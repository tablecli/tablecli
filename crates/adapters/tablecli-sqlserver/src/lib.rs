//! SQL Server adapter for tablecli, over TDS with `tiberius` and rustls.
//!
//! User statements run on one dedicated session, so `USE`, `SET`,
//! temporary tables and transactions behave as in other SQL Server clients.
//! Each statement is sent as a batch; the first result set that has columns
//! is streamed into the sink and the rest are drained. Statements without a
//! result set report `@@ROWCOUNT` as the rows affected. Catalog queries
//! use a second, lazily opened session (reading uncommitted catalog rows,
//! with a lock timeout) so browsing never waits behind a long statement or
//! the user's open transaction. Query plans come from showplan XML on the
//! user's session (`Connection::plan`).
//!
//! A session broken by an I/O or protocol error, or by a cancel whose
//! acknowledgement wasn't read, is dropped and the next statement opens a
//! new one. If a transaction was open on it, it is gone: the statement that
//! finds out fails with [`Error::TransactionLost`].
//!
//! See ADR 0012 for the driver, TLS and read-only choices.

mod catalog;
mod value;

use std::borrow::Cow;
use std::sync::Arc;
use std::time::Duration;

use futures_util::TryStreamExt;
use tablecli_core::{
    Adapter, AdapterInfo, Canceller, Capabilities, CatalogEntry, Column, ConnectConfig, Connection,
    Dialect, Error, ExecSummary, ObjectPath, OptionKind, OptionSpec, OptionValues, ParsedTarget,
    Result, RowSink, ServerUrl, TransactionFlag, Value, async_trait, secrecy::SecretString,
};
use tablecli_core::{Encryption, Transport};
use tiberius::{AuthMethod, Client, ColumnType, EncryptionLevel, QueryItem};
use tokio::net::TcpStream;
use tokio::sync::{Mutex, Notify};
use tokio_util::compat::{Compat, TokioAsyncWriteCompatExt};

/// The SQL Server adapter.
#[derive(Debug, Clone, Copy, Default)]
pub struct SqlServerAdapter;

static INFO: AdapterInfo = AdapterInfo {
    id: "sqlserver",
    name: "SQL Server",
    dialect: Dialect::SqlServer,
    capabilities: Capabilities {
        cancel: true,
        ddl: true,
        transactions: true,
        dashboard: tablecli_core::DashboardSupport::None,
        diagram: true,
    },
    url_schemes: &["sqlserver", "mssql"],
    file_extensions: &[],
};

const HOST: &str = "host";
const PORT: &str = "port";
const DATABASE: &str = "database";
const USER: &str = "user";
const PASSWORD: &str = "password";
const ENCRYPT: &str = "encrypt";
const TRUST_CERT: &str = "trust_cert";

static OPTIONS: &[OptionSpec] = &[
    OptionSpec::new(HOST, "Host", OptionKind::Text)
        .default("localhost")
        .placeholder("localhost"),
    OptionSpec::new(PORT, "Port", OptionKind::Port).default("1433"),
    OptionSpec::new(DATABASE, "Database", OptionKind::Text)
        .placeholder("(the login's default)")
        .help("Database for unqualified names"),
    OptionSpec::new(USER, "User", OptionKind::Text)
        .required()
        .placeholder("sa"),
    OptionSpec::new(PASSWORD, "Password", OptionKind::Secret),
    OptionSpec::new(
        ENCRYPT,
        "Encryption",
        OptionKind::Select(&[
            ("require", "Require (TLS for the whole session)"),
            ("strict", "Strict (TDS 8.0: TLS before anything else)"),
            ("disable", "Disable (no TLS; local servers only)"),
        ]),
    )
    .default("require"),
    OptionSpec::new(TRUST_CERT, "Trust server certificate", OptionKind::Bool)
        .help("Encrypt without verifying the certificate (self-signed servers)"),
];

/// Time to open the TCP connection, and then to log in.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

type Tds = Client<Compat<TcpStream>>;

#[async_trait]
impl Adapter for SqlServerAdapter {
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
        // Parameter names as in ADO.NET / JDBC connection strings, any case.
        let param = |names: &[&str]| {
            url.params
                .iter()
                .find(|(k, _)| names.iter().any(|n| k.eq_ignore_ascii_case(n)))
                .map(|(_, v)| v.clone())
        };
        let mut values = OptionValues::new();
        let mut put = |k: &str, v: Option<String>| {
            if let Some(v) = v.filter(|v| !v.is_empty()) {
                values.insert(k.to_owned(), v);
            }
        };
        put(HOST, url.host.clone());
        put(PORT, url.port.map(|p| p.to_string()));
        put(USER, url.user.clone().or_else(|| param(&["user", "uid"])));
        put(
            DATABASE,
            url.database
                .clone()
                .or_else(|| param(&["database", "databaseName", "initial catalog"])),
        );
        put(ENCRYPT, param(&["encrypt"]).map(|v| normalize_encrypt(&v)));
        put(
            TRUST_CERT,
            param(&[
                "trustServerCertificate",
                "trust_server_certificate",
                "trust_cert",
            ])
            .map(|v| truthy(&v).to_string()),
        );
        let mut parsed = ParsedTarget {
            values,
            ..ParsedTarget::default()
        };
        if let Some(pw) = url.password.clone().or_else(|| param(&["password", "pwd"])) {
            parsed
                .secrets
                .insert(PASSWORD.to_owned(), SecretString::from(pw));
        }
        Some(parsed)
    }

    fn describe(&self, values: &OptionValues) -> String {
        let get = |k: &str, d: &str| values.get(k).cloned().unwrap_or_else(|| d.to_owned());
        let db = values
            .get(DATABASE)
            .map(|d| format!("/{d}"))
            .unwrap_or_default();
        format!(
            "{}@{}:{}{db}",
            get(USER, "?"),
            get(HOST, "localhost"),
            get(PORT, "1433")
        )
    }

    async fn connect(&self, config: ConnectConfig) -> Result<Arc<dyn Connection>> {
        // tiberius builds its TLS config with the process-wide rustls
        // provider when one is installed: use ring, like every other
        // adapter. Fails harmlessly when one is installed already.
        let _ = rustls::crypto::ring::default_provider().install_default();
        let mut tds = tiberius::Config::new();
        tds.host(config.require(HOST)?);
        tds.port(config.parse::<u16>(PORT)?.unwrap_or(1433));
        if let Some(db) = config.get(DATABASE).filter(|d| !d.is_empty()) {
            tds.database(db);
        }
        tds.authentication(AuthMethod::sql_server(
            config.require(USER)?,
            config.secret_str(PASSWORD).unwrap_or_default(),
        ));
        tds.application_name("tablecli");
        tds.encryption(match config.get(ENCRYPT).unwrap_or("require") {
            "strict" => EncryptionLevel::Strict,
            "disable" => EncryptionLevel::NotSupported,
            _ => EncryptionLevel::Required,
        });
        if config.flag(TRUST_CERT) {
            tds.trust_cert();
        }
        // Long statements are the user's to stop (cancel, or the app's
        // timeout), not the driver's 30-second default.
        tds.command_timeout(None);
        // SQL Server has no read-only session. ApplicationIntent=ReadOnly
        // sends availability-group connections to a readable secondary
        // (where writes fail) and is ignored elsewhere; the app's read-only
        // guard checks every statement either way.
        tds.readonly(config.flag(tablecli_core::READ_ONLY_OPTION));
        let mut exec = open(&tds).await?;
        let implicit = implicit_transactions(&mut exec).await;
        let transport = Transport {
            encryption: match (
                config.get(ENCRYPT).unwrap_or("require"),
                config.flag(TRUST_CERT),
            ) {
                ("disable", _) => Encryption::None,
                (_, true) => Encryption::Unverified,
                _ => Encryption::Verified,
            },
            fix: if config.get(ENCRYPT) == Some("disable") {
                "Encryption: Require (encrypt=true)"
            } else {
                "Trust server certificate off (trustServerCertificate=false)"
            },
        };
        let transaction = TransactionFlag::default();
        // A new session has no transaction.
        transaction.set(Some(false));
        Ok(Arc::new(MsConnection {
            transport,
            config: tds,
            exec: Mutex::new(Some(exec)),
            meta: Mutex::new(None),
            running: Arc::new(std::sync::Mutex::new(None)),
            transaction,
            implicit: std::sync::Mutex::new(implicit),
        }))
    }
}

/// `encrypt=` values from connection strings → our names.
fn normalize_encrypt(v: &str) -> String {
    match v.to_ascii_lowercase().as_str() {
        "strict" => "strict",
        "false" | "no" | "0" | "off" | "optional" | "disable" | "disabled" => "disable",
        _ => "require",
    }
    .to_owned()
}

fn truthy(v: &str) -> bool {
    matches!(v.to_ascii_lowercase().as_str(), "true" | "yes" | "1" | "on")
}

/// Opens a session, following one routing redirect (an availability group
/// listener sending a read-intent connection to a replica).
async fn open(config: &tiberius::Config) -> Result<Tds> {
    let mut config = config.clone();
    for _ in 0..2 {
        let addr = config.get_addr();
        let tcp = tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(&addr))
            .await
            .map_err(|_| Error::Connect(format!("{addr}: timed out")))?
            .map_err(|e| Error::Connect(format!("{addr}: {e}")))?;
        let _ = tcp.set_nodelay(true);
        let login = Client::connect(config.clone(), tcp.compat_write());
        match tokio::time::timeout(CONNECT_TIMEOUT, login).await {
            Err(_) => return Err(Error::Connect(format!("{addr}: login timed out"))),
            Ok(Ok(client)) => return Ok(client),
            Ok(Err(tiberius::error::Error::Routing { host, port })) => {
                config.host(host);
                config.port(port);
            }
            Ok(Err(e)) => return Err(Error::Connect(error_text(&e))),
        }
    }
    Err(Error::Connect(
        "the server redirected the connection more than once".into(),
    ))
}

/// `Msg 208, Level 16, State 1, Line 1: Invalid object name 'nope'.` for
/// server errors, the driver's message otherwise.
fn error_text(e: &tiberius::error::Error) -> String {
    match e {
        tiberius::error::Error::Server(t) => format!(
            "Msg {}, Level {}, State {}, Line {}: {}",
            t.code(),
            t.class(),
            t.state(),
            t.line(),
            t.message()
        ),
        other => other.to_string(),
    }
}

pub(crate) fn query_error(e: &tiberius::error::Error) -> Error {
    Error::Query(error_text(e))
}

/// Whether the session survives `e` (server errors leave it usable; I/O
/// and protocol errors don't).
fn session_ok(e: &tiberius::error::Error) -> bool {
    matches!(e, tiberius::error::Error::Server(_))
}

/// T-SQL spells it `BEGIN TRANSACTION`; the app (and habit) say `BEGIN`.
fn translate(sql: &str) -> Cow<'_, str> {
    let words: Vec<String> = sql
        .trim()
        .trim_end_matches(';')
        .split_whitespace()
        .map(str::to_ascii_lowercase)
        .collect();
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    match words.as_slice() {
        ["begin"] | ["begin", "work"] | ["start", "transaction"] => {
            Cow::Borrowed("BEGIN TRANSACTION")
        }
        _ => Cow::Borrowed(sql),
    }
}

struct MsConnection {
    /// How the session is protected, from the settings (tiberius encrypts
    /// as asked or fails).
    transport: Transport,
    config: tiberius::Config,
    /// The session running user statements; `None` after it broke (it is
    /// opened again on the next statement).
    exec: Mutex<Option<Tds>>,
    /// Side session for the catalog and DDL, opened on first use.
    meta: Mutex<Option<Tds>>,
    /// Wakes the running statement to cancel it.
    running: Arc<std::sync::Mutex<Option<Arc<Notify>>>>,
    /// Whether a transaction is open on the session that runs statements
    /// (`@@TRANCOUNT` after the last one). `None` when that couldn't be
    /// learned: a session lost then may have had one.
    transaction: TransactionFlag,
    /// Whether `IMPLICIT_TRANSACTIONS` is on in the session that runs
    /// statements, asked as the session is opened and with every question
    /// after a statement; `None` when it couldn't be learned (the next
    /// statement is then followed by the question whatever it is).
    implicit: std::sync::Mutex<Option<bool>>,
}

/// The error when cancelling left the session out of step.
const CANCEL_RESET: &str = "query cancelled; the SQL Server session was reopened, so its \
     temporary tables and settings are gone";

/// The same, with a transaction open.
const CANCEL_RESET_IN_TRANSACTION: &str = "query cancelled; the SQL Server session was \
     reopened, so the open transaction was rolled back (nothing of it was committed), and its \
     temporary tables and settings are gone";

/// How long a catalog query waits for a lock (held by someone's open
/// transaction) before failing, in milliseconds.
const CATALOG_LOCK_TIMEOUT_MS: u32 = 5000;

impl MsConnection {
    fn implicit(&self) -> Option<bool> {
        *self
            .implicit
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Records what the session said after a statement (`None`: not known,
    /// as for a new session).
    fn learned(&self, state: Option<State>) {
        self.transaction.set(state.map(|s| s.open));
        *self
            .implicit
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = state.map(|s| s.implicit);
    }

    /// Opens the session that runs statements and learns its setting.
    async fn open_exec(&self) -> Result<Tds> {
        let mut client = open(&self.config).await?;
        let implicit = implicit_transactions(&mut client).await;
        *self
            .implicit
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = implicit;
        Ok(client)
    }

    /// Runs `f` on the side session, (re)opening it if needed.
    async fn with_meta<T>(&self, f: impl AsyncFnOnce(&mut Tds) -> Result<T>) -> Result<T> {
        let mut guard = self.meta.lock().await;
        if guard.is_none() {
            let mut config = self.config.clone();
            config.command_timeout(Some(Duration::from_secs(60)));
            let mut client = open(&config).await?;
            client
                .simple_query(format!(
                    "SET LOCK_TIMEOUT {CATALOG_LOCK_TIMEOUT_MS}; \
                     SET TRANSACTION ISOLATION LEVEL READ UNCOMMITTED"
                ))
                .await
                .map_err(|e| query_error(&e))?
                .into_results()
                .await
                .map_err(|e| query_error(&e))?;
            *guard = Some(client);
        }
        let Some(client) = guard.as_mut() else {
            return Err(Error::Closed);
        };
        let result = f(client).await;
        if result.is_err() {
            // Drop a possibly broken session; the next call reconnects.
            *guard = None;
        }
        result
    }
}

/// Sends `sql` and streams its first result set with columns into `sink`;
/// whether there was one.
///
/// Rows past the sink's limit are read and dropped, as are later result
/// sets: the reply must be read to its end before the session takes the
/// next statement. (Stopping it with an attention signal would cost the
/// session: see `execute` and ADR 0012.)
async fn stream(
    client: &mut Tds,
    sql: &str,
    sink: &mut RowSink,
) -> std::result::Result<bool, tiberius::error::Error> {
    let mut items = client.simple_query(sql).await?;
    let mut shown: Option<(usize, Vec<ColumnType>)> = None;
    let mut full = false;
    while let Some(item) = items.try_next().await? {
        match item {
            QueryItem::Metadata(meta) if shown.is_none() && !meta.columns().is_empty() => {
                let columns = meta.columns();
                sink.set_columns(
                    columns
                        .iter()
                        .map(|c| {
                            let name = if c.name().is_empty() {
                                "(no column name)"
                            } else {
                                c.name()
                            };
                            Column::new(name, value::type_label(c.column_type()))
                        })
                        .collect(),
                );
                shown = Some((
                    meta.result_index(),
                    columns.iter().map(tiberius::Column::column_type).collect(),
                ));
            }
            QueryItem::Row(row) => {
                let Some((index, types)) = &shown else {
                    continue;
                };
                if full || row.result_index() != *index {
                    continue;
                }
                let values: Vec<Value> = row
                    .into_iter()
                    .zip(types)
                    .map(|(data, ty)| value::convert(data, *ty))
                    .collect();
                full = sink.push(values).await.is_break();
            }
            QueryItem::Metadata(_) => {}
        }
    }
    Ok(shown.is_some())
}

/// What the session says after a statement: whether a transaction is
/// open (`@@TRANCOUNT`; a batch can open, end or keep one whatever its
/// words say: `BEGIN TRY`, nested `BEGIN TRANSACTION`, `ROLLBACK
/// TRANSACTION name`, an error with `XACT_ABORT ON`), and whether
/// `IMPLICIT_TRANSACTIONS` is on (`@@OPTIONS & 2`), which decides whether
/// a plain read may open one ([`plain_read`]).
#[derive(Debug, Clone, Copy)]
struct State {
    open: bool,
    implicit: bool,
}

/// The session's [`State`] after the statement just run, and with
/// `rowcount` that statement's `@@ROWCOUNT` when it touched rows, in one
/// round trip.
async fn ask_state(
    client: &mut Tds,
    rowcount: bool,
) -> std::result::Result<(Option<u64>, State), tiberius::error::Error> {
    let query = if rowcount {
        "SELECT @@TRANCOUNT, @@OPTIONS & 2, CAST(@@ROWCOUNT AS bigint)"
    } else {
        "SELECT @@TRANCOUNT, @@OPTIONS & 2"
    };
    let row = client.simple_query(query).await?.into_row().await?;
    Ok(read_state(row.as_ref(), rowcount))
}

/// Whether `IMPLICIT_TRANSACTIONS` is on in a session just opened (the
/// server's `user options` can turn it on for every login), so that the
/// session's first statement, when it is a plain read, needs no question
/// after it. `None` when the answer didn't come: the first statement is
/// then asked.
async fn implicit_transactions(client: &mut Tds) -> Option<bool> {
    ask_state(client, false)
        .await
        .ok()
        .map(|(_, state)| state.implicit)
}

fn read_state(row: Option<&tiberius::Row>, rowcount: bool) -> (Option<u64>, State) {
    let int = |i: usize| row.and_then(|r| r.get::<i32, _>(i)).unwrap_or(0);
    let affected = row
        .filter(|_| rowcount)
        .and_then(|r| r.get::<i64, _>(2))
        .and_then(|n| u64::try_from(n).ok())
        .filter(|n| *n > 0);
    let state = State {
        open: int(0) > 0,
        implicit: int(1) != 0,
    };
    (affected, state)
}

/// Words that may open or end a transaction, run something that may, or
/// make a statement more than a read (`INTO` creates a table, a function
/// that goes to another server is not looked into).
const NOT_A_READ: &[&str] = &[
    "begin",
    "commit",
    "rollback",
    "save",
    "exec",
    "execute",
    "set",
    "insert",
    "update",
    "delete",
    "merge",
    "into",
    "openquery",
    "openrowset",
    "opendatasource",
];

/// Whether `sql` is a plain read, after which `@@TRANCOUNT` is what it was
/// as long as `IMPLICIT_TRANSACTIONS` is off: it starts with `SELECT` or
/// `WITH`, and none of its bare words (outside strings, comments and
/// quoted names) is one of [`NOT_A_READ`]. A batch can hold several
/// statements without semicolons (`SELECT 1 BEGIN TRAN`), hence every word
/// counts, not only the first; a procedure is only called without `EXEC`
/// as the first statement of a batch, which here is a `SELECT`.
fn plain_read(sql: &str) -> bool {
    use tablecli_core::TokenKind;
    let tokens = tablecli_core::tokenize(sql, Dialect::SqlServer);
    let mut code = tokens
        .iter()
        .filter(|t| !matches!(t.kind, TokenKind::Whitespace | TokenKind::Comment));
    let word = |t: &tablecli_core::Token| {
        matches!(
            t.kind,
            TokenKind::Keyword | TokenKind::Identifier | TokenKind::Function | TokenKind::Type
        )
        .then(|| {
            sql.get(t.range.clone())
                .unwrap_or_default()
                .to_ascii_lowercase()
        })
    };
    let starts_as_read = code
        .next()
        .and_then(word)
        .is_some_and(|w| matches!(w.as_str(), "select" | "with"));
    starts_as_read
        && !code
            .filter_map(word)
            .any(|w| NOT_A_READ.contains(&w.as_str()))
}

/// Sends `sql` and reads its whole reply, keeping the showplan documents
/// (result sets with one column named `… XML Showplan`); the statement's
/// own result sets are dropped.
async fn showplans(
    client: &mut Tds,
    sql: &str,
) -> std::result::Result<Vec<String>, tiberius::error::Error> {
    let mut items = client.simple_query(sql).await?;
    let mut plan_sets = Vec::new();
    let mut docs = Vec::new();
    while let Some(item) = items.try_next().await? {
        match item {
            QueryItem::Metadata(meta) => {
                if let [column] = meta.columns()
                    && column.name().ends_with("Showplan")
                {
                    plan_sets.push(meta.result_index());
                }
            }
            QueryItem::Row(row) if plan_sets.contains(&row.result_index()) => {
                for data in row {
                    match data {
                        tiberius::ColumnData::String(Some(s)) => docs.push(s.into_owned()),
                        tiberius::ColumnData::Xml(Some(x)) => {
                            docs.push(x.into_owned().into_string())
                        }
                        _ => {}
                    }
                }
            }
            QueryItem::Row(_) => {}
        }
    }
    Ok(docs)
}

/// Switches `STATISTICS XML` off and asks the session's [`State`], in one
/// batch (unlike `SHOWPLAN_XML`, the setting needn't be alone in it).
async fn switch_off_and_ask(
    client: &mut Tds,
) -> std::result::Result<State, tiberius::error::Error> {
    let results = client
        .simple_query("SET STATISTICS XML OFF; SELECT @@TRANCOUNT, @@OPTIONS & 2")
        .await?
        .into_results()
        .await?;
    let row = results.last().and_then(|rows| rows.first());
    Ok(read_state(row, false).1)
}

/// Runs a batch and discards its reply.
async fn run_batch(client: &mut Tds, sql: &str) -> std::result::Result<(), tiberius::error::Error> {
    client.simple_query(sql).await?.into_results().await?;
    Ok(())
}

#[async_trait]
impl Connection for MsConnection {
    async fn execute(&self, sql: &str, mut sink: RowSink) -> Result<ExecSummary> {
        let sql = translate(sql);
        let mut guard = self.exec.lock().await;
        if guard.is_none() {
            *guard = Some(self.open_exec().await?);
            // A session dropped where nothing could say so (a plan) may
            // have had a transaction: said now, and nothing runs before.
            let lost = self.transaction.get() != Some(false);
            self.transaction.set(Some(false));
            if lost {
                return Err(Error::transaction_lost_before());
            }
        }
        let Some(client) = guard.as_mut() else {
            return Err(Error::Closed);
        };
        let in_tx = self.transaction.get() != Some(false);
        // After a plain read that succeeds, nothing has changed what is
        // known of the transaction: no question, and the next statement
        // sees the read's `@@ROWCOUNT`.
        let skip =
            self.implicit() == Some(false) && self.transaction.get().is_some() && plain_read(&sql);
        let stop = Arc::new(Notify::new());
        if let Ok(mut running) = self.running.lock() {
            *running = Some(stop.clone());
        }
        let work = async {
            match stream(client, &sql, &mut sink).await {
                Ok(true) if skip => Ok((None, None)),
                Ok(true) => ask_state(client, false)
                    .await
                    .map(|(_, state)| (None, Some(state))),
                Ok(false) => ask_state(client, true)
                    .await
                    .map(|(affected, state)| (affected, Some(state))),
                Err(e) => Err(e),
            }
        };
        let outcome = tokio::select! {
            // A statement that finished wins over a late cancel.
            biased;
            result = work => Some(result),
            () = stop.notified() => None,
        };
        if let Ok(mut running) = self.running.lock() {
            *running = None;
        }
        let Some(result) = outcome else {
            // Cancelled: an attention signal stops the batch on the server.
            // The server answers a running batch with two replies (the
            // batch's, then the acknowledgement); tiberius 0.13 reads only
            // the first, which leaves the session one reply behind for
            // good. So unless the acknowledgement was read, the session
            // is dropped and the next statement opens a new one.
            let ack = tokio::time::timeout(CONNECT_TIMEOUT, client.cancel_query()).await;
            return match ack {
                Ok(Ok(())) => {
                    self.learned(ask_state(client, false).await.ok().map(|(_, s)| s));
                    Err(Error::Cancelled)
                }
                Ok(Err(_)) | Err(_) => {
                    *guard = None;
                    self.transaction.set(Some(false));
                    if in_tx {
                        Err(Error::TransactionLost(CANCEL_RESET_IN_TRANSACTION.into()))
                    } else {
                        Err(Error::Query(CANCEL_RESET.into()))
                    }
                }
            };
        };
        match result {
            Ok((affected, state)) => {
                if let Some(state) = state {
                    self.learned(Some(state));
                }
                Ok(sink.finish(affected).await)
            }
            Err(e) => {
                let broken = if session_ok(&e) {
                    // An error can end the transaction (`XACT_ABORT ON`,
                    // a deadlock, severity 16 in a trigger) or not.
                    match ask_state(client, false).await {
                        Ok((_, state)) => {
                            self.learned(Some(state));
                            false
                        }
                        Err(asking) => {
                            self.learned(None);
                            !session_ok(&asking)
                        }
                    }
                } else {
                    true
                };
                if !broken {
                    return Err(query_error(&e));
                }
                // The next statement runs on a new session, which has no
                // transaction. It can't be known whether this one ran, so
                // it isn't run again.
                *guard = None;
                self.transaction.set(Some(false));
                if in_tx {
                    Err(Error::transaction_lost_during(&sql, &error_text(&e)))
                } else {
                    Err(query_error(&e))
                }
            }
        }
    }

    fn transaction_open(&self) -> Option<bool> {
        self.transaction.get()
    }

    /// Showplan XML on the user's session (so temporary tables and `USE`
    /// apply): `SET SHOWPLAN_XML ON` compiles without running (estimated
    /// plan); `SET STATISTICS XML ON` runs the statement and adds actual
    /// counts. Each `SET` must be a batch of its own, so the three batches
    /// run while holding the session; the setting is always switched off
    /// again, and if that fails the session is dropped rather than left
    /// returning plans for the next statement.
    async fn plan(&self, sql: &str, analyze: bool) -> Result<Option<Vec<String>>> {
        let sql = translate(sql);
        let setting = if analyze {
            "STATISTICS XML"
        } else {
            "SHOWPLAN_XML"
        };
        let mut guard = self.exec.lock().await;
        if guard.is_none() {
            *guard = Some(self.open_exec().await?);
        }
        let Some(client) = guard.as_mut() else {
            return Err(Error::Closed);
        };
        if let Err(e) = run_batch(client, &format!("SET {setting} ON")).await {
            if !session_ok(&e) {
                *guard = None;
            }
            return Err(query_error(&e));
        }
        let result = showplans(client, &sql).await;
        let reset = if analyze {
            // The statement ran: what it did to the transaction is asked
            // in the batch that switches the setting off.
            switch_off_and_ask(client).await.map(|state| {
                self.learned(Some(state));
            })
        } else {
            run_batch(client, &format!("SET {setting} OFF")).await
        };
        if reset.is_err() || result.as_ref().is_err_and(|e| !session_ok(e)) {
            *guard = None;
        }
        let docs = result.map_err(|e| query_error(&e))?;
        reset.map_err(|e| query_error(&e))?;
        Ok(Some(docs))
    }

    async fn children(&self, parent: &ObjectPath) -> Result<Vec<CatalogEntry>> {
        let parent = parent.clone();
        self.with_meta(async move |c| catalog::children(c, &parent).await)
            .await
    }

    async fn ddl(&self, path: &ObjectPath) -> Result<Option<String>> {
        let path = path.clone();
        self.with_meta(async move |c| catalog::ddl(c, &path).await)
            .await
    }

    fn transport(&self) -> Option<Transport> {
        Some(self.transport)
    }

    fn canceller(&self) -> Option<Canceller> {
        let running = self.running.clone();
        Some(Canceller::from_fn(move || {
            if let Some(stop) = running.lock().ok().and_then(|r| r.clone()) {
                stop.notify_one();
            }
        }))
    }

    async fn close(&self) -> Result<()> {
        if let Some(client) = self.meta.lock().await.take() {
            let _ = client.close().await;
        }
        if let Some(client) = self.exec.lock().await.take() {
            client.close().await.map_err(|e| query_error(&e))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_urls() {
        let p = SqlServerAdapter
            .parse_target(
                "sqlserver://sa:pw@db.local:14330/shop?encrypt=false&TrustServerCertificate=true",
            )
            .expect("parsed");
        assert_eq!(p.values.get(HOST).map(String::as_str), Some("db.local"));
        assert_eq!(p.values.get(PORT).map(String::as_str), Some("14330"));
        assert_eq!(p.values.get(DATABASE).map(String::as_str), Some("shop"));
        assert_eq!(p.values.get(ENCRYPT).map(String::as_str), Some("disable"));
        assert_eq!(p.values.get(TRUST_CERT).map(String::as_str), Some("true"));
        assert!(p.secrets.contains_key(PASSWORD));
        assert!(!p.values.values().any(|v| v == "pw"));
        assert_eq!(
            SqlServerAdapter.describe(&p.values),
            "sa@db.local:14330/shop"
        );
        let p = SqlServerAdapter
            .parse_target("mssql://me@host?database=x&encrypt=strict")
            .expect("parsed");
        assert_eq!(p.values.get(DATABASE).map(String::as_str), Some("x"));
        assert_eq!(p.values.get(ENCRYPT).map(String::as_str), Some("strict"));
        assert!(SqlServerAdapter.parse_target("postgres://u@h").is_none());
    }

    /// Only a read that can't change the transaction skips the question.
    #[test]
    fn plain_reads_are_told_from_the_rest() {
        for sql in [
            "SELECT 1",
            "  -- note\n /* c */ select n from t where s = 'begin tran'",
            "with c as (select 1 as n) select n from c",
            "select [set], [into], \"exec\" from t",
            "select count(*) from t; select 2",
            "select dbo.f(n) from t",
        ] {
            assert!(plain_read(sql), "{sql}");
        }
        for sql in [
            "select 1 begin tran",
            "SELECT 1 COMMIT",
            "select 1 rollback",
            "select 1 save transaction a",
            "select 1 exec p",
            "select 1 execute('begin tran')",
            "select 1 set implicit_transactions on",
            "with c as (select 1 as n) select n into #x from c",
            "select n into t2 from t",
            "with c as (select 1 as n) insert into t select n from c",
            "with c as (select 1 as n) update t set n = 2",
            "with c as (select 1 as n) delete from t",
            "with c as (select 1 as n) merge t using c on 1 = 0 when not matched then insert values (1);",
            "select * from openquery(srv, 'select 1')",
            "select * from OPENROWSET('x', 'y', 'select 1')",
            "(select 1)",
            "begin tran",
            "update t set n = 1",
            "declare @a int select @a",
            "",
        ] {
            assert!(!plain_read(sql), "{sql}");
        }
    }

    #[test]
    fn begin_means_begin_transaction() {
        assert_eq!(translate("BEGIN"), "BEGIN TRANSACTION");
        assert_eq!(translate(" begin work; "), "BEGIN TRANSACTION");
        assert_eq!(translate("START TRANSACTION"), "BEGIN TRANSACTION");
        assert_eq!(translate("begin tran"), "begin tran");
        assert_eq!(
            translate("BEGIN TRY SELECT 1 END TRY"),
            "BEGIN TRY SELECT 1 END TRY"
        );
    }
}
