//! ClickHouse adapter for tablecli, over the HTTP interface (port 8123, or
//! 8443 with TLS).
//!
//! Each statement is one HTTP request with
//! `default_format=JSONCompactEachRowWithNamesAndTypes`: a line of column
//! names, a line of types, then one JSON array per row, read and pushed as it
//! arrives. Stopping early drops the response, and the server cancels the
//! query when the client goes away. Cancelling sends `KILL QUERY` for the
//! statement's `query_id`. No session is used, so catalog loads run next to a
//! running query (and `USE`/`SET` don't persist between statements).

mod value;

use std::io::{BufRead, BufReader, Read};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tablecli_core::{
    Adapter, AdapterInfo, BlockingRowSink, Cancel, Canceller, Capabilities, CatalogEntry, Column,
    ConnectConfig, Connection, Dialect, Error, ExecSummary, ObjectKind, ObjectPath, OptionKind,
    OptionSpec, OptionValues, ParsedTarget, Result, RowSink, ServerUrl, Value, async_trait,
    secrecy::SecretString,
};
use tablecli_core::{Encryption, Transport};

/// The ClickHouse adapter.
#[derive(Debug, Clone, Copy, Default)]
pub struct ClickHouseAdapter;

static INFO: AdapterInfo = AdapterInfo {
    id: "clickhouse",
    name: "ClickHouse",
    // Double-quoted identifiers and standard statements.
    dialect: Dialect::ClickHouse,
    capabilities: Capabilities {
        cancel: true,
        ddl: true,
        transactions: false,
        dashboard: tablecli_core::DashboardSupport::None,
        diagram: true,
    },
    url_schemes: &["clickhouse", "ch"],
    file_extensions: &[],
};

const HOST: &str = "host";
const PORT: &str = "port";
const DATABASE: &str = "database";
const USER: &str = "user";
const PASSWORD: &str = "password";
const SECURE: &str = "secure";

static OPTIONS: &[OptionSpec] = &[
    OptionSpec::new(HOST, "Host", OptionKind::Text)
        .default("localhost")
        .placeholder("localhost"),
    OptionSpec::new(PORT, "Port", OptionKind::Port)
        .default("8123")
        .help("The HTTP interface: 8123, or 8443 with TLS"),
    OptionSpec::new(DATABASE, "Database", OptionKind::Text)
        .default("default")
        .placeholder("default"),
    OptionSpec::new(USER, "User", OptionKind::Text)
        .default("default")
        .placeholder("default"),
    OptionSpec::new(PASSWORD, "Password", OptionKind::Secret),
    OptionSpec::new(SECURE, "TLS (HTTPS)", OptionKind::Bool)
        .help("Connect with HTTPS, verifying the certificate"),
];

/// Databases shown last, marked "system".
const SYSTEM_DATABASES: &[&str] = &["system", "information_schema", "INFORMATION_SCHEMA"];

#[async_trait]
impl Adapter for ClickHouseAdapter {
    fn info(&self) -> &'static AdapterInfo {
        &INFO
    }

    fn options(&self) -> &'static [OptionSpec] {
        OPTIONS
    }

    fn parse_target(&self, target: &str) -> Option<ParsedTarget> {
        let url = ServerUrl::parse(target).ok()?;
        if !INFO.url_schemes.contains(&url.scheme.as_str()) {
            return None;
        }
        let mut values = OptionValues::new();
        let mut put = |k: &str, v: Option<String>| {
            if let Some(v) = v {
                values.insert(k.to_owned(), v);
            }
        };
        put(HOST, url.host.clone());
        put(PORT, url.port.map(|p| p.to_string()));
        put(DATABASE, url.database.clone().filter(|d| !d.is_empty()));
        put(USER, url.user.clone());
        let secure = url
            .param("secure")
            .map(|v| matches!(v, "1" | "true" | "yes"))
            .unwrap_or(url.port == Some(8443));
        if secure {
            put(SECURE, Some("true".into()));
        }
        let mut parsed = ParsedTarget {
            values,
            ..ParsedTarget::default()
        };
        let password = url.param("password").map(str::to_owned);
        if let Some(pw) = url.password.or(password) {
            parsed
                .secrets
                .insert(PASSWORD.to_owned(), SecretString::from(pw));
        }
        Some(parsed)
    }

    fn describe(&self, values: &OptionValues) -> String {
        let get = |k: &str, d: &str| values.get(k).cloned().unwrap_or_else(|| d.to_owned());
        format!(
            "{}@{}:{}/{}",
            get(USER, "default"),
            get(HOST, "localhost"),
            get(PORT, "8123"),
            get(DATABASE, "default")
        )
    }

    async fn connect(&self, config: ConnectConfig) -> Result<Arc<dyn Connection>> {
        let secure = config.flag(SECURE);
        let host = config.get(HOST).unwrap_or("localhost");
        let port = config
            .parse::<u16>(PORT)?
            .unwrap_or(if secure { 8443 } else { 8123 });
        let host = if host.contains(':') {
            format!("[{host}]") // IPv6
        } else {
            host.to_owned()
        };
        let server = Arc::new(Server {
            base: format!("{}://{host}:{port}/", if secure { "https" } else { "http" }),
            database: config.get(DATABASE).unwrap_or("default").to_owned(),
            user: config.get(USER).unwrap_or("default").to_owned(),
            password: config.secret_str(PASSWORD).unwrap_or_default().to_owned(),
            read_only: config.flag(tablecli_core::READ_ONLY_OPTION),
            agent: ureq::Agent::config_builder()
                .timeout_connect(Some(Duration::from_secs(10)))
                .http_status_as_error(false)
                .build()
                .into(),
        });
        // Check the address and credentials now, not on the first query.
        let check = server.clone();
        blocking(move || check.rows("SELECT 1").map(|_| ()))
            .await
            .map_err(|e| Error::Connect(e.to_string()))?;
        Ok(Arc::new(ChConnection {
            server,
            running: Arc::new(Mutex::new(None)),
        }))
    }
}

/// Runs blocking HTTP work off the async runtime.
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| Error::query(format!("worker failed: {e}")))?
}

/// Where and as whom to send requests.
struct Server {
    base: String,
    database: String,
    user: String,
    password: String,
    read_only: bool,
    agent: ureq::Agent,
}

/// Percent-encodes a query-string value.
fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// A ClickHouse string literal (backslashes are escapes there).
pub(crate) fn literal(s: &str) -> String {
    format!("'{}'", s.replace('\\', "\\\\").replace('\'', "\\'"))
}

impl Server {
    /// Sends `sql`; returns the response once its headers have arrived.
    fn send(&self, sql: &str, query_id: Option<&str>) -> Result<ureq::http::Response<ureq::Body>> {
        let mut url = format!(
            "{}?database={}&default_format=JSONCompactEachRowWithNamesAndTypes\
             &output_format_json_quote_64bit_integers=0\
             &output_format_json_quote_decimals=1\
             &output_format_decimal_trailing_zeros=1\
             &output_format_json_quote_denormals=1\
             &cancel_http_readonly_queries_on_client_close=1",
            self.base,
            encode(&self.database)
        );
        if let Some(id) = query_id {
            url.push_str(&format!("&query_id={}", encode(id)));
        }
        if self.read_only {
            // 2: reads only, but settings (like the ones above) may be set.
            url.push_str("&readonly=2");
        }
        let response = self
            .agent
            .post(&url)
            .header("X-ClickHouse-User", &self.user)
            .header("X-ClickHouse-Key", &self.password)
            .send(sql)
            .map_err(|e| Error::query(e.to_string()))?;
        if !response.status().is_success() {
            let mut body = String::new();
            let _ = response
                .into_body()
                .into_reader()
                .take(64 * 1024)
                .read_to_string(&mut body);
            return Err(server_error(&body));
        }
        Ok(response)
    }

    /// Runs a catalog query; every row as JSON values (names and types
    /// lines skipped).
    fn rows(&self, sql: &str) -> Result<Vec<Vec<serde_json::Value>>> {
        let response = self.send(sql, None)?;
        let mut lines = Lines::new(response.into_body().into_reader());
        let mut out = Vec::new();
        let mut i = 0;
        // Names in the catalog are text, but ClickHouse allows any bytes in
        // them: what isn't UTF-8 is marked.
        while let Some(line) = lines.next_lossy()? {
            i += 1;
            if i <= 2 || line.is_empty() {
                continue;
            }
            match serde_json::from_str::<Vec<serde_json::Value>>(&line) {
                Ok(row) => out.push(row),
                Err(_) => return Err(server_error(&line)),
            }
        }
        Ok(out)
    }
}

/// The lines of a response body, as bytes: a ClickHouse `String` is
/// written as the bytes it holds, which need not be UTF-8.
struct Lines<R> {
    reader: BufReader<R>,
    buf: Vec<u8>,
}

impl<R: Read> Lines<R> {
    fn new(reader: R) -> Self {
        Self {
            reader: BufReader::new(reader),
            buf: Vec::new(),
        }
    }

    /// The next line without its line ending.
    fn next(&mut self) -> Result<Option<&[u8]>> {
        self.buf.clear();
        let n = self
            .reader
            .read_until(b'\n', &mut self.buf)
            .map_err(|e| Error::query(e.to_string()))?;
        if n == 0 {
            return Ok(None);
        }
        let mut line = self.buf.as_slice();
        line = line.strip_suffix(b"\n").unwrap_or(line);
        line = line.strip_suffix(b"\r").unwrap_or(line);
        Ok(Some(line))
    }

    /// The next line as text, with what isn't UTF-8 marked.
    fn next_lossy(&mut self) -> Result<Option<String>> {
        Ok(self
            .next()?
            .map(|l| String::from_utf8_lossy(l).into_owned()))
    }
}

/// `Code: 60. DB::Exception: Unknown table … (UNKNOWN_TABLE) (version …)`
/// without the version noise.
fn server_error(body: &str) -> Error {
    let text = body.trim();
    let text = text
        .split_once(" (version ")
        .map_or(text, |(head, _)| head)
        .trim_end_matches('.');
    if text.contains("QUERY_WAS_CANCELLED") || text.contains("Query was cancelled") {
        return Error::Cancelled;
    }
    Error::query(if text.is_empty() {
        "the server returned an error without a message"
    } else {
        text
    })
}

/// An error written into the result stream after rows started: a bare
/// `Code: …` line, `{"exception": "…"}`, or `["Code: … DB::Exception …"]`.
fn exception(line: &str) -> Option<String> {
    let line = line.trim();
    if line.starts_with("Code: ") {
        return Some(line.to_owned());
    }
    match serde_json::from_str::<serde_json::Value>(line).ok()? {
        serde_json::Value::Object(o) => o.get("exception").map(text),
        serde_json::Value::Array(a) if a.len() == 1 => a[0]
            .as_str()
            .filter(|s| s.starts_with("Code: ") && s.contains("DB::Exception"))
            .map(str::to_owned),
        _ => None,
    }
}

struct ChConnection {
    server: Arc<Server>,
    /// The running statement's `query_id`, for `KILL QUERY`.
    running: Arc<Mutex<Option<String>>>,
}

static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn new_query_id() -> String {
    let n = NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    format!("tablecli-{}-{t:x}-{n}", std::process::id())
}

/// Runs one statement and streams its rows into `sink`.
fn execute(
    server: &Server,
    sql: &str,
    query_id: &str,
    mut sink: BlockingRowSink,
) -> Result<ExecSummary> {
    let response = server.send(sql, Some(query_id))?;
    let written = response
        .headers()
        .get("X-ClickHouse-Summary")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok())
        .and_then(|v| {
            v.get("written_rows").and_then(|n| {
                n.as_str()
                    .and_then(|s| s.parse().ok())
                    .or_else(|| n.as_u64())
            })
        });
    let mut lines = Lines::new(response.into_body().into_reader());
    let mut names: Option<Vec<String>> = None;
    let mut types: Vec<String> = Vec::new();
    // The statement chose its own FORMAT: show its lines as text.
    let mut raw = false;
    while let Some(bytes) = lines.next()? {
        // Names, types, and anything that isn't a row, as text.
        let text = || String::from_utf8_lossy(bytes);
        if names.is_none() {
            let line = text();
            match serde_json::from_str::<Vec<String>>(&line) {
                Ok(n) => names = Some(n),
                Err(_) if line.starts_with("Code: ") => return Err(server_error(&line)),
                Err(_) => {
                    raw = true;
                    names = Some(vec!["output".into()]);
                    sink.set_columns(vec![Column::new("output", "String")]);
                    if sink.push(vec![Value::text(line)]).is_break() {
                        break;
                    }
                }
            }
            continue;
        }
        if raw {
            if sink.push(vec![Value::text(text())]).is_break() {
                break;
            }
            continue;
        }
        if types.is_empty() {
            types =
                serde_json::from_str::<Vec<String>>(&text()).map_err(|_| server_error(&text()))?;
            let cols = names
                .iter()
                .flatten()
                .zip(&types)
                .map(|(n, t)| Column::new(n, t))
                .collect();
            sink.set_columns(cols);
            continue;
        }
        if let Some(e) = exception(&text()) {
            return Err(server_error(&e));
        }
        let Some(cells) = value::cells(bytes) else {
            // An error after rows started arrives in the body.
            return Err(server_error(&text()));
        };
        let values = cells
            .into_iter()
            .zip(&types)
            .map(|(v, t)| value::convert(v, t))
            .collect();
        if sink.push(values).is_break() {
            // Dropping the response closes the connection; the server
            // cancels the query.
            break;
        }
    }
    Ok(sink.finish(if names.is_none() { written } else { None }))
}

#[async_trait]
impl Connection for ChConnection {
    async fn execute(&self, sql: &str, sink: RowSink) -> Result<ExecSummary> {
        let id = new_query_id();
        if let Ok(mut r) = self.running.lock() {
            *r = Some(id.clone());
        }
        let server = self.server.clone();
        let sql = sql.to_owned();
        let sink = sink.into_blocking();
        let qid = id.clone();
        let result = blocking(move || execute(&server, &sql, &qid, sink)).await;
        if let Ok(mut r) = self.running.lock()
            && r.as_deref() == Some(id.as_str())
        {
            *r = None;
        }
        result
    }

    async fn children(&self, parent: &ObjectPath) -> Result<Vec<CatalogEntry>> {
        let server = self.server.clone();
        let parent = parent.clone();
        blocking(move || children(&server, &parent)).await
    }

    async fn ddl(&self, path: &ObjectPath) -> Result<Option<String>> {
        let segments = path.segments();
        let [db, rel] = segments else {
            return Ok(None);
        };
        if !rel.kind.is_relation() {
            return Ok(None);
        }
        let sql = format!(
            "SHOW CREATE TABLE {}.{}",
            Dialect::ClickHouse.quote_ident(&db.name),
            Dialect::ClickHouse.quote_ident(&rel.name)
        );
        let server = self.server.clone();
        let rows = blocking(move || server.rows(&sql)).await?;
        Ok(rows
            .first()
            .and_then(|r| r.first())
            .and_then(|v| v.as_str())
            .map(str::to_owned))
    }

    fn transport(&self) -> Option<Transport> {
        // HTTPS always verifies the certificate (the platform's roots).
        Some(Transport {
            encryption: if self.server.base.starts_with("https:") {
                Encryption::Verified
            } else {
                Encryption::None
            },
            fix: "TLS (HTTPS) on, port 8443 (secure=true)",
        })
    }

    fn canceller(&self) -> Option<Canceller> {
        Some(Canceller::new(Kill {
            server: self.server.clone(),
            running: self.running.clone(),
        }))
    }
}

struct Kill {
    server: Arc<Server>,
    running: Arc<Mutex<Option<String>>>,
}

#[async_trait]
impl Cancel for Kill {
    async fn cancel(&self) -> Result<()> {
        let Some(id) = self.running.lock().ok().and_then(|r| r.clone()) else {
            return Ok(());
        };
        let server = self.server.clone();
        blocking(move || {
            server
                .rows(&format!(
                    "KILL QUERY WHERE query_id = {} ASYNC",
                    literal(&id)
                ))
                .map(|_| ())
        })
        .await
    }
}

fn text(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn children(server: &Server, parent: &ObjectPath) -> Result<Vec<CatalogEntry>> {
    match parent.segments() {
        [] => {
            let rows = server.rows("SELECT name FROM system.databases ORDER BY name")?;
            let (system, user): (Vec<String>, Vec<String>) = rows
                .iter()
                .filter_map(|r| r.first().map(text))
                .partition(|n| SYSTEM_DATABASES.contains(&n.as_str()));
            Ok(user
                .into_iter()
                .map(|n| CatalogEntry::branch(ObjectKind::Database, n))
                .chain(
                    system.into_iter().map(|n| {
                        CatalogEntry::branch(ObjectKind::Database, n).with_detail("system")
                    }),
                )
                .collect())
        }
        [db] if db.kind == ObjectKind::Database => {
            let rows = server.rows(&format!(
                "SELECT name, engine, total_rows FROM system.tables WHERE database = {} \
                 ORDER BY engine LIKE '%View', name",
                literal(&db.name)
            ))?;
            Ok(rows
                .iter()
                .map(|r| {
                    let engine = r.get(1).map(text).unwrap_or_default();
                    let kind = match engine.as_str() {
                        "View" => ObjectKind::View,
                        "MaterializedView" => ObjectKind::MaterializedView,
                        _ => ObjectKind::Table,
                    };
                    let name = r.first().map(text).unwrap_or_default();
                    CatalogEntry::branch(kind, name).with_detail(engine)
                })
                .collect())
        }
        [db, rel] if rel.kind.is_relation() => {
            let rows = server.rows(&format!(
                "SELECT name, type, is_in_primary_key FROM system.columns \
                 WHERE database = {} AND table = {} ORDER BY position",
                literal(&db.name),
                literal(&rel.name)
            ))?;
            Ok(rows
                .iter()
                .map(|r| {
                    let mut detail = r.get(1).map(text).unwrap_or_default();
                    if r.get(2)
                        .is_some_and(|v| v.as_u64() == Some(1) || v.as_bool() == Some(true))
                    {
                        detail.push_str(" pk");
                    }
                    CatalogEntry::leaf(ObjectKind::Column, r.first().map(text).unwrap_or_default())
                        .with_detail(detail)
                })
                .collect())
        }
        _ => Ok(Vec::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_urls() {
        let p = ClickHouseAdapter
            .parse_target("clickhouse://me:pw@ch.local:8443/logs")
            .expect("url");
        assert_eq!(p.values.get(HOST).map(String::as_str), Some("ch.local"));
        assert_eq!(p.values.get(DATABASE).map(String::as_str), Some("logs"));
        assert_eq!(
            p.values.get(SECURE).map(String::as_str),
            Some("true"),
            "8443 is TLS"
        );
        assert!(p.secrets.contains_key(PASSWORD));
        let p = ClickHouseAdapter
            .parse_target("ch://localhost")
            .expect("url");
        assert!(!p.values.contains_key(SECURE));
        assert!(ClickHouseAdapter.parse_target("postgres://x").is_none());
    }

    #[test]
    fn exceptions_in_the_stream() {
        assert!(exception("[1, \"x\"]").is_none());
        assert!(exception("[\"Code: 394. DB::Exception: Query was cancelled.\"]").is_some());
        assert!(exception("{\"exception\": \"Code: 1. DB::Exception: x\"}").is_some());
        assert!(matches!(
            server_error("Code: 394. DB::Exception: Query was cancelled. (QUERY_WAS_CANCELLED)"),
            Error::Cancelled
        ));
    }

    #[test]
    fn literals_and_errors() {
        assert_eq!(literal(r"it's a\b"), r"'it\'s a\\b'");
        assert_eq!(encode("a b/é"), "a%20b%2F%C3%A9");
        let e = server_error(
            "Code: 60. DB::Exception: Unknown table expression identifier 'nope'. (UNKNOWN_TABLE) (version 25.1.1.1)\n",
        );
        assert_eq!(
            e.to_string(),
            "Code: 60. DB::Exception: Unknown table expression identifier 'nope'. (UNKNOWN_TABLE)"
        );
    }
}
