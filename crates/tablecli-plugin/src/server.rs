//! Serving an [`Adapter`] as a plugin process (protocol v1).
//!
//! A plugin binary is one line: `fn main() -> ExitCode {
//! tablecli_plugin::server::main(&MyAdapter) }`, or [`main_many`] for a
//! plugin serving several adapters (each session picks one in `hello`). Requests are handled
//! concurrently (a long `execute` doesn't block catalog loading); responses
//! go through one writer so lines never interleave.

use std::collections::{BTreeMap, HashMap};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{Value as Json, json};
use tablecli_core::secrecy::SecretString;
use tablecli_core::{
    Adapter, ConnectConfig, Connection, DEFAULT_CHANNEL_CAPACITY, Error, ResultEvent, RowSink,
    Value,
};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::mpsc;

use crate::wire::{self, PLUGIN_ARG, PROTOCOL};

/// Entry point for a plugin binary: serves `adapter` on stdin/stdout when
/// started by tablecli (`--tablecli-plugin`), otherwise explains itself.
pub fn main(adapter: &'static dyn Adapter) -> ExitCode {
    main_many(Box::leak(Box::new([adapter])))
}

/// [`main`] for a plugin serving several adapters, the first by default.
pub fn main_many(adapters: &'static [&'static dyn Adapter]) -> ExitCode {
    if !std::env::args().any(|a| a == PLUGIN_ARG) {
        let names: Vec<&str> = adapters.iter().map(|a| a.info().name).collect();
        eprintln!(
            "This is the {} plugin for tablecli. tablecli starts it when needed;\n\
             install it next to the tablecli binary or in its plugins directory\n\
             (see `tablecli --paths`).",
            names.join(" and ")
        );
        return ExitCode::from(2);
    }
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("cannot start the async runtime: {e}");
            return ExitCode::FAILURE;
        }
    };
    let result = runtime.block_on(serve_many(
        adapters,
        tokio::io::stdin(),
        tokio::io::stdout(),
    ));
    // Don't wait for driver threads stuck on I/O.
    runtime.shutdown_background();
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("plugin I/O error: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Shared state of one plugin process (one connection).
struct State {
    adapters: &'static [&'static dyn Adapter],
    /// The adapter this session serves: the first until `hello` names one.
    adapter: Mutex<&'static dyn Adapter>,
    conn: Mutex<Option<Arc<dyn Connection>>>,
    /// Stop flags of streaming `execute` requests, by request id.
    streams: Mutex<HashMap<u64, Arc<AtomicBool>>>,
    /// The host takes `message` events (it said so in `hello`); a host
    /// that doesn't (0.1.0) gets none.
    messages: AtomicBool,
    /// The host takes results of documents (it said so in `hello`):
    /// `columns_added` events and `absent` cells. A host that doesn't
    /// gets the columns of the first `columns` event only, a null for an
    /// absent cell, and a warning naming the fields left out.
    documents: AtomicBool,
    out: mpsc::UnboundedSender<Json>,
}

impl State {
    fn send(&self, msg: Json) {
        // The writer only stops when stdout is gone; then nobody listens.
        let _ = self.out.send(msg);
    }

    fn reply(&self, id: u64, result: Result<Json, Error>) {
        self.send(match result {
            Ok(r) => json!({ "id": id, "result": r }),
            Err(e) => json!({ "id": id, "error": wire::error_to_json(&e) }),
        });
    }

    fn adapter(&self) -> &'static dyn Adapter {
        *lock(&self.adapter)
    }

    fn connection(&self) -> Result<Arc<dyn Connection>, Error> {
        lock(&self.conn).clone().ok_or(Error::Closed)
    }
}

/// Locks a mutex; a poisoned lock (a panicking task) still holds valid data.
fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Serves `adapter` until `input` closes or `close` is received.
pub async fn serve<R, W>(adapter: &'static dyn Adapter, input: R, output: W) -> std::io::Result<()>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin + Send + 'static,
{
    serve_many(Box::leak(Box::new([adapter])), input, output).await
}

/// [`serve`] for several adapters: `hello` may name the one to serve.
pub async fn serve_many<R, W>(
    adapters: &'static [&'static dyn Adapter],
    input: R,
    output: W,
) -> std::io::Result<()>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin + Send + 'static,
{
    let (out, mut out_rx) = mpsc::unbounded_channel::<Json>();
    let writer = tokio::spawn(async move {
        let mut output = output;
        while let Some(msg) = out_rx.recv().await {
            let mut line = msg.to_string();
            line.push('\n');
            output.write_all(line.as_bytes()).await?;
            output.flush().await?;
        }
        Ok::<_, std::io::Error>(())
    });
    let Some(&first) = adapters.first() else {
        return Err(std::io::Error::other("a plugin needs an adapter"));
    };
    let state = Arc::new(State {
        adapters,
        adapter: Mutex::new(first),
        conn: Mutex::new(None),
        streams: Mutex::new(HashMap::new()),
        messages: AtomicBool::new(false),
        documents: AtomicBool::new(false),
        out,
    });

    let mut lines = BufReader::new(input).lines();
    let mut closed = false;
    while let Some(line) = lines.next_line().await? {
        if line.trim().is_empty() {
            continue;
        }
        let msg: Json = match serde_json::from_str(&line) {
            Ok(m) => m,
            Err(e) => {
                state.send(json!({ "error": { "kind": "query", "message": format!("invalid JSON: {e}") } }));
                continue;
            }
        };
        let method = msg
            .get("method")
            .and_then(Json::as_str)
            .unwrap_or("")
            .to_owned();
        let params = msg.get("params").cloned().unwrap_or(Json::Null);
        let id = msg.get("id").and_then(Json::as_u64);
        if method == "close" {
            if let Ok(conn) = state.connection() {
                let _ = conn.close().await;
            }
            if let Some(id) = id {
                state.reply(id, Ok(json!({})));
            }
            closed = true;
            break;
        }
        if method == "connect" {
            // In order: requests sent after `connect` must see the connection.
            let result = run(&state, &method, &params, id.unwrap_or(0)).await;
            if let Some(id) = id {
                state.reply(id, result);
            }
            continue;
        }
        handle(&state, &method, params, id);
    }
    // The host went away without `close` (it exited, or was killed): the
    // connection is closed all the same, so that a file database writes
    // back what it holds before this process ends.
    if !closed && let Ok(conn) = state.connection() {
        let _ = conn.close().await;
    }
    // Give queued replies (e.g. to `close`) a moment to be written; tasks
    // still running are abandoned: the host is gone or asked us to stop.
    drop(state);
    match tokio::time::timeout(std::time::Duration::from_millis(500), writer).await {
        Ok(joined) => joined.map_err(std::io::Error::other)?,
        Err(_) => Ok(()),
    }
}

fn handle(state: &Arc<State>, method: &str, params: Json, id: Option<u64>) {
    let Some(id) = id else {
        // Notifications.
        match method {
            "stop" => {
                if let Some(target) = params.get("id").and_then(Json::as_u64)
                    && let Some(flag) = lock(&state.streams).get(&target)
                {
                    flag.store(true, Ordering::SeqCst);
                }
            }
            "cancel" => {
                if let Ok(conn) = state.connection()
                    && let Some(c) = conn.canceller()
                {
                    tokio::spawn(async move {
                        let _ = c.cancel().await;
                    });
                }
            }
            _ => {}
        }
        return;
    };
    match method {
        "hello" => {
            let theirs = params.get("protocol").and_then(Json::as_u64);
            let wanted = params.get("adapter").and_then(Json::as_str);
            let chosen = match wanted {
                None => Some(state.adapter()),
                Some(w) => state.adapters.iter().copied().find(|a| a.info().id == w),
            };
            let result = match (theirs == Some(PROTOCOL), chosen) {
                (false, _) => Err(Error::Config(format!(
                    "protocol {theirs:?} not supported (this plugin speaks {PROTOCOL})"
                ))),
                (true, None) => Err(Error::Config(format!(
                    "this plugin has no adapter {}",
                    wanted.unwrap_or_default()
                ))),
                (true, Some(adapter)) => {
                    *lock(&state.adapter) = adapter;
                    let messages = params.get("messages").and_then(Json::as_bool);
                    state
                        .messages
                        .store(messages == Some(true), Ordering::SeqCst);
                    let documents = params.get("documents").and_then(Json::as_bool);
                    state
                        .documents
                        .store(documents == Some(true), Ordering::SeqCst);
                    let describe =
                        |a: &&'static dyn Adapter| wire::describe_adapter(a.info(), a.options());
                    let mut reply = json!({
                        "protocol": PROTOCOL,
                        "adapter": describe(&adapter),
                    });
                    if state.adapters.len() > 1 {
                        reply["adapters"] = state.adapters.iter().map(describe).collect();
                    }
                    Ok(reply)
                }
            };
            state.reply(id, result);
        }
        "describe" => {
            let values = wire::string_map_from_json(params.get("values"));
            state.reply(id, Ok(Json::String(state.adapter().describe(&values))));
        }
        "parse_target" => {
            let target = params.get("target").and_then(Json::as_str).unwrap_or("");
            let result = state.adapter().parse_target(target).map_or(Json::Null, |p| {
                let mut reply = json!({
                    "values": wire::string_map_to_json(p.values.iter().map(|(k, v)| (k, v.as_str()))),
                    "secrets": wire::string_map_to_json(p.secrets.iter().map(|(k, v)| {
                        (k, tablecli_core::secrecy::ExposeSecret::expose_secret(v))
                    })),
                });
                if !p.notes.is_empty() {
                    reply["notes"] = json!(p.notes);
                }
                reply
            });
            state.reply(id, Ok(result));
        }
        _ => {
            let state = Arc::clone(state);
            let method = method.to_owned();
            tokio::spawn(async move {
                let result = run(&state, &method, &params, id).await;
                state.reply(id, result);
            });
        }
    }
}

async fn run(state: &Arc<State>, method: &str, params: &Json, id: u64) -> Result<Json, Error> {
    match method {
        "connect" => {
            let values = wire::string_map_from_json(params.get("values"));
            let secrets: BTreeMap<String, SecretString> =
                wire::string_map_from_json(params.get("secrets"))
                    .into_iter()
                    .map(|(k, v)| (k, SecretString::from(v)))
                    .collect();
            let config = ConnectConfig::new(state.adapter().options(), values, secrets)?;
            let conn = state.adapter().connect(config).await?;
            let result = match conn.transport() {
                Some(t) => json!({ "transport": wire::transport_to_json(&t) }),
                None => json!({}),
            };
            *lock(&state.conn) = Some(conn);
            Ok(result)
        }
        "execute" => execute(state, params, id).await,
        "children" => {
            let path = wire::path_from_json(params.get("path").unwrap_or(&Json::Null))
                .map_err(Error::Query)?;
            let entries = state.connection()?.children(&path).await?;
            Ok(wire::entries_to_json(&entries))
        }
        "ddl" => {
            let path = wire::path_from_json(params.get("path").unwrap_or(&Json::Null))
                .map_err(Error::Query)?;
            Ok(state
                .connection()?
                .ddl(&path)
                .await?
                .map_or(Json::Null, Json::String))
        }
        "dashboard" => Ok(state
            .connection()?
            .dashboard()
            .await?
            .map_or(Json::Null, |d| wire::dashboard_to_json(&d))),
        _ => Err(Error::Unsupported("unknown method")),
    }
}

/// Runs a statement, streaming `columns` and `rows` events. A `stop`
/// notification (the host has enough rows) drops the receiver, which makes
/// the adapter's sink report "consumer gone" so it stops fetching.
async fn execute(state: &Arc<State>, params: &Json, id: u64) -> Result<Json, Error> {
    let conn = state.connection()?;
    let sql = params
        .get("sql")
        .and_then(Json::as_str)
        .unwrap_or("")
        .to_owned();
    let limit = params.get("limit").and_then(Json::as_u64);
    let stop = Arc::new(AtomicBool::new(false));
    lock(&state.streams).insert(id, Arc::clone(&stop));

    let (tx, mut rx) = mpsc::channel(DEFAULT_CHANNEL_CAPACITY);
    let sink = RowSink::new(tx, limit);
    let task = tokio::spawn(async move { conn.execute(&sql, sink).await });
    let documents = state.documents.load(Ordering::SeqCst);
    // For a host that doesn't take documents: how many columns it was
    // sent, and the fields it isn't.
    let mut width = usize::MAX;
    let mut left_out: Vec<String> = Vec::new();
    while let Some(event) = rx.recv().await {
        if stop.load(Ordering::SeqCst) {
            break;
        }
        state.send(match event {
            ResultEvent::Columns(cols) => {
                width = cols.len();
                json!({ "id": id, "event": "columns", "columns": wire::columns_to_json(&cols) })
            }
            ResultEvent::ColumnsAdded(cols) if documents => json!({
                "id": id,
                "event": "columns_added",
                "columns": wire::columns_to_json(&cols),
            }),
            ResultEvent::ColumnsAdded(cols) => {
                left_out.extend(cols.into_iter().map(|c| c.name));
                continue;
            }
            ResultEvent::Rows(rows) if documents => json!({
                "id": id,
                "event": "rows",
                "rows": rows.iter().map(|r| wire::row_to_json(r)).collect::<Vec<_>>(),
            }),
            ResultEvent::Rows(rows) => json!({
                "id": id,
                "event": "rows",
                "rows": rows.iter().map(|r| older_row(r, width)).collect::<Vec<_>>(),
            }),
            ResultEvent::Message(m) if state.messages.load(Ordering::SeqCst) => json!({
                "id": id,
                "event": "message",
                "severity": m.severity,
                "text": m.text,
            }),
            ResultEvent::Message(_) => continue,
        });
    }
    drop(rx);
    let result = task
        .await
        .map_err(|e| Error::Query(format!("plugin task failed: {e}")))?;
    lock(&state.streams).remove(&id);
    if !left_out.is_empty() && state.messages.load(Ordering::SeqCst) {
        state.send(json!({
            "id": id,
            "event": "message",
            "severity": "warning",
            "text": left_out_warning(&left_out),
        }));
    }
    result.map(|s| wire::summary_to_json(&s))
}

/// How many field names the warning about fields left out lists.
const LEFT_OUT_SHOWN: usize = 20;

/// A row for a host that doesn't take documents: the columns it was sent,
/// an absent cell as null, an exact value as the value shown.
fn older_row(row: &[Value], width: usize) -> Json {
    Json::Array(
        row.iter()
            .take(width)
            .map(|v| match v.plain() {
                Value::Absent => Json::Null,
                v => wire::value_to_json(v),
            })
            .collect(),
    )
}

/// The warning a host that doesn't take documents gets for the columns it
/// wasn't sent.
fn left_out_warning(names: &[String]) -> String {
    let shown = names.len().min(LEFT_OUT_SHOWN);
    let mut list = names[..shown].join(", ");
    if names.len() > shown {
        list.push_str(&format!(" and {} more", names.len() - shown));
    }
    format!("fields first seen after the first rows are not shown as columns: {list}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use tablecli_core::{AdapterInfo, Capabilities, Dialect, OptionSpec, async_trait};

    #[derive(Debug)]
    struct Named(&'static AdapterInfo);

    #[async_trait]
    impl Adapter for Named {
        fn info(&self) -> &'static AdapterInfo {
            self.0
        }
        fn options(&self) -> &'static [OptionSpec] {
            &[]
        }
        async fn connect(
            &self,
            _config: ConnectConfig,
        ) -> tablecli_core::Result<Arc<dyn Connection>> {
            Err(Error::Connect(format!("connect to {}", self.0.id)))
        }
    }

    const fn info(id: &'static str) -> AdapterInfo {
        AdapterInfo {
            id,
            name: id,
            dialect: Dialect::Ansi,
            capabilities: Capabilities {
                cancel: false,
                ddl: false,
                transactions: false,
                dashboard: tablecli_core::DashboardSupport::None,
                diagram: false,
            },
            url_schemes: &[],
            file_extensions: &[],
        }
    }

    /// Connects; its statements raise `n` notices, `n` the SQL text.
    #[derive(Debug)]
    struct Talker;

    #[derive(Debug)]
    struct Talks;

    #[async_trait]
    impl Adapter for Talker {
        fn info(&self) -> &'static AdapterInfo {
            &A
        }
        fn options(&self) -> &'static [OptionSpec] {
            &[]
        }
        async fn connect(
            &self,
            _config: ConnectConfig,
        ) -> tablecli_core::Result<Arc<dyn Connection>> {
            Ok(Arc::new(Talks))
        }
    }

    #[async_trait]
    impl Connection for Talks {
        async fn execute(
            &self,
            sql: &str,
            mut sink: RowSink,
        ) -> tablecli_core::Result<tablecli_core::ExecSummary> {
            if sql == "documents" {
                // Two documents that differ: `b` first seen in the second.
                sink.set_columns(vec![tablecli_core::Column::new("a", "")]);
                let one = tablecli_core::Value::exact(tablecli_core::Value::Int(1), "1.0");
                let _ = sink.push(vec![one]).await;
                // Sent before the column comes.
                sink.message(tablecli_core::Message::new("NOTICE", "flush"))
                    .await;
                sink.add_columns(vec![tablecli_core::Column::new("b", "")])
                    .await;
                let _ = sink
                    .push(vec![
                        tablecli_core::Value::Absent,
                        tablecli_core::Value::exact(
                            tablecli_core::Value::Int(2),
                            r#"{"$numberLong": "2"}"#,
                        ),
                    ])
                    .await;
                return Ok(sink.finish(None).await);
            }
            for i in 0..sql.parse::<usize>().unwrap_or(0) {
                sink.message(tablecli_core::Message::new("NOTICE", format!("n {i}")))
                    .await;
            }
            Ok(sink.finish(None).await)
        }
        async fn dashboard(
            &self,
        ) -> tablecli_core::Result<Option<tablecli_core::dashboard::Dashboard>> {
            Ok(Some(tablecli_core::dashboard::Dashboard {
                pages: vec![tablecli_core::dashboard::Page::note(
                    "Queries",
                    "Queries",
                    "Statements",
                    "CREATE EXTENSION x",
                )],
            }))
        }
        async fn children(
            &self,
            _parent: &tablecli_core::ObjectPath,
        ) -> tablecli_core::Result<Vec<tablecli_core::CatalogEntry>> {
            Ok(Vec::new())
        }
    }

    /// `message` events go only to a host that said in `hello` it takes
    /// them; those past the limit are counted in the reply.
    #[tokio::test]
    async fn messages_are_sent_only_to_a_host_that_takes_them() {
        static TALKER: [&dyn Adapter; 1] = [&Talker];
        let lines = |messages: Option<bool>, sql: &str| {
            let mut params = json!({ "protocol": PROTOCOL });
            if let Some(m) = messages {
                params["messages"] = json!(m);
            }
            vec![
                json!({ "id": 1, "method": "hello", "params": params }),
                json!({ "id": 2, "method": "connect", "params": {} }),
                json!({ "id": 3, "method": "execute", "params": { "sql": sql } }),
            ]
        };
        let events = |replies: &[Json]| -> Vec<Json> {
            replies
                .iter()
                .filter(|r| r["event"] == "message")
                .cloned()
                .collect()
        };
        let r = session(&TALKER, &lines(Some(true), "2")).await;
        let got = events(&r);
        assert_eq!(got.len(), 2, "{r:?}");
        assert_eq!(
            (&got[0]["id"], &got[0]["severity"], &got[0]["text"]),
            (&json!(3), &json!("NOTICE"), &json!("n 0"))
        );
        let reply = r.iter().find(|r| r.get("result").is_some() && r["id"] == 3);
        let reply = reply.expect("the reply");
        assert!(
            reply["result"].get("messages_dropped").is_none(),
            "as before"
        );
        // A host that doesn't say so (0.1.0): none, as before.
        for messages in [None, Some(false)] {
            let r = session(&TALKER, &lines(messages, "2")).await;
            assert!(events(&r).is_empty(), "{r:?}");
        }
        // Past the limit: counted in the reply.
        let n = tablecli_core::MAX_MESSAGES + 3;
        let r = session(&TALKER, &lines(Some(true), &n.to_string())).await;
        assert_eq!(events(&r).len(), tablecli_core::MAX_MESSAGES);
        let reply = r.iter().find(|r| r.get("result").is_some() && r["id"] == 3);
        assert_eq!(reply.expect("the reply")["result"]["messages_dropped"], 3);
    }

    /// A host that takes documents gets the column added late and the
    /// absent cell; one that doesn't (before this) gets the first columns,
    /// a null, and a warning naming the field it isn't shown.
    #[tokio::test]
    async fn documents_go_as_the_host_takes_them() {
        static TALKER: [&dyn Adapter; 1] = [&Talker];
        let lines = |documents: Option<bool>| {
            let mut params = json!({ "protocol": PROTOCOL, "messages": true });
            if let Some(d) = documents {
                params["documents"] = json!(d);
            }
            vec![
                json!({ "id": 1, "method": "hello", "params": params }),
                json!({ "id": 2, "method": "connect", "params": {} }),
                json!({ "id": 3, "method": "execute", "params": { "sql": "documents" } }),
            ]
        };
        let shape = |replies: &[Json]| -> Vec<Json> {
            replies
                .iter()
                .filter(|r| r["id"] == 3)
                .map(|r| match r["event"].as_str() {
                    Some("columns" | "columns_added") => json!([r["event"], r["columns"]]),
                    Some("rows") => json!([r["event"], r["rows"]]),
                    Some("message") => json!([r["event"], r["text"]]),
                    _ => json!("reply"),
                })
                .collect()
        };
        let r = session(&TALKER, &lines(Some(true))).await;
        assert_eq!(
            shape(&r),
            [
                json!(["columns", [{"name": "a", "type": ""}]]),
                json!(["rows", [[{"t": "exact", "v": 1, "json": "1.0"}]]]),
                json!(["message", "flush"]),
                json!(["columns_added", [{"name": "b", "type": ""}]]),
                json!(["rows", [[
                    {"t": "absent", "v": null},
                    {"t": "exact", "v": 2, "json": "{\"$numberLong\": \"2\"}"},
                ]]]),
                json!("reply"),
            ]
        );
        for documents in [None, Some(false)] {
            let r = session(&TALKER, &lines(documents)).await;
            assert_eq!(
                shape(&r),
                [
                    json!(["columns", [{"name": "a", "type": ""}]]),
                    json!(["rows", [[1]]]),
                    json!(["message", "flush"]),
                    json!(["rows", [[null]]]),
                    json!([
                        "message",
                        "fields first seen after the first rows are not shown as columns: b"
                    ]),
                    json!("reply"),
                ]
            );
        }
    }

    /// `dashboard` answers the connection's pages as JSON.
    #[tokio::test]
    async fn the_dashboard_is_answered_as_json() {
        static TALKER: [&dyn Adapter; 1] = [&Talker];
        let r = session(
            &TALKER,
            &[
                json!({ "id": 1, "method": "hello", "params": { "protocol": PROTOCOL } }),
                json!({ "id": 2, "method": "connect", "params": {} }),
                json!({ "id": 3, "method": "dashboard", "params": {} }),
            ],
        )
        .await;
        let reply = r.iter().find(|r| r["id"] == 3).expect("the reply");
        let d = wire::dashboard_from_json(&reply["result"]).expect("a dashboard");
        assert_eq!(d.pages[0].name, "Queries");
    }

    static A: AdapterInfo = info("first");
    static B: AdapterInfo = info("second");
    static BOTH: [&dyn Adapter; 2] = [&Named(&A), &Named(&B)];

    /// Sends `lines` to a server for `adapters` and returns its replies.
    async fn session(adapters: &'static [&'static dyn Adapter], lines: &[Json]) -> Vec<Json> {
        let input: String = lines.iter().map(|l| format!("{l}\n")).collect();
        // Room for every reply: they are read once the session has ended.
        let (out_w, out_r) = tokio::io::duplex(1 << 20);
        serve_many(adapters, input.as_bytes(), out_w)
            .await
            .expect("served");
        let mut replies = Vec::new();
        let mut lines = BufReader::new(out_r).lines();
        while let Ok(Some(l)) = lines.next_line().await {
            replies.push(serde_json::from_str(&l).expect("json"));
        }
        replies.sort_by_key(|r: &Json| r["id"].as_u64());
        replies
    }

    #[tokio::test]
    async fn a_plugin_with_several_adapters_lists_them_and_serves_the_one_named() {
        let hello = |adapter: Option<&str>| {
            let mut params = json!({ "protocol": PROTOCOL });
            if let Some(a) = adapter {
                params["adapter"] = json!(a);
            }
            json!({ "id": 1, "method": "hello", "params": params })
        };
        let connect = json!({ "id": 2, "method": "connect", "params": {} });
        // No name: the first, and the list of all.
        let r = session(&BOTH, &[hello(None), connect.clone()]).await;
        assert_eq!(r[0]["result"]["adapter"]["id"], "first");
        let ids: Vec<&str> = r[0]["result"]["adapters"]
            .as_array()
            .expect("listed")
            .iter()
            .filter_map(|a| a["id"].as_str())
            .collect();
        assert_eq!(ids, vec!["first", "second"]);
        assert!(
            r[1]["error"]["message"]
                .as_str()
                .unwrap_or("")
                .contains("first")
        );
        // Named: that one serves the session.
        let r = session(&BOTH, &[hello(Some("second")), connect.clone()]).await;
        assert_eq!(r[0]["result"]["adapter"]["id"], "second");
        assert!(
            r[1]["error"]["message"]
                .as_str()
                .unwrap_or("")
                .contains("second")
        );
        // Unknown name: an error.
        let r = session(&BOTH, &[hello(Some("third"))]).await;
        assert!(
            r[0]["error"]["message"]
                .as_str()
                .unwrap_or("")
                .contains("third")
        );
        // A single adapter: no list, as before.
        static ONE: [&dyn Adapter; 1] = [&Named(&A)];
        let r = session(&ONE, &[hello(None)]).await;
        assert_eq!(r[0]["result"]["adapter"]["id"], "first");
        assert!(r[0]["result"].get("adapters").is_none());
    }
}
