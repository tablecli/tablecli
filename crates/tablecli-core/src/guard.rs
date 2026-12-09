//! Read-only mode: which statements may run on a read-only connection.
//!
//! The database enforces read-only mode where it can (adapters read
//! [`READ_ONLY_OPTION`]); this check runs first in the application, so it
//! also covers adapters without a server-side mode and closes session-level
//! escape hatches such as `BEGIN READ WRITE`.

use crate::dialect::Dialect;
use crate::tokens::{Token, TokenKind, tokenize};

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

/// Functions refused wherever they are called, because calling one
/// changes something a read-only transaction doesn't protect, or isn't
/// seen as a write by its first word: a setting, the server's state or
/// its files, another session, a sequence, a large object, statistics, or
/// another server.
///
/// The PostgreSQL names are taken from its documentation (version 19),
/// section by section, alphabetically within each: every function of the
/// section that acts is listed, those that only report are not
/// (`current_setting`, `pg_logical_slot_peek_changes`, `currval`, `lo_get`,
/// the functions that read the server's files).
const FUNCTIONS: &[&str] = &[
    // Configuration settings: can switch the read-only mode off.
    "set_config",
    // Server signaling: other sessions, the configuration, the log.
    "pg_cancel_backend",
    "pg_log_backend_memory_contexts",
    "pg_reload_conf",
    "pg_rotate_logfile",
    "pg_terminate_backend",
    // Backup control.
    "pg_backup_start",
    "pg_backup_stop",
    "pg_create_restore_point",
    "pg_switch_wal",
    // Recovery control.
    "pg_promote",
    "pg_wal_replay_pause",
    "pg_wal_replay_resume",
    // Snapshot synchronization: a file on the server, a record in the log.
    "pg_export_snapshot",
    "pg_log_standby_snapshot",
    // Replication management: slots and origins made, moved, consumed or
    // dropped.
    "pg_copy_logical_replication_slot",
    "pg_copy_physical_replication_slot",
    "pg_create_logical_replication_slot",
    "pg_create_physical_replication_slot",
    "pg_drop_replication_slot",
    "pg_logical_emit_message",
    "pg_logical_slot_get_binary_changes",
    "pg_logical_slot_get_changes",
    "pg_replication_origin_advance",
    "pg_replication_origin_create",
    "pg_replication_origin_drop",
    "pg_replication_origin_session_reset",
    "pg_replication_origin_session_setup",
    "pg_replication_origin_xact_reset",
    "pg_replication_origin_xact_setup",
    "pg_replication_slot_advance",
    "pg_sync_replication_slots",
    // Collations and planner statistics.
    "pg_clear_attribute_stats",
    "pg_clear_extended_stats",
    "pg_clear_relation_stats",
    "pg_import_system_collations",
    "pg_restore_attribute_stats",
    "pg_restore_extended_stats",
    "pg_restore_relation_stats",
    // Index maintenance.
    "brin_desummarize_range",
    "brin_summarize_new_values",
    "brin_summarize_range",
    "gin_clean_pending_list",
    // Advisory locks: other sessions wait for them.
    "pg_advisory_lock",
    "pg_advisory_lock_shared",
    "pg_advisory_unlock",
    "pg_advisory_unlock_all",
    "pg_advisory_unlock_shared",
    "pg_advisory_xact_lock",
    "pg_advisory_xact_lock_shared",
    "pg_try_advisory_lock",
    "pg_try_advisory_lock_shared",
    "pg_try_advisory_xact_lock",
    "pg_try_advisory_xact_lock_shared",
    // Monitoring: counters set back to zero.
    "pg_stat_reset",
    "pg_stat_reset_backend_stats",
    "pg_stat_reset_replication_slot",
    "pg_stat_reset_shared",
    "pg_stat_reset_single_function_counters",
    "pg_stat_reset_single_table_counters",
    "pg_stat_reset_slru",
    "pg_stat_reset_subscription_stats",
    // Notifications: other sessions listen and act.
    "pg_notify",
    // Sequences.
    "nextval",
    "setval",
    // Large objects: made, written, removed, or copied to and from the
    // server's files.
    "lo_creat",
    "lo_create",
    "lo_export",
    "lo_from_bytea",
    "lo_import",
    "lo_put",
    "lo_truncate",
    "lo_truncate64",
    "lo_unlink",
    "lowrite",
    // adminpack (PostgreSQL 16 and older): the server's files.
    "pg_file_rename",
    "pg_file_sync",
    "pg_file_unlink",
    "pg_file_write",
    // dblink: a connection to another server, and what runs there.
    "dblink",
    "dblink_connect",
    "dblink_connect_u",
    "dblink_exec",
    "dblink_open",
    "dblink_send_query",
    // MySQL and MariaDB: a named lock other sessions wait for.
    "get_lock",
    // SQLite: loads code into the process.
    "load_extension",
    // T-SQL: a query run on another server, whatever it does there.
    "openquery",
    "openrowset",
    "opendatasource",
];

/// T-SQL statements that write or act on the server, by their first words,
/// none of them in [`WRITES`]. A batch may run one right after another
/// statement without `;` (`SELECT 1 DBCC CHECKIDENT(…)`), so they are
/// refused wherever they start. Most of these words are reserved in T-SQL
/// and so can't be bare names; those that aren't (`DISABLE`, `SEND`, …)
/// count only with the words that make them a statement.
const TSQL_STATEMENTS: &[&[&str]] = &[
    &["backup"],
    &["restore"],
    &["dbcc"],
    &["kill"],
    &["shutdown"],
    &["deny"],
    &["reconfigure"],
    &["setuser"],
    &["writetext"],
    &["updatetext"],
    &["receive"],
    &["disable", "trigger"],
    &["enable", "trigger"],
    &["send", "on", "conversation"],
    &["end", "conversation"],
    &["move", "conversation"],
    &["begin", "dialog"],
    &["begin", "conversation"],
];

fn is_word(t: &Token) -> bool {
    matches!(
        t.kind,
        TokenKind::Keyword | TokenKind::Identifier | TokenKind::Function | TokenKind::Type
    )
}

/// The first of [`TSQL_STATEMENTS`] in `tokens` (no whitespace or
/// comments), as its words in upper case. A word next to a `.` is part of a
/// qualified name (`t.backup`, `dbo.kill`), not a statement.
fn tsql_statement(sql: &str, tokens: &[Token]) -> Option<String> {
    let text = |i: usize| tokens.get(i).map(|t| &sql[t.range.clone()]);
    let word = |i: usize| {
        tokens
            .get(i)
            .filter(|t| is_word(t))
            .map(|t| sql[t.range.clone()].to_ascii_lowercase())
    };
    (0..tokens.len()).find_map(|i| {
        if i.checked_sub(1).and_then(text) == Some(".") || text(i + 1) == Some(".") {
            return None;
        }
        TSQL_STATEMENTS
            .iter()
            .find(|rule| {
                rule.iter()
                    .enumerate()
                    .all(|(k, w)| word(i + k).as_deref() == Some(*w))
            })
            .map(|rule| rule.join(" "))
    })
}

/// Why `sql` may not run on a read-only connection, or `None` if it only
/// reads. Conservative: a read that uses a listed word as a bare name is
/// refused too.
///
/// The statement's first word (whatever follows it, `EXEC(…)` included)
/// must be a known read; a statement that doesn't start with a word (or a
/// parenthesis) is refused, an empty one allowed. Comments, string literals
/// and quoted names are otherwise ignored, except MySQL executable comments
/// (`/*! … */`, `/*M! … */`), which are code and refused in every dialect
/// (an ODBC or plugin connection may reach MySQL). Functions that lift the
/// mode or act where a read-only transaction doesn't reach (`set_config`,
/// `pg_terminate_backend`, `dblink`, …, see `FUNCTIONS`) are refused by
/// name. In SQL Server and ANSI SQL (an ODBC connection may reach
/// SQL Server), the T-SQL statements that write or act on the server and
/// aren't in the list of writing words (`DBCC`, `KILL`, `BACKUP`, …) are
/// refused wherever they start, since T-SQL runs a statement that follows
/// another without `;`. Other functions with side effects, such as one defined
/// in the database, can't be seen here; the database's own read-only mode
/// catches those where it has one.
pub fn read_only_violation(sql: &str, dialect: Dialect) -> Option<String> {
    if dialect == Dialect::MongoDb {
        return crate::mongo::read_only_violation(sql);
    }
    sql_read_only_violation(sql, dialect)
}

/// Why this version of tablecli doesn't run `statement` on any connection
/// of `dialect`, whatever its settings: said before anything else (the
/// production confirmation, the read-only check), as a confirmation that
/// leads to a refusal would mislead. Today a MongoDB method that writes
/// (`insertOne`, …), which the adapter refuses (milestone 35 writes);
/// `None` for everything else, every SQL statement included. The guards
/// that follow still know these statements as writes, for when they run.
pub fn unsupported(statement: &str, dialect: Dialect) -> Option<String> {
    match dialect {
        Dialect::MongoDb => crate::mongo::unsupported(statement),
        _ => None,
    }
}

/// [`read_only_violation`] for the SQL dialects.
fn sql_read_only_violation(sql: &str, dialect: Dialect) -> Option<String> {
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
    // T-SQL statements that may follow a read without `;`. ODBC may reach
    // SQL Server, so the ANSI dialect is checked too.
    if matches!(dialect, Dialect::SqlServer | Dialect::Ansi)
        && let Some(s) = tsql_statement(sql, &tokens)
    {
        return refuse(&s);
    }
    // Bare words, minus function calls (`replace(…)` is a string function).
    // In T-SQL `EXEC('…')` and `EXECUTE (@sql)` are no calls: they run a
    // string as a batch, so they count with their parenthesis.
    let tsql = matches!(dialect, Dialect::SqlServer | Dialect::Ansi);
    let words: Vec<String> = tokens
        .iter()
        .enumerate()
        .filter(|(i, t)| {
            let text = &sql[t.range.clone()];
            matches!(t.kind, TokenKind::Keyword | TokenKind::Identifier)
                && tokens
                    .get(i + 1)
                    .is_none_or(|n| &sql[n.range.clone()] != "(")
                || tsql
                    && is_word(t)
                    && (text.eq_ignore_ascii_case("exec") || text.eq_ignore_ascii_case("execute"))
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
    if dialect == Dialect::MongoDb {
        return crate::mongo::destructive(sql);
    }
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
///
/// `ROLLBACK [WORK | TRANSACTION] TO [SAVEPOINT] x` keeps the transaction
/// open; `COMMIT`, `ROLLBACK`, `END` or `ABORT` `… AND CHAIN` ends one and
/// opens the next, so it leaves one open (`AND NO CHAIN` doesn't). In SQL
/// Server `ROLLBACK TRAN[SACTION] name` rolls back to a savepoint or the
/// whole transaction, depending on what `name` was given to, which the
/// text doesn't say: it is taken for a savepoint, the way it is mostly
/// used (a plain `ROLLBACK` ends the transaction).
///
/// `BEGIN` opens a transaction alone or followed by what may follow it as
/// a transaction statement (`WORK`, `TRANSACTION`, `TRAN`, SQLite's
/// `DEFERRED`, `IMMEDIATE` and `EXCLUSIVE`, Postgres' modes, SQL Server's
/// `DISTRIBUTED`). Followed by anything else it is a block, not a
/// transaction: SQL Server's `BEGIN TRY`, `BEGIN … END` and `BEGIN DIALOG`.
pub fn transaction_effect(sql: &str) -> Option<bool> {
    let lower = sql.trim_start().to_ascii_lowercase();
    let mut words = lower
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .filter(|w| !w.is_empty());
    let first = words.next()?;
    let second = words.next();
    match first {
        "begin" => match second {
            None
            | Some(
                "work" | "transaction" | "tran" | "deferred" | "immediate" | "exclusive"
                | "isolation" | "read" | "not" | "deferrable" | "distributed",
            ) => Some(true),
            Some(_) => None,
        },
        "start" if second == Some("transaction") => Some(true),
        "commit" | "rollback" | "end" | "abort" => {
            let (named, next) = match second {
                Some("work") => (false, words.next()),
                Some("transaction" | "tran") => (true, words.next()),
                other => (false, other),
            };
            let rollback = matches!(first, "rollback" | "abort");
            match next {
                Some("to") if rollback => None,
                Some("and") => Some(words.next() == Some("chain")),
                // MySQL's `ROLLBACK [NO] RELEASE` ends it.
                Some(w) if named && first == "rollback" && !matches!(w, "release" | "no") => None,
                _ => Some(false),
            }
        }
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

    /// `BEGIN` as a transaction statement, in every dialect's form, and
    /// SQL Server's blocks that start with the same word (26.2).
    #[test]
    fn begin_opens_a_transaction_and_a_block_does_not() {
        for sql in [
            "begin",
            "BEGIN;",
            "  begin  ",
            "begin work",
            "BEGIN TRANSACTION",
            "begin transaction isolation level serializable",
            "BEGIN TRAN",
            "begin tran t1",
            "BEGIN TRANSACTION @name WITH MARK 'x'",
            "BEGIN DISTRIBUTED TRANSACTION",
            "begin deferred",
            "BEGIN IMMEDIATE TRANSACTION",
            "begin exclusive",
            "BEGIN ISOLATION LEVEL READ COMMITTED",
            "begin read only",
            "BEGIN READ WRITE",
            "begin not deferrable",
            "BEGIN DEFERRABLE",
        ] {
            assert_eq!(transaction_effect(sql), Some(true), "{sql}");
        }
        for sql in [
            "BEGIN TRY SELECT 1 END TRY BEGIN CATCH SELECT 2 END CATCH",
            "begin try\n  insert into t values (1)\nend try\nbegin catch\nend catch",
            "BEGIN SELECT 1 END",
            "begin\n  update t set a = 1\nend",
            "BEGIN INSERT INTO t VALUES (1); BEGIN TRANSACTION; END",
            "BEGIN DIALOG CONVERSATION @h FROM SERVICE s TO SERVICE 't'",
            "BEGIN CONVERSATION TIMER (@h) TIMEOUT = 60",
            "begin atomic select 1; end",
            "begin_date",
        ] {
            assert_eq!(transaction_effect(sql), None, "{sql}");
        }
    }

    /// Every way to roll back to a savepoint keeps the transaction open, and
    /// a chained end opens the next one (25.4).
    #[test]
    fn savepoints_and_chains() {
        for sql in [
            "rollback to a",
            "ROLLBACK TO SAVEPOINT a",
            "ROLLBACK TRANSACTION TO SAVEPOINT a",
            "rollback work to savepoint a",
            "rollback transaction to a",
            "abort to savepoint a",
            // SQL Server: a name after `ROLLBACK TRAN[SACTION]` is taken
            // for a savepoint's.
            "ROLLBACK TRANSACTION sp1",
            "rollback tran @name",
        ] {
            assert_eq!(transaction_effect(sql), None, "{sql}");
        }
        for sql in [
            "COMMIT AND CHAIN",
            "commit work and chain",
            "ROLLBACK AND CHAIN",
            "rollback transaction and chain",
            "end and chain",
            "abort work and chain",
        ] {
            assert_eq!(transaction_effect(sql), Some(true), "{sql}");
        }
        for sql in [
            "commit and no chain",
            "ROLLBACK AND NO CHAIN",
            "rollback work",
            "rollback transaction",
            "ROLLBACK TRAN",
            "commit transaction",
            "commit tran t1",
            "rollback release",
            "rollback work no release",
            "end transaction",
            "abort",
        ] {
            assert_eq!(transaction_effect(sql), Some(false), "{sql}");
        }
    }

    fn allowed(sql: &str) -> bool {
        read_only_violation(sql, Dialect::Postgres).is_none()
    }

    /// A name listed twice would be a slip of the hand; one written with a
    /// capital would never match, since names are compared in lower case.
    #[test]
    fn the_function_list_has_each_name_once_in_lower_case() {
        let mut seen = std::collections::HashSet::new();
        for name in FUNCTIONS {
            assert!(seen.insert(name), "{name} is listed twice");
            assert_eq!(*name, name.to_ascii_lowercase(), "{name}");
        }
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
            // Functions that only report, next to ones that are refused.
            "select current_setting('search_path')",
            "select * from pg_logical_slot_peek_changes('s', null, null)",
            "select currval('s')",
            "select lo_get(1)",
            "select pg_is_in_recovery()",
            "select 'pg_notify' as s",
        ] {
            assert!(allowed(sql), "{sql}");
        }
        // MySQL: plain comments, and reads with `#` comments, pass.
        for sql in [
            "select 1 /* not ! executable */",
            "select 1 # x",
            "show tables",
            "select is_free_lock('jobs')",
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
            // One of each group of the list.
            ("select pg_reload_conf()", Dialect::Postgres),
            ("select pg_backup_start('x')", Dialect::Postgres),
            ("select pg_wal_replay_pause()", Dialect::Postgres),
            ("select pg_export_snapshot()", Dialect::Postgres),
            (
                "select * from pg_logical_slot_get_changes('s', null, null)",
                Dialect::Postgres,
            ),
            ("select pg_drop_replication_slot('s')", Dialect::Postgres),
            (
                "select pg_clear_relation_stats('public', 't')",
                Dialect::Postgres,
            ),
            ("select brin_summarize_new_values('i')", Dialect::Postgres),
            ("select pg_advisory_lock(1)", Dialect::Postgres),
            ("select pg_try_advisory_xact_lock(1, 2)", Dialect::Postgres),
            ("select pg_stat_reset()", Dialect::Postgres),
            ("select pg_notify('jobs', 'run')", Dialect::Postgres),
            ("select setval('s', 1)", Dialect::Postgres),
            ("select lowrite(0, 'x')", Dialect::Postgres),
            ("select lo_truncate(0, 0)", Dialect::Postgres),
            (
                "select pg_file_unlink('postgresql.conf')",
                Dialect::Postgres,
            ),
            ("select dblink_connect('c', 'host=x')", Dialect::Postgres),
            (
                "select dblink_open('c', 'cur', 'select 1')",
                Dialect::Postgres,
            ),
            ("select get_lock('jobs', 10)", Dialect::MySql),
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

    /// T-SQL: a statement may follow another without `;`. Those that write
    /// or act on the server are refused wherever they start (25.2).
    #[test]
    fn tsql_statements_after_a_read_are_refused() {
        let statements = [
            ("dbcc checkident('dbo.r2', reseed, 500)", "DBCC"),
            ("kill 53", "KILL"),
            ("shutdown with nowait", "SHUTDOWN"),
            ("backup database app to disk = 'x.bak'", "BACKUP"),
            ("restore database app from disk = 'x.bak'", "RESTORE"),
            ("disable trigger tr on dbo.t", "DISABLE TRIGGER"),
            ("enable trigger all on database", "ENABLE TRIGGER"),
            ("deny select on dbo.t to public", "DENY"),
            ("reconfigure", "RECONFIGURE"),
            ("RECONFIGURE WITH OVERRIDE", "RECONFIGURE"),
            ("setuser 'guest'", "SETUSER"),
            ("writetext dbo.t.c @p 'x'", "WRITETEXT"),
            ("updatetext dbo.t.c @p 0 null 'x'", "UPDATETEXT"),
            ("receive top (1) * from dbo.q", "RECEIVE"),
            ("send on conversation @h ('x')", "SEND ON CONVERSATION"),
            ("end conversation @h", "END CONVERSATION"),
        ];
        for (statement, word) in statements {
            for lead in ["select 1", "set nocount on", "SELECT * FROM t WHERE a = 1"] {
                for dialect in [Dialect::SqlServer, Dialect::Ansi] {
                    let sql = format!("{lead} {statement}");
                    assert_eq!(
                        read_only_violation(&sql, dialect),
                        Some(format!("read-only connection: {word} isn't allowed")),
                        "{sql} ({dialect:?})"
                    );
                }
            }
        }
        // Reads that only name such a word pass: quoted, qualified, a
        // string, a comment, a common word that starts no statement here.
        for sql in [
            "select [backup], [kill] from t",
            "select \"dbcc\" from t",
            "select t.backup, s.restore from t join s on t.id = s.id",
            "select * from dbo.kill",
            "select 'dbcc checkident' as s",
            "select 1 -- kill 53",
            "select disable, enable from t",
            "select send from t",
            "select * from t join u send on t.id = send.id",
        ] {
            assert_eq!(read_only_violation(sql, Dialect::SqlServer), None, "{sql}");
        }
        // Other dialects have no such statements: Postgres reads them as
        // names.
        assert_eq!(
            read_only_violation("select backup, kill from t", Dialect::Postgres),
            None
        );
    }

    /// `EXEC('…')` and `EXECUTE (@sql)` run a string as a batch: a
    /// statement, not a function call, wherever they appear. Calls that
    /// reach another server are refused by name. The string functions the
    /// exemption for `name(` exists for still pass (completes 25.2).
    #[test]
    fn exec_with_a_parenthesis_is_refused_after_a_read() {
        for dialect in [Dialect::SqlServer, Dialect::Ansi] {
            for (sql, why) in [
                ("select 1 exec('delete from dbo.r2')", "EXEC"),
                ("select 1 EXEC ('delete from dbo.r2')", "EXEC"),
                ("select 1 execute('delete from dbo.r2')", "EXECUTE"),
                ("set nocount on exec (@sql)", "EXEC"),
                ("select 1 exec(@a + @b)", "EXEC"),
                ("select 1 exec('delete from t') at linked", "EXEC"),
                (
                    "select * from openquery(srv, 'delete from t')",
                    "OPENQUERY()",
                ),
                (
                    "select * from openrowset('MSOLEDBSQL', 'x'; 'u'; 'p', 'select 1')",
                    "OPENROWSET()",
                ),
                (
                    "select * from opendatasource('MSOLEDBSQL', 'x').db.dbo.t",
                    "OPENDATASOURCE()",
                ),
                ("select 1 dbcc(checkident)", "DBCC"),
            ] {
                assert_eq!(
                    read_only_violation(sql, dialect),
                    Some(format!("read-only connection: {why} isn't allowed")),
                    "{sql} ({dialect:?})"
                );
            }
            for sql in [
                "select replace(a, 'x', 'y') from t",
                "select left(a, 2), right(a, 1) from t",
                "select 'exec(1)' as s",
                "select \"exec\" from t",
            ] {
                assert_eq!(
                    read_only_violation(sql, dialect),
                    None,
                    "{sql} ({dialect:?})"
                );
            }
        }
        // MySQL's string functions named like writes still pass.
        for sql in [
            "select insert('abc', 1, 1, 'x')",
            "select truncate(1.5, 0)",
            "select replace('a', 'a', 'b')",
        ] {
            assert_eq!(read_only_violation(sql, Dialect::MySql), None, "{sql}");
        }
        // Postgres `EXECUTE stmt(1)` as a later word was refused already.
        assert!(read_only_violation("explain analyze execute s(1)", Dialect::Postgres).is_some());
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
