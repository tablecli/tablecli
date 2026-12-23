//! PostgreSQL adapter for tablecli, on `tokio-postgres` with rustls.
//!
//! Statements are prepared first (to learn result column types), then rows are
//! streamed with the extended protocol and decoded from the binary format by
//! [`decode`]. Columns of a type without a decoder are cast to text by a
//! statement that nests the user's ([`Shape::text_query`]); one that can't
//! be nested runs with the simple query protocol, all in text.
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
//!
//! The server's notices go to the statement running when they come
//! ([`notices`]), as messages in its result.
//!
//! Its dashboard ([`dashboard`]) is written for the server it reaches.

mod catalog;
mod dashboard;
mod decode;
mod notices;
mod tls;

use std::hash::BuildHasher;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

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
use crate::notices::{Notices, PgSink};
use crate::tls::{ChannelBinding, SslMode, TlsConnector, connector};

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
        dashboard: tablecli_core::DashboardSupport::OwnConnection,
        diagram: true,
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
const CHANNEL_BINDING: &str = "channel_binding";

/// URL query options read by [`PostgresAdapter::parse_target`]; any other
/// is named in a note and otherwise ignored.
const URL_PARAMS: &[&str] = &[HOST, USER, PASSWORD, SSLMODE, CHANNEL_BINDING];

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
    OptionSpec::new(
        CHANNEL_BINDING,
        "Channel binding",
        OptionKind::Select(&[
            (
                "prefer",
                "Prefer (bind the login to TLS when the server can)",
            ),
            ("require", "Require (fail unless the login is bound to TLS)"),
            ("disable", "Disable"),
        ]),
    )
    .default("prefer")
    .help("Same meaning as libpq's channel_binding (SCRAM over TLS)"),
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
        put(SSLMODE, url.param(SSLMODE).map(str::to_owned));
        put(
            CHANNEL_BINDING,
            url.param(CHANNEL_BINDING).map(str::to_owned),
        );
        let mut parsed = ParsedTarget {
            values,
            notes: url.ignored_params_note(URL_PARAMS).into_iter().collect(),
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
        let binding: ChannelBinding = config.require(CHANNEL_BINDING)?.parse()?;
        pg.channel_binding(binding.to_driver());
        if binding == ChannelBinding::Require && mode == SslMode::Disable {
            // As libpq: binding is to a TLS session, and there is none.
            return Err(Error::config(
                "channel_binding=require needs TLS, but sslmode is disable",
            ));
        }

        let tls = if mode == SslMode::Disable {
            None
        } else {
            Some(connector(mode)?)
        };
        let notices = Arc::new(Notices::default());
        let client = match open(&pg, tls.as_ref(), &notices).await {
            Err(Error::Connect(msg))
                if binding == ChannelBinding::Require && msg.contains("channel binding") =>
            {
                return Err(Error::Connect(format!(
                    "{msg} (channel_binding=require: the server must take TLS and \
                     authenticate with SCRAM-SHA-256-PLUS)"
                )));
            }
            opened => opened?,
        };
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
            notices,
            fetches: FetchTexts::new(),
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

/// Opens a session and spawns its connection task, which puts the
/// server's notices in `notices`.
async fn open(
    pg: &tokio_postgres::Config,
    tls: Option<&TlsConnector>,
    notices: &Arc<Notices>,
) -> Result<Client> {
    open_within(pg, tls, notices, CONNECT_WAIT).await
}

async fn open_within(
    pg: &tokio_postgres::Config,
    tls: Option<&TlsConnector>,
    notices: &Arc<Notices>,
    wait: std::time::Duration,
) -> Result<Client> {
    let opening = async {
        Ok(match tls {
            None => {
                let (client, connection) = pg.connect(NoTls).await.map_err(connect_error)?;
                notices::drive(connection, notices.clone());
                client
            }
            Some(tls) => {
                let (client, connection) = pg.connect(tls.clone()).await.map_err(connect_error)?;
                notices::drive(connection, notices.clone());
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
    /// The server's notices, for the statement running (follows
    /// reconnects).
    notices: Arc<Notices>,
    /// A new text for every `FETCH` the cursor path prepares.
    fetches: FetchTexts,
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
            let client = open(&self.config, self.tls.as_ref(), &self.notices).await?;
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
        let statement = self.notices.open();
        let mut sink = PgSink::new(sink, &self.notices);
        let result = if sink.limit().is_some() && cursor_candidate(sql) {
            self.execute_with_cursor(&client, sql, &mut sink, zone.as_ref())
                .await
        } else {
            execute_plain(&client, sql, &mut sink, zone.as_ref(), in_tx).await
        };
        let result = match result {
            Ok(rows_affected) => Ok(sink.finish(rows_affected).await),
            Err(e) => {
                sink.fail().await;
                Err(e)
            }
        };
        self.notices.close(statement);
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

    async fn dashboard(&self) -> Result<Option<tablecli_core::dashboard::Dashboard>> {
        let server = dashboard::server(&*self.client().await?).await?;
        Ok(Some(dashboard::pages(&server)))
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

/// The text of each `FETCH` a connection prepares, a new one every time.
///
/// A prepared `FETCH`'s columns are fixed when the server parses it, from
/// the cursor declared then. Straight to Postgres every prepare is a new
/// statement, parsed afresh; but a pooler with protocol-level prepared
/// statements (PgBouncer's `max_prepared_statements`, as on hosted pooled
/// endpoints) shares a server's prepared statements by their text, across
/// its clients: a text it has seen is not parsed again, and describes the
/// earlier cursor's columns. A comment that differs each time (random per
/// connection, so two clients behind one pooler differ too, and counted)
/// makes every text new. A comment rather than a cursor name of its own:
/// since Postgres 16 `pg_stat_statements` tells utility statements apart
/// by their parse tree, which a comment leaves alone, so they stay one
/// entry where a varying cursor name could add one per statement run.
struct FetchTexts {
    token: u64,
    next: AtomicU64,
}

impl FetchTexts {
    fn new() -> Self {
        // `RandomState` is seeded at random, per process and per instance.
        let token = std::collections::hash_map::RandomState::new().hash_one(std::process::id());
        Self {
            token,
            next: AtomicU64::new(0),
        }
    }

    /// `FETCH FORWARD … FROM` the cursor, with a comment not used before.
    fn next(&self) -> String {
        let n = self.next.fetch_add(1, Ordering::Relaxed);
        format!(
            "FETCH FORWARD {FETCH_ROWS} FROM {CURSOR} /* tablecli {:016x}-{n} */",
            self.token
        )
    }
}

/// The first word of `sql`, lower-cased (`(` for a parenthesised query).
fn first_word(sql: &str) -> Option<String> {
    tablecli_core::tokenize(sql, Dialect::Postgres)
        .into_iter()
        .find(|t| {
            !matches!(
                t.kind,
                tablecli_core::TokenKind::Whitespace | tablecli_core::TokenKind::Comment
            )
        })
        .map(|t| sql[t.range].to_ascii_lowercase())
}

/// Statements `DECLARE … CURSOR FOR` accepts, by first keyword (a data-
/// modifying `WITH` is refused by the server and falls back).
fn cursor_candidate(sql: &str) -> bool {
    matches!(
        first_word(sql).as_deref(),
        Some("select" | "with" | "values" | "table")
    )
}

/// `sql` without what follows its last token (a `;`, comments, spaces), so
/// it can be put inside parentheses.
fn statement_body(sql: &str) -> &str {
    use tablecli_core::TokenKind;
    let end = tablecli_core::tokenize(sql, Dialect::Postgres)
        .into_iter()
        .rev()
        .find(|t| {
            !matches!(t.kind, TokenKind::Whitespace | TokenKind::Comment)
                && &sql[t.range.clone()] != ";"
        })
        .map_or(0, |t| t.range.end);
    &sql[..end]
}

/// The columns of a result: what the grid shows (the statement's own names
/// and types), and which of them are read as text because there is no
/// decoder for their type.
struct Shape {
    columns: Vec<Column>,
    types: Vec<tokio_postgres::types::Type>,
    text: Vec<bool>,
}

impl Shape {
    fn of(columns: &[tokio_postgres::Column]) -> Self {
        Self {
            columns: columns
                .iter()
                .map(|c| Column::new(c.name(), type_name(c.type_())))
                .collect(),
            types: columns.iter().map(|c| c.type_().clone()).collect(),
            text: columns
                .iter()
                .map(|c| !decode::decodable(c.type_()))
                .collect(),
        }
    }

    fn needs_text(&self) -> bool {
        self.text.contains(&true)
    }

    /// `sql` changed so the server writes the columns without a decoder as
    /// text (`::text`), the others untouched; `None` for a statement that
    /// can't be put in a `WITH` (`SHOW`, `FETCH`, `EXECUTE`, `CALL`…). A
    /// `WITH` rather than a subquery so that `INSERT … RETURNING` fits too;
    /// it is inlined for a query, so the plan is the statement's own.
    fn text_query(&self, sql: &str) -> Option<String> {
        if !matches!(
            first_word(sql).as_deref(),
            Some(
                "select"
                    | "with"
                    | "values"
                    | "table"
                    | "("
                    | "insert"
                    | "update"
                    | "delete"
                    | "merge"
            )
        ) {
            return None;
        }
        let names: Vec<String> = (1..=self.types.len()).map(|i| format!("\"{i}\"")).collect();
        let select: Vec<String> = self
            .types
            .iter()
            .zip(&names)
            .map(|(ty, name)| {
                if decode::decodable(ty) {
                    format!("tablecli_q.{name}")
                } else {
                    format!("tablecli_q.{name}::{}", decode::text_cast(ty))
                }
            })
            .collect();
        Some(format!(
            "WITH tablecli_q({}) AS (\n{}\n) SELECT {} FROM tablecli_q",
            names.join(", "),
            statement_body(sql),
            select.join(", ")
        ))
    }

    /// A row's values, read from the binary format (text for the columns
    /// cast to it).
    fn values(
        &self,
        row: &tokio_postgres::Row,
        zone: Option<&jiff::tz::TimeZone>,
    ) -> Result<Vec<Value>, tokio_postgres::Error> {
        decode::with_zone(zone, || {
            self.text
                .iter()
                .enumerate()
                .map(|(i, &text)| {
                    row.try_get::<_, Cell>(i).map(
                        |c| {
                            if text { decode::text_form(c.0) } else { c.0 }
                        },
                    )
                })
                .collect()
        })
    }
}

impl PgConnection {
    /// Runs `sql` through a cursor into `sink`; the rows affected, which
    /// a query has none of, are for [`PgSink::finish`].
    async fn execute_with_cursor(
        &self,
        client: &Client,
        sql: &str,
        sink: &mut PgSink<'_>,
        zone: Option<&jiff::tz::TimeZone>,
    ) -> Result<Option<u64>, tokio_postgres::Error> {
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
        // Every statement here but the user's (`DECLARE` plans it, `FETCH`
        // runs it) is the adapter's own: what the server says about it is
        // not the user's (`quietly`).
        let notices = sink.notices();
        // One round trip: open, then declare (a failed DECLARE leaves the
        // transaction aborted, which `undo` clears). If it fails, what was
        // said goes too: the statement runs again below, or the error is
        // the user's anyway. If it works, what was said is about planning
        // the user's statement (the `BEGIN`'s debug lines with it).
        let body = sql.trim_end().trim_end_matches(';');
        let declare = format!("{open}; DECLARE {CURSOR} NO SCROLL CURSOR FOR {body}");
        let before = notices.mark();
        if let Err(e) = client.batch_execute(&declare).await {
            notices.forget_since(before);
            let _ = notices.quietly(client.batch_execute(&undo)).await;
            if e.code() == Some(&SqlState::QUERY_CANCELED) || ends_session(&e) {
                return Err(e);
            }
            // Not something a cursor can hold: run it as usual (which also
            // reports a genuine error in the statement).
            return execute_plain(client, sql, sink, zone, in_tx).await;
        }
        let prepared = notices
            .quietly(async {
                let fetch = client.prepare(&self.fetches.next()).await?;
                let shape = Shape::of(fetch.columns());
                Ok::<_, tokio_postgres::Error>((fetch, shape))
            })
            .await;
        let (fetch, shape) = match prepared {
            Ok(prepared) => prepared,
            Err(e) => {
                let _ = notices.quietly(client.batch_execute(&undo)).await;
                return Err(e);
            }
        };
        // Columns without a decoder: declare the cursor again over the
        // statement with those cast to text. DECLARE only plans, so the
        // statement still runs once.
        let fetch = match shape.text_query(sql) {
            Some(text_query) if shape.needs_text() => {
                let redeclare =
                    format!("CLOSE {CURSOR}; DECLARE {CURSOR} NO SCROLL CURSOR FOR {text_query}");
                // The statement was planned once already: said again.
                let redeclared = notices
                    .quietly(async {
                        client.batch_execute(&redeclare).await?;
                        // Over the other cursor: a text of its own.
                        client.prepare(&self.fetches.next()).await
                    })
                    .await;
                match redeclared {
                    Ok(fetch) => fetch,
                    Err(e) => {
                        let _ = notices.quietly(client.batch_execute(&undo)).await;
                        if e.code() == Some(&SqlState::QUERY_CANCELED) || ends_session(&e) {
                            return Err(e);
                        }
                        return execute_plain(client, sql, sink, zone, in_tx).await;
                    }
                }
            }
            _ => fetch,
        };
        match fetch_all(client, &fetch, &shape, sink, zone).await {
            Ok(()) => {
                notices.quietly(client.batch_execute(&done)).await?;
                Ok(None)
            }
            Err(e) => {
                // Our own transaction is rolled back, as autocommit would
                // have; in the user's, the error aborts it as usual.
                if !in_tx {
                    let _ = notices.quietly(client.batch_execute("ROLLBACK")).await;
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
    fetch: &tokio_postgres::Statement,
    shape: &Shape,
    sink: &mut PgSink<'_>,
    zone: Option<&jiff::tz::TimeZone>,
) -> Result<(), tokio_postgres::Error> {
    sink.set_columns(shape.columns.clone());
    loop {
        let rows = client.query_raw(fetch, NO_PARAMS).await?;
        pin_mut!(rows);
        let mut got = 0;
        while let Some(row) = rows.next().await {
            let row = row?;
            got += 1;
            if sink.push(shape.values(&row, zone)?).await.is_break() {
                // The rest of this batch (at most FETCH_ROWS) is drained by
                // the driver; the server produces nothing more.
                return Ok(());
            }
        }
        if got < FETCH_ROWS {
            return Ok(());
        }
    }
}

/// Prepares `sql` (to learn its columns) and streams every row. Columns
/// without a decoder are cast to text by a changed statement; one that
/// can't be changed runs with the simple query protocol, where every value
/// is text. Returns the rows affected (for [`PgSink::finish`]).
async fn execute_plain(
    client: &Client,
    sql: &str,
    sink: &mut PgSink<'_>,
    zone: Option<&jiff::tz::TimeZone>,
    in_tx: bool,
) -> Result<Option<u64>, tokio_postgres::Error> {
    let stmt = client.prepare(sql).await?;
    if stmt.columns().is_empty() {
        let n = client.execute_raw(&stmt, NO_PARAMS).await?;
        return Ok((n > 0).then_some(n));
    }
    let shape = Shape::of(stmt.columns());
    let stmt = if shape.needs_text() {
        let prepared = match shape.text_query(sql) {
            // The adapter's own statements (the user's was prepared
            // above): nothing they cause is the user's.
            Some(text_query) => {
                sink.notices()
                    .quietly(prepare_guarded(client, &text_query, in_tx))
                    .await?
            }
            None => None,
        };
        match prepared {
            Some(stmt) => stmt,
            None => return execute_simple(client, sql, &shape, sink).await,
        }
    } else {
        stmt
    };
    sink.set_columns(shape.columns.clone());
    let rows = client.query_raw(&stmt, NO_PARAMS).await?;
    pin_mut!(rows);
    while let Some(row) = rows.next().await {
        let row = row?;
        if sink.push(shape.values(&row, zone)?).await.is_break() {
            // Remaining rows are drained by the driver and discarded
            // (queries with a row limit use a cursor instead).
            break;
        }
    }
    Ok(None)
}

/// Prepares the changed statement `sql`; `None` if the server refuses it
/// (a data-modifying `WITH` can't be nested). Inside the user's
/// transaction a savepoint keeps the refusal from aborting it.
async fn prepare_guarded(
    client: &Client,
    sql: &str,
    in_tx: bool,
) -> Result<Option<tokio_postgres::Statement>, tokio_postgres::Error> {
    if in_tx {
        client.batch_execute(&format!("SAVEPOINT {CURSOR}")).await?;
    }
    let prepared = match client.prepare(sql).await {
        Err(e) if e.code() == Some(&SqlState::QUERY_CANCELED) || ends_session(&e) => {
            return Err(e);
        }
        other => other.ok(),
    };
    if in_tx {
        let end = if prepared.is_some() {
            format!("RELEASE SAVEPOINT {CURSOR}")
        } else {
            format!("ROLLBACK TO SAVEPOINT {CURSOR}; RELEASE SAVEPOINT {CURSOR}")
        };
        client.batch_execute(&end).await?;
    }
    Ok(prepared)
}

/// Runs `sql` with the simple query protocol, which returns every value as
/// text, read by the types `shape` learned when it was prepared.
async fn execute_simple(
    client: &Client,
    sql: &str,
    shape: &Shape,
    sink: &mut PgSink<'_>,
) -> Result<Option<u64>, tokio_postgres::Error> {
    sink.set_columns(shape.columns.clone());
    let messages = client.simple_query_raw(sql).await?;
    pin_mut!(messages);
    while let Some(message) = messages.next().await {
        let tokio_postgres::SimpleQueryMessage::Row(row) = message? else {
            continue;
        };
        let values = shape
            .types
            .iter()
            .enumerate()
            .map(|(i, ty)| decode::from_text(ty, row.get(i)))
            .collect();
        if sink.push(values).await.is_break() {
            // The rest is drained by the driver and discarded.
            break;
        }
    }
    Ok(None)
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
        Some(db) => format!("{}: {}", db.severity(), notices::text(db)),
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
        let notices = Arc::default();
        let opening = open_within(&pg, None, &notices, wait);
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

    /// A hosted service's URL: `channel_binding` is read, not dropped.
    #[test]
    fn reads_channel_binding_from_urls() {
        for value in ["disable", "prefer", "require"] {
            let url = format!("postgres://u:pw@h/db?sslmode=require&channel_binding={value}");
            let p = PostgresAdapter.parse_target(&url).expect("parsed");
            assert_eq!(
                p.values.get(CHANNEL_BINDING).map(String::as_str),
                Some(value)
            );
            assert!(p.notes.is_empty(), "{:?}", p.notes);
            let config = ConnectConfig::new(OPTIONS, p.values, p.secrets).expect("valid");
            let binding: ChannelBinding = config
                .require(CHANNEL_BINDING)
                .expect("defaulted")
                .parse()
                .expect("valid");
            assert_eq!(
                binding.to_driver(),
                match value {
                    "disable" => tokio_postgres::config::ChannelBinding::Disable,
                    "prefer" => tokio_postgres::config::ChannelBinding::Prefer,
                    _ => tokio_postgres::config::ChannelBinding::Require,
                }
            );
        }
        // Absent: libpq's default.
        let p = PostgresAdapter
            .parse_target("postgres://u@h/db")
            .expect("parsed");
        assert!(!p.values.contains_key(CHANNEL_BINDING));
        let config = ConnectConfig::new(OPTIONS, p.values, p.secrets).expect("valid");
        assert_eq!(config.get(CHANNEL_BINDING), Some("prefer"));
    }

    #[test]
    fn an_unknown_channel_binding_is_a_config_error() {
        let p = PostgresAdapter
            .parse_target("postgres://u@h/db?channel_binding=always")
            .expect("parsed");
        let err = ConnectConfig::new(OPTIONS, p.values, p.secrets).expect_err("rejected");
        assert!(matches!(err, Error::Config(_)), "{err:?}");
        assert!(err.to_string().contains("Channel binding"), "{err}");
        let err = "always".parse::<ChannelBinding>().expect_err("rejected");
        assert!(
            err.to_string().contains("channel_binding `always`"),
            "{err}"
        );
    }

    /// Options tablecli doesn't understand are named, by key only and
    /// once each; the ones it reads (`host`, `user`, `password`,
    /// `sslmode`, `channel_binding`) are not.
    #[test]
    fn names_ignored_url_options_without_their_values() {
        let p = PostgresAdapter
            .parse_target(
                "postgres://h/db?user=u&password=pw-in-query&sslmode=require\
                 &channel_binding=require&options=-c%20search_path%3Dhidden\
                 &target_session_attrs=read-write&options=again&host=h2",
            )
            .expect("parsed");
        assert_eq!(
            p.notes,
            ["URL options ignored: options, target_session_attrs"]
        );
        for note in &p.notes {
            for value in ["pw-in-query", "hidden", "read-write", "again"] {
                assert!(!note.contains(value), "{note}");
            }
        }
        let p = PostgresAdapter
            .parse_target("postgres://u:pw@h/db?sslmode=require")
            .expect("parsed");
        assert!(p.notes.is_empty());
    }

    #[test]
    fn describes_without_password() {
        let p = PostgresAdapter
            .parse_target("postgres://bob:pw@h/db")
            .expect("parsed");
        assert_eq!(PostgresAdapter.describe(&p.values), "bob@h:5432/db");
    }
}
