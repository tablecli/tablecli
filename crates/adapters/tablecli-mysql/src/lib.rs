//! MySQL / MariaDB adapter for tablecli, on `mysql_async` with rustls.
//!
//! User statements run on one dedicated connection so session state (`USE`,
//! `SET`, transactions, temporary tables) behaves as in the `mysql` client.
//! Catalog queries and cancellation (`KILL QUERY`) use a separate, lazily
//! opened connection so browsing never waits behind a long query.
//!
//! A plain read run with a row limit gets `sql_select_limit` set to the
//! limit plus one on its session, so the server stops there instead of
//! sending the rest of the result (ADR 0019).

mod catalog;

use std::sync::Arc;

use mysql_async::consts::{ColumnFlags, ColumnType};
use mysql_async::prelude::Queryable;
use mysql_async::{Conn, Opts, OptsBuilder, SslOpts, Value as MyValue};
use tablecli_core::{
    Adapter, AdapterInfo, Cancel, Canceller, Capabilities, CatalogEntry, Column, ConnectConfig,
    Connection, Dialect, Encryption, Error, ExecSummary, ObjectPath, OptionKind, OptionSpec,
    OptionValues, ParsedTarget, Result, RowSink, ServerUrl, Token, TokenKind, Transport, Value,
    async_trait, secrecy::SecretString, tokenize,
};
use tokio::sync::Mutex;

/// The MySQL / MariaDB adapter.
#[derive(Debug, Clone, Copy, Default)]
pub struct MySqlAdapter;

static INFO: AdapterInfo = AdapterInfo {
    id: "mysql",
    name: "MySQL",
    dialect: Dialect::MySql,
    capabilities: Capabilities {
        cancel: true,
        ddl: true,
        transactions: true,
    },
    url_schemes: &["mysql", "mariadb"],
    file_extensions: &[],
};

const HOST: &str = "host";
const PORT: &str = "port";
const USER: &str = "user";
const PASSWORD: &str = "password";
const DATABASE: &str = "database";
const TLS: &str = "tls";

static OPTIONS: &[OptionSpec] = &[
    OptionSpec::new(HOST, "Host", OptionKind::Text)
        .default("localhost")
        .placeholder("localhost"),
    OptionSpec::new(PORT, "Port", OptionKind::Port).default("3306"),
    OptionSpec::new(USER, "User", OptionKind::Text)
        .required()
        .placeholder("root"),
    OptionSpec::new(PASSWORD, "Password", OptionKind::Secret),
    OptionSpec::new(DATABASE, "Database", OptionKind::Text)
        .placeholder("(optional)")
        .help("Default database for unqualified names"),
    OptionSpec::new(
        TLS,
        "TLS",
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
    .default("prefer"),
];

#[async_trait]
impl Adapter for MySqlAdapter {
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
        put(USER, url.user.clone());
        put(DATABASE, url.database.clone());
        put(
            TLS,
            url.param("tls")
                .or_else(|| url.param("ssl-mode"))
                .map(normalize_tls_mode),
        );
        let mut parsed = ParsedTarget {
            values,
            ..ParsedTarget::default()
        };
        if let Some(pw) = url.password {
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
            get(PORT, "3306")
        )
    }

    async fn connect(&self, config: ConnectConfig) -> Result<Arc<dyn Connection>> {
        // mysql_async builds its TLS config with the process-wide rustls
        // provider. In a binary that also links aws-lc-rs (SQL Server's
        // driver does) rustls can't choose one by itself and panics on the
        // first TLS handshake: use ring, like every other adapter. Fails
        // harmlessly when one is installed already.
        let _ = rustls::crypto::ring::default_provider().install_default();
        let base = OptsBuilder::default()
            .ip_or_hostname(config.require(HOST)?)
            .tcp_port(config.parse::<u16>(PORT)?.unwrap_or(3306))
            .user(Some(config.require(USER)?))
            .pass(config.secret_str(PASSWORD))
            .db_name(config.get(DATABASE))
            .prefer_socket(false);
        // Runs on every connection the adapter opens (also the side one).
        let base = if config.flag(tablecli_core::READ_ONLY_OPTION) {
            base.init(vec!["SET SESSION TRANSACTION READ ONLY"])
        } else {
            base
        };
        let mode = config.require(TLS)?;
        let ((exec, opts), encryption) = match mode {
            "disable" => (
                connect_with(base, None).await.map_err(connect_error)?,
                Encryption::None,
            ),
            "require" => (
                connect_with(base, Some(no_verify()))
                    .await
                    .map_err(connect_error)?,
                Encryption::Unverified,
            ),
            "verify-full" => (
                connect_with(base, Some(SslOpts::default()))
                    .await
                    .map_err(connect_error)?,
                Encryption::Verified,
            ),
            // prefer: try TLS, and fall back to plain text like libpq's
            // `prefer`, but only when TLS itself failed: never after an
            // authentication or other server error, which would only repeat
            // the attempt (and send the password) without encryption.
            _ => match connect_with(base.clone(), Some(no_verify())).await {
                Ok(ok) => (ok, Encryption::Unverified),
                Err(e) if tls_unavailable(&e) => (
                    connect_with(base, None).await.map_err(connect_error)?,
                    Encryption::None,
                ),
                Err(e) => return Err(connect_error(e)),
            },
        };
        let exec_id = exec.id();
        Ok(Arc::new(MyConnection {
            exec: Mutex::new(Exec {
                conn: exec,
                select_limit: SelectLimit::Default,
            }),
            meta: Mutex::new(None),
            opts,
            exec_id,
            encryption,
        }))
    }
}

/// `ssl-mode=REQUIRED` style values from mysql URLs → our names.
fn normalize_tls_mode(v: &str) -> String {
    match v.to_ascii_lowercase().as_str() {
        "disabled" | "disable" | "false" => "disable",
        "required" | "require" | "true" => "require",
        "verify_identity" | "verify-full" | "verify_ca" => "verify-full",
        _ => "prefer",
    }
    .to_owned()
}

fn no_verify() -> SslOpts {
    SslOpts::default()
        .with_danger_accept_invalid_certs(true)
        .with_danger_skip_domain_validation(true)
}

async fn connect_with(
    base: OptsBuilder,
    ssl: Option<SslOpts>,
) -> std::result::Result<(Conn, Opts), mysql_async::Error> {
    let opts: Opts = base.ssl_opts(ssl).into();
    let conn = Conn::new(opts.clone()).await?;
    Ok((conn, opts))
}

/// Whether a connection attempt with TLS failed because of TLS: the server
/// doesn't offer it, or the handshake failed (a TLS error, or the stream
/// cut or garbled during it). Authentication and other server errors, and
/// network errors before TLS (refused, timed out), aren't.
fn tls_unavailable(e: &mysql_async::Error) -> bool {
    use mysql_async::{DriverError, Error as E, IoError};
    use std::io::ErrorKind;
    match e {
        E::Driver(DriverError::NoClientSslFlagFromServer) | E::Io(IoError::Tls(_)) => true,
        E::Io(IoError::Io(io)) => matches!(
            io.kind(),
            ErrorKind::InvalidData | ErrorKind::ConnectionReset | ErrorKind::UnexpectedEof
        ),
        _ => false,
    }
}

struct MyConnection {
    /// Connection running user statements.
    exec: Mutex<Exec>,
    /// Side connection for catalog queries and `KILL QUERY`, opened lazily.
    meta: Mutex<Option<Conn>>,
    opts: Opts,
    exec_id: u32,
    /// How the session is protected (with `prefer`, whether TLS was taken).
    encryption: Encryption,
}

/// The session running user statements, and what the adapter knows of it.
struct Exec {
    conn: Conn,
    /// The session's `sql_select_limit`, as the adapter last set it, so an
    /// unchanged limit costs no round trip.
    select_limit: SelectLimit,
}

/// The session's `sql_select_limit`, which caps the rows a top-level
/// `SELECT` produces (not a `SELECT` in a stored program, a subquery,
/// `INSERT … SELECT`, or one with its own `LIMIT`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SelectLimit {
    /// The server's default, no cap: a new session, or set back to it.
    Default,
    /// Capped at this many rows.
    Rows(u64),
    /// A statement of the user's named the variable: from then on it is
    /// theirs, and the adapter leaves it alone.
    User,
}

impl SelectLimit {
    /// What the session should have for a statement run with `limit`: the
    /// limit plus one, the row that tells "exactly the limit" from "more".
    fn for_limit(limit: Option<u64>) -> Self {
        limit.map_or(Self::Default, |n| Self::Rows(n.saturating_add(1)))
    }

    /// The statement that sets it, if this is one the adapter sets.
    fn statement(self) -> Option<String> {
        match self {
            Self::Default => Some("SET SESSION sql_select_limit = DEFAULT".to_owned()),
            Self::Rows(n) => Some(format!("SET SESSION sql_select_limit = {n}")),
            Self::User => None,
        }
    }
}

/// Whether `sql` names `sql_select_limit` (sets it, reads it, or anything
/// else): such a statement hands the variable over to the user.
fn names_select_limit(sql: &str) -> bool {
    sql.to_ascii_lowercase().contains("sql_select_limit")
}

/// What `sql_select_limit` may be while a statement runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Capping {
    /// A read whose rows only go to the client: the cap stops it early and
    /// changes nothing else.
    Cap,
    /// A statement the cap has no effect on, so the session's is left as
    /// it is and costs no round trip (an edit between two reads).
    Keep,
    /// Anything else runs without a cap.
    Lift,
}

/// First words of statements `sql_select_limit` has no effect on (checked
/// on MySQL 8.4 and MariaDB 11, `INSERT … SELECT` and `REPLACE … SELECT`
/// included).
const UNCAPPED: &[&str] = &[
    "insert",
    "update",
    "delete",
    "replace",
    "begin",
    "start",
    "commit",
    "rollback",
    "savepoint",
    "release",
    "use",
];

/// How `sql` runs with a row limit. The cap is not only about the rows
/// sent: it also cuts the file of a `SELECT … INTO OUTFILE`, puts a
/// `Limit` into the plan an `EXPLAIN` shows, and stops a locking read
/// (`FOR UPDATE`, `FOR SHARE`, `LOCK IN SHARE MODE`) from locking the rows
/// past it. So only a statement that starts with `SELECT`, `WITH`, `TABLE`
/// or `VALUES` and has none of the words `INTO`, `UPDATE`, `SHARE` and
/// `DELETE` in it is capped; one that only uses such a word as a name runs uncapped, which
/// is slower and never wrong (`DELETE` is on the list for `WITH … DELETE`).
/// Executable comments (`/*! … */`) are code the tokenizer doesn't read, so
/// a statement with one isn't capped either.
fn capping(sql: &str) -> Capping {
    let tokens = tokenize(sql, Dialect::MySql);
    let text = |t: &Token| &sql[t.range.clone()];
    let executable = |t: &Token| {
        let c = text(t).as_bytes();
        t.kind == TokenKind::Comment
            && (c.starts_with(b"/*!")
                || c.get(..4).is_some_and(|b| b.eq_ignore_ascii_case(b"/*m!")))
    };
    if tokens.iter().any(executable) {
        return Capping::Lift;
    }
    // Bare words; the first thing in the statement must be one, after
    // parentheses only.
    let mut code = tokens
        .iter()
        .filter(|t| !matches!(t.kind, TokenKind::Whitespace | TokenKind::Comment))
        .skip_while(|t| text(t) == "(");
    let first = match code.next() {
        Some(t) if matches!(t.kind, TokenKind::Keyword | TokenKind::Identifier) => {
            text(t).to_ascii_lowercase()
        }
        _ => return Capping::Lift,
    };
    if UNCAPPED.contains(&first.as_str()) {
        return Capping::Keep;
    }
    let reads = matches!(first.as_str(), "select" | "with" | "table" | "values");
    let other = code.any(|t| {
        matches!(t.kind, TokenKind::Keyword | TokenKind::Identifier)
            && matches!(
                text(t).to_ascii_lowercase().as_str(),
                "into" | "update" | "share" | "delete"
            )
    });
    if reads && !other {
        Capping::Cap
    } else {
        Capping::Lift
    }
}

impl Exec {
    /// Brings the session's `sql_select_limit` in line with `limit` before
    /// `sql` runs, unless the user has taken it over.
    async fn prepare(&mut self, sql: &str, limit: Option<u64>) -> Result<()> {
        if self.select_limit == SelectLimit::User {
            return Ok(());
        }
        if names_select_limit(sql) {
            // Leave theirs alone, but don't leave ours behind either: a
            // `SELECT @@sql_select_limit` shows the server's default.
            if self.select_limit != SelectLimit::Default {
                self.set(SelectLimit::Default).await?;
            }
            self.select_limit = SelectLimit::User;
            return Ok(());
        }
        let want = match capping(sql) {
            Capping::Cap => SelectLimit::for_limit(limit),
            Capping::Keep => return Ok(()),
            Capping::Lift => SelectLimit::Default,
        };
        if self.select_limit != want {
            self.set(want).await?;
        }
        Ok(())
    }

    async fn set(&mut self, want: SelectLimit) -> Result<()> {
        if let Some(stmt) = want.statement() {
            self.conn.query_drop(stmt).await.map_err(query_error)?;
            self.select_limit = want;
        }
        Ok(())
    }
}

impl MyConnection {
    /// Runs `f` on the side connection, (re)opening it if needed.
    async fn with_meta<T>(&self, f: impl AsyncFnOnce(&mut Conn) -> Result<T>) -> Result<T> {
        let mut guard = self.meta.lock().await;
        if guard.is_none() {
            *guard = Some(Conn::new(self.opts.clone()).await.map_err(connect_error)?);
        }
        let Some(conn) = guard.as_mut() else {
            return Err(Error::Closed);
        };
        let result = f(conn).await;
        if result.is_err() {
            // Drop a possibly broken connection; the next call reconnects.
            *guard = None;
        }
        result
    }
}

#[async_trait]
impl Connection for MyConnection {
    async fn execute(&self, sql: &str, mut sink: RowSink) -> Result<ExecSummary> {
        let mut exec = self.exec.lock().await;
        exec.prepare(sql, sink.limit()).await?;
        let mut result = exec.conn.query_iter(sql).await.map_err(query_error)?;
        let columns = result.columns_ref().to_vec();
        if columns.is_empty() {
            let affected = result.affected_rows();
            result.drop_result().await.map_err(query_error)?;
            return Ok(sink.finish((affected > 0).then_some(affected)).await);
        }
        let kinds: Vec<ColKind> = columns.iter().map(ColKind::of).collect();
        sink.set_columns(
            columns
                .iter()
                .zip(&kinds)
                .map(|(c, k)| Column::new(c.name_str(), k.label))
                .collect(),
        );
        while let Some(row) = result.next().await.map_err(query_error)? {
            let values = row
                .unwrap()
                .into_iter()
                .zip(&kinds)
                .map(|(v, k)| k.convert(v))
                .collect();
            if sink.push(values).await.is_break() {
                break;
            }
        }
        // Drains remaining rows and any further result sets (CALL ...).
        // With `sql_select_limit` set, a plain read has at most one row
        // more than the limit, so there is nothing left to read; the rest
        // of what a procedure, a locking read or a `SELECT … LIMIT` sends
        // is still read.
        result.drop_result().await.map_err(query_error)?;
        Ok(sink.finish(None).await)
    }

    async fn children(&self, parent: &ObjectPath) -> Result<Vec<CatalogEntry>> {
        let parent = parent.clone();
        self.with_meta(async move |conn| catalog::children(conn, &parent).await)
            .await
    }

    async fn ddl(&self, path: &ObjectPath) -> Result<Option<String>> {
        let path = path.clone();
        self.with_meta(async move |conn| catalog::ddl(conn, &path).await)
            .await
    }

    fn transport(&self) -> Option<Transport> {
        Some(Transport {
            encryption: self.encryption,
            fix: "TLS: Verify full (tls=verify-full)",
        })
    }

    fn canceller(&self) -> Option<Canceller> {
        Some(Canceller::new(KillQuery {
            opts: self.opts.clone(),
            id: self.exec_id,
        }))
    }
}

/// Cancels by issuing `KILL QUERY <id>` from a fresh connection (the running
/// one is busy). This interrupts the statement but keeps the session.
struct KillQuery {
    opts: Opts,
    id: u32,
}

#[async_trait]
impl Cancel for KillQuery {
    async fn cancel(&self) -> Result<()> {
        let mut conn = Conn::new(self.opts.clone()).await.map_err(connect_error)?;
        conn.query_drop(format!("KILL QUERY {}", self.id))
            .await
            .map_err(query_error)?;
        let _ = conn.disconnect().await;
        Ok(())
    }
}

/// How to convert values of one result column (text protocol: values arrive
/// as bytes and are typed using the column metadata).
#[derive(Debug, Clone, Copy)]
struct ColKind {
    ty: ColumnType,
    unsigned: bool,
    binary: bool,
    label: &'static str,
}

/// Character set id 63 marks binary data.
const BINARY_CHARSET: u16 = 63;

impl ColKind {
    fn of(c: &mysql_async::Column) -> Self {
        use ColumnType as T;
        let ty = c.column_type();
        let binary = c.character_set() == BINARY_CHARSET;
        let label = match ty {
            T::MYSQL_TYPE_TINY => "tinyint",
            T::MYSQL_TYPE_SHORT => "smallint",
            T::MYSQL_TYPE_INT24 => "mediumint",
            T::MYSQL_TYPE_LONG => "int",
            T::MYSQL_TYPE_LONGLONG => "bigint",
            T::MYSQL_TYPE_FLOAT => "float",
            T::MYSQL_TYPE_DOUBLE => "double",
            T::MYSQL_TYPE_DECIMAL | T::MYSQL_TYPE_NEWDECIMAL => "decimal",
            T::MYSQL_TYPE_DATE | T::MYSQL_TYPE_NEWDATE => "date",
            T::MYSQL_TYPE_TIME | T::MYSQL_TYPE_TIME2 => "time",
            T::MYSQL_TYPE_DATETIME | T::MYSQL_TYPE_DATETIME2 => "datetime",
            T::MYSQL_TYPE_TIMESTAMP | T::MYSQL_TYPE_TIMESTAMP2 => "timestamp",
            T::MYSQL_TYPE_YEAR => "year",
            T::MYSQL_TYPE_BIT => "bit",
            T::MYSQL_TYPE_JSON => "json",
            T::MYSQL_TYPE_ENUM => "enum",
            T::MYSQL_TYPE_SET => "set",
            T::MYSQL_TYPE_GEOMETRY => "geometry",
            T::MYSQL_TYPE_TINY_BLOB
            | T::MYSQL_TYPE_MEDIUM_BLOB
            | T::MYSQL_TYPE_LONG_BLOB
            | T::MYSQL_TYPE_BLOB => {
                if binary {
                    "blob"
                } else {
                    "text"
                }
            }
            T::MYSQL_TYPE_VAR_STRING | T::MYSQL_TYPE_VARCHAR => {
                if binary {
                    "varbinary"
                } else {
                    "varchar"
                }
            }
            T::MYSQL_TYPE_STRING => {
                if binary {
                    "binary"
                } else {
                    "char"
                }
            }
            T::MYSQL_TYPE_NULL => "null",
            _ => "",
        };
        Self {
            ty,
            unsigned: c.flags().contains(ColumnFlags::UNSIGNED_FLAG),
            binary,
            label,
        }
    }

    fn convert(self, v: MyValue) -> Value {
        use ColumnType as T;
        let bytes = match v {
            MyValue::NULL => return Value::Null,
            MyValue::Bytes(b) => b,
            // Binary-protocol values (not produced by query_iter, but handle
            // them for completeness).
            MyValue::Int(i) => return Value::Int(i),
            MyValue::UInt(u) => return Value::UInt(u),
            MyValue::Float(f) => return Value::Float(f64::from(f)),
            MyValue::Double(f) => return Value::Float(f),
            other => return Value::Other(format!("{other:?}").into()),
        };
        let text = || {
            String::from_utf8_lossy(&bytes)
                .into_owned()
                .into_boxed_str()
        };
        match self.ty {
            T::MYSQL_TYPE_TINY
            | T::MYSQL_TYPE_SHORT
            | T::MYSQL_TYPE_INT24
            | T::MYSQL_TYPE_LONG
            | T::MYSQL_TYPE_LONGLONG
            | T::MYSQL_TYPE_YEAR => {
                let s = text();
                if self.unsigned {
                    s.parse::<u64>().map_or(Value::Other(s), |u| {
                        i64::try_from(u).map_or(Value::UInt(u), Value::Int)
                    })
                } else {
                    s.parse::<i64>().map_or(Value::Other(s), Value::Int)
                }
            }
            T::MYSQL_TYPE_FLOAT | T::MYSQL_TYPE_DOUBLE => {
                let s = text();
                s.parse::<f64>().map_or(Value::Other(s), Value::Float)
            }
            T::MYSQL_TYPE_DECIMAL | T::MYSQL_TYPE_NEWDECIMAL => Value::Decimal(text()),
            T::MYSQL_TYPE_DATE | T::MYSQL_TYPE_NEWDATE => Value::Date(text()),
            T::MYSQL_TYPE_TIME | T::MYSQL_TYPE_TIME2 => Value::Time(text()),
            T::MYSQL_TYPE_DATETIME
            | T::MYSQL_TYPE_DATETIME2
            | T::MYSQL_TYPE_TIMESTAMP
            | T::MYSQL_TYPE_TIMESTAMP2 => Value::Timestamp(text()),
            T::MYSQL_TYPE_JSON => Value::Json(text()),
            T::MYSQL_TYPE_BIT | T::MYSQL_TYPE_GEOMETRY => Value::Bytes(bytes.into_boxed_slice()),
            _ if self.binary => Value::Bytes(bytes.into_boxed_slice()),
            _ => Value::Text(text()),
        }
    }
}

fn connect_error(e: mysql_async::Error) -> Error {
    Error::Connect(e.to_string())
}

/// `ER_QUERY_INTERRUPTED`: the statement was stopped by `KILL QUERY`.
const ER_QUERY_INTERRUPTED: u16 = 1317;

pub(crate) fn query_error(e: mysql_async::Error) -> Error {
    match &e {
        mysql_async::Error::Server(s) if s.code == ER_QUERY_INTERRUPTED => Error::Cancelled,
        mysql_async::Error::Server(s) => {
            Error::Query(format!("ERROR {} ({}): {}", s.code, s.state, s.message))
        }
        _ => Error::Query(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_reads_are_capped() {
        for sql in [
            "select * from t",
            "SELECT a, replace(b, 'x', 'y') FROM t WHERE c = 'into'",
            "  -- note\n  /* c */ select 1",
            "(select 1) union all (select 2)",
            "with q as (select 1) select * from q",
            "table t",
            "values row(1), row(2)",
            "select `into`, `update` from t",
            "select insert(a, 1, 2, 'x') from t",
        ] {
            assert_eq!(capping(sql), Capping::Cap, "{sql}");
        }
        for sql in [
            // The cap would change what these do.
            "select * from t into outfile '/tmp/x'",
            "SELECT a FROM t INTO @v",
            "select * from t into dumpfile '/tmp/x'",
            "select * from t for update",
            "select * from t FOR SHARE",
            "select * from t lock in share mode",
            "with q as (select 1) delete from t where id in (select * from q)",
            "with q as (select 1) update t set a = 1",
            "explain select * from t",
            "EXPLAIN ANALYZE select * from t",
            "describe select * from t",
            "execute stmt",
            "call p()",
            "select /*! sql_no_cache */ * from t",
            "select * from t /*M! into outfile 'x' */",
            // Not known to be untouched by it.
            "show tables",
            "set @a = 1",
            "create table x as select * from t",
            "handler t read first",
            "",
            "; select 1",
            "'select'",
        ] {
            assert_eq!(capping(sql), Capping::Lift, "{sql}");
        }
        for sql in [
            "insert into t2 select * from t",
            "UPDATE t SET a = 1",
            "delete from t",
            "replace into t2 select * from t",
            "begin",
            "start transaction",
            "commit",
            "rollback",
            "use other",
        ] {
            assert_eq!(capping(sql), Capping::Keep, "{sql}");
        }
    }

    /// `prefer` retries in plain text only when TLS itself failed.
    #[test]
    fn plain_text_retry_only_when_tls_fails() {
        use mysql_async::{DriverError, Error as E, IoError, ServerError};
        use std::io::{Error as IoErr, ErrorKind};
        let auth = E::Server(ServerError {
            code: 1045,
            message: "Access denied for user 'app'@'10.0.0.2' (using password: YES)".into(),
            state: "28000".into(),
        });
        assert!(
            !tls_unavailable(&auth),
            "never after an authentication error"
        );
        let too_many = E::Server(ServerError {
            code: 1040,
            message: "Too many connections".into(),
            state: "08004".into(),
        });
        assert!(!tls_unavailable(&too_many));
        assert!(!tls_unavailable(&E::Io(IoError::Io(IoErr::from(
            ErrorKind::ConnectionRefused
        )))));
        assert!(!tls_unavailable(&E::Io(IoError::Io(IoErr::from(
            ErrorKind::TimedOut
        )))));
        assert!(tls_unavailable(&E::Driver(
            DriverError::NoClientSslFlagFromServer
        )));
        assert!(tls_unavailable(&E::Io(IoError::Io(IoErr::new(
            ErrorKind::InvalidData,
            "received corrupt message"
        )))));
        assert!(tls_unavailable(&E::Io(IoError::Io(IoErr::from(
            ErrorKind::UnexpectedEof
        )))));
    }

    #[test]
    fn parses_urls() {
        let p = MySqlAdapter
            .parse_target("mysql://root:pw@db.local:3307/shop?ssl-mode=REQUIRED")
            .expect("parsed");
        assert_eq!(p.values.get(HOST).map(String::as_str), Some("db.local"));
        assert_eq!(p.values.get(PORT).map(String::as_str), Some("3307"));
        assert_eq!(p.values.get(DATABASE).map(String::as_str), Some("shop"));
        assert_eq!(p.values.get(TLS).map(String::as_str), Some("require"));
        assert!(p.secrets.contains_key(PASSWORD));
        assert!(!p.values.values().any(|v| v == "pw"));
        assert!(MySqlAdapter.parse_target("mariadb://u@h").is_some());
        assert!(MySqlAdapter.parse_target("postgres://u@h").is_none());
        assert_eq!(MySqlAdapter.describe(&p.values), "root@db.local:3307/shop");
    }

    fn kind(ty: ColumnType, unsigned: bool, binary: bool) -> ColKind {
        ColKind {
            ty,
            unsigned,
            binary,
            label: "",
        }
    }

    #[test]
    fn converts_text_protocol_values() {
        use ColumnType as T;
        let b = |s: &str| MyValue::Bytes(s.as_bytes().to_vec());
        assert_eq!(
            kind(T::MYSQL_TYPE_LONG, false, false).convert(b("-5")),
            Value::Int(-5)
        );
        assert_eq!(
            kind(T::MYSQL_TYPE_LONGLONG, true, false).convert(b("18446744073709551615")),
            Value::UInt(u64::MAX)
        );
        assert_eq!(
            kind(T::MYSQL_TYPE_NEWDECIMAL, false, false).convert(b("12.50")),
            Value::Decimal("12.50".into())
        );
        assert_eq!(
            kind(T::MYSQL_TYPE_DATETIME, false, false).convert(b("2026-11-09 16:15:00")),
            Value::Timestamp("2026-11-09 16:15:00".into())
        );
        assert_eq!(
            kind(T::MYSQL_TYPE_BLOB, false, true).convert(MyValue::Bytes(vec![0xff])),
            Value::Bytes(vec![0xff].into())
        );
        assert_eq!(
            kind(T::MYSQL_TYPE_VAR_STRING, false, false).convert(b("héllo")),
            Value::text("héllo")
        );
        assert_eq!(
            kind(T::MYSQL_TYPE_LONG, false, false).convert(MyValue::NULL),
            Value::Null
        );
    }

    #[test]
    fn tls_mode_aliases() {
        assert_eq!(normalize_tls_mode("DISABLED"), "disable");
        assert_eq!(normalize_tls_mode("VERIFY_IDENTITY"), "verify-full");
        assert_eq!(normalize_tls_mode("PREFERRED"), "prefer");
    }
}
