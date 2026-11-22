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
        let exec = open(&tds).await?;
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

/// `@@ROWCOUNT` of the statement just run, when it touched rows, and
/// whether a transaction is open after it (`@@TRANCOUNT`), in one round
/// trip.
async fn rows_affected(
    client: &mut Tds,
) -> std::result::Result<(Option<u64>, bool), tiberius::error::Error> {
    let row = client
        .simple_query("SELECT CAST(@@ROWCOUNT AS bigint), @@TRANCOUNT")
        .await?
        .into_row()
        .await?;
    let affected = row
        .as_ref()
        .and_then(|r| r.get::<i64, _>(0))
        .and_then(|n| u64::try_from(n).ok())
        .filter(|n| *n > 0);
    let open = row.and_then(|r| r.get::<i32, _>(1)).is_some_and(|n| n > 0);
    Ok((affected, open))
}

/// Whether a transaction is open on the session (`@@TRANCOUNT`): a batch
/// can open, end or keep one whatever its words say (`BEGIN TRY`, nested
/// `BEGIN TRANSACTION`, `ROLLBACK TRANSACTION name`, an error with
/// `XACT_ABORT ON`).
async fn transaction_open(client: &mut Tds) -> std::result::Result<bool, tiberius::error::Error> {
    let row = client
        .simple_query("SELECT @@TRANCOUNT")
        .await?
        .into_row()
        .await?;
    Ok(row.and_then(|r| r.get::<i32, _>(0)).is_some_and(|n| n > 0))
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
            *guard = Some(open(&self.config).await?);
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
        let stop = Arc::new(Notify::new());
        if let Ok(mut running) = self.running.lock() {
            *running = Some(stop.clone());
        }
        let work = async {
            match stream(client, &sql, &mut sink).await {
                Ok(true) => Ok((None, transaction_open(client).await?)),
                Ok(false) => rows_affected(client).await,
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
                    self.transaction.set(transaction_open(client).await.ok());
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
            Ok((affected, open)) => {
                self.transaction.set(Some(open));
                Ok(sink.finish(affected).await)
            }
            Err(e) => {
                let broken = if session_ok(&e) {
                    // An error can end the transaction (`XACT_ABORT ON`,
                    // a deadlock, severity 16 in a trigger) or not.
                    match transaction_open(client).await {
                        Ok(open) => {
                            self.transaction.set(Some(open));
                            false
                        }
                        Err(asking) => {
                            self.transaction.set(None);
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
            *guard = Some(open(&self.config).await?);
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
        let reset = run_batch(client, &format!("SET {setting} OFF")).await;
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
