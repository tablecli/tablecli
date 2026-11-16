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
];

/// Why `sql` may not run on a read-only connection, or `None` if it only
/// reads. Conservative: a read that uses a listed word as a bare name is
/// refused too. Comments, string literals and quoted names are ignored.
/// Functions with side effects can't be seen here; the database's own
/// read-only mode catches those where it has one.
pub fn read_only_violation(sql: &str, dialect: Dialect) -> Option<String> {
    let tokens: Vec<_> = tokenize(sql, dialect)
        .into_iter()
        .filter(|t| !matches!(t.kind, TokenKind::Whitespace | TokenKind::Comment))
        .collect();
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
    let first = words.first()?;
    let refuse = |word: &str| {
        Some(format!(
            "read-only connection: {} isn't allowed",
            word.to_ascii_uppercase()
        ))
    };
    if !READS.contains(&first.as_str()) {
        return refuse(first);
    }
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
    if changes_mode
        && let Some(w) = words.iter().find(|w| {
            MODE_CHANGES.contains(&w.as_str()) && !(begins && w.as_str() == "transaction")
        })
    {
        return refuse(&format!("{first} … {w}"));
    }
    None
}

/// Why `sql` destroys data, or `None`: `DROP`, `TRUNCATE`, `ALTER … DROP`,
/// any `DELETE`, and an `UPDATE` without a `WHERE` (at the statement's own
/// level, not in a subquery). Used to ask before running on connections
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
    match first {
        "drop" | "truncate" => return Some(first.to_ascii_uppercase()),
        "alter" if has("drop") => return Some("ALTER … DROP".into()),
        _ => {}
    }
    // The UPDATE or DELETE itself (also after a WITH), and whether a WHERE
    // follows it at the same depth.
    for (i, (w, d)) in words.iter().enumerate() {
        if w != "update" && w != "delete" {
            continue;
        }
        // `… FOR UPDATE`, `ON DELETE CASCADE` aren't statements.
        if i > 0 && matches!(words[i - 1].0.as_str(), "for" | "on") {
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
        ] {
            assert!(allowed(sql), "{sql}");
        }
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
    }
}
