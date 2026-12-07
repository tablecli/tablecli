//! MySQL / MariaDB adapter for tablecli, on `mysql_async` with rustls.
//!
//! User statements run on one dedicated connection so session state (`USE`,
//! `SET`, transactions, temporary tables) behaves as in the `mysql` client.
//! Catalog queries and cancellation (`KILL QUERY`) use a separate, lazily
//! opened connection so browsing never waits behind a long query.
//!
//! When the session that runs statements is closed (`KILL`, `wait_timeout`,
//! a restart, the network), the statement that finds out fails and the
//! next one runs on a new session. If a transaction was open on the closed
//! session, it is gone: the statement that finds out fails with
//! [`Error::TransactionLost`] (and one that wasn't sent yet isn't run).
//!
//! A plain read run with a row limit gets `sql_select_limit` set to the
//! limit plus one on its session, so the server stops there instead of
//! sending the rest of the result (ADR 0019). A read that shows it changes
//! something for each row (a variable, a lock, a sequence, a stored
//! function) is not such a read, and runs to its end.
//!
//! A statement whose reply counts warnings gets a message saying how many
//! (`SHOW WARNINGS` lists them); nothing is run to read them, so the
//! user's next statement answers as if tablecli weren't there.
//!
//! Its dashboard ([`dashboard`]) is written for the server it reaches,
//! MySQL or MariaDB, and runs on a connection of its own.

mod catalog;
mod dashboard;

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use mysql_async::consts::{ColumnFlags, ColumnType, StatusFlags};
use mysql_async::prelude::Queryable;
use mysql_async::{Conn, Opts, OptsBuilder, SslOpts, Value as MyValue};
use tablecli_core::{
    Adapter, AdapterInfo, Cancel, Canceller, Capabilities, CatalogEntry, Column, ConnectConfig,
    Connection, Dialect, Encryption, Error, ExecSummary, Message, ObjectPath, OptionKind,
    OptionSpec, OptionValues, ParsedTarget, Result, RowSink, ServerUrl, Token, TokenKind,
    TransactionFlag, Transport, Value, async_trait, secrecy::SecretString, tokenize,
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
        dashboard: tablecli_core::DashboardSupport::OwnConnection,
        diagram: true,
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
            .prefer_socket(false)
            // Rows affected by an UPDATE are the rows it matched, as other
            // databases count them, not only those whose value differed:
            // applying grid edits checks that each changed one row.
            .client_found_rows(true);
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
        let exec_id = Arc::new(AtomicU32::new(exec.id()));
        let transaction = TransactionFlag::default();
        // A new session has no transaction.
        transaction.set(Some(false));
        Ok(Arc::new(MyConnection {
            exec: Mutex::new(Exec {
                conn: exec,
                select_limit: SelectLimit::Default,
                gone: false,
            }),
            meta: Mutex::new(None),
            functions: Mutex::new(None),
            opts,
            exec_id,
            encryption,
            transaction,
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
    let conn = open(opts.clone(), CONNECT_WAIT).await?;
    Ok((conn, opts))
}

/// How long opening a connection may take, from the first packet to the
/// end of the login. The driver has no limit of its own, and the server
/// speaks first: a peer that takes the connection and says nothing would
/// be waited for for ever. That is a port that is open but isn't MySQL's,
/// a forwarder with nothing behind it, or the connection itself: one to a
/// local port nothing listens on can be given that very port as its own,
/// and TCP then connects it to itself.
const CONNECT_WAIT: Duration = Duration::from_secs(30);

/// Opens a connection, or gives up after `wait`.
async fn open(opts: Opts, wait: Duration) -> std::result::Result<Conn, mysql_async::Error> {
    let to = format!("{}:{}", opts.ip_or_hostname(), opts.tcp_port());
    match tokio::time::timeout(wait, Conn::new(opts)).await {
        Ok(conn) => conn,
        // As an I/O error that is not one of those `prefer` takes for "no
        // TLS here" ([`tls_unavailable`]): it isn't tried again in plain
        // text.
        Err(_) => Err(mysql_async::Error::Io(mysql_async::IoError::Io(
            std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                format!("{to}: no answer within {} seconds", wait.as_secs()),
            ),
        ))),
    }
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
    /// The stored functions that may change something, as last read.
    functions: Mutex<Option<Functions>>,
    opts: Opts,
    /// The id of the session that runs statements, for `KILL QUERY` (a new
    /// session has another).
    exec_id: Arc<AtomicU32>,
    /// How the session is protected (with `prefer`, whether TLS was taken).
    encryption: Encryption,
    /// Whether a transaction is open on the session that runs statements,
    /// after the last one ([`Exec::transaction_open`]). `None` when that
    /// couldn't be learned: a session lost then may have had one.
    transaction: TransactionFlag,
}

/// The names (in lower case) of the server's stored functions that may
/// change something, kept for [`FUNCTIONS_KEPT`]: a read that calls one is
/// not capped.
struct Functions {
    read: Instant,
    /// `None` when they could not be read: any function may be one then.
    names: Option<HashSet<String>>,
}

/// How long the names are kept before they are read again. A function
/// created in another session is unknown here for at most this long (its
/// calls stop at the row limit meanwhile); one created in this session is
/// seen at once, since a statement that may create one forgets the names
/// ([`REDEFINES`]).
const FUNCTIONS_KEPT: Duration = Duration::from_secs(60);

/// How long a statement waits for the names (the side connection may have
/// to be opened, or be busy loading the catalog) before it runs uncapped
/// without them: it holds the session meanwhile, and a cancel then finds
/// nothing running to stop.
const FUNCTIONS_WAIT: Duration = Duration::from_secs(3);

/// How long "could not be read" is kept before another try.
const FUNCTIONS_RETRY: Duration = Duration::from_secs(10);

/// Stored functions of every schema, except those declared not to change
/// anything (`NO SQL`, `READS SQL DATA`). One declared nothing is `CONTAINS
/// SQL`, which says nothing either way.
const CHANGING_FUNCTIONS: &str = "SELECT DISTINCT LOWER(ROUTINE_NAME) \
     FROM information_schema.ROUTINES \
     WHERE ROUTINE_TYPE = 'FUNCTION' \
       AND SQL_DATA_ACCESS NOT IN ('NO SQL', 'READS SQL DATA')";

/// A statement that changes nothing, not even the warnings of the one
/// before, and whose reply carries the session's status flags.
const ASK_STATUS: &str = "SHOW COUNT(*) WARNINGS";

/// The session running user statements, and what the adapter knows of it.
struct Exec {
    conn: Conn,
    /// The session's `sql_select_limit`, as the adapter last set it, so an
    /// unchanged limit costs no round trip.
    select_limit: SelectLimit,
    /// The server said it ends the session ([`ends_session`]); the driver
    /// marks one it found closed itself.
    gone: bool,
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

    /// Whether a statement run under `self` loses no row it would have
    /// under `want`: no cap, or one at least as high.
    fn cuts_no_more_than(self, want: Self) -> bool {
        match (self, want) {
            (Self::Default, _) => true,
            (Self::Rows(have), Self::Rows(want)) => have >= want,
            _ => false,
        }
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
#[derive(Debug, Clone, PartialEq, Eq)]
enum Capping {
    /// A read whose rows only go to the client: the cap stops it early and
    /// changes nothing else, unless one of `calls` (the names it calls, in
    /// lower case) is a stored function that changes something. `asks`
    /// when it reads what the statement before it left
    /// ([`asks_about_last`]): then the session's cap is kept if it cuts no
    /// more rows than this statement's would.
    Cap { calls: Vec<String>, asks: bool },
    /// A statement the cap has no effect on, so the session's is left as
    /// it is and costs no round trip (an edit between two reads).
    Keep,
    /// Anything else runs without a cap. `forget` when it may be what
    /// creates, changes or drops a stored function, or can't be told: the
    /// names kept of them are then read again.
    Lift { forget: bool },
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

/// First words of statements after which the stored functions may be
/// others than before, or others may be visible (`CALL` and `EXECUTE` for
/// what they run).
const REDEFINES: &[&str] = &[
    "create", "alter", "drop", "call", "execute", "grant", "revoke",
];

/// Whether the code of a statement (no whitespace or comments) reads what
/// the statement before it left: calls `ROW_COUNT()`, or reads
/// `@@warning_count` or `@@error_count` (also after `SESSION.` or
/// `LOCAL.`). The adapter's own `SET SESSION sql_select_limit` is a
/// statement too: it sets `ROW_COUNT()` to 0 and, on MySQL, clears the
/// warnings, so it must not run between the two. (A `SET` leaves
/// `FOUND_ROWS()` as it was, on MySQL 8.4 and MariaDB 11.)
fn asks_about_last<'a>(code: &[&Token], text: impl Fn(&Token) -> &'a str) -> bool {
    let is = |i: usize, what: &str| {
        code.get(i)
            .is_some_and(|t| text(t).eq_ignore_ascii_case(what))
    };
    code.iter().enumerate().any(|(i, t)| match t.kind {
        // The built-in: a quoted name is a stored function.
        TokenKind::Keyword | TokenKind::Function | TokenKind::Identifier => {
            text(t).eq_ignore_ascii_case("row_count") && is(i + 1, "(")
        }
        // `@@x` is an `@` and the parameter `@x`.
        TokenKind::Parameter if i > 0 && text(code[i - 1]) == "@" => {
            let var = text(t).get(1..).unwrap_or("");
            let counts = |v: &str| {
                v.eq_ignore_ascii_case("warning_count") || v.eq_ignore_ascii_case("error_count")
            };
            let scope = var.eq_ignore_ascii_case("session") || var.eq_ignore_ascii_case("local");
            counts(var)
                || (scope && is(i + 1, ".") && code.get(i + 2).is_some_and(|t| counts(text(t))))
        }
        _ => false,
    })
}

/// Whether a statement starting with `words` (its first tokens, in lower
/// case) is a diagnostic statement: `SHOW WARNINGS`, `SHOW ERRORS`, their
/// `SHOW COUNT(*) …` forms, `GET [CURRENT | STACKED] DIAGNOSTICS`. They
/// answer about the statement before, and the cap has no effect on them
/// (`SHOW WARNINGS` lists them all with the variable below their number).
fn diagnostic(words: &[String]) -> bool {
    let word = |i: usize| words.get(i).map_or("", String::as_str);
    match word(0) {
        "show" => {
            matches!(word(1), "warnings" | "errors")
                || (word(1) == "count"
                    && word(2) == "("
                    && word(3) == "*"
                    && word(4) == ")"
                    && matches!(word(5), "warnings" | "errors"))
        }
        "get" => {
            word(1) == "diagnostics"
                || (matches!(word(1), "current" | "stacked") && word(2) == "diagnostics")
        }
        _ => false,
    }
}

/// Built-in functions that change something each time they are called: a
/// read calling one for each row is cut short by the cap, like a write.
/// (`LAST_INSERT_ID` only with an argument; without one it reads.)
const CHANGING: &[&str] = &[
    "get_lock",
    "release_lock",
    "release_all_locks",
    "last_insert_id",
    "nextval",
    "setval",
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
///
/// Nor is a read that changes something for each row, where the statement
/// shows it: it assigns a user variable (`@n := …`), takes a sequence's
/// next value, or calls one of [`CHANGING`]. Before the cap such a
/// statement ran for every row, and still does. Whether a name it calls is
/// a stored function is the server's to say: see `Capping::Cap`.
fn capping(sql: &str) -> Capping {
    let tokens = tokenize(sql, Dialect::MySql);
    let text = |t: &Token| &sql[t.range.clone()];
    let executable = |t: &Token| {
        let c = text(t).as_bytes();
        t.kind == TokenKind::Comment
            && (c.starts_with(b"/*!")
                || c.get(..4).is_some_and(|b| b.eq_ignore_ascii_case(b"/*m!")))
    };
    // (`mysqldump` writes `CREATE FUNCTION` in such comments.)
    if tokens.iter().any(executable) {
        return Capping::Lift { forget: true };
    }
    // Bare words; the first thing in the statement must be one, after
    // parentheses only.
    let code: Vec<&Token> = tokens
        .iter()
        .filter(|t| !matches!(t.kind, TokenKind::Whitespace | TokenKind::Comment))
        .skip_while(|t| text(t) == "(")
        .collect();
    let bare = |t: &Token| matches!(t.kind, TokenKind::Keyword | TokenKind::Identifier);
    let first = match code.first() {
        Some(t) if bare(t) => text(t).to_ascii_lowercase(),
        _ => return Capping::Lift { forget: true },
    };
    if UNCAPPED.contains(&first.as_str()) {
        return Capping::Keep;
    }
    let words: Vec<String> = code
        .iter()
        .take(6)
        .map(|t| text(t).to_ascii_lowercase())
        .collect();
    // A `SET` or `DO` gives the same answer under the cap (a subquery in
    // it isn't capped), so one that asks about the statement before
    // (`SET @n = ROW_COUNT()`) leaves the cap as it is.
    if diagnostic(&words)
        || (matches!(first.as_str(), "set" | "do") && asks_about_last(&code, text))
    {
        return Capping::Keep;
    }
    let reads = matches!(first.as_str(), "select" | "with" | "table" | "values");
    let other = code.iter().skip(1).any(|t| {
        bare(t)
            && matches!(
                text(t).to_ascii_lowercase().as_str(),
                "into" | "update" | "share" | "delete"
            )
    });
    if !reads || other {
        return Capping::Lift {
            forget: REDEFINES.contains(&first.as_str()),
        };
    }

    // A name, quoted or not, in lower case.
    let name = |t: &Token| match t.kind {
        TokenKind::Keyword | TokenKind::Type | TokenKind::Function | TokenKind::Identifier => {
            Some(text(t).to_lowercase())
        }
        TokenKind::QuotedIdentifier => {
            let quoted = text(t);
            let inner = quoted.get(1..quoted.len().saturating_sub(1)).unwrap_or("");
            Some(inner.replace("``", "`").to_lowercase())
        }
        _ => None,
    };
    let is = |t: Option<&&Token>, what: &str| t.is_some_and(|t| text(t) == what);
    let mut calls = Vec::new();
    for (i, t) in code.iter().enumerate() {
        let next = code.get(i + 1);
        // `@n := …`, however the two characters are split up.
        if t.kind != TokenKind::String
            && t.kind != TokenKind::QuotedIdentifier
            && (text(t).contains(":=")
                || (text(t).ends_with(':') && next.is_some_and(|n| text(n).starts_with('='))))
        {
            return Capping::Lift { forget: false };
        }
        let Some(name) = name(t) else { continue };
        // `NEXTVAL(s)`, `s.nextval`, `NEXT VALUE FOR s`, `SETVAL(s, n)`.
        let next_value =
            name == "next" && next.is_some_and(|n| text(n).eq_ignore_ascii_case("value"));
        if next_value
            || (t.kind != TokenKind::QuotedIdentifier
                && matches!(name.as_str(), "nextval" | "setval"))
        {
            return Capping::Lift { forget: false };
        }
        if !is(next, "(") {
            continue;
        }
        if t.kind != TokenKind::QuotedIdentifier && CHANGING.contains(&name.as_str()) {
            let reads_only = name == "last_insert_id" && is(code.get(i + 2), ")");
            if !reads_only {
                return Capping::Lift { forget: false };
            }
        }
        calls.push(name);
    }
    calls.sort_unstable();
    calls.dedup();
    Capping::Cap {
        calls,
        asks: asks_about_last(&code, text),
    }
}

impl Exec {
    /// Brings the session's `sql_select_limit` in line with `limit` before
    /// `sql` runs, unless the user has taken it over. `owner` knows the
    /// server's stored functions.
    async fn prepare(&mut self, sql: &str, limit: Option<u64>, owner: &MyConnection) -> Result<()> {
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
            Capping::Cap { calls, asks } => {
                let want = if limit.is_some() && owner.changes_something(&calls).await {
                    SelectLimit::Default
                } else {
                    SelectLimit::for_limit(limit)
                };
                // A `SET` would change its answer; the session's cap
                // doesn't, unless it would cut rows this one wouldn't.
                if asks && self.select_limit.cuts_no_more_than(want) {
                    return Ok(());
                }
                want
            }
            Capping::Keep => return Ok(()),
            Capping::Lift { forget } => {
                if forget {
                    *owner.functions.lock().await = None;
                }
                SelectLimit::Default
            }
        };
        if self.select_limit != want {
            self.set(want).await?;
        }
        Ok(())
    }

    /// Whether a transaction is open, from the status flags the server
    /// sends with every reply (no round trip). An error reply has none, and
    /// the driver forgets those of the reply before: after a failed
    /// statement the server is asked with `SHOW COUNT(*) WARNINGS`, a
    /// diagnostic statement, which unlike `DO 0` keeps the error for a
    /// `SHOW WARNINGS` of the user's.
    async fn transaction_open(&mut self, failed: bool) -> Option<bool> {
        if failed {
            if self.conn.is_disconnected() {
                return None;
            }
            self.conn.query_drop(ASK_STATUS).await.ok()?;
        }
        self.conn.last_ok_packet().map(|ok| {
            ok.status_flags()
                .contains(StatusFlags::SERVER_STATUS_IN_TRANS)
        })
    }

    async fn set(&mut self, want: SelectLimit) -> Result<()> {
        if let Some(stmt) = want.statement() {
            if let Err(e) = self.conn.query_drop(stmt).await {
                self.gone |= ends_session(&e);
                return Err(query_error(e));
            }
            self.select_limit = want;
        }
        Ok(())
    }

    /// Whether the session is closed: the driver found it closed (an I/O
    /// error), or the server said it closes it.
    fn ended(&self) -> bool {
        self.gone || self.conn.is_disconnected()
    }

    /// Replaces the closed session with a new one, which has none of the
    /// old one's settings (the adapter's included) or transaction.
    async fn reopen(&mut self, owner: &MyConnection) -> Result<()> {
        let conn = open(owner.opts.clone(), CONNECT_WAIT)
            .await
            .map_err(connect_error)?;
        owner.exec_id.store(conn.id(), Ordering::SeqCst);
        self.conn = conn;
        self.select_limit = SelectLimit::Default;
        self.gone = false;
        owner.transaction.set(Some(false));
        Ok(())
    }
}

impl MyConnection {
    /// Runs `f` on the side connection, (re)opening it if needed.
    async fn with_meta<T>(&self, f: impl AsyncFnOnce(&mut Conn) -> Result<T>) -> Result<T> {
        let mut guard = self.meta.lock().await;
        if guard.is_none() {
            *guard = Some(
                open(self.opts.clone(), CONNECT_WAIT)
                    .await
                    .map_err(connect_error)?,
            );
        }
        // Taken out while in use, and put back only after success: an
        // error, or this future dropped half-way through a query (a wait
        // that gave up), leaves no possibly broken connection behind; the
        // next call reconnects.
        let Some(mut conn) = guard.take() else {
            return Err(Error::Closed);
        };
        let result = f(&mut conn).await;
        if result.is_ok() {
            *guard = Some(conn);
        }
        result
    }

    /// Whether one of `calls` is a stored function that may change
    /// something. The names are read on the side connection and kept for a
    /// while; when they can't be read, any call may be one.
    async fn changes_something(&self, calls: &[String]) -> bool {
        if calls.is_empty() {
            return false;
        }
        let mut kept = self.functions.lock().await;
        let stale = |f: &Functions| {
            let keep = if f.names.is_some() {
                FUNCTIONS_KEPT
            } else {
                FUNCTIONS_RETRY
            };
            f.read.elapsed() > keep
        };
        if kept.as_ref().is_none_or(stale) {
            let read = self.with_meta(async |conn| {
                let names: Vec<String> =
                    conn.query(CHANGING_FUNCTIONS).await.map_err(query_error)?;
                Ok(names.into_iter().collect::<HashSet<_>>())
            });
            let names = tokio::time::timeout(FUNCTIONS_WAIT, read).await;
            *kept = Some(Functions {
                read: Instant::now(),
                names: names.ok().and_then(Result::ok),
            });
        }
        match kept.as_ref().and_then(|f| f.names.as_ref()) {
            Some(names) => calls.iter().any(|c| names.contains(c)),
            None => true,
        }
    }
}

#[async_trait]
impl Connection for MyConnection {
    async fn execute(&self, sql: &str, sink: RowSink) -> Result<ExecSummary> {
        let mut guard = self.exec.lock().await;
        let exec = &mut *guard;
        let mut fresh = false;
        loop {
            if exec.ended() {
                // The statement that found the session closed has failed
                // already. If the transaction it may have had wasn't
                // reported then, it is now, and nothing runs before.
                let lost = self.transaction.get() != Some(false);
                exec.reopen(self).await?;
                fresh = true;
                if lost {
                    return Err(Error::transaction_lost_before());
                }
            }
            let in_tx = self.transaction.get() != Some(false);
            match exec.prepare(sql, sink.limit(), self).await {
                Ok(()) => break,
                Err(e) if !exec.ended() => return Err(e),
                Err(_) if in_tx => {
                    self.transaction.set(Some(false));
                    return Err(Error::transaction_lost_before());
                }
                Err(e) if fresh => return Err(e),
                // Nothing of the statement was sent: it runs on a new
                // session.
                Err(_) => {}
            }
        }
        let in_tx = self.transaction.get() != Some(false);
        let result = query(&mut exec.conn, sql, sink).await;
        if let Err(e) = &result {
            exec.gone |= ends_session(e);
        }
        if !exec.ended() {
            let open = exec.transaction_open(result.is_err()).await;
            if !exec.ended() {
                self.transaction.set(open);
                return result.map_err(query_error);
            }
        }
        // The session ended during the statement (or right after it, while
        // asking whether a transaction is open). It can't be known whether
        // the statement ran, so it isn't run again.
        match result {
            Err(e) if in_tx => {
                self.transaction.set(Some(false));
                Err(Error::transaction_lost_during(sql, &error_text(&e)))
            }
            Err(e) => {
                self.transaction.set(Some(false));
                Err(query_error(e))
            }
            // Ran, and the session closed after it. If a transaction may
            // have been open, the flag still says so and the next
            // statement reports it.
            Ok(summary) => {
                if !in_tx {
                    self.transaction.set(Some(false));
                }
                Ok(summary)
            }
        }
    }

    fn transaction_open(&self) -> Option<bool> {
        self.transaction.get()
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

    /// Learned on the side session, so nothing runs on the one that runs
    /// statements (which, when the dashboard couldn't have a connection of
    /// its own, is the user's).
    async fn dashboard(&self) -> Result<Option<tablecli_core::dashboard::Dashboard>> {
        let server = self
            .with_meta(async |conn| dashboard::server(conn).await)
            .await?;
        Ok(Some(dashboard::pages(&server)))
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
            id: self.exec_id.clone(),
        }))
    }
}

/// Runs `sql` on `conn`, streaming its first result set into `sink`.
async fn query(
    conn: &mut Conn,
    sql: &str,
    mut sink: RowSink,
) -> std::result::Result<ExecSummary, mysql_async::Error> {
    let mut result = conn.query_iter(sql).await?;
    let columns = result.columns_ref().to_vec();
    if columns.is_empty() {
        let affected = result.affected_rows();
        result.drop_result().await?;
        warnings(conn, &mut sink).await;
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
    while let Some(row) = result.next().await? {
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
    result.drop_result().await?;
    warnings(conn, &mut sink).await;
    Ok(sink.finish(None).await)
}

/// The warnings of the statement just run, as one message saying how many
/// the server's reply counts. They are not read: a `SHOW WARNINGS` of the
/// adapter's would change what the user's next statement answers
/// (`ROW_COUNT()` and `FOUND_ROWS()` would be about it), and the user's
/// own `SHOW WARNINGS`, as the next statement, lists them.
async fn warnings(conn: &Conn, sink: &mut RowSink) {
    let count = conn.get_warnings();
    if count > 0 {
        let what = if count == 1 { "warning" } else { "warnings" };
        sink.message(Message::new(
            "Warning",
            format!("{count} {what}; SHOW WARNINGS lists them"),
        ))
        .await;
    }
}

/// Cancels by issuing `KILL QUERY <id>` from a fresh connection (the running
/// one is busy). This interrupts the statement but keeps the session.
struct KillQuery {
    opts: Opts,
    id: Arc<AtomicU32>,
}

#[async_trait]
impl Cancel for KillQuery {
    async fn cancel(&self) -> Result<()> {
        let mut conn = open(self.opts.clone(), CONNECT_WAIT)
            .await
            .map_err(connect_error)?;
        let id = self.id.load(Ordering::SeqCst);
        conn.query_drop(format!("KILL QUERY {id}"))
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
    match &e {
        // A time that ran out ([`open`]'s, or the system's): said as it
        // is, without the driver's "Input/output error" twice in front.
        mysql_async::Error::Io(mysql_async::IoError::Io(io))
            if io.kind() == std::io::ErrorKind::TimedOut =>
        {
            Error::Connect(io.to_string())
        }
        _ => Error::Connect(e.to_string()),
    }
}

/// `ER_QUERY_INTERRUPTED`: the statement was stopped by `KILL QUERY`.
const ER_QUERY_INTERRUPTED: u16 = 1317;

pub(crate) fn query_error(e: mysql_async::Error) -> Error {
    match &e {
        mysql_async::Error::Server(s) if s.code == ER_QUERY_INTERRUPTED => Error::Cancelled,
        _ => Error::Query(error_text(&e)),
    }
}

/// `ERROR 1146 (42S02): Table 'x.y' doesn't exist` for server errors, the
/// driver's message otherwise.
fn error_text(e: &mysql_async::Error) -> String {
    match e {
        mysql_async::Error::Server(s) => {
            format!("ERROR {} ({}): {}", s.code, s.state, s.message)
        }
        _ => e.to_string(),
    }
}

/// Server errors that end the session: `ER_SERVER_SHUTDOWN`,
/// `ER_CONNECTION_KILLED` (MariaDB's `KILL`), `ER_SESSION_WAS_KILLED`,
/// `ER_CLIENT_INTERACTION_TIMEOUT` (MySQL's `wait_timeout`). Errors that
/// aren't the server's (I/O, protocol) leave the driver's connection
/// marked closed by themselves.
const ENDS_SESSION: &[u16] = &[1053, 1927, 3169, 4031];

fn ends_session(e: &mysql_async::Error) -> bool {
    matches!(e, mysql_async::Error::Server(s) if ENDS_SESSION.contains(&s.code))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A peer that takes the connection and says nothing (what a
    /// connection to itself is, here: the server speaks first) is given up
    /// on, and the error says where and after how long.
    #[tokio::test]
    async fn a_peer_that_says_nothing_is_not_waited_for_for_ever() {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("bind");
        let port = listener.local_addr().expect("address").port();
        let silent = tokio::spawn(async move {
            let mut kept = Vec::new();
            while let Ok((peer, _)) = listener.accept().await {
                kept.push(peer);
            }
        });
        let opts: Opts = OptsBuilder::default()
            .ip_or_hostname("127.0.0.1")
            .tcp_port(port)
            .prefer_socket(false)
            .into();
        let started = Instant::now();
        let opening = open(opts, Duration::from_millis(300));
        let err = match tokio::time::timeout(Duration::from_secs(20), opening).await {
            Err(_) => panic!("waited for a peer that says nothing"),
            Ok(Ok(_)) => panic!("connected to a peer that says nothing"),
            Ok(Err(e)) => e,
        };
        assert!(started.elapsed() < Duration::from_secs(10));
        assert!(!tls_unavailable(&err), "not a reason to try plain text");
        let said = connect_error(err).to_string();
        let expected = format!("127.0.0.1:{port}: no answer within ");
        assert!(said.contains(&expected), "{said}");
        silent.abort();
    }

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
            assert!(matches!(capping(sql), Capping::Cap { .. }), "{sql}");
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
            assert!(matches!(capping(sql), Capping::Lift { .. }), "{sql}");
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

    #[test]
    fn a_read_that_changes_something_is_not_capped() {
        for sql in [
            "select @n := @n + 1 from t",
            "select @n:=id from t",
            "select id, @prev := id from t order by id",
            "select get_lock(concat('l', id), 0) from t",
            "SELECT RELEASE_LOCK('a') FROM t",
            "select release_all_locks()",
            "select last_insert_id(id) from t",
            "select LAST_INSERT_ID (id + 1) from t",
            "select nextval(s) from t",
            "select NEXT VALUE FOR s from t",
            "select s.nextval from t",
            "select setval(s, 5)",
        ] {
            assert_eq!(capping(sql), Capping::Lift { forget: false }, "{sql}");
        }
        for sql in [
            // Reads, or only looks like one of the above.
            "select last_insert_id()",
            "select 'a := b', \"get_lock('x', 0)\" from t",
            "select a /* @n := 1 */ from t",
            "select `nextval`, `get_lock`(1) from t",
            "select is_free_lock('a'), found_rows(), row_count()",
        ] {
            assert!(matches!(capping(sql), Capping::Cap { .. }), "{sql}");
        }
    }

    /// The names kept of the stored functions are forgotten by what may
    /// change them, and not by the statements run between two reads.
    #[test]
    fn only_what_may_change_the_functions_forgets_them() {
        for sql in [
            "create function f() returns int deterministic return 1",
            "CREATE OR REPLACE FUNCTION f() RETURNS INT RETURN 1",
            "drop function f",
            "alter function f comment 'x'",
            "call p()",
            "execute stmt",
            "grant execute on function d.f to someone",
            "/*!50003 CREATE*/ /*!50003 FUNCTION f() RETURNS INT RETURN 1 */",
            "; select 1",
            "",
        ] {
            assert_eq!(capping(sql), Capping::Lift { forget: true }, "{sql}");
        }
        for sql in [
            "show tables",
            "explain select f(a) from t",
            "describe t",
            "set @a = 1",
            "select * from t for update",
            "select a from t into @v",
        ] {
            assert_eq!(capping(sql), Capping::Lift { forget: false }, "{sql}");
        }
    }

    /// The names a capped read calls, for the server to say whether one is
    /// a stored function.
    #[test]
    fn a_capped_read_lists_what_it_calls() {
        let calls = |sql| match capping(sql) {
            Capping::Cap { calls, .. } => calls,
            other => panic!("{sql}: {other:?}"),
        };
        assert_eq!(calls("select a, b from t where c = 'f(x)'"), [""; 0]);
        let found = calls(
            "select Noted(a), `Log It`(b), app.audit (c), count(*), noted(d) \
             from t where x in (select max(y) from u)",
        );
        for name in ["noted", "log it", "audit", "count", "max"] {
            assert!(found.iter().any(|f| f == name), "{name} in {found:?}");
        }
        assert_eq!(found.iter().filter(|f| *f == "noted").count(), 1);
        assert!(!found.iter().any(|f| f == "app"), "{found:?}");
        // Lower case as the server makes it, not only for ASCII.
        assert_eq!(calls("select Élan(a) from t"), ["élan"]);
    }

    /// Statements that ask about the statement before them get no `SET`
    /// before them: the diagnostic statements and a `SET` or `DO` that
    /// reads the counts are left at the session's cap, and a read of them
    /// says so.
    #[test]
    fn what_asks_about_the_statement_before_is_seen() {
        for sql in [
            "show warnings",
            "SHOW WARNINGS LIMIT 10",
            "show errors",
            "show count(*) warnings",
            "SHOW COUNT ( * ) ERRORS",
            "get diagnostics @n = number",
            "GET CURRENT DIAGNOSTICS CONDITION 1 @m = MESSAGE_TEXT",
            "get stacked diagnostics @n = number",
            "set @r = row_count()",
            "SET @w = @@warning_count, @e = @@SESSION.error_count",
            "do row_count()",
        ] {
            assert_eq!(capping(sql), Capping::Keep, "{sql}");
        }
        for sql in [
            "show tables",
            "show variables like 'warning_count'",
            "show count(*) tables",
            "show profile",
            "set @r = 1",
            "set @r = `row_count`()",
            "get_diagnostics",
        ] {
            assert!(matches!(capping(sql), Capping::Lift { .. }), "{sql}");
        }
        let asks = |sql| match capping(sql) {
            Capping::Cap { asks, .. } => asks,
            other => panic!("{sql}: {other:?}"),
        };
        for sql in [
            "select row_count()",
            "SELECT ROW_COUNT ( )",
            "select @@warning_count",
            "select @@error_count, 1",
            "select @@session.warning_count",
            "select @@LOCAL.error_count",
            "select /* c */ row_count() as n",
        ] {
            assert!(asks(sql), "{sql}");
        }
        for sql in [
            "select found_rows()",
            "select 'row_count()', \"@@warning_count\"",
            "select `row_count`()",
            "select row_count from t",
            "select @warning_count",
            "select @@global.warning_count",
            "select @@sql_mode",
            "select a /* row_count() */ from t",
        ] {
            assert!(!asks(sql), "{sql}");
        }
    }

    /// A cap already set is kept for a statement that asks about the one
    /// before when it cuts no row that statement's cap wouldn't.
    #[test]
    fn a_cap_that_cuts_no_more_is_kept() {
        use SelectLimit::{Default, Rows};
        assert!(Default.cuts_no_more_than(Rows(11)));
        assert!(Default.cuts_no_more_than(Default));
        assert!(Rows(11).cuts_no_more_than(Rows(11)));
        assert!(Rows(101).cuts_no_more_than(Rows(11)));
        assert!(!Rows(11).cuts_no_more_than(Rows(101)));
        assert!(!Rows(11).cuts_no_more_than(Default));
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
