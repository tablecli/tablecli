//! Read-only mode: which statements may run on a read-only connection.
//!
//! The database enforces read-only mode where it can (adapters read
//! [`READ_ONLY_OPTION`]); this check runs first in the application, so it
//! also covers adapters without a server-side mode and closes session-level
//! escape hatches such as `BEGIN READ WRITE`.

use crate::dialect::Dialect;
use crate::tokens::{TokenKind, tokenize};

/// Option key set to `true` when a connection must not change anything.
/// SQLite and DuckDB open the file read-only; server adapters make the
/// session's transactions read-only.
pub const READ_ONLY_OPTION: &str = "read_only";

/// Statements that only read, by first keyword.
const READS: &[&str] = &[
    "select",
    "with",
    "values",
    "table",
    "show",
    "describe",
    "desc",
    "explain",
    "pragma",
    "set",
    "reset",
    "use",
    "begin",
    "start",
    "commit",
    "rollback",
    "end",
    "abort",
    "savepoint",
    "release",
    "summarize",
];

/// Words that mean a statement writes, wherever they appear (a
/// data-modifying `WITH`, `SELECT … INTO`, `… FOR UPDATE`).
const WRITES: &[&str] = &[
    "insert",
    "update",
    "delete",
    "merge",
    "upsert",
    "replace",
    "into",
    "create",
    "drop",
    "alter",
    "truncate",
    "grant",
    "revoke",
    "copy",
    "call",
    "exec",
    "execute",
    "lock",
    "vacuum",
    "attach",
    "detach",
    "install",
    "load",
    "import",
    "export",
    "checkpoint",
    "reindex",
    "refresh",
];

/// Words that would lift read-only mode for the session or transaction.
const MODE_CHANGES: &[&str] = &[
    "write",
    "transaction",
    "characteristics",
    "default_transaction_read_only",
    "transaction_read_only",
    "session_replication_role",
    "query_only",
    "tx_read_only",
    "super_read_only",
    "read_only",
];

/// Functions that lift read-only mode, write, or act outside the database
/// (signal other sessions, read and write server files, reach other
/// servers), refused wherever they are called.
const FUNCTIONS: &[&str] = &[
    "set_config",
    "pg_terminate_backend",
    "pg_cancel_backend",
    "pg_reload_conf",
    "pg_rotate_logfile",
    "pg_promote",
    "pg_switch_wal",
    "pg_file_write",
    "lo_import",
    "lo_export",
    "lo_unlink",
    "lo_create",
    "lo_from_bytea",
    "lo_put",
    "dblink",
    "dblink_exec",
    "dblink_send_query",
    "nextval",
    "setval",
    "load_extension",
];

/// Why `sql` may not run on a read-only connection, or `None` if it only
/// reads. Conservative: a read that uses a listed word as a bare name is
/// refused too.
///
/// The statement's first word (whatever follows it, `EXEC(…)` included)
/// must be a known read; a statement that doesn't start with a word (or a
/// parenthesis) is refused, an empty one allowed. Comments, string literals
/// and quoted names are otherwise ignored, except MySQL executable comments
/// (`/*! … */`, `/*M! … */`), which are code and refused in every dialect
/// (an ODBC or plugin connection may reach MySQL). A few functions that lift
/// the mode or act outside the database (`set_config`, `dblink`, …) are
/// refused by name. Other functions with side effects, such as one defined
/// in the database, can't be seen here; the database's own read-only mode
/// catches those where it has one.
pub fn read_only_violation(sql: &str, dialect: Dialect) -> Option<String> {
    let all = tokenize(sql, dialect);
    let refuse = |word: &str| {
        Some(format!(
            "read-only connection: {} isn't allowed",
            word.to_ascii_uppercase()
        ))
    };
    if all.iter().any(|t| {
        t.kind == TokenKind::Comment && {
            let text = &sql[t.range.clone()];
            text.starts_with("/*!")
                || text
                    .as_bytes()
                    .get(..4)
                    .is_some_and(|b| b.eq_ignore_ascii_case(b"/*m!"))
        }
    }) {
        return Some("read-only connection: executable comments (/*! … */) aren't allowed".into());
    }
    let tokens: Vec<_> = all
        .into_iter()
        .filter(|t| !matches!(t.kind, TokenKind::Whitespace | TokenKind::Comment))
        .collect();
    let is_word = |t: &crate::tokens::Token| {
        matches!(
            t.kind,
            TokenKind::Keyword | TokenKind::Identifier | TokenKind::Function | TokenKind::Type
        )
    };
    // The first word, whatever follows it; only parentheses (and empty
    // statements' `;`) may come first.
    let lead = tokens.iter().find(|t| {
        !(t.kind == TokenKind::Punctuation && matches!(&sql[t.range.clone()], "(" | ";"))
    });
    let first = match lead {
        None => return None,
        Some(t) if is_word(t) => sql[t.range.clone()].to_ascii_lowercase(),
        Some(t) => return refuse(&sql[t.range.clone()]),
    };
    if !READS.contains(&first.as_str()) {
        return refuse(&first);
    }
    // Functions refused by name, also quoted or schema-qualified.
    if let Some(f) = tokens.iter().find_map(|t| {
        let text = &sql[t.range.clone()];
        let name = match t.kind {
            TokenKind::QuotedIdentifier => {
                text.trim_matches(|c| matches!(c, '"' | '`' | '[' | ']'))
            }
            _ if is_word(t) => text,
            _ => return None,
        };
        let name = name.to_ascii_lowercase();
        FUNCTIONS.contains(&name.as_str()).then_some(name)
    }) {
        return refuse(&format!("{f}()"));
    }
    // Bare words, minus function calls (`replace(…)` is a string function).
    let words: Vec<String> = tokens
        .iter()
        .enumerate()
        .filter(|(i, t)| {
            matches!(t.kind, TokenKind::Keyword | TokenKind::Identifier)
                && tokens
                    .get(i + 1)
                    .is_none_or(|n| &sql[n.range.clone()] != "(")
        })
        .map(|(_, t)| sql[t.range.clone()].to_ascii_lowercase())
        .collect();
    // These never execute anything (`SHOW CREATE TABLE`, `EXPLAIN DELETE`);
    // `EXPLAIN ANALYZE` does, so it is checked like the statement itself.
    let describes = matches!(first.as_str(), "show" | "describe" | "desc" | "summarize")
        || first == "explain" && !words.iter().any(|w| w == "analyze" || w == "analyse");
    if describes {
        return None;
    }
    if let Some(w) = words.iter().find(|w| WRITES.contains(&w.as_str())) {
        return refuse(w);
    }
    let changes_mode = matches!(
        first.as_str(),
        "set" | "reset" | "begin" | "start" | "pragma"
    );
    // `BEGIN TRANSACTION` / `START TRANSACTION` are fine on their own.
    let begins = matches!(first.as_str(), "begin" | "start");
    // MySQL system variables: `SET @@tx_read_only = 0` is one parameter token.
    let variables = tokens.iter().filter_map(|t| {
        let text = &sql[t.range.clone()];
        (t.kind == TokenKind::Parameter && text.starts_with('@'))
            .then(|| text.trim_start_matches('@').to_ascii_lowercase())
    });
    let names: Vec<String> = words.iter().cloned().chain(variables).collect();
    if changes_mode
        && let Some(w) = names.iter().find(|w| {
            MODE_CHANGES.contains(&w.as_str()) && !(begins && w.as_str() == "transaction")
        })
    {
        return refuse(&format!("{first} … {w}"));
    }
    None
}

/// Why `sql` destroys data, or `None`: `DROP`, `TRUNCATE`, `ALTER … DROP`,
/// any `DELETE`, an `UPDATE` without a `WHERE` (at the statement's own
/// level, not in a subquery), `MERGE`, `REPLACE INTO` (and SQLite's `INSERT
/// OR REPLACE`) and `CREATE OR REPLACE TABLE`. The update of an upsert
/// (`ON DUPLICATE KEY UPDATE`, `ON CONFLICT … DO UPDATE`) isn't one. Used to ask before running on connections
/// that want confirmation.
pub fn destructive(sql: &str, dialect: Dialect) -> Option<String> {
    let mut depth = 0usize;
    // (word, parenthesis depth)
    let mut words: Vec<(String, usize)> = Vec::new();
    for t in tokenize(sql, dialect) {
        let text = &sql[t.range.clone()];
        match t.kind {
            TokenKind::Punctuation if text == "(" => depth += 1,
            TokenKind::Punctuation if text == ")" => depth = depth.saturating_sub(1),
            TokenKind::Keyword | TokenKind::Identifier => {
                words.push((text.to_ascii_lowercase(), depth));
            }
            _ => {}
        }
    }
    let first = words.first().map(|(w, _)| w.as_str())?;
    let has = |w: &str| words.iter().any(|(x, _)| x == w);
    let starts =
        |seq: &[&str]| words.len() >= seq.len() && words.iter().zip(seq).all(|((w, _), s)| w == s);
    match first {
        "drop" | "truncate" => return Some(first.to_ascii_uppercase()),
        "alter" if has("drop") => return Some("ALTER … DROP".into()),
        // Updates or deletes the rows it matches.
        "merge" => return Some("MERGE".into()),
        // Deletes the rows a new one conflicts with.
        "replace" => return Some("REPLACE".into()),
        "insert" if starts(&["insert", "or", "replace"]) => {
            return Some("INSERT OR REPLACE".into());
        }
        // Drops the table it replaces.
        "create"
            if starts(&["create", "or", "replace"])
                && words
                    .iter()
                    .skip(3)
                    .find(|(w, _)| !matches!(w.as_str(), "temp" | "temporary"))
                    .is_some_and(|(w, _)| w == "table") =>
        {
            return Some("CREATE OR REPLACE TABLE".into());
        }
        _ => {}
    }
    // The UPDATE or DELETE itself (also after a WITH), and whether a WHERE
    // follows it at the same depth.
    for (i, (w, d)) in words.iter().enumerate() {
        if w != "update" && w != "delete" {
            continue;
        }
        // `… FOR UPDATE`, `ON DELETE CASCADE`, `ON DUPLICATE KEY UPDATE` and
        // `ON CONFLICT … DO UPDATE` aren't statements of their own.
        if i > 0 && matches!(words[i - 1].0.as_str(), "for" | "on" | "key" | "do") {
            continue;
        }
        let filtered = words[i + 1..]
            .iter()
            .take_while(|(_, d2)| d2 >= d)
            .any(|(x, d2)| x == "where" && d2 == d);
        return Some(match (w.as_str(), filtered) {
            ("delete", true) => "DELETE".into(),
            (_, false) => format!("{} without WHERE", w.to_ascii_uppercase()),
            _ => continue,
        });
    }
    None
}

/// What a statement does to the transaction: opens it (`Some(true)`),
/// ends it (`Some(false)`) or neither.
pub fn transaction_effect(sql: &str) -> Option<bool> {
    let lower = sql.trim_start().to_ascii_lowercase();
    let mut words = lower
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .filter(|w| !w.is_empty());
    let first = words.next()?;
    let second = words.next();
    match first {
        "begin" => Some(true),
        "start" if second == Some("transaction") => Some(true),
        // `ROLLBACK TO SAVEPOINT x` keeps the transaction open.
        "rollback" | "abort" if second == Some("to") => None,
        "commit" | "rollback" | "end" | "abort" => Some(false),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_transaction_statements() {
        assert_eq!(transaction_effect("BEGIN"), Some(true));
        assert_eq!(
            transaction_effect("  start transaction read only"),
            Some(true)
        );
        assert_eq!(transaction_effect("commit"), Some(false));
        assert_eq!(transaction_effect("ROLLBACK"), Some(false));
        assert_eq!(transaction_effect("rollback to savepoint a"), None);
        assert_eq!(transaction_effect("end"), Some(false));
        assert_eq!(transaction_effect("select 1"), None);
        assert_eq!(transaction_effect("start replica"), None);
    }

    fn allowed(sql: &str) -> bool {
        read_only_violation(sql, Dialect::Postgres).is_none()
    }

    #[test]
    fn reads_pass() {
        for sql in [
            "select * from t",
            "  -- note\n SELECT 1",
            "with x as (select 1) select * from x",
            "explain analyze select * from t",
            "show search_path",
            "set search_path to app",
            "begin",
            "start transaction read only",
            "commit",
            "values (1), (2)",
            "show create table t",
            "explain delete from t",
            "select replace(a, 'x', 'y') from t",
            "select 'drop table t' as s",
            "select \"update\" from t",
            "",
            "  ;  ",
            "(select 1) union (select 2)",
            "values(1)",
            "select count(*) from t",
            "select /* a comment */ 1",
            "select 'set_config(1)' as s",
            "set search_path = app, public",
        ] {
            assert!(allowed(sql), "{sql}");
        }
        // MySQL: plain comments, and reads with `#` comments, pass.
        for sql in [
            "select 1 /* not ! executable */",
            "select 1 # x",
            "show tables",
        ] {
            assert!(read_only_violation(sql, Dialect::MySql).is_none(), "{sql}");
        }
    }

    /// Statements that slipped through when the first word was followed by
    /// `(`, functions and comments that lift the mode, and the MySQL mode
    /// variables.
    #[test]
    fn escapes_are_refused() {
        let cases: &[(&str, Dialect)] = &[
            ("EXEC('DROP TABLE t')", Dialect::SqlServer),
            ("exec ('drop table t')", Dialect::SqlServer),
            ("EXECUTE('DROP TABLE t')", Dialect::SqlServer),
            ("[dbo].[purge]", Dialect::SqlServer),
            ("COPY (SELECT 1) TO PROGRAM 'id'", Dialect::Postgres),
            ("DO($$ begin drop table t; end $$)", Dialect::Postgres),
            ("CALL(p)", Dialect::MySql),
            ("insert(t) values (1)", Dialect::Ansi),
            (
                "SELECT set_config('default_transaction_read_only','off',false)",
                Dialect::Postgres,
            ),
            (
                "select pg_catalog.set_config('a', 'b', false)",
                Dialect::Postgres,
            ),
            ("select \"set_config\"('a', 'b', false)", Dialect::Postgres),
            ("select pg_terminate_backend(42)", Dialect::Postgres),
            ("select pg_cancel_backend (42)", Dialect::Postgres),
            ("select lo_import('/etc/passwd')", Dialect::Postgres),
            ("select lo_export(1, '/tmp/x')", Dialect::Postgres),
            ("select lo_unlink(1)", Dialect::Postgres),
            ("select dblink('host=x', 'select 1')", Dialect::Postgres),
            ("select dblink_exec('drop table t')", Dialect::Postgres),
            ("select nextval('s')", Dialect::Postgres),
            ("select load_extension('x')", Dialect::Sqlite),
            ("select 1 /*! ; drop table t */", Dialect::MySql),
            ("/*!50000 drop table t */", Dialect::MySql),
            ("select /*M!100000 sleep(1) */ 1", Dialect::MySql),
            ("select /*!40101 1 */", Dialect::Ansi),
            ("set tx_read_only = 0", Dialect::MySql),
            ("set @@tx_read_only = 0", Dialect::MySql),
            ("set @@session.transaction_read_only = 0", Dialect::MySql),
            ("set global super_read_only = off", Dialect::MySql),
            ("set global read_only = 0", Dialect::MySql),
            ("SET SESSION TRANSACTION READ WRITE", Dialect::MySql),
        ];
        for &(sql, dialect) in cases {
            assert!(
                read_only_violation(sql, dialect).is_some(),
                "{sql} should be refused"
            );
        }
        assert_eq!(
            read_only_violation("EXEC('DROP TABLE t')", Dialect::SqlServer).as_deref(),
            Some("read-only connection: EXEC isn't allowed")
        );
        assert_eq!(
            read_only_violation("COPY (SELECT 1) TO PROGRAM 'id'", Dialect::Postgres).as_deref(),
            Some("read-only connection: COPY isn't allowed")
        );
        // Unterminated quotes and comments with non-ASCII text don't panic.
        for sql in ["select \"é", "select /*é", "select `é", "select [é"] {
            for d in [
                Dialect::Postgres,
                Dialect::MySql,
                Dialect::SqlServer,
                Dialect::Sqlite,
            ] {
                let _ = read_only_violation(sql, d);
            }
        }
    }

    /// MySQL: `--` before something other than whitespace is two minus
    /// signs, so what follows it is code (25.1).
    #[test]
    fn mysql_double_dash_hides_nothing() {
        let sql =
            "select 1 --1; set session transaction read write; delete from r2.t where 1\n or 1";
        assert!(read_only_violation(sql, Dialect::MySql).is_some());
        let refused: Vec<String> = crate::dialect::split_statements(sql, Dialect::MySql)
            .iter()
            .filter_map(|s| read_only_violation(s.text(sql), Dialect::MySql))
            .collect();
        assert_eq!(
            refused,
            vec![
                "read-only connection: SET … TRANSACTION isn't allowed",
                "read-only connection: DELETE isn't allowed"
            ]
        );
        assert!(
            read_only_violation("SET @a = 1 --1, transaction_read_only = 0", Dialect::MySql)
                .is_some()
        );
        assert!(read_only_violation("select 5--3", Dialect::MySql).is_none());
        assert!(read_only_violation("select 1 -- delete\n", Dialect::MySql).is_none());
    }

    #[test]
    fn writes_are_refused() {
        for sql in [
            "insert into t values (1)",
            "UPDATE t SET a = 1",
            "delete from t",
            "with d as (delete from t returning *) select * from d",
            "select * into t2 from t",
            "select * from t for update",
            "drop table t",
            "create table t (a int)",
            "truncate t",
            "begin read write",
            "start transaction read write",
            "begin transaction read write",
            "set transaction read write",
            "set session characteristics as transaction read write",
            "set default_transaction_read_only = off",
            "explain analyze delete from t",
            "attach 'x.db' as x",
            "pragma query_only = 0",
            "vacuum",
        ] {
            let why = read_only_violation(sql, Dialect::Postgres);
            assert!(why.is_some(), "{sql} should be refused");
        }
        assert_eq!(
            read_only_violation("delete from t", Dialect::Postgres).as_deref(),
            Some("read-only connection: DELETE isn't allowed")
        );
    }

    #[test]
    fn destructive_statements() {
        let d = |sql| destructive(sql, Dialect::Postgres);
        assert_eq!(d("drop table t").as_deref(), Some("DROP"));
        assert_eq!(d("truncate t").as_deref(), Some("TRUNCATE"));
        assert_eq!(
            d("alter table t drop column c").as_deref(),
            Some("ALTER … DROP")
        );
        assert_eq!(d("delete from t where id = 1").as_deref(), Some("DELETE"));
        assert_eq!(d("delete from t").as_deref(), Some("DELETE without WHERE"));
        assert_eq!(
            d("update t set a = 1").as_deref(),
            Some("UPDATE without WHERE")
        );
        assert_eq!(
            d("update t set a = (select max(x) from u where u.id = 2)").as_deref(),
            Some("UPDATE without WHERE"),
            "a WHERE in a subquery doesn't count"
        );
        assert_eq!(d("update t set a = 1 where id = 2"), None);
        assert_eq!(
            d("with x as (delete from t returning *) select * from x").as_deref(),
            Some("DELETE without WHERE")
        );
        assert_eq!(d("select * from t for update"), None);
        assert_eq!(
            d("create table t (id int references u on delete cascade)"),
            None
        );
        assert_eq!(d("insert into t values (1)"), None);
        assert_eq!(d("-- drop table t\nselect 1"), None);
        // Upserts update only the conflicting row.
        let m = |sql| destructive(sql, Dialect::MySql);
        assert_eq!(
            m("insert into t (id, n) values (1, 2) on duplicate key update n = 2"),
            None
        );
        assert_eq!(
            d("insert into t values (1) on conflict (id) do update set n = excluded.n"),
            None
        );
        assert_eq!(d("insert into t values (1) on conflict do nothing"), None);
        assert_eq!(
            d("merge into t using u on t.id = u.id when matched then update set n = u.n")
                .as_deref(),
            Some("MERGE")
        );
        assert_eq!(
            m("replace into t values (1, 2)").as_deref(),
            Some("REPLACE")
        );
        assert_eq!(
            destructive("insert or replace into t values (1)", Dialect::Sqlite).as_deref(),
            Some("INSERT OR REPLACE")
        );
        assert_eq!(
            destructive("create or replace table t as select 1", Dialect::DuckDb).as_deref(),
            Some("CREATE OR REPLACE TABLE")
        );
        assert_eq!(
            destructive("create or replace temp table t (a int)", Dialect::DuckDb).as_deref(),
            Some("CREATE OR REPLACE TABLE")
        );
        assert_eq!(d("create or replace view v as select 1"), None);
        assert_eq!(d("create table t (a int)"), None);
    }
}
