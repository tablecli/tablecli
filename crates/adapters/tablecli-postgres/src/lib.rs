//! PostgreSQL adapter for tablecli, on `tokio-postgres` with rustls.
//!
//! Statements are prepared first (to learn result column types), then rows are
//! streamed with the extended protocol and decoded from the binary format by
//! [`decode`].
//!
//! A connection whose socket closed (server restart, network drop) is opened
//! again on the next statement; the statement that hit the closed socket
//! fails rather than being retried, since it may have written.

mod catalog;
mod decode;
mod tls;

use std::sync::Arc;

use futures_util::{StreamExt, pin_mut};
use tablecli_core::{
    Adapter, AdapterInfo, Cancel, Canceller, Capabilities, CatalogEntry, Column, ConnectConfig,
    Connection, Dialect, Error, ExecSummary, ObjectPath, OptionKind, OptionSpec, OptionValues,
    ParsedTarget, Result, RowSink, ServerUrl, Value, async_trait, secrecy::SecretString,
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
        let cancel = Arc::new(PgCancel {
            token: std::sync::Mutex::new(client.cancel_token()),
            tls: tls.clone(),
        });
        Ok(Arc::new(PgConnection {
            config: pg,
            tls,
            client: tokio::sync::Mutex::new(Arc::new(client)),
            cancel,
        }))
    }
}

/// Opens a session and spawns its connection task.
async fn open(pg: &tokio_postgres::Config, tls: Option<&TlsConnector>) -> Result<Client> {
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
}

struct PgConnection {
    config: tokio_postgres::Config,
    tls: Option<TlsConnector>,
    /// Replaced when the old one's socket has closed.
    client: tokio::sync::Mutex<Arc<Client>>,
    cancel: Arc<PgCancel>,
}

impl PgConnection {
    /// The live client, reconnecting first if the socket closed.
    async fn client(&self) -> Result<Arc<Client>> {
        let mut guard = self.client.lock().await;
        if guard.is_closed() {
            let client = open(&self.config, self.tls.as_ref()).await?;
            if let Ok(mut token) = self.cancel.token.lock() {
                *token = client.cancel_token();
            }
            *guard = Arc::new(client);
        }
        Ok(guard.clone())
    }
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
    async fn execute(&self, sql: &str, mut sink: RowSink) -> Result<ExecSummary> {
        let client = self.client().await?;
        let stmt = client.prepare(sql).await.map_err(query_error)?;
        if stmt.columns().is_empty() {
            let n = client
                .execute_raw(&stmt, NO_PARAMS)
                .await
                .map_err(query_error)?;
            return Ok(sink.finish((n > 0).then_some(n)).await);
        }
        sink.set_columns(
            stmt.columns()
                .iter()
                .map(|c| Column::new(c.name(), type_name(c.type_())))
                .collect(),
        );
        let width = stmt.columns().len();
        let rows = client
            .query_raw(&stmt, NO_PARAMS)
            .await
            .map_err(query_error)?;
        pin_mut!(rows);
        while let Some(row) = rows.next().await {
            let row = row.map_err(query_error)?;
            let values = (0..width)
                .map(|i| row.try_get::<_, Cell>(i).map(|c| c.0))
                .collect::<std::result::Result<Vec<Value>, _>>()
                .map_err(query_error)?;
            if sink.push(values).await.is_break() {
                // Remaining rows are drained by the driver and discarded; see
                // CHANGELOG (server-side cursors are in the backlog).
                break;
            }
        }
        Ok(sink.finish(None).await)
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
