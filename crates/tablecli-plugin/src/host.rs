//! The host side: a plugin executable presented as an ordinary [`Adapter`].
//!
//! Probing (`hello`) and `parse_target` use short-lived blocking sessions
//! (they run at startup, before the UI). Connections use a long-lived child
//! process driven asynchronously: one writer channel, one reader task that
//! routes responses to the waiting request by id.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value as Json, json};
use tablecli_core::secrecy::{ExposeSecret, SecretString};
use tablecli_core::{
    Adapter, AdapterInfo, Canceller, CatalogEntry, ConnectConfig, Connection, Error, ExecSummary,
    Message, ObjectPath, OptionKind, OptionSpec, OptionValues, ParsedTarget, Result, RowSink,
    Transport, async_trait,
};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
use tokio::sync::mpsc;

use crate::wire::{self, PLUGIN_ARG, PROTOCOL};

/// How long a plugin may take to answer `hello` or `parse_target`.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(5);

/// The second chance after [`PROBE_TIMEOUT`]: the first start of a new or
/// rebuilt executable can take several seconds on macOS (the system scans
/// it), and the second one is fast.
pub const SLOW_START_TIMEOUT: Duration = Duration::from_secs(20);

/// Error text of a session that got no answer in time.
const NO_ANSWER: &str = "no answer in time";

/// How long the UI waits for a connection label (`describe`) before falling
/// back to a generic one. Asked once per set of values: the answer, or
/// that there was none, is kept for the run.
pub const DESCRIBE_TIMEOUT: Duration = Duration::from_millis(500);

/// An adapter implemented by an external executable.
#[derive(Debug)]
pub struct PluginAdapter {
    exe: PathBuf,
    /// The adapter to ask for in `hello`, when the plugin serves several
    /// (`None`: its only one).
    select: Option<&'static str>,
    info: &'static AdapterInfo,
    options: &'static [OptionSpec],
    /// `label` from `hello`: how to name a connection, e.g.
    /// `"{user}@{host}/{database}"` or `"{path:file}"`.
    label: Option<String>,
    /// The plugin answers `describe` (Rust plugins served by
    /// `server::main` do: it calls the adapter's own `describe`).
    can_describe: bool,
    /// What `describe` gave, by option values.
    labels: Arc<Mutex<HashMap<OptionValues, Described>>>,
    /// What `parse_target` answered, by target (`None`: not the plugin's).
    parsed: Mutex<HashMap<String, Option<ParsedTarget>>>,
}

/// How many answers to `parse_target` are kept (a few targets are asked
/// again and again; each file opened adds one).
const PARSED_KEPT: usize = 256;

/// A label asked of the plugin with `describe`.
#[derive(Debug)]
enum Described {
    /// Still waiting: a slow first start (see [`SLOW_START_TIMEOUT`]) may
    /// answer after the UI stopped waiting.
    Asking,
    Label(String),
    /// No answer, or an error: the generic label for the rest of the run.
    Failed,
}

impl PluginAdapter {
    /// Starts `exe`, asks for its description and returns its (first)
    /// adapter. See [`PluginAdapter::probe_all`].
    pub fn probe(exe: &Path) -> std::result::Result<&'static Self, String> {
        Self::probe_all(exe)?
            .into_iter()
            .next()
            .ok_or_else(|| "hello reply without adapter".to_owned())
    }

    /// Starts `exe`, asks for its description and returns every adapter it
    /// serves (leaked: adapters live for the whole process, like the
    /// built-in ones). A plugin serving several lists them in `adapters`;
    /// each session then names the one it wants in `hello`.
    pub fn probe_all(exe: &Path) -> std::result::Result<Vec<&'static Self>, String> {
        Self::from_hello(exe, &Self::hello(exe)?)
    }

    /// Starts `exe` and returns its answer to `hello`: the description of
    /// the adapters it serves. The answer depends only on the executable,
    /// so it can be kept and given to [`PluginAdapter::from_hello`] at the
    /// next start instead of starting the plugin again.
    pub fn hello(exe: &Path) -> std::result::Result<Json, String> {
        let replies = probe_session(exe, None, &[])?;
        replies
            .into_iter()
            .next()
            .ok_or_else(|| "no reply to hello".to_owned())
    }

    /// The adapters `exe` serves, from its answer to `hello` (fresh from
    /// [`PluginAdapter::hello`] or kept from an earlier start). Nothing is
    /// started; the plugin runs when one of its adapters is first used.
    pub fn from_hello(exe: &Path, hello: &Json) -> std::result::Result<Vec<&'static Self>, String> {
        let listed = hello
            .get("adapters")
            .and_then(Json::as_array)
            .filter(|l| l.len() > 1);
        let entries: Vec<(&Json, bool)> = match listed {
            Some(list) => list.iter().map(|a| (a, true)).collect(),
            None => vec![(
                hello.get("adapter").ok_or("hello reply without adapter")?,
                false,
            )],
        };
        let mut out = Vec::with_capacity(entries.len());
        for (adapter, selected) in entries {
            let (info, options) = wire::adapter_from_json(adapter)?;
            let adapter: &'static Self = Box::leak(Box::new(Self {
                exe: exe.to_owned(),
                select: selected.then_some(info.id),
                info,
                options,
                label: adapter
                    .get("label")
                    .and_then(Json::as_str)
                    .map(str::to_owned),
                can_describe: adapter
                    .get("describe")
                    .and_then(Json::as_bool)
                    .unwrap_or(false),
                labels: Arc::default(),
                parsed: Mutex::new(HashMap::new()),
            }));
            out.push(adapter);
        }
        Ok(out)
    }

    /// The plugin executable.
    pub fn path(&self) -> &Path {
        &self.exe
    }

    /// The plugin's label for `values`. Asked once: the first time the
    /// plugin is started in the background and waited for
    /// [`DESCRIBE_TIMEOUT`]; an answer that comes later (a slow first
    /// start) is kept for the next frames, and no answer within
    /// [`SLOW_START_TIMEOUT`], or an error, is kept as `None`. A frame
    /// never waits for an earlier one's question, and never starts the
    /// plugin again for the same values.
    fn ask_describe(&self, values: &OptionValues) -> Option<String> {
        {
            let mut labels = lock(&self.labels);
            match labels.get(values) {
                Some(Described::Label(label)) => return Some(label.clone()),
                Some(Described::Asking | Described::Failed) => return None,
                None => {
                    labels.insert(values.clone(), Described::Asking);
                }
            }
        }
        let request = json!({
            "method": "describe",
            "params": { "values": wire::string_map_to_json(values.iter().map(|(k, v)| (k, v.as_str()))) },
        });
        let (tx, rx) = std::sync::mpsc::channel();
        let (exe, select, labels, values) = (
            self.exe.clone(),
            self.select,
            Arc::clone(&self.labels),
            values.clone(),
        );
        std::thread::spawn(move || {
            let label = blocking_session(&exe, select, &[request], SLOW_START_TIMEOUT)
                .ok()
                .and_then(|r| r.get(1).and_then(Json::as_str).map(str::to_owned));
            let described = match &label {
                Some(l) => Described::Label(l.clone()),
                None => Described::Failed,
            };
            lock(&labels).insert(values, described);
            // Nobody waits any more when the answer came late.
            let _ = tx.send(label);
        });
        rx.recv_timeout(DESCRIBE_TIMEOUT).ok().flatten()
    }

    /// Whether `target` looks like ours (URL scheme or file extension), so
    /// the plugin is only started for targets it may accept.
    fn may_accept(&self, target: &str) -> bool {
        let scheme = target.split_once(':').map(|(s, _)| s.to_ascii_lowercase());
        let ext = Path::new(target)
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase);
        scheme.is_some_and(|s| self.info.url_schemes.contains(&s.as_str()))
            || ext.is_some_and(|e| self.info.file_extensions.contains(&e.as_str()))
            // A folder: a plugin may serve it (the Files adapter does).
            || Path::new(target).is_dir()
    }
}

#[async_trait]
impl Adapter for PluginAdapter {
    fn info(&self) -> &'static AdapterInfo {
        self.info
    }

    fn options(&self) -> &'static [OptionSpec] {
        self.options
    }

    /// Called by the UI on every frame: uses the plugin's `label`
    /// template; else, when the plugin answers `describe`, asks it once per
    /// set of values (see [`PluginAdapter::ask_describe`]); else, or while
    /// there is no answer, the file name of the first path option, else the
    /// first required option, else the adapter name.
    fn describe(&self, values: &OptionValues) -> String {
        let value = |key: &str| {
            values.get(key).map(String::as_str).or_else(|| {
                self.options
                    .iter()
                    .find(|o| o.key == key)
                    .and_then(|o| o.default)
            })
        };
        if let Some(template) = &self.label {
            return render_label(template, &value);
        }
        if self.can_describe
            && let Some(label) = self.ask_describe(values)
        {
            return label;
        }
        let file_name = |p: &str| {
            Path::new(p)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(p)
                .to_owned()
        };
        self.options
            .iter()
            .find(|o| o.kind == OptionKind::Path)
            .and_then(|o| value(o.key))
            .map(file_name)
            .or_else(|| {
                self.options
                    .iter()
                    .find(|o| o.required && !o.is_secret())
                    .and_then(|o| value(o.key))
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| self.info.name.to_owned())
    }

    /// Asks the plugin once per target, as the answer depends on the
    /// target only: the connections dialog asks for each container it
    /// lists at every frame. A failure (no answer, an error) isn't kept,
    /// so the next use asks again, as before.
    fn parse_target(&self, target: &str) -> Option<ParsedTarget> {
        if !self.may_accept(target) {
            return None;
        }
        if let Some(parsed) = lock(&self.parsed).get(target) {
            return parsed.as_ref().map(copy_parsed);
        }
        let request = json!({ "method": "parse_target", "params": { "target": target } });
        let replies = probe_session(&self.exe, self.select, &[request]).ok()?;
        let parsed = replies.get(1)?;
        let parsed = (!parsed.is_null()).then(|| ParsedTarget {
            values: wire::string_map_from_json(parsed.get("values")),
            secrets: wire::string_map_from_json(parsed.get("secrets"))
                .into_iter()
                .map(|(k, v)| (k, SecretString::from(v)))
                .collect(),
            notes: wire::strings_from_json(parsed.get("notes")),
        });
        let mut kept = lock(&self.parsed);
        if kept.len() >= PARSED_KEPT {
            kept.clear();
        }
        kept.insert(target.to_owned(), parsed.as_ref().map(copy_parsed));
        parsed
    }

    async fn connect(&self, config: ConnectConfig) -> Result<Arc<dyn Connection>> {
        let client = Client::spawn(&self.exe, self.info.id)?;
        let hello = client.request("hello", hello_params(self.select)).await?;
        if hello.get("protocol").and_then(Json::as_u64) != Some(PROTOCOL) {
            return Err(Error::Connect(
                "plugin speaks another protocol version".into(),
            ));
        }
        let values = wire::string_map_to_json(config.values().iter().map(|(k, v)| (k, v.as_str())));
        let secrets =
            wire::string_map_to_json(config.secrets().iter().map(|(k, v)| (k, v.expose_secret())));
        let connected = client
            .request("connect", json!({ "values": values, "secrets": secrets }))
            .await?;
        Ok(Arc::new(PluginConnection {
            client: Arc::new(client),
            cancel: self.info.capabilities.cancel,
            dashboard: self.info.capabilities.dashboard.exists(),
            transport: wire::transport_from_json(connected.get("transport")),
        }))
    }
}

/// A copy of `parsed` (`ParsedTarget` isn't `Clone`; its secrets stay
/// wrapped).
fn copy_parsed(parsed: &ParsedTarget) -> ParsedTarget {
    ParsedTarget {
        values: parsed.values.clone(),
        secrets: parsed.secrets.clone(),
        notes: parsed.notes.clone(),
    }
}

/// Fills `{key}` (the value) and `{key:file}` (its file name) in a label
/// template; unknown or empty keys become `?`.
fn render_label<'a>(template: &str, value: &dyn Fn(&str) -> Option<&'a str>) -> String {
    let mut out = String::new();
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        let Some(end) = rest[start..].find('}') else {
            out.push_str(&rest[start..]);
            return out;
        };
        let field = &rest[start + 1..start + end];
        let (key, file) = match field.strip_suffix(":file") {
            Some(k) => (k, true),
            None => (field, false),
        };
        let v = value(key).filter(|v| !v.is_empty()).unwrap_or("?");
        if file {
            out.push_str(
                Path::new(v)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or(v),
            );
        } else {
            out.push_str(v);
        }
        rest = &rest[start + end + 1..];
    }
    out.push_str(rest);
    out
}

/// [`blocking_session`] with [`PROBE_TIMEOUT`], tried once more with
/// [`SLOW_START_TIMEOUT`] if the plugin didn't answer in time.
fn probe_session(
    exe: &Path,
    select: Option<&str>,
    requests: &[Json],
) -> std::result::Result<Vec<Json>, String> {
    probe_session_with(exe, select, requests, PROBE_TIMEOUT, SLOW_START_TIMEOUT)
}

fn probe_session_with(
    exe: &Path,
    select: Option<&str>,
    requests: &[Json],
    first: Duration,
    second: Duration,
) -> std::result::Result<Vec<Json>, String> {
    match blocking_session(exe, select, requests, first) {
        Err(e) if e == NO_ANSWER => blocking_session(exe, select, requests, second),
        other => other,
    }
}

/// `hello`'s parameters: the protocol, that this host takes `message`
/// events and results of documents (`columns_added`, absent cells), and
/// the adapter wanted when the plugin serves several.
fn hello_params(select: Option<&str>) -> Json {
    let mut params = json!({ "protocol": PROTOCOL, "messages": true, "documents": true });
    if let Some(id) = select {
        params["adapter"] = json!(id);
    }
    params
}

/// Runs `hello` plus `requests` (ids assigned here) in a fresh plugin
/// process, then closes it. Returns the results in order, `hello` first.
fn blocking_session(
    exe: &Path,
    select: Option<&str>,
    requests: &[Json],
    timeout: Duration,
) -> std::result::Result<Vec<Json>, String> {
    let mut child = std::process::Command::new(exe)
        .arg(PLUGIN_ARG)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("cannot start: {e}"))?;
    let mut lines = vec![json!({ "id": 0, "method": "hello", "params": hello_params(select) })];
    lines.extend(requests.iter().enumerate().map(|(i, r)| {
        let mut r = r.clone();
        r["id"] = json!(i + 1);
        r
    }));
    let count = lines.len();
    if let Some(mut stdin) = child.stdin.take() {
        for l in &lines {
            writeln!(stdin, "{l}").map_err(|e| format!("cannot write to plugin: {e}"))?;
        }
        // Dropping stdin closes it: the plugin exits after answering.
    }
    let stdout = child.stdout.take().ok_or("no stdout")?;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut results: Vec<Option<std::result::Result<Json, String>>> = vec![None; count];
        for line in BufReader::new(stdout)
            .lines()
            .map_while(std::result::Result::ok)
        {
            let Ok(msg) = serde_json::from_str::<Json>(&line) else {
                continue;
            };
            let Some(i) = msg.get("id").and_then(Json::as_u64).map(|i| i as usize) else {
                continue;
            };
            if let Some(slot) = results.get_mut(i) {
                *slot = Some(match (msg.get("result"), msg.get("error")) {
                    (Some(r), _) => Ok(r.clone()),
                    (_, Some(e)) => Err(wire::error_from_json(e).to_string()),
                    _ => Err("malformed reply".into()),
                });
            }
            if results.iter().all(Option::is_some) {
                break;
            }
        }
        let _ = tx.send(results);
    });
    let outcome = rx.recv_timeout(timeout);
    let _ = child.kill();
    let _ = child.wait();
    let results = outcome.map_err(|_| NO_ANSWER.to_owned())?;
    results
        .into_iter()
        .map(|r| r.unwrap_or_else(|| Err("no reply".into())))
        .collect()
}

/// A running plugin process with request routing.
#[derive(Debug)]
struct Client {
    out: mpsc::UnboundedSender<String>,
    pending: Arc<Mutex<HashMap<u64, mpsc::UnboundedSender<Json>>>>,
    next_id: AtomicU64,
    closed: Arc<AtomicBool>,
    /// Killed when the client is dropped (`kill_on_drop`); taken by
    /// [`Client::shutdown`].
    child: Mutex<Option<tokio::process::Child>>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl Client {
    fn spawn(exe: &Path, id: &'static str) -> Result<Self> {
        let mut child = tokio::process::Command::new(exe)
            .arg(PLUGIN_ARG)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| Error::Connect(format!("cannot start plugin {}: {e}", exe.display())))?;
        let (Some(stdin), Some(stdout), Some(stderr)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            return Err(Error::Connect("plugin pipes unavailable".into()));
        };

        let (out, mut out_rx) = mpsc::unbounded_channel::<String>();
        tokio::spawn(async move {
            let mut stdin = stdin;
            while let Some(line) = out_rx.recv().await {
                if stdin.write_all(line.as_bytes()).await.is_err() || stdin.flush().await.is_err() {
                    break;
                }
            }
        });

        let pending: Arc<Mutex<HashMap<u64, mpsc::UnboundedSender<Json>>>> = Arc::default();
        let closed = Arc::new(AtomicBool::new(false));
        {
            let pending = Arc::clone(&pending);
            let closed = Arc::clone(&closed);
            tokio::spawn(async move {
                let mut lines = tokio::io::BufReader::new(stdout).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    let Ok(msg) = serde_json::from_str::<Json>(&line) else {
                        tracing::warn!(plugin = id, "ignoring non-protocol output: {line}");
                        continue;
                    };
                    let Some(rid) = msg.get("id").and_then(Json::as_u64) else {
                        continue;
                    };
                    let done = msg.get("result").is_some() || msg.get("error").is_some();
                    let mut map = lock(&pending);
                    if let Some(tx) = map.get(&rid) {
                        let _ = tx.send(msg);
                    }
                    if done {
                        map.remove(&rid);
                    }
                }
                // Process gone: fail everything still waiting.
                closed.store(true, Ordering::SeqCst);
                lock(&pending).clear();
            });
        }
        // Plugin diagnostics go to the tablecli log, never the screen.
        tokio::spawn(async move {
            let mut lines = tokio::io::BufReader::new(stderr).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                tracing::debug!(plugin = id, "{line}");
            }
        });

        Ok(Self {
            out,
            pending,
            next_id: AtomicU64::new(1),
            closed,
            child: Mutex::new(Some(child)),
        })
    }

    fn send(&self, msg: &Json) {
        let _ = self.out.send(format!("{msg}\n"));
    }

    /// Sends a request; its replies (events, then result or error) arrive on
    /// the returned channel.
    fn start(&self, method: &str, params: Json) -> Result<(u64, mpsc::UnboundedReceiver<Json>)> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(Error::Closed);
        }
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = mpsc::unbounded_channel();
        lock(&self.pending).insert(id, tx);
        self.send(&json!({ "id": id, "method": method, "params": params }));
        Ok((id, rx))
    }

    /// Asks the plugin to close, then waits for the process to exit (so
    /// files it held, e.g. a DuckDB database lock, are released); kills it
    /// if it doesn't exit in time.
    async fn shutdown(&self) {
        let _ =
            tokio::time::timeout(Duration::from_secs(2), self.request("close", json!({}))).await;
        let child = lock(&self.child).take();
        if let Some(mut child) = child
            && tokio::time::timeout(Duration::from_secs(2), child.wait())
                .await
                .is_err()
        {
            let _ = child.kill().await;
        }
    }

    async fn request(&self, method: &str, params: Json) -> Result<Json> {
        let (_, mut rx) = self.start(method, params)?;
        while let Some(msg) = rx.recv().await {
            if let Some(r) = msg.get("result") {
                return Ok(r.clone());
            }
            if let Some(e) = msg.get("error") {
                return Err(wire::error_from_json(e));
            }
        }
        Err(Error::Closed)
    }
}

/// A connection served by a plugin process.
#[derive(Debug)]
struct PluginConnection {
    client: Arc<Client>,
    cancel: bool,
    /// The plugin said it has a dashboard (`hello`).
    dashboard: bool,
    /// What `connect` said of the connection's transport, if it did.
    transport: Option<Transport>,
}

fn protocol_error(e: String) -> Error {
    Error::Query(format!("plugin protocol error: {e}"))
}

#[async_trait]
impl Connection for PluginConnection {
    async fn execute(&self, sql: &str, mut sink: RowSink) -> Result<ExecSummary> {
        let (id, mut rx) = self
            .client
            .start("execute", json!({ "sql": sql, "limit": sink.limit() }))?;
        let mut stopped = false;
        while let Some(msg) = rx.recv().await {
            match msg.get("event").and_then(Json::as_str) {
                Some("columns") if !stopped => {
                    let cols = wire::columns_from_json(&msg["columns"]).map_err(protocol_error)?;
                    sink.set_columns(cols);
                }
                Some("columns_added") if !stopped => {
                    let cols = wire::columns_from_json(&msg["columns"]).map_err(protocol_error)?;
                    sink.add_columns(cols).await;
                }
                Some("rows") if !stopped => {
                    for row in msg["rows"].as_array().into_iter().flatten() {
                        let row = wire::row_from_json(row).map_err(protocol_error)?;
                        if sink.push(row).await.is_break() {
                            // Limit or memory cap reached here: tell the plugin.
                            self.client
                                .send(&json!({ "method": "stop", "params": { "id": id } }));
                            stopped = true;
                            break;
                        }
                    }
                }
                // Kept even after `stop`: the rows are enough, not the
                // messages (the sink bounds them).
                Some("message") => {
                    let text = |key: &str| msg[key].as_str().unwrap_or_default().to_owned();
                    sink.message(Message::new(text("severity"), text("text")))
                        .await;
                }
                Some(_) => {}
                None => {
                    if let Some(e) = msg.get("error") {
                        return Err(wire::error_from_json(e));
                    }
                    let theirs = wire::summary_from_json(msg.get("result").unwrap_or(&Json::Null));
                    sink.messages_dropped(theirs.messages_dropped);
                    let mut summary = sink.finish(theirs.rows_affected).await;
                    summary.truncated |= theirs.truncated;
                    return Ok(summary);
                }
            }
        }
        Err(Error::Closed)
    }

    async fn children(&self, parent: &ObjectPath) -> Result<Vec<CatalogEntry>> {
        let r = self
            .client
            .request("children", json!({ "path": wire::path_to_json(parent) }))
            .await?;
        wire::entries_from_json(&r).map_err(protocol_error)
    }

    async fn ddl(&self, path: &ObjectPath) -> Result<Option<String>> {
        let r = self
            .client
            .request("ddl", json!({ "path": wire::path_to_json(path) }))
            .await?;
        Ok(r.as_str().map(str::to_owned))
    }

    async fn dashboard(&self) -> Result<Option<tablecli_core::dashboard::Dashboard>> {
        // Asked only of a plugin that says it has one: an older plugin
        // doesn't know the method.
        if !self.dashboard {
            return Ok(None);
        }
        let r = self.client.request("dashboard", json!({})).await?;
        if r.is_null() {
            return Ok(None);
        }
        wire::dashboard_from_json(&r)
            .map(Some)
            .map_err(protocol_error)
    }

    fn canceller(&self) -> Option<Canceller> {
        if !self.cancel {
            return None;
        }
        let client = Arc::clone(&self.client);
        Some(Canceller::from_fn(move || {
            client.send(&json!({ "method": "cancel" }));
        }))
    }

    fn transport(&self) -> Option<Transport> {
        self.transport
    }

    async fn close(&self) -> Result<()> {
        self.client.shutdown().await;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::render_label;

    #[test]
    fn label_templates() {
        let v = |k: &str| match k {
            "user" => Some("bob"),
            "host" => Some("db.example.com"),
            "path" => Some("/data/sales.csv"),
            "empty" => Some(""),
            _ => None,
        };
        assert_eq!(render_label("{user}@{host}", &v), "bob@db.example.com");
        assert_eq!(render_label("{path:file}", &v), "sales.csv");
        assert_eq!(render_label("{missing}/{empty}", &v), "?/?");
        assert_eq!(render_label("open {brace", &v), "open {brace");
    }

    /// A plugin slow only on its first start (as on macOS after a rebuild)
    /// answers the second try; one that never answers still fails.
    #[cfg(unix)]
    #[test]
    fn a_slow_first_start_gets_a_second_chance() {
        use std::time::Duration;
        let dir = std::env::temp_dir().join(format!("tablecli-slow-plugin-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let marker = dir.join("started");
        let exe = dir.join("plugin.sh");
        tablecli_testdb::write_executable(
            &exe,
            &format!(
                "#!/bin/sh\nif [ ! -e '{m}' ]; then touch '{m}'; sleep 2; fi\nread line\necho '{{\"id\":0,\"result\":{{}}}}'\n",
                m = marker.display()
            ),
        );
        let fast = Duration::from_millis(500);
        let replies = super::probe_session_with(&exe, None, &[], fast, Duration::from_secs(10))
            .expect("second try answers");
        assert_eq!(replies.len(), 1);
        tablecli_testdb::write_executable(&exe, "#!/bin/sh\nsleep 5\n");
        let err =
            super::probe_session_with(&exe, None, &[], fast, fast).expect_err("never answers");
        assert_eq!(err, super::NO_ANSWER);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A plugin in a script: answers `hello` with one adapter that says it
    /// answers `describe`, then runs `then` (shell); each start is a line
    /// in `starts`. Returns the adapter.
    #[cfg(unix)]
    fn scripted(name: &str, then: &str) -> (&'static super::PluginAdapter, std::path::PathBuf) {
        use tablecli_core::{AdapterInfo, Capabilities, Dialect, OptionKind, OptionSpec};
        static OPTS: &[OptionSpec] =
            &[OptionSpec::new("path", "File", OptionKind::Path).required()];
        static INFO: AdapterInfo = AdapterInfo {
            id: "mute",
            name: "Mute",
            dialect: Dialect::Ansi,
            capabilities: Capabilities {
                cancel: false,
                ddl: false,
                transactions: false,
                dashboard: tablecli_core::DashboardSupport::None,
                diagram: false,
            },
            url_schemes: &["mute"],
            file_extensions: &[],
        };
        let dir = std::env::temp_dir().join(format!("tablecli-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        let starts = dir.join("starts");
        let exe = dir.join("plugin.sh");
        tablecli_testdb::write_executable(
            &exe,
            &format!(
                "#!/bin/sh\n[ -n \"$WARM_UP\" ] && exit 0\necho started >> '{}'\nread line\necho '{{\"id\":0,\"result\":{{}}}}'\n{then}\n",
                starts.display()
            ),
        );
        // The first start of a new executable can be slow on macOS (see
        // `SLOW_START_TIMEOUT`): not the one the test times.
        let _ = std::process::Command::new(&exe)
            .env("WARM_UP", "1")
            .status();
        let hello = serde_json::json!({
            "protocol": crate::wire::PROTOCOL,
            "adapter": crate::wire::describe_adapter(&INFO, OPTS),
        });
        let adapter = super::PluginAdapter::from_hello(&exe, &hello)
            .expect("adapter")
            .into_iter()
            .next()
            .expect("one adapter");
        (adapter, starts)
    }

    #[cfg(unix)]
    fn starts(file: &std::path::Path) -> usize {
        std::fs::read_to_string(file)
            .unwrap_or_default()
            .lines()
            .count()
    }

    /// A plugin that says it answers `describe` and doesn't: the label is
    /// the generic one, and the plugin is asked once, not at every frame
    /// (each time half a second and a process).
    #[cfg(unix)]
    #[test]
    fn a_plugin_that_does_not_describe_is_asked_once() {
        use std::time::{Duration, Instant};
        use tablecli_core::Adapter;
        let (adapter, file) = scripted("mute-plugin", "exec sleep 3");
        let values: tablecli_core::OptionValues =
            [("path".to_owned(), "/data/sales.db".to_owned())].into();
        let first = adapter.describe(&values);
        assert_eq!(first, "sales.db", "the generic label");
        let started = Instant::now();
        let second = adapter.describe(&values);
        let took = started.elapsed();
        assert_eq!(second, first);
        let count = starts(&file);
        assert!(
            took < Duration::from_millis(50),
            "asked again: {took:?}, {count} starts"
        );
        assert_eq!(count, 1, "started again");
    }

    #[cfg(unix)]
    fn path_values(path: &str) -> tablecli_core::OptionValues {
        [("path".to_owned(), path.to_owned())].into()
    }

    /// An answer in time is the label at once; other values are asked on
    /// their own; an error is kept like no answer.
    #[cfg(unix)]
    #[test]
    fn describe_answers_and_errors_are_kept() {
        use tablecli_core::Adapter;
        let (adapter, file) = scripted(
            "describing-plugin",
            r#"read line; case "$line" in *x.db*) echo '{"id":1,"result":"the x database"}';; *) echo '{"id":1,"error":{"kind":"query","message":"no"}}';; esac"#,
        );
        assert_eq!(adapter.describe(&path_values("/a/x.db")), "the x database");
        assert_eq!(adapter.describe(&path_values("/a/x.db")), "the x database");
        assert_eq!(starts(&file), 1);
        assert_eq!(adapter.describe(&path_values("/a/y.db")), "y.db");
        assert_eq!(adapter.describe(&path_values("/a/y.db")), "y.db");
        assert_eq!(starts(&file), 2);
    }

    /// A plugin slow to answer (its first start, on macOS after a rebuild)
    /// gets the generic label first and its own once it answers, without
    /// being started again.
    #[cfg(unix)]
    #[test]
    fn a_late_label_shows_once_it_comes() {
        use std::time::{Duration, Instant};
        use tablecli_core::Adapter;
        let (adapter, file) = scripted(
            "late-plugin",
            r#"read line; sleep 1; echo '{"id":1,"result":"late label"}'"#,
        );
        let values = path_values("/a/z.db");
        assert_eq!(adapter.describe(&values), "z.db");
        let deadline = Instant::now() + Duration::from_secs(10);
        while adapter.describe(&values) != "late label" && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(adapter.describe(&values), "late label");
        assert_eq!(starts(&file), 1);
    }

    /// `parse_target` is asked once per target: the connections dialog
    /// asks it for every container it lists, at every frame.
    #[cfg(unix)]
    #[test]
    fn a_target_is_parsed_once() {
        use std::time::Instant;
        use tablecli_core::Adapter;
        let (adapter, file) = scripted(
            "parsing-plugin",
            r#"read line; case "$line" in *mute:one*) echo '{"id":1,"result":{"values":{"path":"/one"}}}';; *) echo '{"id":1,"result":null}';; esac"#,
        );
        let started = Instant::now();
        let one = adapter.parse_target("mute:one").expect("parsed");
        let first = started.elapsed();
        assert_eq!(one.values.get("path").map(String::as_str), Some("/one"));
        let started = Instant::now();
        let again = adapter.parse_target("mute:one").expect("parsed");
        let second = started.elapsed();
        assert_eq!(again.values, one.values);
        assert!(adapter.parse_target("mute:two").is_none());
        assert!(adapter.parse_target("mute:two").is_none());
        let count = starts(&file);
        assert_eq!(count, 2, "first {first:?}, second {second:?}");
    }
}
