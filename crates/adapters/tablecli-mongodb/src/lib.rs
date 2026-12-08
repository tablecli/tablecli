//! MongoDB adapter for tablecli, on the official `mongodb` driver.
//!
//! A statement is written as in the shell, `db.orders.find({status:
//! "open"}).sort({at: -1})`, or as a command document, the server's own
//! language: `{find: "orders", filter: {status: "open"}}`. It is read by
//! [`shell`] into the command it runs (values as [`parse`] reads them),
//! run in the connection's database (or the one `getSiblingDB` or a `$db`
//! field names), and its result streamed as rows: a cursor's documents,
//! followed with `getMore` until the row limit and closed with
//! `killCursors` when the limit stops it early; a count as one row, the
//! values of `distinct` one per row, any other reply as one row.
//!
//! Each statement carries a `comment` (unless it has one of its own), by
//! which cancel finds its operation in `$currentOp` and ends it with
//! `killOp`. Driver futures are always polled to the end (the driver asks
//! for it), on a task of their own: a cancel stops waiting for them, not
//! running them.
//!
//! Documents become rows as [`convert`] says. TLS is rustls with the
//! `ring` provider, like the other adapters.

mod catalog;
mod convert;
pub mod parse;
pub mod shell;

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use mongodb::bson::{Bson, Document, doc};
use mongodb::options::{ClientOptions, SelectionCriteria, ServerAddress, Tls};
use mongodb::{Client, ClientSession};
use tablecli_core::{
    Adapter, AdapterInfo, Cancel, Canceller, Capabilities, CatalogEntry, Column, ConnectConfig,
    Connection, Dialect, Encryption, Error, ExecSummary, Message, ObjectPath, OptionKind,
    OptionSpec, OptionValues, ParsedTarget, Result, RowSink, Transport, Value, async_trait,
    secrecy::SecretString,
};
use tokio::sync::Notify;

/// The MongoDB adapter.
#[derive(Debug, Clone, Copy, Default)]
pub struct MongoAdapter;

static INFO: AdapterInfo = AdapterInfo {
    id: "mongodb",
    name: "MongoDB",
    // Splits statements as the shell writes them, says which only read,
    // and writes the statement that opens a collection.
    dialect: Dialect::MongoDb,
    capabilities: Capabilities {
        cancel: true,
        ddl: false,
        transactions: false,
        dashboard: tablecli_core::DashboardSupport::None,
        diagram: false,
    },
    url_schemes: &["mongodb", "mongodb+srv"],
    file_extensions: &[],
};

const HOST: &str = "host";
const PORT: &str = "port";
const SRV: &str = "srv";
const DATABASE: &str = "database";
const USER: &str = "user";
const PASSWORD: &str = "password";
const AUTH_SOURCE: &str = "auth_source";
const REPLICA_SET: &str = "replica_set";
const TLS: &str = "tls";
const URI_OPTIONS: &str = "options";

const DEFAULT_PORT: u16 = 27017;
const DEFAULT_DATABASE: &str = "test";

static OPTIONS: &[OptionSpec] = &[
    OptionSpec::new(HOST, "Host", OptionKind::Text)
        .default("localhost")
        .placeholder("localhost")
        .help("Host name; several as a,b:27018,c (a replica set); the SRV name with mongodb+srv"),
    OptionSpec::new(PORT, "Port", OptionKind::Port).default("27017"),
    OptionSpec::new(SRV, "DNS seed list (mongodb+srv)", OptionKind::Bool)
        .default("false")
        .help("Find the servers from the host's DNS SRV records, as Atlas does"),
    OptionSpec::new(DATABASE, "Database", OptionKind::Text)
        .default(DEFAULT_DATABASE)
        .placeholder(DEFAULT_DATABASE)
        .help("Where commands run (a $db field in a command names another)"),
    OptionSpec::new(USER, "User", OptionKind::Text).help("Empty: no authentication"),
    OptionSpec::new(PASSWORD, "Password", OptionKind::Secret),
    OptionSpec::new(AUTH_SOURCE, "Authentication database", OptionKind::Text)
        .placeholder("admin")
        .help("Where the user is defined; empty: admin"),
    OptionSpec::new(REPLICA_SET, "Replica set", OptionKind::Text)
        .help("The replica set's name, to connect to its members as a set"),
    OptionSpec::new(
        TLS,
        "TLS",
        OptionKind::Select(&[
            ("default", "Default (on with mongodb+srv, off otherwise)"),
            ("disable", "Disable"),
            ("require", "Require (encrypt, no verification)"),
            (
                "verify-full",
                "Verify full (encrypt, verify certificate and host)",
            ),
        ]),
    )
    .default("default"),
    OptionSpec::new(URI_OPTIONS, "Other URI options", OptionKind::Text)
        .placeholder("authMechanism=SCRAM-SHA-256&tlsCAFile=/path/ca.pem")
        .help("Connection string options, as after the ? of a mongodb:// URL"),
];

/// A `mongodb://` or `mongodb+srv://` URL, split.
#[derive(Debug, Default, PartialEq)]
struct MongoUrl {
    srv: bool,
    user: Option<String>,
    password: Option<String>,
    /// As written (`a:27017,b:27018`), decoded.
    hosts: String,
    database: Option<String>,
    /// Name (decoded) and value (as written, still encoded).
    params: Vec<(String, String)>,
}

/// Percent-decoding; text that isn't valid is kept as it is.
fn decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(hex) = s.get(i + 1..i + 3)
            && let Ok(b) = u8::from_str_radix(hex, 16)
        {
            out.push(b);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| s.to_owned())
}

fn parse_url(target: &str) -> Option<MongoUrl> {
    let (scheme, rest) = target.split_once("://")?;
    let srv = match scheme.to_ascii_lowercase().as_str() {
        "mongodb" => false,
        "mongodb+srv" => true,
        _ => return None,
    };
    let (before, query) = rest.split_once('?').unwrap_or((rest, ""));
    // The last `@`: a password may hold an unencoded one.
    let (userinfo, after) = match before.rfind('@') {
        Some(at) => (Some(&before[..at]), &before[at + 1..]),
        None => (None, before),
    };
    let (hosts, database) = after.split_once('/').unwrap_or((after, ""));
    let mut url = MongoUrl {
        srv,
        hosts: decode(hosts),
        database: Some(decode(database)).filter(|d| !d.is_empty()),
        ..MongoUrl::default()
    };
    if let Some(info) = userinfo {
        let (user, password) = match info.split_once(':') {
            Some((u, p)) => (u, Some(p)),
            None => (info, None),
        };
        url.user = Some(decode(user)).filter(|u| !u.is_empty());
        url.password = password.map(decode);
    }
    for pair in query.split('&').filter(|p| !p.is_empty()) {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        url.params.push((decode(k), v.to_owned()));
    }
    Some(url)
}

/// Splits `host:port` (or `[v6]:port`) into its parts.
fn host_port(s: &str) -> (&str, Option<&str>) {
    if let Some(rest) = s.strip_prefix('[') {
        return match rest.split_once(']') {
            Some((h, after)) => (h, after.strip_prefix(':')),
            None => (s, None),
        };
    }
    match s.rsplit_once(':') {
        Some((h, p)) if !h.contains(':') && p.bytes().all(|b| b.is_ascii_digit()) => (h, Some(p)),
        _ => (s, None),
    }
}

#[async_trait]
impl Adapter for MongoAdapter {
    fn info(&self) -> &'static AdapterInfo {
        &INFO
    }

    fn options(&self) -> &'static [OptionSpec] {
        OPTIONS
    }

    /// `mongodb://user:pass@host:27017/db?replicaSet=rs0&authSource=admin`,
    /// several hosts, or `mongodb+srv://user@cluster.example.net/db`.
    /// Options this form has a field for go to it; the rest are kept as
    /// "Other URI options".
    fn parse_target(&self, target: &str) -> Option<ParsedTarget> {
        let url = parse_url(target)?;
        let mut values = OptionValues::new();
        let single = !url.hosts.contains(',');
        if single && !url.srv {
            let (host, port) = host_port(&url.hosts);
            if !host.is_empty() {
                values.insert(HOST.into(), host.to_owned());
            }
            if let Some(port) = port {
                values.insert(PORT.into(), port.to_owned());
            }
        } else if !url.hosts.is_empty() {
            values.insert(HOST.into(), url.hosts.clone());
        }
        if url.srv {
            values.insert(SRV.into(), "true".into());
        }
        if let Some(db) = &url.database {
            values.insert(DATABASE.into(), db.clone());
        }
        if let Some(user) = &url.user {
            values.insert(USER.into(), user.clone());
        }
        let mut tls: Option<bool> = None;
        let mut insecure = false;
        let mut auth_source = None;
        let mut rest = Vec::new();
        for (k, v) in &url.params {
            let lower = k.to_ascii_lowercase();
            match lower.as_str() {
                "replicaset" => {
                    values.insert(REPLICA_SET.into(), decode(v));
                }
                "authsource" => auth_source = Some(decode(v)),
                "tls" | "ssl" => tls = Some(v.eq_ignore_ascii_case("true")),
                "tlsinsecure" | "tlsallowinvalidcertificates" => {
                    insecure = v.eq_ignore_ascii_case("true");
                }
                _ => rest.push(format!("{k}={v}")),
            }
        }
        // The URL's database is where its user is defined, unless it says
        // otherwise (the connection string's own rule).
        let auth_source = auth_source.or_else(|| url.user.as_ref().and(url.database.clone()));
        if let Some(source) = auth_source {
            values.insert(AUTH_SOURCE.into(), source);
        }
        let mode = match (tls, insecure) {
            (Some(false), _) => Some("disable"),
            (Some(true), true) => Some("require"),
            (Some(true), false) => Some("verify-full"),
            (None, true) => Some("require"),
            (None, false) => None,
        };
        if let Some(mode) = mode {
            values.insert(TLS.into(), mode.into());
        }
        if !rest.is_empty() {
            values.insert(URI_OPTIONS.into(), rest.join("&"));
        }
        let mut parsed = ParsedTarget {
            values,
            ..ParsedTarget::default()
        };
        if let Some(pw) = url.password {
            parsed
                .secrets
                .insert(PASSWORD.into(), SecretString::from(pw));
        }
        Some(parsed)
    }

    fn describe(&self, values: &OptionValues) -> String {
        let get = |k: &str| values.get(k).map(String::as_str).filter(|v| !v.is_empty());
        let host = get(HOST).unwrap_or("localhost");
        let srv = get(SRV) == Some("true");
        let place = if srv || host.contains(',') {
            host.to_owned()
        } else {
            format!("{host}:{}", get(PORT).unwrap_or("27017"))
        };
        let user = get(USER).map(|u| format!("{u}@")).unwrap_or_default();
        let db = get(DATABASE).unwrap_or(DEFAULT_DATABASE);
        format!("{user}{place}/{db}")
    }

    async fn connect(&self, config: ConnectConfig) -> Result<Arc<dyn Connection>> {
        let settings = Settings::from_config(&config)?;
        let mut options = ClientOptions::parse(settings.uri())
            .await
            .map_err(|e| Error::Connect(driver_message(&e)))?;
        settings.apply(&mut options, config.secret_str(PASSWORD));
        let waited = options.server_selection_timeout.unwrap_or_default();
        let transport = transport(options.tls.as_ref());
        let pins = Arc::new(Pins::default());
        let seen = pins.clone();
        options.command_event_handler = Some(mongodb::event::EventHandler::callback(
            move |event: mongodb::event::command::CommandEvent| seen.started(&event),
        ));
        let client =
            Client::with_options(options).map_err(|e| Error::Connect(driver_message(&e)))?;
        // Fail now, with a clear message, rather than at the first statement
        // (a wrong password, a host that doesn't answer).
        client
            .database("admin")
            .run_command(doc! {"ping": 1})
            .await
            .map_err(|e| Error::Connect(connect_message(&e, &settings, waited)))?;
        Ok(Arc::new(MongoConnection {
            client,
            database: Mutex::new(settings.database),
            read_only: config.flag(tablecli_core::READ_ONLY_OPTION),
            transport,
            current: Arc::new(Mutex::new(None)),
            pins,
        }))
    }
}

/// The connection's settings, read from its options.
#[derive(Debug)]
struct Settings {
    hosts: String,
    srv: bool,
    port: u16,
    database: String,
    user: Option<String>,
    auth_source: Option<String>,
    replica_set: Option<String>,
    tls: String,
    uri_options: String,
}

impl Settings {
    fn from_config(config: &ConnectConfig) -> Result<Self> {
        let text = |k: &str| {
            config
                .get(k)
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(str::to_owned)
        };
        let hosts = text(HOST).unwrap_or_else(|| "localhost".into());
        if hosts.contains(['/', '?', '@', '#']) || hosts.chars().any(char::is_whitespace) {
            return Err(Error::config(format!(
                "Host: `{hosts}` isn't a host name (several are written a,b:27018)"
            )));
        }
        Ok(Self {
            hosts,
            srv: config.flag(SRV),
            port: config.parse(PORT)?.unwrap_or(DEFAULT_PORT),
            database: text(DATABASE).unwrap_or_else(|| DEFAULT_DATABASE.into()),
            user: text(USER),
            auth_source: text(AUTH_SOURCE),
            replica_set: text(REPLICA_SET),
            tls: text(TLS).unwrap_or_else(|| "default".into()),
            uri_options: text(URI_OPTIONS)
                .map(|o| o.trim_start_matches('?').to_owned())
                .unwrap_or_default(),
        })
    }

    /// The hosts with their ports (`a:27017,b:27018`), or the SRV name.
    fn host_list(&self) -> String {
        if self.srv {
            return self.hosts.clone();
        }
        self.hosts
            .split(',')
            .map(str::trim)
            .filter(|h| !h.is_empty())
            .map(|h| match host_port(h) {
                (_, Some(_)) => h.to_owned(),
                (host, None) if host.contains(':') => format!("[{host}]:{}", self.port),
                (host, None) => format!("{host}:{}", self.port),
            })
            .collect::<Vec<_>>()
            .join(",")
    }

    fn single_host(&self) -> bool {
        !self.srv && !self.hosts.contains(',')
    }

    /// The connection string, without user or password (those are set
    /// on the options, so a password is never in a string an error could
    /// quote).
    fn uri(&self) -> String {
        let scheme = if self.srv { "mongodb+srv" } else { "mongodb" };
        format!("{scheme}://{}/?{}", self.host_list(), self.uri_options)
    }

    fn apply(&self, options: &mut ClientOptions, password: Option<&str>) {
        options.app_name.get_or_insert_with(|| "tablecli".into());
        options
            .connect_timeout
            .get_or_insert(Duration::from_secs(10));
        options
            .server_selection_timeout
            .get_or_insert(Duration::from_secs(10));
        if let Some(user) = &self.user {
            let mut credential = options.credential.take().unwrap_or_default();
            credential.username = Some(user.clone());
            credential.password = password.map(str::to_owned);
            if let Some(source) = &self.auth_source {
                credential.source = Some(source.clone());
            }
            options.credential = Some(credential);
        } else if let (Some(credential), Some(source)) =
            (options.credential.as_mut(), &self.auth_source)
        {
            credential.source = Some(source.clone());
        }
        if let Some(name) = &self.replica_set {
            options.repl_set_name = Some(name.clone());
        }
        let kept = match options.tls.take() {
            Some(Tls::Enabled(t)) => Some(t),
            _ => None,
        };
        options.tls = match self.tls.as_str() {
            "disable" => Some(Tls::Disabled),
            "require" => {
                let mut t = kept.unwrap_or_default();
                t.allow_invalid_certificates = Some(true);
                Some(Tls::Enabled(t))
            }
            "verify-full" => {
                let mut t = kept.unwrap_or_default();
                t.allow_invalid_certificates = None;
                Some(Tls::Enabled(t))
            }
            // The connection string's own default: on for mongodb+srv.
            _ => kept.map(Tls::Enabled),
        };
        // One host and no replica set: that server itself, as mongosh
        // does, rather than the members it names (which may not be
        // reachable from here, as through an SSH tunnel).
        if self.single_host()
            && options.repl_set_name.is_none()
            && options.direct_connection.is_none()
        {
            options.direct_connection = Some(true);
        }
    }
}

fn transport(tls: Option<&Tls>) -> Option<Transport> {
    let encryption = match tls {
        None | Some(Tls::Disabled) => Encryption::None,
        Some(Tls::Enabled(t)) if t.allow_invalid_certificates == Some(true) => {
            Encryption::Unverified
        }
        Some(Tls::Enabled(_)) => Encryption::Verified,
    };
    Some(Transport {
        encryption,
        fix: "TLS: Verify full (tls=true)",
    })
}

/// A driver error as a person reads it: a command's error with its code
/// name, others as the driver says them.
fn driver_message(e: &mongodb::error::Error) -> String {
    use mongodb::error::ErrorKind;
    match e.kind.as_ref() {
        ErrorKind::Command(c) => {
            if c.code_name.is_empty() {
                format!("{} (code {})", c.message, c.code)
            } else {
                format!("{} ({}, code {})", c.message, c.code_name, c.code)
            }
        }
        _ => e.to_string(),
    }
}

/// Why connecting failed. A server that doesn't answer is reported by
/// the driver with the whole topology it saw; the reason for each server
/// is what matters.
fn connect_message(e: &mongodb::error::Error, settings: &Settings, waited: Duration) -> String {
    use mongodb::error::ErrorKind;
    match e.kind.as_ref() {
        ErrorKind::ServerSelection { message, .. } => {
            no_server_message(message, &settings.host_list(), waited)
        }
        ErrorKind::Authentication { message, .. } => {
            let user = settings.user.as_deref().unwrap_or("");
            let source = settings.auth_source.as_deref().unwrap_or("admin");
            format!("{message} (user {user}, authentication database {source})")
        }
        _ => driver_message(e),
    }
}

/// The driver's "no available servers" `message` for a person: the reason
/// it has for each server, or, when it has none yet (on Windows a refused
/// connection takes longer to be known than a short wait), how long was
/// `waited`; never the topology it prints.
fn no_server_message(message: &str, hosts: &str, waited: Duration) -> String {
    let reasons: Vec<&str> = message
        .split("Error: ")
        .skip(1)
        .filter_map(|r| r.split(", labels").next())
        .map(|r| r.trim_start_matches("Kind: ").trim())
        .collect();
    if reasons.is_empty() {
        format!(
            "no server answered at {hosts} within {} s",
            waited.as_secs_f32()
        )
    } else {
        format!("no server answered at {hosts}: {}", reasons.join("; "))
    }
}

/// The server each running statement's commands went to, learned from the
/// driver's command events, so that `getMore` goes to the server holding
/// the cursor (mongos routers each keep their own).
#[derive(Default)]
struct Pins {
    /// The running statement's comment, and where its command went.
    current: Mutex<Option<(Bson, Option<ServerAddress>)>>,
}

impl Pins {
    fn started(&self, event: &mongodb::event::command::CommandEvent) {
        let mongodb::event::command::CommandEvent::Started(started) = event else {
            return;
        };
        let mut current = self.current.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((comment, at)) = current.as_mut()
            && at.is_none()
            && started.command.get("comment") == Some(comment)
        {
            *at = Some(started.connection.address.clone());
        }
    }

    fn watch(&self, comment: Bson) {
        *self.current.lock().unwrap_or_else(PoisonError::into_inner) = Some((comment, None));
    }

    fn server(&self) -> Option<ServerAddress> {
        self.current
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .and_then(|(_, at)| at.clone())
    }

    /// Stops watching for the statement with `comment`.
    fn clear(&self, comment: &Bson) {
        let mut current = self.current.lock().unwrap_or_else(PoisonError::into_inner);
        if current.as_ref().is_some_and(|(c, _)| c == comment) {
            *current = None;
        }
    }
}

/// The statement running now, as cancel sees it.
struct Running {
    /// The `comment` its commands carry.
    comment: Bson,
    cancelled: AtomicBool,
    done: AtomicBool,
    notify: Notify,
}

struct MongoConnection {
    client: Client,
    /// Where commands run unless they say (`getSiblingDB`, `$db`): the
    /// connection's database, until a `use` changes it for every later
    /// statement of the connection (all its tabs). A new connection
    /// (after a reconnect) starts again from its settings, as a new
    /// `mongosh` session does.
    database: Mutex<String>,
    read_only: bool,
    transport: Option<Transport>,
    current: Arc<Mutex<Option<Arc<Running>>>>,
    pins: Arc<Pins>,
}

/// A comment no other statement has: this process, and a count.
fn new_comment() -> Bson {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    Bson::String(format!("tablecli {}-{n}", std::process::id()))
}

/// Why a read-only connection refuses `cmd`, if it does: a command not
/// known to only read, an `aggregate` with a stage that writes (`$out`,
/// `$merge`), or an `explain` of such a command. The lists are core's
/// ([`tablecli_core::mongo`]), which the app's guard reads statements
/// with, so the two can't disagree on a name.
fn read_only_refusal(cmd: &Document) -> Option<String> {
    let Some(name) = cmd.keys().next() else {
        return Some("this connection is read-only, and the command is empty".into());
    };
    if name.eq_ignore_ascii_case("explain") {
        return match cmd.get(name) {
            Some(Bson::Document(inner)) => {
                read_only_refusal(inner).map(|why| format!("{why} (explained by `{name}`)"))
            }
            _ => Some(format!(
                "this connection is read-only, and `{name}` explains a command: a document"
            )),
        };
    }
    if !tablecli_core::mongo::command_reads(name) {
        return Some(format!(
            "this connection is read-only, and `{name}` isn't among the commands known to only read"
        ));
    }
    if name.eq_ignore_ascii_case("aggregate")
        && let Ok(pipeline) = cmd.get_array("pipeline")
        && pipeline.iter().any(|stage| {
            matches!(stage, Bson::Document(s) if s.keys().any(|k| tablecli_core::mongo::stage_writes(k)))
        })
    {
        return Some("this connection is read-only, and the pipeline writes ($out or $merge)".into());
    }
    None
}

/// What a command's reply is: a cursor's first batch, or one document.
enum Reply {
    Cursor {
        id: i64,
        /// The collection `getMore` names (`orders`, `$cmd.aggregate`).
        collection: String,
        batch: Vec<Document>,
    },
    One(Document),
}

fn documents(batch: Option<&Bson>) -> Vec<Document> {
    match batch {
        Some(Bson::Array(items)) => items
            .iter()
            .map(|d| match d {
                Bson::Document(d) => d.clone(),
                // Not a document: shown as one with the value alone.
                other => doc! {"value": other.clone()},
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn cursor_id(cursor: &Document) -> Option<i64> {
    match cursor.get("id")? {
        Bson::Int64(id) => Some(*id),
        Bson::Int32(id) => Some(i64::from(*id)),
        _ => None,
    }
}

impl Reply {
    fn of(mut reply: Document) -> Self {
        if let Ok(cursor) = reply.get_document("cursor")
            && let Some(id) = cursor_id(cursor)
            && let Ok(ns) = cursor.get_str("ns")
            && cursor.contains_key("firstBatch")
        {
            return Self::Cursor {
                id,
                collection: ns.split_once('.').map_or(ns, |(_, c)| c).to_owned(),
                batch: documents(cursor.get("firstBatch")),
            };
        }
        // Gossip of a replica set or a sharded cluster, not the answer.
        reply.remove("$clusterTime");
        reply.remove("operationTime");
        Self::One(reply)
    }
}

/// How many field names a warning about fields left out lists.
const LATE_FIELDS_SHOWN: usize = 20;

impl MongoConnection {
    /// Where statements run that don't say.
    fn current_database(&self) -> String {
        self.database
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Runs `cmd` in `db` to the end on a task of its own; a cancel stops
    /// the wait (once the server has ended the operation, or after a few
    /// seconds).
    async fn command(
        &self,
        running: &Running,
        db: &str,
        cmd: Document,
        session: &mut Option<ClientSession>,
        pinned: bool,
    ) -> Result<Document> {
        if running.cancelled.load(Ordering::SeqCst) {
            return Err(Error::Cancelled);
        }
        let database = self.client.database(db);
        let pin = if pinned { self.pins.server() } else { None };
        // The driver refuses these in an explicit session.
        let sessionless = cmd.keys().next().is_some_and(|name| {
            matches!(
                name.to_ascii_lowercase().as_str(),
                "killcursors" | "parallelcollectionscan"
            )
        });
        let mut owned = session.take();
        let task = tokio::spawn(async move {
            let mut action = database.run_command(cmd);
            if let Some(address) = pin {
                action = action.selection_criteria(SelectionCriteria::Predicate(Arc::new(
                    move |server| server.address() == &address,
                )));
            }
            let result = match owned.as_mut() {
                Some(s) if !sessionless => action.session(s).await,
                _ => action.await,
            };
            (result, owned)
        });
        tokio::pin!(task);
        let joined = tokio::select! {
            joined = &mut task => joined,
            () = running.notify.notified() => {
                // `killOp` is on its way: the reply comes once the server has
                // ended the operation.
                if let Ok(Ok((_, s))) =
                    tokio::time::timeout(Duration::from_secs(5), &mut task).await
                {
                    *session = s;
                }
                return Err(Error::Cancelled);
            }
        };
        let (result, s) =
            joined.map_err(|e| Error::query(format!("the command's task failed: {e}")))?;
        *session = s;
        result.map_err(|e| {
            if running.cancelled.load(Ordering::SeqCst) {
                Error::Cancelled
            } else {
                Error::Query(driver_message(&e))
            }
        })
    }

    /// The command of `run`, the database it runs in, and the comment it
    /// carries (its own, or a new one put on it).
    fn prepare(&self, run: shell::Run) -> Result<(String, Document, Bson)> {
        let mut cmd = run.command;
        let db = match cmd.remove("$db") {
            None => run.database.unwrap_or_else(|| self.current_database()),
            Some(Bson::String(db)) if !db.is_empty() => db,
            Some(_) => return Err(Error::Query("$db names a database: a string".into())),
        };
        if cmd.is_empty() {
            return Err(Error::Query(
                "a command document names its command first: {find: \"orders\"}".into(),
            ));
        }
        if self.read_only
            && let Some(why) = read_only_refusal(&cmd)
        {
            return Err(Error::Query(why));
        }
        let comment = match cmd.get("comment") {
            Some(c) => c.clone(),
            None => {
                let c = new_comment();
                cmd.insert("comment", c.clone());
                c
            }
        };
        Ok((db, cmd, comment))
    }

    async fn run(
        &self,
        running: &Running,
        db: String,
        cmd: Document,
        shape: shell::Shape,
        mut sink: RowSink,
    ) -> Result<ExecSummary> {
        let comment = running.comment.clone();
        let mut session = self.client.start_session().await.ok();
        let first = self.command(running, &db, cmd, &mut session, false).await?;
        match shape {
            shell::Shape::Reply => {}
            shell::Shape::Count => {
                let n = match Reply::of(first) {
                    Reply::One(reply) => count_of(reply.get("n")),
                    Reply::Cursor {
                        id,
                        collection,
                        batch,
                    } => {
                        if id != 0 {
                            let kill = doc! {"killCursors": collection.as_str(), "cursors": [id], "comment": comment.clone()};
                            let _ = self.command(running, &db, kill, &mut session, true).await;
                        }
                        batch
                            .first()
                            .map_or(Value::Int(0), |d| count_of(d.get("n")))
                    }
                };
                sink.set_columns(vec![Column::new("count", "long")]);
                let _ = sink.push(vec![n]).await;
                return Ok(sink.finish(None).await);
            }
            shell::Shape::Values { column } => {
                let values = match first.get("values") {
                    Some(Bson::Array(values)) => values.as_slice(),
                    _ => &[],
                };
                let ty = values
                    .iter()
                    .find(|v| !matches!(v, Bson::Null))
                    .map_or("", convert::type_name);
                sink.set_columns(vec![Column::new(&column, ty)]);
                for v in values {
                    if sink.push(vec![convert::value(v)]).await.is_break() {
                        break;
                    }
                }
                return Ok(sink.finish(None).await);
            }
            shell::Shape::Array { field } => {
                let docs = documents(first.get(field));
                let columns = convert::columns_of(&docs);
                sink.set_columns(columns_with_types(&columns, &docs));
                for d in &docs {
                    let row = columns
                        .iter()
                        .map(|c| d.get(c).map_or(Value::Null, convert::value))
                        .collect();
                    if sink.push(row).await.is_break() {
                        break;
                    }
                }
                return Ok(sink.finish(None).await);
            }
        }
        let (mut id, collection, mut batch) = match Reply::of(first) {
            Reply::One(reply) => {
                let columns = convert::columns_of(std::slice::from_ref(&reply));
                sink.set_columns(columns_with_types(&columns, std::slice::from_ref(&reply)));
                let row = columns
                    .iter()
                    .map(|c| reply.get(c).map_or(Value::Null, convert::value))
                    .collect();
                let _ = sink.push(row).await;
                return Ok(sink.finish(None).await);
            }
            Reply::Cursor {
                id,
                collection,
                batch,
            } => (id, collection, batch),
        };
        let mut columns: Option<Vec<String>> = None;
        // Fields of later batches that aren't columns (task 34.3 lets the
        // grid take a column late; until then they are named in a warning).
        let mut late: Vec<String> = Vec::new();
        let mut pushed: u64 = 0;
        let mut stopped = false;
        let outcome: Result<()> = async {
            loop {
                if columns.is_none() && !batch.is_empty() {
                    let cols = convert::columns_of(&batch);
                    sink.set_columns(columns_with_types(&cols, &batch));
                    columns = Some(cols);
                }
                if let Some(cols) = &columns {
                    for doc in &batch {
                        for key in doc.keys() {
                            if !cols.contains(key) && !late.contains(key) {
                                late.push(key.clone());
                            }
                        }
                        let row = cols
                            .iter()
                            .map(|c| doc.get(c).map_or(Value::Null, convert::value))
                            .collect();
                        pushed += 1;
                        if sink.push(row).await.is_break() {
                            stopped = true;
                            break;
                        }
                    }
                }
                if stopped || id == 0 {
                    return Ok(());
                }
                let mut more = doc! {"getMore": id, "collection": collection.as_str()};
                if let Some(limit) = sink.limit() {
                    // Never more than the rows still wanted (the limit and one
                    // more, which tells the result was cut).
                    let wanted = limit.saturating_add(1).saturating_sub(pushed).max(1);
                    more.insert("batchSize", i64::try_from(wanted).unwrap_or(i64::MAX));
                }
                more.insert("comment", comment.clone());
                let reply = self.command(running, &db, more, &mut session, true).await?;
                let cursor = reply
                    .get_document("cursor")
                    .map_err(|_| Error::query("getMore answered without a cursor"))?;
                id = cursor_id(cursor).unwrap_or(0);
                batch = documents(cursor.get("nextBatch"));
            }
        }
        .await;
        if id != 0 {
            // Stopped early (the limit, a cancel, an error): the server
            // keeps the cursor open until told, or for ten idle minutes.
            let kill = doc! {"killCursors": collection.as_str(), "cursors": [id], "comment": comment.clone()};
            let quiet = Running {
                comment: comment.clone(),
                cancelled: AtomicBool::new(false),
                done: AtomicBool::new(false),
                notify: Notify::new(),
            };
            let _ = self.command(&quiet, &db, kill, &mut session, true).await;
        }
        outcome?;
        if columns.is_none() {
            sink.set_columns(Vec::new());
        }
        if !late.is_empty() {
            let shown = late.len().min(LATE_FIELDS_SHOWN);
            let mut names = late[..shown].join(", ");
            if late.len() > shown {
                names.push_str(&format!(" and {} more", late.len() - shown));
            }
            sink.message(Message::new(
                "warning",
                format!(
                    "fields first seen after the first batch of documents are not shown as columns: {names}"
                ),
            ))
            .await;
        }
        Ok(sink.finish(None).await)
    }
}

/// A count from a reply (`n`), as an integer.
fn count_of(n: Option<&Bson>) -> Value {
    match n {
        Some(Bson::Int32(n)) => Value::Int(i64::from(*n)),
        Some(Bson::Int64(n)) => Value::Int(*n),
        Some(other) => convert::value(other),
        None => Value::Int(0),
    }
}

/// Columns named `names`, each with the type of its first value in `docs`.
fn columns_with_types(names: &[String], docs: &[Document]) -> Vec<Column> {
    names
        .iter()
        .map(|n| {
            let ty = docs
                .iter()
                .find_map(|d| d.get(n).filter(|v| !matches!(v, Bson::Null)))
                .map_or("", convert::type_name);
            Column::new(n, ty)
        })
        .collect()
}

#[async_trait]
impl Connection for MongoConnection {
    async fn execute(&self, sql: &str, sink: RowSink) -> Result<ExecSummary> {
        let run = match shell::parse(sql).map_err(|e| Error::Query(e.to_string()))? {
            shell::Statement::Run(run) => run,
            shell::Statement::Use(name) => {
                // As mongosh: nothing is sent, the database needn't exist
                // yet (it does once something is written to it).
                *self.database.lock().unwrap_or_else(PoisonError::into_inner) = name.clone();
                let mut sink = sink;
                sink.message(Message::new("info", format!("switched to db {name}")))
                    .await;
                return Ok(sink.finish(None).await);
            }
        };
        let shape = run.shape.clone();
        let (db, cmd, comment) = self.prepare(run)?;
        let running = Arc::new(Running {
            comment,
            cancelled: AtomicBool::new(false),
            done: AtomicBool::new(false),
            notify: Notify::new(),
        });
        *self.current.lock().unwrap_or_else(PoisonError::into_inner) = Some(running.clone());
        self.pins.watch(running.comment.clone());
        let result = self.run(&running, db, cmd, shape, sink).await;
        running.done.store(true, Ordering::SeqCst);
        // Unless another statement has started since (the app runs one at
        // a time on a connection; this keeps the next one's if not).
        self.pins.clear(&running.comment);
        let mut current = self.current.lock().unwrap_or_else(PoisonError::into_inner);
        if current.as_ref().is_some_and(|c| Arc::ptr_eq(c, &running)) {
            *current = None;
        }
        result
    }

    async fn children(&self, parent: &ObjectPath) -> Result<Vec<CatalogEntry>> {
        catalog::children(&self.client, &self.current_database(), parent).await
    }

    fn canceller(&self) -> Option<Canceller> {
        Some(Canceller::new(MongoCancel {
            client: self.client.clone(),
            current: self.current.clone(),
        }))
    }

    fn transport(&self) -> Option<Transport> {
        self.transport
    }
}

struct MongoCancel {
    client: Client,
    current: Arc<Mutex<Option<Arc<Running>>>>,
}

#[async_trait]
impl Cancel for MongoCancel {
    async fn cancel(&self) -> Result<()> {
        let running = self
            .current
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let Some(running) = running else {
            return Ok(());
        };
        running.cancelled.store(true, Ordering::SeqCst);
        running.notify.notify_one();
        // The statement's operation may not be on the server yet (just
        // sent), or be between two batches: look a few times while it runs.
        let admin = self.client.database("admin");
        for _ in 0..20 {
            if running.done.load(Ordering::SeqCst) {
                break;
            }
            let ops = operations(&admin, &running.comment).await?;
            if !ops.is_empty() {
                for op in ops {
                    // Already ended: nothing to do.
                    let _ = admin.run_command(doc! {"killOp": 1, "op": op}).await;
                }
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        Ok(())
    }
}

/// The ids of the operations whose command (or whose cursor's command)
/// carries `comment`. Only the user's own operations are listed, which
/// needs no privilege, and `killOp` on one's own needs none either.
async fn operations(admin: &mongodb::Database, comment: &Bson) -> Result<Vec<Bson>> {
    let pipeline = vec![
        doc! {"$currentOp": {"allUsers": false, "idleConnections": false}},
        doc! {"$match": {"$or": [
            {"command.comment": comment.clone()},
            {"cursor.originatingCommand.comment": comment.clone()},
        ]}},
        doc! {"$project": {"opid": 1}},
    ];
    let reply = admin
        .run_command(doc! {"aggregate": 1, "pipeline": pipeline, "cursor": {}})
        .await
        .map_err(|e| Error::Query(format!("cancel: {}", driver_message(&e))))?;
    let ops = reply
        .get_document("cursor")
        .ok()
        .and_then(|c| c.get_array("firstBatch").ok())
        .map(|batch| {
            batch
                .iter()
                .filter_map(|op| match op {
                    Bson::Document(d) => d.get("opid").cloned(),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(ops)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mongodb::options::TlsOptions;
    use tablecli_core::ObjectKind;

    fn target(url: &str) -> ParsedTarget {
        MongoAdapter.parse_target(url).expect("a MongoDB URL")
    }

    fn get<'a>(p: &'a ParsedTarget, k: &str) -> Option<&'a str> {
        p.values.get(k).map(String::as_str)
    }

    #[test]
    fn parses_urls() {
        let p = target(
            "mongodb://app:p%40ss@db.example:27018/shop?replicaSet=rs0&tls=true&retryWrites=false",
        );
        assert_eq!(get(&p, HOST), Some("db.example"));
        assert_eq!(get(&p, PORT), Some("27018"));
        assert_eq!(get(&p, DATABASE), Some("shop"));
        assert_eq!(get(&p, USER), Some("app"));
        assert_eq!(get(&p, AUTH_SOURCE), Some("shop"), "the URL's database");
        assert_eq!(get(&p, REPLICA_SET), Some("rs0"));
        assert_eq!(get(&p, TLS), Some("verify-full"));
        assert_eq!(get(&p, URI_OPTIONS), Some("retryWrites=false"));
        assert_eq!(get(&p, SRV), None);
        use tablecli_core::secrecy::ExposeSecret;
        assert_eq!(
            p.secrets
                .get(PASSWORD)
                .map(|s| s.expose_secret().to_owned())
                .as_deref(),
            Some("p@ss")
        );
        assert!(
            !p.values
                .values()
                .any(|v| v.contains("p@ss") || v.contains("p%40ss"))
        );

        let p = target("mongodb://a:1,b,c:3/?authSource=admin&tlsInsecure=true");
        assert_eq!(get(&p, HOST), Some("a:1,b,c:3"));
        assert_eq!(get(&p, PORT), None);
        assert_eq!(get(&p, AUTH_SOURCE), Some("admin"));
        assert_eq!(get(&p, TLS), Some("require"));

        let p = target("mongodb+srv://u@cluster0.example.net/app");
        assert_eq!(get(&p, SRV), Some("true"));
        assert_eq!(get(&p, HOST), Some("cluster0.example.net"));
        assert_eq!(get(&p, TLS), None, "the scheme's default: on");

        let p = target("mongodb://localhost");
        assert_eq!(get(&p, HOST), Some("localhost"));
        assert_eq!(get(&p, AUTH_SOURCE), None);
        let p = target("mongodb://[::1]:27017/x");
        assert_eq!(get(&p, HOST), Some("::1"));
        assert_eq!(get(&p, PORT), Some("27017"));
        assert!(MongoAdapter.parse_target("postgres://x").is_none());
    }

    fn settings(values: &[(&str, &str)]) -> Settings {
        let values = values
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        let config = ConnectConfig::new(OPTIONS, values, Default::default()).expect("valid");
        Settings::from_config(&config).expect("settings")
    }

    #[test]
    fn builds_connection_strings() {
        let s = settings(&[(HOST, "a,b:27018,::1")]);
        assert_eq!(s.uri(), "mongodb://a:27017,b:27018,[::1]:27017/?");
        let s = settings(&[
            (HOST, "cluster.example.net"),
            (SRV, "true"),
            (URI_OPTIONS, "?w=1"),
        ]);
        assert_eq!(s.uri(), "mongodb+srv://cluster.example.net/?w=1");
        let values = [(HOST, "a/b")]
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        let config = ConnectConfig::new(OPTIONS, values, Default::default()).expect("valid");
        assert!(Settings::from_config(&config).is_err());
    }

    #[test]
    fn one_host_is_a_direct_connection() {
        let mut o = ClientOptions::default();
        settings(&[(HOST, "db"), (USER, "u")]).apply(&mut o, Some("pw"));
        assert_eq!(o.direct_connection, Some(true));
        let credential = o.credential.expect("credential");
        assert_eq!(credential.username.as_deref(), Some("u"));
        assert_eq!(credential.source, None, "the driver's default: admin");
        let mut o = ClientOptions::default();
        settings(&[(HOST, "db"), (REPLICA_SET, "rs0")]).apply(&mut o, None);
        assert_eq!(o.direct_connection, None);
        assert_eq!(o.repl_set_name.as_deref(), Some("rs0"));
        let mut o = ClientOptions::default();
        settings(&[(HOST, "a,b")]).apply(&mut o, None);
        assert_eq!(o.direct_connection, None);
        assert!(o.credential.is_none());
    }

    #[test]
    fn tls_modes() {
        let mode = |tls: &str| {
            let mut o = ClientOptions::default();
            settings(&[(TLS, tls)]).apply(&mut o, None);
            transport(o.tls.as_ref()).map(|t| t.encryption)
        };
        assert_eq!(mode("default"), Some(Encryption::None));
        assert_eq!(mode("disable"), Some(Encryption::None));
        assert_eq!(mode("require"), Some(Encryption::Unverified));
        assert_eq!(mode("verify-full"), Some(Encryption::Verified));
        // `default` keeps what the connection string said (mongodb+srv).
        let mut o = ClientOptions::default();
        o.tls = Some(Tls::Enabled(TlsOptions::default()));
        settings(&[]).apply(&mut o, None);
        assert_eq!(
            transport(o.tls.as_ref()).map(|t| t.encryption),
            Some(Encryption::Verified)
        );
    }

    #[test]
    fn describes_without_secrets() {
        let mut v = OptionValues::new();
        v.insert(HOST.into(), "db".into());
        v.insert(USER.into(), "app".into());
        v.insert(DATABASE.into(), "shop".into());
        assert_eq!(MongoAdapter.describe(&v), "app@db:27017/shop");
        v.insert(SRV.into(), "true".into());
        assert_eq!(MongoAdapter.describe(&v), "app@db/shop");
    }

    #[test]
    fn previews_name_the_database() {
        let preview = |db: &str, coll: &str| {
            let p = ObjectPath::root()
                .child(ObjectKind::Database, db)
                .child(ObjectKind::Collection, coll);
            MongoAdapter.preview_sql(&p, 100).expect("preview")
        };
        assert_eq!(
            preview("shop", "orders"),
            r#"db.getSiblingDB("shop").orders.find({})"#
        );
        assert_eq!(
            preview("shop", "system.profile"),
            r#"db.getSiblingDB("shop").system.profile.find({})"#
        );
        for (db, coll) in [
            ("shop", "or\"ders"),
            ("my-db", "a b"),
            ("x", "1st"),
            ("x", "a..b"),
            ("x", "é"),
            ("x", "a\\b\n"),
        ] {
            let sql = preview(db, coll);
            let Ok(shell::Statement::Run(run)) = shell::parse(&sql) else {
                panic!("{sql} reads back");
            };
            assert_eq!(run.database.as_deref(), Some(db), "{sql}");
            assert_eq!(run.command.get_str("find").ok(), Some(coll), "{sql}");
            assert!(tablecli_core::read_only_violation(&sql, Dialect::MongoDb).is_none());
        }
    }

    #[test]
    fn read_only_refuses_writes() {
        let refused = |s: &str| read_only_refusal(&parse::parse_document(s).expect("command"));
        for s in [
            "{find: 'a'}",
            "{dbStats: 1}",
            "{aggregate: 'a', pipeline: [], cursor: {}}",
            "{explain: {find: 'a'}, verbosity: 'executionStats'}",
        ] {
            assert!(refused(s).is_none(), "{s}");
        }
        for s in [
            "{insert: 'a', documents: [{}]}",
            "{drop: 'a'}",
            "{aggregate: 'a', pipeline: [{$match: {}}, {$out: 'b'}], cursor: {}}",
            "{explain: {delete: 'a', deletes: []}}",
            "{explain: 'find'}",
            "{noSuchCommand: 1}",
        ] {
            assert!(refused(s).is_some(), "{s}");
        }
    }

    /// Statements to check the app's guard (core, by shape) against what
    /// the adapter sends (ADR 0022).
    pub(crate) const GUARDED: &[&str] = &[
        "{find: 'a'}",
        "{$db: 'x', find: 'a', filter: {drop: 1}}",
        "{dbStats: 1}",
        "{aggregate: 'a', pipeline: [], cursor: {}}",
        "{aggregate: 'a', pipeline: [{$out: 'b'}], cursor: {}}",
        "{aggregate: 'a', pipeline: [{'$merge': {into: 'b'}}], cursor: {}}",
        "{aggregate: 'a', pipeline: [{$match: {x: '$out'}}], cursor: {}}",
        "{explain: {find: 'a'}, verbosity: 'executionStats'}",
        "{explain: {update: 'a', updates: []}}",
        "{insert: 'a', documents: [{}]}",
        "{'drop': 'a'}",
        "{\"find\": 'a', comment: 'x'}",
        "{noSuchCommand: 1}",
        "{ping: 1};",
        "{listCollections: 1, nameOnly: true}",
        "{killOp: 1, op: 5}",
    ];

    /// The same, in the shell's syntax.
    const GUARDED_SHELL: &[&str] = &[
        "db.orders.find({drop: 1}).sort({a: 1}).limit(2)",
        "db.orders.find().explain('executionStats')",
        "db.orders.explain().aggregate([{$out: 'x'}])",
        "db.orders.aggregate([{$match: {}}, {$merge: {into: 'x'}}])",
        "db.aggregate([{$currentOp: {}}])",
        "db.orders.countDocuments({})",
        "db.orders.estimatedDocumentCount()",
        "db.orders.distinct('a')",
        "db.orders.getIndexes()",
        "db.orders.stats()",
        "db.orders.findOne()",
        "db.orders.find().count()",
        "db.runCommand({insert: 'o', documents: []})",
        "db.adminCommand({shutdown: 1})",
        "db.getSiblingDB('x').runCommand({dropDatabase: 1})",
        "db.getSiblingDB('x').getCollection('y').find()",
        "db.runCommand({explain: {delete: 'o', deletes: []}})",
        "db.runCommand({$db: 'x', find: 'o'})",
        "show dbs",
        "show collections",
    ];

    /// Whenever the adapter would send a command that writes, the app's
    /// guard said the statement writes: the guard may be more careful
    /// than the adapter, never less.
    #[test]
    fn the_apps_guard_is_never_less_careful() {
        for s in GUARDED.iter().chain(GUARDED_SHELL) {
            let core = tablecli_core::read_only_violation(s, Dialect::MongoDb);
            // As `prepare` sends it: without `$db`.
            let ours = match shell::parse(s) {
                Ok(shell::Statement::Run(mut run)) => {
                    run.command.remove("$db");
                    read_only_refusal(&run.command)
                }
                _ => None,
            };
            assert!(
                ours.is_none() || core.is_some(),
                "{s}: the adapter refuses ({ours:?}), the app's guard lets it through"
            );
        }
    }

    #[test]
    fn no_server_says_why_or_how_long() {
        let refused = "Server selection timeout: No available servers. Topology: { Type: \
            Single, Servers: [ { Address: 127.0.0.1:1, Type: Unknown, Error: Kind: I/O \
            error: Connection refused (os error 61), labels: {} } ] }";
        assert_eq!(
            no_server_message(refused, "127.0.0.1:1", Duration::from_secs(10)),
            "no server answered at 127.0.0.1:1: I/O error: Connection refused (os error 61)"
        );
        // No reason known yet (as on Windows after a short wait): the
        // time, not the driver's topology.
        let unknown = "Server selection timeout: No available servers. Topology: { Type: \
            Single, Servers: [ { Address: 127.0.0.1:1, Type: Unknown } ] }";
        assert_eq!(
            no_server_message(unknown, "127.0.0.1:1", Duration::from_millis(1500)),
            "no server answered at 127.0.0.1:1 within 1.5 s"
        );
    }

    #[test]
    fn replies_with_a_cursor() {
        let r = Reply::of(
            doc! {"cursor": {"id": 5_i64, "ns": "shop.orders", "firstBatch": [{"_id": 1}, 2]}, "ok": 1},
        );
        let Reply::Cursor {
            id,
            collection,
            batch,
        } = r
        else {
            panic!("a cursor")
        };
        assert_eq!((id, collection.as_str(), batch.len()), (5, "orders", 2));
        assert_eq!(batch[1], doc! {"value": 2});
        let r = Reply::of(
            doc! {"cursor": {"id": 0_i64, "ns": "shop.$cmd.aggregate", "firstBatch": []}, "ok": 1},
        );
        assert!(matches!(r, Reply::Cursor { collection, .. } if collection == "$cmd.aggregate"));
        let r = Reply::of(doc! {"n": 3, "ok": 1.0, "$clusterTime": {}, "operationTime": 1});
        assert!(matches!(r, Reply::One(d) if d == doc! {"n": 3, "ok": 1.0}));
    }
}
