//! The adapter contract every database implements.
//!
//! An [`Adapter`] is a stateless, `'static` description of a database type
//! (metadata, options, how to connect). [`Adapter::connect`] yields a
//! [`Connection`], which executes statements and serves the catalog.
//!
//! Blocking drivers should implement [`crate::BlockingConnection`] instead of
//! [`Connection`] and wrap it with [`crate::spawn_blocking_connection`].

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use async_trait::async_trait;

use crate::catalog::{CatalogEntry, ObjectPath};
use crate::dialect::Dialect;
use crate::error::Result;
use crate::options::{ConnectConfig, OptionSpec, OptionValues};
use crate::sink::{ExecSummary, RowSink};

/// Optional features an adapter supports. The UI enables actions based on these
/// flags instead of probing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Capabilities {
    /// Running statements can be cancelled ([`Connection::canceller`]).
    pub cancel: bool,
    /// [`Connection::ddl`] returns definitions.
    pub ddl: bool,
    /// Statements run on one session that understands `BEGIN`, `COMMIT`
    /// and `ROLLBACK`, so the app can offer a manual-commit mode.
    pub transactions: bool,
    /// Whether [`Connection::dashboard`] has pages, and on which connection
    /// they run.
    pub dashboard: crate::dashboard::DashboardSupport,
    /// The catalog's tables have keys that [`crate::structure::table_info`]
    /// reads (primary keys, and foreign keys where the database has them),
    /// so the app offers an entity-relationship diagram of them
    /// ([`crate::erd`]). Off for sources whose objects aren't tables in
    /// that sense (key-value stores, data files).
    pub diagram: bool,
}

/// Static metadata about an adapter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AdapterInfo {
    /// Stable identifier used in profiles and on the command line (`sqlite`).
    pub id: &'static str,
    /// Human name (`SQLite`).
    pub name: &'static str,
    /// SQL dialect, for quoting and statement splitting.
    pub dialect: Dialect,
    /// Supported optional features.
    pub capabilities: Capabilities,
    /// URL schemes this adapter accepts (`postgres`, `postgresql`).
    pub url_schemes: &'static [&'static str],
    /// File extensions that identify this adapter's files (`db`, `sqlite`).
    pub file_extensions: &'static [&'static str],
}

/// A database type. Implementations are zero-sized and registered statically.
#[async_trait]
pub trait Adapter: Send + Sync + 'static {
    /// Static metadata.
    fn info(&self) -> &'static AdapterInfo;

    /// Connection options (drives forms, validation and secret routing).
    fn options(&self) -> &'static [OptionSpec];

    /// Parses a command-line target (URL or file path) into option values plus
    /// secrets found in it (e.g. a password in a URL). `None` when the target is
    /// not for this adapter.
    fn parse_target(&self, _target: &str) -> Option<ParsedTarget> {
        None
    }

    /// Short human description of a connection, e.g. `app@db.example:5432` or
    /// a file name. Must not include secrets.
    fn describe(&self, values: &OptionValues) -> String {
        self.options()
            .iter()
            .find(|o| o.required && !o.is_secret())
            .and_then(|o| values.get(o.key))
            .cloned()
            .unwrap_or_else(|| self.info().name.to_owned())
    }

    /// SQL that previews rows of the relation at `path`.
    fn preview_sql(&self, path: &ObjectPath, limit: u64) -> Option<String> {
        self.info().dialect.preview_sql(path, limit)
    }

    /// Opens a connection.
    async fn connect(&self, config: ConnectConfig) -> Result<Arc<dyn Connection>>;
}

impl fmt::Debug for dyn Adapter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Adapter").field(&self.info().id).finish()
    }
}

/// Result of [`Adapter::parse_target`].
#[derive(Debug, Default)]
pub struct ParsedTarget {
    /// Non-secret option values.
    pub values: OptionValues,
    /// Secret values found in the target (e.g. a URL password).
    pub secrets: std::collections::BTreeMap<String, secrecy::SecretString>,
    /// What the user should know about the target, shown once when it is
    /// opened (a startup message in the interface, standard error in a
    /// headless run): e.g. URL options the adapter ignores
    /// ([`crate::ServerUrl::ignored_params_note`]). Never secrets.
    pub notes: Vec<String>,
}

/// An open connection. Methods take `&self` so the UI can share it (`Arc`)
/// between the query runner and catalog loading.
#[async_trait]
pub trait Connection: Send + Sync {
    /// Executes one statement, streaming any result set into `sink`. Must end by
    /// returning `sink.finish(..)`, and must stop fetching when a push returns
    /// [`std::ops::ControlFlow::Break`].
    async fn execute(&self, sql: &str, sink: RowSink) -> Result<ExecSummary>;

    /// Children of the catalog node at `parent` (the root for an empty path).
    async fn children(&self, parent: &ObjectPath) -> Result<Vec<CatalogEntry>>;

    /// DDL / definition of the object at `path`, when available.
    async fn ddl(&self, _path: &ObjectPath) -> Result<Option<String>> {
        Ok(None)
    }

    /// The query plan of `sql` as documents in the database's own format, for
    /// databases whose plan isn't the result of a single `EXPLAIN` statement
    /// (SQL Server's showplan XML needs session settings around the
    /// statement, so the adapter runs them together). With `analyze` the
    /// statement runs and the plan carries actual counts. `None`: not
    /// supported here; the application uses the dialect's `EXPLAIN`.
    async fn plan(&self, _sql: &str, _analyze: bool) -> Result<Option<Vec<String>>> {
        Ok(None)
    }

    /// Whether a transaction is open on the session that runs statements,
    /// as the session said after the last statement it ran, whether that
    /// statement succeeded, failed or was cancelled. The server can end a
    /// transaction without a `COMMIT` or `ROLLBACK` (DDL in MySQL, a cancel
    /// in SQLite, an error with `XACT_ABORT` in SQL Server) and keep one
    /// open after a statement that looks like an end (a nested `COMMIT`);
    /// the application believes this over the text of the statements.
    ///
    /// `None`: the connection can't tell; the application then goes by the
    /// statements' text ([`crate::transaction_effect`]). Called right after
    /// each statement, so it must be cheap and must not wait: return what
    /// was learned while the statement ran, not ask the server now.
    fn transaction_open(&self) -> Option<bool> {
        None
    }

    /// The dashboard's pages, written for the server this connection
    /// reaches (its version, what is installed, what the role may read).
    /// Called once, when the dashboard is first shown, on the connection
    /// its pages run on ([`Capabilities::dashboard`]). `None`: no
    /// dashboard.
    async fn dashboard(&self) -> Result<Option<crate::dashboard::Dashboard>> {
        Ok(None)
    }

    /// A handle that cancels the currently running statement from any task.
    fn canceller(&self) -> Option<Canceller> {
        None
    }

    /// How the connection's traffic to its server is protected, as learned
    /// when connecting (with `prefer`, whether the server took TLS). `None`:
    /// not known or not a network connection (files, a plugin that
    /// doesn't say). The application warns about a remote connection that
    /// isn't encrypted or verified (ADR 0018).
    fn transport(&self) -> Option<Transport> {
        None
    }

    /// Closes the connection gracefully. Dropping it must also be safe.
    async fn close(&self) -> Result<()> {
        Ok(())
    }
}

/// What a connection last learned of its session's transaction, kept
/// where [`Connection::transaction_open`] can read it without waiting:
/// set while a statement runs, read from any thread.
#[derive(Debug, Default)]
pub struct TransactionFlag(AtomicU8);

impl TransactionFlag {
    const UNKNOWN: u8 = 0;
    const CLOSED: u8 = 1;
    const OPEN: u8 = 2;

    /// Records what the session said (`None`: it didn't say).
    pub fn set(&self, open: Option<bool>) {
        let v = match open {
            None => Self::UNKNOWN,
            Some(false) => Self::CLOSED,
            Some(true) => Self::OPEN,
        };
        self.0.store(v, Ordering::SeqCst);
    }

    /// What was recorded last, for [`Connection::transaction_open`].
    pub fn get(&self) -> Option<bool> {
        match self.0.load(Ordering::SeqCst) {
            Self::OPEN => Some(true),
            Self::CLOSED => Some(false),
            _ => None,
        }
    }
}

/// Whether a connection's traffic is encrypted, and its server checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encryption {
    /// Plain text.
    None,
    /// Encrypted, but the server's certificate wasn't checked: safe from
    /// eavesdropping, not from someone in the middle.
    Unverified,
    /// Encrypted, and the certificate checked against trusted roots and the
    /// host name.
    Verified,
}

/// What [`Connection::transport`] reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Transport {
    /// How the traffic is protected.
    pub encryption: Encryption,
    /// The setting that would encrypt and verify, as the connection form
    /// and URLs name it (`SSL mode: Verify full (sslmode=verify-full)`).
    pub fix: &'static str,
}

impl fmt::Debug for dyn Connection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Connection")
    }
}

/// Cancels the running statement of a connection.
#[async_trait]
pub trait Cancel: Send + Sync {
    /// Requests cancellation. Returns once the request was sent; the statement
    /// then fails with [`crate::Error::Cancelled`] or a driver error.
    async fn cancel(&self) -> Result<()>;
}

/// Shared cancellation handle.
#[derive(Clone)]
pub struct Canceller(Arc<dyn Cancel>);

impl Canceller {
    /// Wraps a [`Cancel`] implementation.
    pub fn new(cancel: impl Cancel + 'static) -> Self {
        Self(Arc::new(cancel))
    }

    /// Wraps a synchronous closure (e.g. an SQLite interrupt handle).
    pub fn from_fn(f: impl Fn() + Send + Sync + 'static) -> Self {
        struct FnCancel<F>(F);
        #[async_trait]
        impl<F: Fn() + Send + Sync> Cancel for FnCancel<F> {
            async fn cancel(&self) -> Result<()> {
                (self.0)();
                Ok(())
            }
        }
        Self::new(FnCancel(f))
    }

    /// Requests cancellation.
    pub async fn cancel(&self) -> Result<()> {
        self.0.cancel().await
    }
}

impl fmt::Debug for Canceller {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Canceller")
    }
}
