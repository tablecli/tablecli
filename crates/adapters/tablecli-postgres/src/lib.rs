//! PostgreSQL adapter for tablecli, on `tokio-postgres` with rustls.
//!
//! Statements are prepared first (to learn result column types), then rows are
//! streamed with the extended protocol and decoded from the binary format by
//! [`decode`].
//!
//! A row-returning query with a row limit (the grid's) reads through a
//! server-side cursor (`DECLARE … CURSOR`, `FETCH n`), so the server stops
//! producing rows at the limit instead of sending the whole result for the
//! driver to discard. Outside a transaction the cursor gets its own
//! `BEGIN … COMMIT`; inside the user's, a savepoint lets a statement that
//! can't be a cursor (`WITH … DELETE … RETURNING`) fall back to the plain
//! path without aborting it. See ADR 0013.
//!
//! A connection whose socket closed (server restart, network drop) is opened
//! again on the next statement; the statement that hit the closed socket
//! fails rather than being retried, since it may have written. If a
//! transaction was open on the closed session, it is gone: the statement
//! that finds out fails with [`Error::TransactionLost`] (and is not run),
//! and only the one after runs on a new session.

mod catalog;
mod decode;
mod tls;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use futures_util::{StreamExt, pin_mut};
use tablecli_core::{
    Adapter, AdapterInfo, Cancel, Canceller, Capabilities, CatalogEntry, Column, ConnectConfig,
    Connection, Dialect, Encryption, Error, ExecSummary, ObjectPath, OptionKind, OptionSpec,
    OptionValues, ParsedTarget, Result, RowSink, ServerUrl, Transport, Value, async_trait,
    secrecy::SecretString,
};
use tokio_postgres::error::SqlState;
use tokio_postgres::types::ToSql;
use tokio_postgres::{CancelToken, Client, NoTls};

use crate::decode::Cell;
use crate::tls::{SslMode, TlsConnector, connector};

/// The PostgreSQL adapter.
#[derive(Debug, Clone, Copy, Default)]
pub struct PostgresAdapter;

static INFO: AdapterInfo = AdapterInfo {
    id: "postgres",
    name: "PostgreSQL",
    dialect: Dialect::Postgres,
    capabilities: Capabilities {
        cancel: true,
        ddl: true,
        transactions: true,
    },
    url_schemes: &["postgres", "postgresql"],
    file_extensions: &[],
};

const HOST: &str = "host";
const PORT: &str = "port";
const DATABASE: &str = "database";
const USER: &str = "user";
const PASSWORD: &str = "password";
const SSLMODE: &str = "sslmode";

static OPTIONS: &[OptionSpec] = &[
    OptionSpec::new(HOST, "Host", OptionKind::Text)
        .default("localhost")
        .placeholder("localhost")
        .help("Host name, IP address, or Unix socket directory"),
    OptionSpec::new(PORT, "Port", OptionKind::Port).default("5432"),
    OptionSpec::new(DATABASE, "Database", OptionKind::Text)
        .default("postgres")
        .placeholder("postgres"),
    OptionSpec::new(USER, "User", OptionKind::Text)
        .required()
        .placeholder("postgres"),
    OptionSpec::new(PASSWORD, "Password", OptionKind::Secret),
    OptionSpec::new(
        SSLMODE,
        "SSL mode",
        OptionKind::Select(&[
            ("disable", "Disable"),
            ("prefer", "Prefer (encrypt if possible, no verification)"),
            ("require", "Require (encrypt, no verification)"),
            (
                "verify-full",
                "Verify full (encrypt, verify certificate and host)",
            ),
        ]),
    )
    .default("prefer")
    .help("Same meaning as libpq's sslmode"),
];

#[async_trait]
impl Adapter for PostgresAdapter {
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
        put(
            HOST,
            url.host
                .clone()
                .or_else(|| url.param("host").map(str::to_owned)),
        );
        put(PORT, url.port.map(|p| p.to_string()));
        put(DATABASE, url.database.clone());
        put(
            USER,
            url.user
                .clone()
                .or_else(|| url.param("user").map(str::to_owned)),
        );
        put(SSLMODE, url.param("sslmode").map(str::to_owned));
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
            get(USER, "?"),
            get(HOST, "localhost"),
            get(PORT, "5432"),
            get(DATABASE, "postgres")
        )
    }

    async fn connect(&self, config: ConnectConfig) -> Result<Arc<dyn Connection>> {
        let mut pg = tokio_postgres::Config::new();
        pg.host(config.require(HOST)?)
            .port(config.parse::<u16>(PORT)?.unwrap_or(5432))
            .dbname(config.require(DATABASE)?)
            .user(config.require(USER)?)
            .application_name("tablecli")
            .connect_timeout(std::time::Duration::from_secs(10));
        if let Some(pw) = config.secret_str(PASSWORD) {
            pg.password(pw);
        }
        if config.flag(tablecli_core::READ_ONLY_OPTION) {
            // Every transaction of the session starts read-only.
            pg.options("-c default_transaction_read_only=on");
        }
        let mode: SslMode = config.require(SSLMODE)?.parse()?;
        pg.ssl_mode(mode.to_driver());

        let tls = if mode == SslMode::Disable {
            None
        } else {
            Some(connector(mode)?)
        };
        let client = open(&pg, tls.as_ref()).await?;
        let zone = session_zone(&client).await;
        let transport = transport(mode, &client).await;
        let cancel = Arc::new(PgCancel {
            token: std::sync::Mutex::new(client.cancel_token()),
            tls: tls.clone(),
        });
        Ok(Arc::new(PgConnection {
            config: pg,
            tls,
            client: tokio::sync::Mutex::new(Arc::new(client)),
            cancel,
            in_transaction: AtomicBool::new(false),
            lost: AtomicBool::new(false),
            zone: std::sync::Mutex::new(zone),
            transport,
        }))
    }
}

/// How the session is protected. With `prefer`, the server says whether it
/// took TLS (`pg_stat_ssl`, readable by every user since Postgres 9.5);
/// `None` if it can't tell.
async fn transport(mode: SslMode, client: &Client) -> Option<Transport> {
    const FIX: &str = "SSL mode: Verify full (sslmode=verify-full)";
    let encryption = match mode {
        SslMode::Disable => Encryption::None,
        SslMode::Require => Encryption::Unverified,
        SslMode::VerifyFull => Encryption::Verified,
        SslMode::Prefer => {
            let rows = client
                .simple_query("SELECT ssl FROM pg_stat_ssl WHERE pid = pg_backend_pid()")
                .await
                .ok()?;
            let ssl = rows.iter().find_map(|m| match m {
                tokio_postgres::SimpleQueryMessage::Row(r) => r.get(0).map(|v| v == "t"),
                _ => None,
            })?;
            if ssl {
                Encryption::Unverified
            } else {
                Encryption::None
            }
        }
    };
    Some(Transport {
        encryption,
        fix: FIX,
    })
}

/// How long opening a session may take in all. The driver's own limit
/// (`connect_timeout`) ends with the TCP connection; after it a peer that
/// never completes the handshake would be waited for for ever. That is a
/// port that is open but isn't Postgres', a forwarder with nothing behind
/// it, or the connection itself: one to a local port nothing listens on
/// can be given that very port as its own, TCP then connects it to
/// itself, and the driver reads its own greeting as the start of a very
/// long answer.
const CONNECT_WAIT: std::time::Duration = std::time::Duration::from_secs(30);

/// Opens a session and spawns its connection task.
async fn open(pg: &tokio_postgres::Config, tls: Option<&TlsConnector>) -> Result<Client> {
    open_within(pg, tls, CONNECT_WAIT).await
}

async fn open_within(
    pg: &tokio_postgres::Config,
    tls: Option<&TlsConnector>,
    wait: std::time::Duration,
) -> Result<Client> {
    let opening = async {
        Ok(match tls {
            None => {
                let (client, connection) = pg.connect(NoTls).await.map_err(connect_error)?;
                tokio::spawn(connection);
                client
            }
            Some(tls) => {
                let (client, connection) = pg.connect(tls.clone()).await.map_err(connect_error)?;
                tokio::spawn(connection);
                client
            }
        })
    };
    match tokio::time::timeout(wait, opening).await {
        Ok(opened) => opened,
        Err(_) => {
            let host = match pg.get_hosts().first() {
                Some(tokio_postgres::config::Host::Tcp(name)) => name.clone(),
                #[cfg(unix)]
                Some(tokio_postgres::config::Host::Unix(path)) => path.display().to_string(),
                None => String::new(),
            };
            let port = pg.get_ports().first().copied().unwrap_or(5432);
            Err(Error::Connect(format!(
                "{host}:{port}: no answer within {} seconds",
                wait.as_secs()
            )))
        }
    }
}

struct PgConnection {
    config: tokio_postgres::Config,
    tls: Option<TlsConnector>,
    /// Replaced when the old one's socket has closed.
    client: tokio::sync::Mutex<Arc<Client>>,
    cancel: Arc<PgCancel>,
    /// A transaction is open on the session, from the `BEGIN`/`COMMIT`
    /// statements run on it (decides how a cursor is wrapped, and whether a
    /// closed session lost one).
    in_transaction: AtomicBool,
    /// A catalog load replaced a session that had a transaction open; the
    /// next statement fails saying so instead of running.
    lost: AtomicBool,
    /// The session's `TimeZone`, for showing `timestamptz` (`None`: UTC).
    zone: std::sync::Mutex<Option<jiff::tz::TimeZone>>,
    /// Learned when connecting; a reconnect uses the same settings.
    transport: Option<Transport>,
}

/// The session's time zone (`SHOW TimeZone`); `None` for UTC or one the
/// system doesn't know.
async fn session_zone(client: &Client) -> Option<jiff::tz::TimeZone> {
    let rows = client.simple_query("SHOW TimeZone").await.ok()?;
    let name = rows.iter().find_map(|m| match m {
        tokio_postgres::SimpleQueryMessage::Row(r) => r.get(0).map(str::to_owned),
        _ => None,
    })?;
    decode::zone_named(&name)
}

/// Whether `sql` may change the session's time zone (`SET TIME ZONE`,
/// `SET timezone`, `RESET`, or the end of a transaction that did).
fn may_change_zone(sql: &str) -> bool {
    let lower = sql.trim_start().to_ascii_lowercase();
    lower.starts_with("reset")
        || (lower.starts_with("set") && (lower.contains("time zone") || lower.contains("timezone")))
        || tablecli_core::transaction_effect(sql) == Some(false)
}

impl PgConnection {
    fn zone(&self) -> Option<jiff::tz::TimeZone> {
        self.zone
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// The live client, reconnecting first if the socket closed.
    async fn client(&self) -> Result<Arc<Client>> {
        let mut guard = self.client.lock().await;
        if guard.is_closed() {
            // A new session has no transaction, and the default zone. A
            // transaction the old one had is reported by the next statement.
            if self.in_transaction.swap(false, Ordering::SeqCst) {
                self.lost.store(true, Ordering::SeqCst);
            }
            let client = open(&self.config, self.tls.as_ref()).await?;
            if let Ok(mut token) = self.cancel.token.lock() {
                *token = client.cancel_token();
            }
            let zone = session_zone(&client).await;
            *self
                .zone
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = zone;
            *guard = Arc::new(client);
        }
        Ok(guard.clone())
    }

    /// Whether the session closed with a transaction open, found now (the
    /// socket closed while idle) or by a catalog load that reconnected.
    /// Either way the transaction is no longer tracked as open.
    async fn transaction_lost(&self) -> bool {
        let guard = self.client.lock().await;
        self.lost.swap(false, Ordering::SeqCst)
            || (guard.is_closed() && self.in_transaction.swap(false, Ordering::SeqCst))
    }
}

/// The statement found the session closed with a transaction open.
const LOST_BEFORE: &str = "the session was lost (closed by the server or the network) and the \
     open transaction was rolled back: nothing of it was committed. This statement was not run; \
     the next one runs on a new session";

/// The session ended while `sql` ran inside a transaction (`why`: the
/// driver's or server's error).
fn lost_during(sql: &str, why: &str) -> String {
    let first = sql
        .trim_start()
        .split(|c: char| !c.is_ascii_alphabetic())
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    if matches!(first.as_str(), "commit" | "end") {
        format!(
            "the session was lost during the commit ({why}): whether the transaction was \
             committed is not known. The next statement runs on a new session"
        )
    } else {
        format!(
            "the session was lost during this statement ({why}) and the open transaction was \
             rolled back: nothing of it was committed. The next statement runs on a new session"
        )
    }
}

/// Whether an error ends the session: the driver found the connection
/// closed, or the server sent a fatal error (`pg_terminate_backend`, an
/// idle-in-transaction timeout, a shutdown) and closes it next.
fn ends_session(e: &tokio_postgres::Error) -> bool {
    use tokio_postgres::error::Severity;
    e.is_closed()
        || e.as_db_error()
            .and_then(tokio_postgres::error::DbError::parsed_severity)
            .is_some_and(|s| matches!(s, Severity::Fatal | Severity::Panic))
}

struct PgCancel {
    /// Follows reconnects.
    token: std::sync::Mutex<CancelToken>,
    tls: Option<TlsConnector>,
}

#[async_trait]
impl Cancel for PgCancel {
    async fn cancel(&self) -> Result<()> {
        let token = self
            .token
            .lock()
            .map_err(|_| Error::query("cancel token unavailable"))?
            .clone();
        let res = match &self.tls {
            Some(tls) => token.cancel_query(tls.clone()).await,
            None => token.cancel_query(NoTls).await,
        };
        res.map_err(Error::query)
    }
}

/// Lets the shared `Arc<PgCancel>` be wrapped in a [`Canceller`].
struct SharedCancel(Arc<PgCancel>);

#[async_trait]
impl Cancel for SharedCancel {
    async fn cancel(&self) -> Result<()> {
        self.0.cancel().await
    }
}

const NO_PARAMS: [&(dyn ToSql + Sync); 0] = [];

#[async_trait]
impl Connection for PgConnection {
    async fn execute(&self, sql: &str, sink: RowSink) -> Result<ExecSummary> {
        // Nothing runs on a new session before the loss of the old one's
        // transaction has been reported.
        if self.transaction_lost().await {
            return Err(Error::TransactionLost(LOST_BEFORE.to_owned()));
        }
        let client = self.client().await?;
        let zone = self.zone();
        let in_tx = self.in_transaction.load(Ordering::SeqCst);
        let result = if sink.limit().is_some() && cursor_candidate(sql) {
            self.execute_with_cursor(&client, sql, sink, zone.as_ref())
                .await
        } else {
            execute_plain(&client, sql, sink, zone.as_ref()).await
        };
        let result = match result {
            Err(e) if in_tx && (ends_session(&e) || client.is_closed()) => {
                self.in_transaction.store(false, Ordering::SeqCst);
                return Err(Error::TransactionLost(lost_during(sql, &pg_message(&e))));
            }
            other => other.map_err(query_error),
        };
        if result.is_ok()
            && let Some(open) = tablecli_core::transaction_effect(sql)
        {
            self.in_transaction.store(open, Ordering::SeqCst);
        }
        if may_change_zone(sql) {
            let zone = session_zone(&client).await;
            *self
                .zone
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = zone;
        }
        result
    }

    async fn children(&self, parent: &ObjectPath) -> Result<Vec<CatalogEntry>> {
        catalog::children(&*self.client().await?, parent).await
    }

    async fn ddl(&self, path: &ObjectPath) -> Result<Option<String>> {
        catalog::ddl(&*self.client().await?, path).await
    }

    fn canceller(&self) -> Option<Canceller> {
        Some(Canceller::new(SharedCancel(self.cancel.clone())))
    }

    fn transport(&self) -> Option<Transport> {
        self.transport
    }
}

/// Rows per `FETCH`: small enough that the first rows show at once and
/// little is read past the limit, large enough to keep round trips few.
const FETCH_ROWS: usize = 1000;

/// The cursor's (and savepoint's) name; one statement runs at a time on a
/// session, so one name is enough.
const CURSOR: &str = "tablecli_cursor";

/// Statements `DECLARE … CURSOR FOR` accepts, by first keyword (a data-
/// modifying `WITH` is refused by the server and falls back).
fn cursor_candidate(sql: &str) -> bool {
    let first = tablecli_core::tokenize(sql, Dialect::Postgres)
        .into_iter()
        .find(|t| {
            !matches!(
                t.kind,
                tablecli_core::TokenKind::Whitespace | tablecli_core::TokenKind::Comment
            )
        })
        .map(|t| sql[t.range].to_ascii_lowercase());
    matches!(
        first.as_deref(),
        Some("select" | "with" | "values" | "table")
    )
}

impl PgConnection {
    async fn execute_with_cursor(
        &self,
        client: &Client,
        sql: &str,
        sink: RowSink,
        zone: Option<&jiff::tz::TimeZone>,
    ) -> Result<ExecSummary, tokio_postgres::Error> {
        let in_tx = self.in_transaction.load(Ordering::SeqCst);
        let (open, undo, done) = if in_tx {
            (
                format!("SAVEPOINT {CURSOR}"),
                format!("ROLLBACK TO SAVEPOINT {CURSOR}; RELEASE SAVEPOINT {CURSOR}"),
                format!("CLOSE {CURSOR}; RELEASE SAVEPOINT {CURSOR}"),
            )
        } else {
            (
                "BEGIN".to_owned(),
                "ROLLBACK".to_owned(),
                format!("CLOSE {CURSOR}; COMMIT"),
            )
        };
        // One round trip: open, then declare (a failed DECLARE leaves the
        // transaction aborted, which `undo` clears).
        let body = sql.trim_end().trim_end_matches(';');
        let declare = format!("{open}; DECLARE {CURSOR} NO SCROLL CURSOR FOR {body}");
        if let Err(e) = client.batch_execute(&declare).await {
            let _ = client.batch_execute(&undo).await;
            if e.code() == Some(&SqlState::QUERY_CANCELED) || ends_session(&e) {
                return Err(e);
            }
            // Not something a cursor can hold: run it as usual (which also
            // reports a genuine error in the statement).
            return execute_plain(client, sql, sink, zone).await;
        }
        match fetch_all(client, sink, zone).await {
            Ok(summary) => {
                client.batch_execute(&done).await?;
                Ok(summary)
            }
            Err(e) => {
                // Our own transaction is rolled back, as autocommit would
                // have; in the user's, the error aborts it as usual.
                if !in_tx {
                    let _ = client.batch_execute("ROLLBACK").await;
                }
                Err(e)
            }
        }
    }
}

/// Reads the open cursor `FETCH_ROWS` at a time until it's exhausted or the
/// sink is full.
async fn fetch_all(
    client: &Client,
    mut sink: RowSink,
    zone: Option<&jiff::tz::TimeZone>,
) -> Result<ExecSummary, tokio_postgres::Error> {
    let fetch = client
        .prepare(&format!("FETCH FORWARD {FETCH_ROWS} FROM {CURSOR}"))
        .await?;
    sink.set_columns(
        fetch
            .columns()
            .iter()
            .map(|c| Column::new(c.name(), type_name(c.type_())))
            .collect(),
    );
    let width = fetch.columns().len();
    loop {
        let rows = client.query_raw(&fetch, NO_PARAMS).await?;
        pin_mut!(rows);
        let mut got = 0;
        while let Some(row) = rows.next().await {
            let row = row?;
            got += 1;
            let values = decode::with_zone(zone, || {
                (0..width)
                    .map(|i| row.try_get::<_, Cell>(i).map(|c| c.0))
                    .collect::<std::result::Result<Vec<Value>, _>>()
            })?;
            if sink.push(values).await.is_break() {
                // The rest of this batch (at most FETCH_ROWS) is drained by
                // the driver; the server produces nothing more.
                return Ok(sink.finish(None).await);
            }
        }
        if got < FETCH_ROWS {
            return Ok(sink.finish(None).await);
        }
    }
}

/// Prepares `sql` (to learn its columns) and streams every row.
async fn execute_plain(
    client: &Client,
    sql: &str,
    mut sink: RowSink,
    zone: Option<&jiff::tz::TimeZone>,
) -> Result<ExecSummary, tokio_postgres::Error> {
    let stmt = client.prepare(sql).await?;
    if stmt.columns().is_empty() {
        let n = client.execute_raw(&stmt, NO_PARAMS).await?;
        return Ok(sink.finish((n > 0).then_some(n)).await);
    }
    sink.set_columns(
        stmt.columns()
            .iter()
            .map(|c| Column::new(c.name(), type_name(c.type_())))
            .collect(),
    );
    let width = stmt.columns().len();
    let rows = client.query_raw(&stmt, NO_PARAMS).await?;
    pin_mut!(rows);
    while let Some(row) = rows.next().await {
        let row = row?;
        let values = decode::with_zone(zone, || {
            (0..width)
                .map(|i| row.try_get::<_, Cell>(i).map(|c| c.0))
                .collect::<std::result::Result<Vec<Value>, _>>()
        })?;
        if sink.push(values).await.is_break() {
            // Remaining rows are drained by the driver and discarded
            // (queries with a row limit use a cursor instead).
            break;
        }
    }
    Ok(sink.finish(None).await)
}

/// Display name for a column type: `text[]` rather than the internal `_text`.
fn type_name(ty: &tokio_postgres::types::Type) -> String {
    match ty.kind() {
        tokio_postgres::types::Kind::Array(elem) => format!("{}[]", elem.name()),
        _ => ty.name().to_owned(),
    }
}

fn connect_error(e: tokio_postgres::Error) -> Error {
    Error::Connect(pg_message(&e))
}

pub(crate) fn query_error(e: tokio_postgres::Error) -> Error {
    if e.code() == Some(&SqlState::QUERY_CANCELED) {
        return Error::Cancelled;
    }
    Error::Query(pg_message(&e))
}

/// The server's message (with detail and hint) rather than tokio-postgres'
/// generic "db error" wrapper.
fn pg_message(e: &tokio_postgres::Error) -> String {
    match e.as_db_error() {
        Some(db) => {
            let mut msg = format!("{}: {}", db.severity(), db.message());
            if let Some(detail) = db.detail() {
                msg.push_str(&format!("\nDETAIL: {detail}"));
            }
            if let Some(hint) = db.hint() {
                msg.push_str(&format!("\nHINT: {hint}"));
            }
            msg
        }
        None => {
            // Include the source chain: "error connecting to server: Connection refused".
            let mut msg = e.to_string();
            let mut source = std::error::Error::source(e);
            while let Some(s) = source {
                msg.push_str(&format!(": {s}"));
                source = s.source();
            }
            msg
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A peer that sends back what it is sent (what a connection to
    /// itself is) is given up on, and the error says where and after how
    /// long. The driver takes its own greeting for the start of an answer
    /// and would wait for the rest.
    #[tokio::test]
    async fn a_peer_that_only_echoes_is_not_waited_for_for_ever() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("bind");
        let port = listener.local_addr().expect("address").port();
        let echo = tokio::spawn(async move {
            while let Ok((mut peer, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0; 1024];
                    while let Ok(n) = peer.read(&mut buf).await {
                        if n == 0 || peer.write_all(&buf[..n]).await.is_err() {
                            break;
                        }
                    }
                });
            }
        });
        let mut pg = tokio_postgres::Config::new();
        pg.host("127.0.0.1")
            .port(port)
            .user("someone")
            .dbname("app")
            .ssl_mode(tokio_postgres::config::SslMode::Disable);
        let started = std::time::Instant::now();
        let wait = std::time::Duration::from_millis(300);
        let opening = open_within(&pg, None, wait);
        let limit = std::time::Duration::from_secs(20);
        let err = match tokio::time::timeout(limit, opening).await {
            Err(_) => panic!("waited for an echo"),
            Ok(Ok(_)) => panic!("connected to an echo"),
            Ok(Err(e)) => e,
        };
        assert!(started.elapsed() < std::time::Duration::from_secs(10));
        let expected = format!("127.0.0.1:{port}: no answer within ");
        assert!(err.to_string().contains(&expected), "{err}");
        echo.abort();
    }

    #[test]
    fn parses_urls_and_keeps_password_secret() {
        let p = PostgresAdapter
            .parse_target("postgresql://alice:s3cret@db.local:6543/app?sslmode=require")
            .expect("parsed");
        assert_eq!(p.values.get(HOST).map(String::as_str), Some("db.local"));
        assert_eq!(p.values.get(PORT).map(String::as_str), Some("6543"));
        assert_eq!(p.values.get(DATABASE).map(String::as_str), Some("app"));
        assert_eq!(p.values.get(USER).map(String::as_str), Some("alice"));
        assert_eq!(p.values.get(SSLMODE).map(String::as_str), Some("require"));
        assert!(!p.values.values().any(|v| v.contains("s3cret")));
        assert!(p.secrets.contains_key(PASSWORD));
        assert!(PostgresAdapter.parse_target("mysql://x").is_none());
        assert!(PostgresAdapter.parse_target("app.db").is_none());
    }

    #[test]
    fn describes_without_password() {
        let p = PostgresAdapter
            .parse_target("postgres://bob:pw@h/db")
            .expect("parsed");
        assert_eq!(PostgresAdapter.describe(&p.values), "bob@h:5432/db");
    }
}
