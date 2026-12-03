//! The MySQL and MariaDB dashboard (milestone 28.6): its pages, written
//! for the server the connection reaches.
//!
//! Before writing them it looks, on the connection's side session (never
//! the one that runs statements), at the flavour (`version()` says
//! `MariaDB`), at whether the performance schema is on, at what the user
//! may read (the `PROCESS` privilege, `SELECT` on the performance schema),
//! and at whether the server replicates. The two flavours keep the same
//! facts in different places:
//!
//! | What | MySQL 8 | MariaDB |
//! |---|---|---|
//! | status counters | `performance_schema.global_status` (also with the performance schema off) | `information_schema.GLOBAL_STATUS` |
//! | sessions | `performance_schema.processlist` (`information_schema.PROCESSLIST` is deprecated, and used only with the performance schema off) | `information_schema.PROCESSLIST` |
//! | who blocks whom | `performance_schema.data_lock_waits` | `information_schema.INNODB_LOCK_WAITS` (gone from MySQL 8) |
//! | statement digests | `performance_schema.events_statements_summary_by_digest` | the same, when the performance schema is on (off by default) |
//! | this server as a replica | `performance_schema.replication_*` | `information_schema.SLAVE_STATUS`, or `SHOW ALL SLAVES STATUS` before it existed |
//!
//! A page the user or the server can't give is a note saying what it
//! needs, or says in its line what it can't show. Every query passes the
//! read-only guard as it is; the row actions (`KILL QUERY`, `KILL`) say
//! they write.

use mysql_async::Conn;
use mysql_async::prelude::Queryable;
use tablecli_core::Result;
use tablecli_core::dashboard::{Dashboard, Figure, Maintenance, Page, Unit};

use crate::query_error;

/// What the dashboard depends on, as the server says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Server {
    pub(crate) flavour: Flavour,
    /// `@@performance_schema`.
    pub(crate) performance_schema: bool,
    /// The user has `PROCESS`: it sees every session and InnoDB's
    /// transactions.
    pub(crate) process: bool,
    /// Whether who blocks whom can be read.
    pub(crate) locks: Locks,
    /// Whether the statement digests can be read.
    pub(crate) digests: Digests,
    /// This server replicates from a source, and where that is said.
    pub(crate) replica: Replica,
    /// Replicas read this server's binary log (seen as `Binlog Dump`
    /// sessions, which need `PROCESS` to be seen).
    pub(crate) source: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Flavour {
    MySql,
    MariaDb,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Locks {
    Ready,
    /// `information_schema.INNODB_TRX` needs `PROCESS`.
    NoProcess,
    /// MySQL: `data_lock_waits` is empty with the performance schema off.
    PerformanceSchemaOff,
    /// MySQL: no `SELECT` on `performance_schema.data_lock_waits`.
    NoGrant,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Digests {
    Ready,
    PerformanceSchemaOff,
    /// No `SELECT` on the digest table.
    NoGrant,
    /// The `statements_digest` consumer is disabled.
    ConsumerOff,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Replica {
    No,
    /// In tables (MySQL's performance schema, MariaDB's
    /// `information_schema.SLAVE_STATUS`).
    Tables,
    /// MariaDB without `information_schema.SLAVE_STATUS` (before 11.6):
    /// only `SHOW ALL SLAVES STATUS` says it.
    Show,
}

/// Whether `sql` runs for this user: a server error (no privilege, no such
/// table) is `false`; a lost connection is an error.
async fn readable(conn: &mut Conn, sql: &str) -> Result<bool> {
    match conn.query_drop(sql).await {
        Ok(()) => Ok(true),
        Err(mysql_async::Error::Server(_)) => Ok(false),
        Err(e) => Err(query_error(e)),
    }
}

/// A count, or 0 when it can't be read.
async fn count(conn: &mut Conn, sql: &str) -> Result<u64> {
    match conn.query_first::<u64, _>(sql).await {
        Ok(n) => Ok(n.unwrap_or(0)),
        Err(mysql_async::Error::Server(_)) => Ok(0),
        Err(e) => Err(query_error(e)),
    }
}

/// Learns what [`pages`] depends on, on `conn` (the side session).
pub(crate) async fn server(conn: &mut Conn) -> Result<Server> {
    let (version, ps, slave_status): (String, u64, u64) = conn
        .query_first(
            "SELECT version(), @@performance_schema, \
                    (SELECT COUNT(*) FROM information_schema.TABLES \
                      WHERE TABLE_SCHEMA = 'information_schema' AND TABLE_NAME = 'SLAVE_STATUS')",
        )
        .await
        .map_err(query_error)?
        .unwrap_or_default();
    let flavour = if version.to_ascii_lowercase().contains("mariadb") {
        Flavour::MariaDb
    } else {
        Flavour::MySql
    };
    let performance_schema = ps != 0;
    let process = readable(conn, "SELECT 1 FROM information_schema.INNODB_TRX LIMIT 1").await?;
    let locks = match flavour {
        _ if !process => Locks::NoProcess,
        Flavour::MariaDb => Locks::Ready,
        Flavour::MySql if !performance_schema => Locks::PerformanceSchemaOff,
        Flavour::MySql => {
            let waits = readable(
                conn,
                "SELECT 1 FROM performance_schema.data_lock_waits LIMIT 1",
            )
            .await?;
            let locks =
                readable(conn, "SELECT 1 FROM performance_schema.data_locks LIMIT 1").await?;
            if waits && locks {
                Locks::Ready
            } else {
                Locks::NoGrant
            }
        }
    };
    let digests = if !performance_schema {
        Digests::PerformanceSchemaOff
    } else if !readable(
        conn,
        "SELECT 1 FROM performance_schema.events_statements_summary_by_digest LIMIT 1",
    )
    .await?
    {
        Digests::NoGrant
    } else {
        // The consumer table may be closed to a user who reads the
        // digests: then they are taken as collected.
        let enabled: Option<String> = conn
            .query_first(
                "SELECT ENABLED FROM performance_schema.setup_consumers \
                  WHERE NAME = 'statements_digest'",
            )
            .await
            .unwrap_or(None);
        if enabled.is_some_and(|e| e.eq_ignore_ascii_case("no")) {
            Digests::ConsumerOff
        } else {
            Digests::Ready
        }
    };
    let replica = match flavour {
        Flavour::MySql => {
            let channels = count(
                conn,
                "SELECT COUNT(*) FROM performance_schema.replication_connection_configuration",
            )
            .await?;
            if channels > 0 {
                Replica::Tables
            } else {
                Replica::No
            }
        }
        Flavour::MariaDb if slave_status > 0 => {
            let channels =
                count(conn, "SELECT COUNT(*) FROM information_schema.SLAVE_STATUS").await?;
            if channels > 0 {
                Replica::Tables
            } else {
                Replica::No
            }
        }
        Flavour::MariaDb => match conn
            .query::<mysql_async::Row, _>("SHOW ALL SLAVES STATUS")
            .await
        {
            Ok(rows) if !rows.is_empty() => Replica::Show,
            Ok(_) | Err(mysql_async::Error::Server(_)) => Replica::No,
            Err(e) => return Err(query_error(e)),
        },
    };
    let sessions = processlist(flavour, performance_schema);
    let source = count(
        conn,
        &format!("SELECT COUNT(*) FROM {sessions} WHERE COMMAND LIKE 'Binlog Dump%'"),
    )
    .await?
        > 0;
    Ok(Server {
        flavour,
        performance_schema,
        process,
        locks,
        digests,
        replica,
        source,
    })
}

/// The process list: MySQL's performance schema table when it is on
/// (`information_schema.PROCESSLIST` is deprecated there and warns), the
/// `information_schema` one otherwise.
fn processlist(flavour: Flavour, performance_schema: bool) -> &'static str {
    if flavour == Flavour::MySql && performance_schema {
        "performance_schema.processlist"
    } else {
        "information_schema.PROCESSLIST"
    }
}

/// What a user without `PROCESS` can't see, said on the pages it affects.
const NO_PROCESS: &str = "Your user sees its own sessions only: it needs the PROCESS \
     privilege to see every session (GRANT PROCESS ON *.* TO …).";

/// How to turn the performance schema on.
const PERFORMANCE_SCHEMA_ON: &str = "The performance schema is off on this server. It is \
     turned on at server start: performance_schema = ON in the [mysqld] section of the \
     server's configuration file (or --performance-schema=ON), then a restart.";

/// `about`, with what the user can't see when it can't.
fn about(text: &str, server: &Server) -> String {
    if server.process {
        text.to_owned()
    } else {
        format!("{text} {NO_PROCESS}")
    }
}

/// `x` (bytes) as text in the largest binary unit that fits, in SQL both
/// flavours have.
fn pretty_bytes(x: &str) -> String {
    format!(
        "CASE WHEN {x} >= 1073741824 THEN CONCAT(ROUND({x} / 1073741824, 1), ' GiB') \
              WHEN {x} >= 1048576 THEN CONCAT(ROUND({x} / 1048576, 1), ' MiB') \
              WHEN {x} >= 1024 THEN CONCAT(ROUND({x} / 1024, 1), ' KiB') \
              ELSE CONCAT({x}, ' bytes') END"
    )
}

/// The pages for `server`.
pub(crate) fn pages(server: &Server) -> Dashboard {
    let mut pages = vec![
        overview(server),
        sessions(server),
        locks(server),
        tables(),
        queries(server),
    ];
    if let Some(p) = replication(server) {
        pages.push(p);
    }
    if let Some(p) = replicas(server) {
        pages.push(p);
    }
    pages.push(maintenance(server));
    Dashboard { pages }
}

/// Status variables read by the overview: (column, variable name in upper
/// case). MariaDB writes the names in upper case, MySQL in mixed case.
const STATUS: &[(&str, &str)] = &[
    ("uptime", "UPTIME"),
    ("connections", "THREADS_CONNECTED"),
    ("running", "THREADS_RUNNING"),
    ("max_used_connections", "MAX_USED_CONNECTIONS"),
    ("questions", "QUESTIONS"),
    ("slow_queries", "SLOW_QUERIES"),
    ("pool_reads", "INNODB_BUFFER_POOL_READS"),
    ("pool_requests", "INNODB_BUFFER_POOL_READ_REQUESTS"),
    ("pool_data", "INNODB_BUFFER_POOL_BYTES_DATA"),
    ("row_lock_waits", "INNODB_ROW_LOCK_WAITS"),
    ("aborted_connects", "ABORTED_CONNECTS"),
    ("bytes_received", "BYTES_RECEIVED"),
    ("bytes_sent", "BYTES_SENT"),
];

fn overview(server: &Server) -> Page {
    // `SHOW GLOBAL STATUS` can't be a subquery: the same values are in a
    // table on both flavours. MySQL fills `performance_schema.global_status`
    // also with the performance schema off.
    let table = match server.flavour {
        Flavour::MySql => "performance_schema.global_status",
        Flavour::MariaDb => "information_schema.GLOBAL_STATUS",
    };
    let pivot: Vec<String> = STATUS
        .iter()
        .map(|(column, name)| {
            format!(
                "MAX(CASE WHEN UPPER(VARIABLE_NAME) = '{name}' \
                 THEN CAST(VARIABLE_VALUE AS UNSIGNED) END) AS {column}"
            )
        })
        .collect();
    let names: Vec<String> = STATUS.iter().map(|(_, n)| format!("'{n}'")).collect();
    let sql = format!(
        "SELECT version() AS version,
       s.uptime,
       s.connections,
       @@max_connections AS max_connections,
       s.running,
       s.max_used_connections,
       s.questions,
       s.slow_queries,
       GREATEST(0, ROUND(100 - 100 * s.pool_reads / NULLIF(s.pool_requests, 0), 2))
         AS buffer_pool_hit_ratio,
       s.pool_data AS buffer_pool_data,
       @@innodb_buffer_pool_size AS buffer_pool_size,
       s.row_lock_waits,
       s.aborted_connects,
       s.bytes_received,
       s.bytes_sent
  FROM (SELECT {}
          FROM {table}
         WHERE UPPER(VARIABLE_NAME) IN ({})) s",
        pivot.join(",\n               "),
        names.join(", ")
    );
    Page::figures(
        "Overview",
        "The server at a glance",
        "Connections of max_connections, queries per second, and since the server \
         started: slow queries, the InnoDB buffer pool's hit ratio, row lock waits and \
         refused connections.",
        &sql,
        vec![
            Figure::new("version", "Version", Unit::Text),
            Figure::new("uptime", "Up for", Unit::Seconds),
            Figure::new("connections", "Connections", Unit::Count).of("max_connections"),
            Figure::new("running", "Running", Unit::Count),
            Figure::new("max_used_connections", "Most connections", Unit::Count)
                .of("max_connections"),
            Figure::new("questions", "Queries", Unit::Count).counter(),
            Figure::new("slow_queries", "Slow queries", Unit::Count),
            Figure::new("buffer_pool_hit_ratio", "Buffer pool hits", Unit::Percent),
            Figure::new("buffer_pool_data", "Buffer pool data", Unit::Bytes).of("buffer_pool_size"),
            Figure::new("row_lock_waits", "Row lock waits", Unit::Count),
            Figure::new("aborted_connects", "Refused connections", Unit::Count),
            Figure::new("bytes_received", "Received", Unit::Bytes).counter(),
            Figure::new("bytes_sent", "Sent", Unit::Bytes).counter(),
        ],
    )
}

fn sessions(server: &Server) -> Page {
    let table = processlist(server.flavour, server.performance_schema);
    let sql = format!(
        "SELECT ID AS id,
       USER AS `user`,
       HOST AS host,
       DB AS db,
       CASE WHEN ID = CONNECTION_ID() THEN 'tablecli (this dashboard)'
            ELSE COMMAND END AS command,
       TIME AS seconds,
       STATE AS state,
       INFO AS query
  FROM {table}
 WHERE COMMAND <> 'Daemon'
 ORDER BY COMMAND = 'Sleep', TIME DESC, ID"
    );
    Page::rows(
        "Sessions",
        "Who is connected and what runs",
        &about(
            &format!(
                "One row per session ({table}): running ones first, the longest first; \
                 seconds is how long the session has been in its state."
            ),
            server,
        ),
        &sql,
    )
    .action(
        "Kill the query",
        "Stops the statement the session runs (KILL QUERY); the session stays connected",
        "KILL QUERY {id}",
        true,
    )
    .action(
        "Kill the session",
        "Disconnects the session (KILL); its open transaction is rolled back",
        "KILL {id}",
        true,
    )
}

fn locks(server: &Server) -> Page {
    const NAME: &str = "Locks";
    const TITLE: &str = "Who waits for whom";
    let sql = match (server.locks, server.flavour) {
        (Locks::NoProcess, _) => {
            return Page::note(
                NAME,
                TITLE,
                "Your user can't read InnoDB's transactions.",
                "This page reads information_schema.INNODB_TRX, which needs the PROCESS \
                 privilege. An administrator grants it with:\n\n    \
                 GRANT PROCESS ON *.* TO 'user'@'host';",
            );
        }
        (Locks::PerformanceSchemaOff, _) => {
            return Page::note(
                NAME,
                TITLE,
                "MySQL keeps InnoDB's lock waits in the performance schema, which is off.",
                &format!(
                    "This page reads performance_schema.data_lock_waits, which stays empty \
                     while the performance schema is off. {PERFORMANCE_SCHEMA_ON}"
                ),
            );
        }
        (Locks::NoGrant, _) => {
            return Page::note(
                NAME,
                TITLE,
                "Your user can't read the performance schema's lock tables.",
                "This page reads performance_schema.data_lock_waits and data_locks. An \
                 administrator grants that with:\n\n    \
                 GRANT SELECT ON performance_schema.* TO 'user'@'host';",
            );
        }
        (Locks::Ready, Flavour::MySql) => {
            "SELECT r.trx_mysql_thread_id AS waiting_id,
       TIMESTAMPDIFF(SECOND, r.trx_wait_started, NOW()) AS waiting_seconds,
       b.trx_mysql_thread_id AS blocking_id,
       TIMESTAMPDIFF(SECOND, b.trx_started, NOW()) AS blocking_transaction_seconds,
       CONCAT(l.OBJECT_SCHEMA, '.', l.OBJECT_NAME) AS locked_table,
       l.LOCK_MODE AS wanted_mode,
       r.trx_query AS waiting_query,
       b.trx_query AS blocking_query
  FROM performance_schema.data_lock_waits w
  JOIN information_schema.INNODB_TRX r ON r.trx_id = w.REQUESTING_ENGINE_TRANSACTION_ID
  JOIN information_schema.INNODB_TRX b ON b.trx_id = w.BLOCKING_ENGINE_TRANSACTION_ID
  LEFT JOIN performance_schema.data_locks l ON l.ENGINE_LOCK_ID = w.REQUESTING_ENGINE_LOCK_ID
 ORDER BY waiting_seconds DESC, waiting_id"
        }
        (Locks::Ready, Flavour::MariaDb) => {
            "SELECT r.trx_mysql_thread_id AS waiting_id,
       TIMESTAMPDIFF(SECOND, r.trx_wait_started, NOW()) AS waiting_seconds,
       b.trx_mysql_thread_id AS blocking_id,
       TIMESTAMPDIFF(SECOND, b.trx_started, NOW()) AS blocking_transaction_seconds,
       l.lock_table AS locked_table,
       l.lock_mode AS wanted_mode,
       r.trx_query AS waiting_query,
       b.trx_query AS blocking_query
  FROM information_schema.INNODB_LOCK_WAITS w
  JOIN information_schema.INNODB_TRX r ON r.trx_id = w.requesting_trx_id
  JOIN information_schema.INNODB_TRX b ON b.trx_id = w.blocking_trx_id
  LEFT JOIN information_schema.INNODB_LOCKS l ON l.lock_id = w.requested_lock_id
 ORDER BY waiting_seconds DESC, waiting_id"
        }
    };
    Page::rows(
        NAME,
        TITLE,
        "Each InnoDB transaction waiting for a row lock and the one holding it, the \
         longest wait first. A blocking query that is empty is a transaction left open \
         between statements. No rows: nobody waits.",
        sql,
    )
    .action(
        "Kill the blocking session",
        "Disconnects the session holding the lock (KILL); its transaction is rolled back \
         and the lock freed",
        "KILL {blocking_id}",
        true,
    )
    .action(
        "Kill the blocking query",
        "Stops the statement of the session holding the lock (KILL QUERY); its \
         transaction, and the lock, stay",
        "KILL QUERY {blocking_id}",
        true,
    )
    .action(
        "Kill the waiting query",
        "Stops the statement that waits (KILL QUERY)",
        "KILL QUERY {waiting_id}",
        true,
    )
}

fn tables() -> Page {
    let total = "CAST(COALESCE(DATA_LENGTH, 0) + COALESCE(INDEX_LENGTH, 0) AS UNSIGNED)";
    let sql = format!(
        "SELECT TABLE_SCHEMA AS `schema`,
       TABLE_NAME AS `table`,
       ENGINE AS engine,
       {} AS size,
       {total} AS bytes,
       DATA_LENGTH AS data_bytes,
       INDEX_LENGTH AS index_bytes,
       DATA_FREE AS free_bytes,
       TABLE_ROWS AS rows_estimated
  FROM information_schema.TABLES
 WHERE TABLE_TYPE IN ('BASE TABLE', 'SYSTEM VERSIONED')
   AND TABLE_SCHEMA NOT IN ('mysql', 'sys', 'information_schema', 'performance_schema')
 ORDER BY bytes DESC, `schema`, `table`",
        pretty_bytes(total)
    );
    Page::rows(
        "Tables",
        "Tables by size",
        "Data and indexes, free space and the row estimate, as the server last measured \
         them: MySQL keeps them for information_schema_stats_expiry (a day by default), \
         and ANALYZE TABLE measures again.",
        &sql,
    )
}

fn queries(server: &Server) -> Page {
    const NAME: &str = "Queries";
    const TITLE: &str = "Statements by time spent";
    let off = |about: &str, note: String| Page::note(NAME, TITLE, about, &note);
    match server.digests {
        Digests::PerformanceSchemaOff => off(
            "The performance schema is off: no statement digests.",
            format!(
                "This page reads performance_schema.events_statements_summary_by_digest. \
                 {PERFORMANCE_SCHEMA_ON}"
            ),
        ),
        Digests::NoGrant => off(
            "Your user can't read the statement digests.",
            "This page reads performance_schema.events_statements_summary_by_digest. An \
             administrator grants that with:\n\n    \
             GRANT SELECT ON performance_schema.* TO 'user'@'host';"
                .to_owned(),
        ),
        Digests::ConsumerOff => off(
            "The performance schema doesn't collect statement digests.",
            "The consumer statements_digest is disabled. An administrator enables it with:\n\n    \
             UPDATE performance_schema.setup_consumers SET ENABLED = 'YES'\n     \
             WHERE NAME = 'statements_digest';\n\nor, to keep it after a restart, \
             performance-schema-consumer-statements-digest = ON in the server's \
             configuration file."
                .to_owned(),
        ),
        Digests::Ready => Page::rows(
            NAME,
            TITLE,
            "Statements grouped by their normalized text (the performance schema's \
             digests) since the server started or the table was truncated: calls, total and \
             mean time, rows sent and examined, the most time first.",
            "SELECT COUNT_STAR AS calls,
       ROUND(SUM_TIMER_WAIT / 1000000000, 1) AS total_ms,
       ROUND(AVG_TIMER_WAIT / 1000000000, 2) AS mean_ms,
       SUM_ROWS_SENT AS rows_sent,
       SUM_ROWS_EXAMINED AS rows_examined,
       DIGEST_TEXT AS query,
       SCHEMA_NAME AS db,
       LAST_SEEN AS last_seen
  FROM performance_schema.events_statements_summary_by_digest
 ORDER BY SUM_TIMER_WAIT DESC",
        ),
    }
}

/// This server as a replica: left out when it isn't one.
fn replication(server: &Server) -> Option<Page> {
    const NAME: &str = "Replication";
    const TITLE: &str = "This replica";
    let (about, sql) = match (server.replica, server.flavour) {
        (Replica::No, _) => return None,
        (Replica::Tables, Flavour::MySql) => (
            "Each source this server replicates from (a channel): whether it receives and \
             applies, the seconds the transaction being applied is behind its commit on the \
             source (0 when nothing is being applied), and the last errors.",
            "SELECT c.CHANNEL_NAME AS channel,
       CONCAT(c.HOST, ':', c.PORT) AS source,
       s.SERVICE_STATE AS receiving,
       a.SERVICE_STATE AS applying,
       (SELECT MAX(CASE WHEN w.APPLYING_TRANSACTION <> ''
                        THEN TIMESTAMPDIFF(SECOND,
                               w.APPLYING_TRANSACTION_ORIGINAL_COMMIT_TIMESTAMP, NOW(6))
                        ELSE 0 END)
          FROM performance_schema.replication_applier_status_by_worker w
         WHERE w.CHANNEL_NAME = c.CHANNEL_NAME) AS lag_seconds,
       NULLIF(s.LAST_ERROR_MESSAGE, '') AS receive_error,
       (SELECT MAX(NULLIF(w.LAST_ERROR_MESSAGE, ''))
          FROM performance_schema.replication_applier_status_by_worker w
         WHERE w.CHANNEL_NAME = c.CHANNEL_NAME) AS apply_error
  FROM performance_schema.replication_connection_configuration c
  LEFT JOIN performance_schema.replication_connection_status s
    ON s.CHANNEL_NAME = c.CHANNEL_NAME
  LEFT JOIN performance_schema.replication_applier_status a
    ON a.CHANNEL_NAME = c.CHANNEL_NAME
 ORDER BY c.CHANNEL_NAME",
        ),
        (Replica::Tables, Flavour::MariaDb) => (
            "Each source this server replicates from (a connection): whether it receives \
             and applies, how far behind it is, and the last errors.",
            "SELECT Connection_name AS channel,
       CONCAT(Master_Host, ':', Master_Port) AS source,
       Slave_IO_Running AS receiving,
       Slave_SQL_Running AS applying,
       Seconds_Behind_Master AS lag_seconds,
       Using_Gtid AS gtid,
       NULLIF(Last_IO_Error, '') AS receive_error,
       NULLIF(Last_SQL_Error, '') AS apply_error
  FROM information_schema.SLAVE_STATUS
 ORDER BY Connection_name",
        ),
        // Before information_schema.SLAVE_STATUS, MariaDB says it only in
        // a `SHOW`, which can't be a subquery: its rows as they are.
        (Replica::Show, _) => (
            "Each source this server replicates from, as SHOW ALL SLAVES STATUS gives it \
             (this MariaDB has no information_schema.SLAVE_STATUS): see Slave_IO_Running, \
             Slave_SQL_Running, Seconds_Behind_Master and Last_Error.",
            "SHOW ALL SLAVES STATUS",
        ),
    };
    Some(Page::rows(NAME, TITLE, about, sql))
}

/// The replicas reading this server's binary log: left out when none is
/// seen.
fn replicas(server: &Server) -> Option<Page> {
    if !server.source {
        return None;
    }
    let table = processlist(server.flavour, server.performance_schema);
    let sql = format!(
        "SELECT ID AS id,
       USER AS `user`,
       HOST AS host,
       TIME AS seconds,
       STATE AS state
  FROM {table}
 WHERE COMMAND LIKE 'Binlog Dump%'
 ORDER BY HOST"
    );
    Some(Page::rows(
        "Replicas",
        "Replicas of this server",
        "The sessions through which replicas read this server's binary log (Binlog Dump): \
         where each comes from and what it is doing.",
        &sql,
    ))
}

/// One maintenance action on a table (`{object}`). Each of these commits
/// the session's open transaction before it runs (MySQL and MariaDB list
/// the table maintenance statements among those that cause an implicit
/// commit, which running them confirms), so the app refuses them while
/// one is open rather than end it behind the user's back.
fn action(name: &str, about: &str, locks: &str, statement: &str) -> Maintenance {
    Maintenance::new(name, about, locks, statement)
        .for_table()
        .outside_transaction()
}

/// Table maintenance, said as each flavour's documentation says it of
/// InnoDB (the sources are in the changelog).
fn maintenance(server: &Server) -> Page {
    let actions = match server.flavour {
        Flavour::MySql => vec![
            action(
                "Analyze",
                "Refreshes the index statistics the optimizer uses, by sampling each index.",
                "Takes a read lock on the table while it runs: reads go on, writes wait \
                 (it samples, so it is usually quick).",
                "ANALYZE TABLE {object}",
            ),
            action(
                "Optimize",
                "Rebuilds the table (as ALTER TABLE … FORCE), which updates index statistics \
                 and frees unused space in the clustered index.",
                "Online: reads and writes go on, and an exclusive lock is taken only briefly \
                 at its start and end; a table with a FULLTEXT index is copied instead, and \
                 writes wait.",
                "OPTIMIZE TABLE {object}",
            ),
            action(
                "Check",
                "Checks the table's index pages and each of their entries for errors.",
                "Reads the whole table; on a large table other sessions may be blocked while \
                 it runs.",
                "CHECK TABLE {object}",
            ),
        ],
        Flavour::MariaDb => vec![
            action(
                "Analyze",
                "Refreshes the index statistics (the key distribution) the optimizer uses.",
                "Doesn't block on InnoDB: reads and writes go on (since MariaDB 10.6.16).",
                "ANALYZE TABLE {object}",
            ),
            action(
                "Optimize",
                "Rebuilds the table and refreshes its statistics (MariaDB answers “doing \
                 recreate + analyze instead”), which frees unused space.",
                "Online on InnoDB: reads and writes go on while it rebuilds; on a table with \
                 a FULLTEXT index, writes wait until it ends.",
                "OPTIMIZE TABLE {object}",
            ),
            action(
                "Check",
                "Checks the table for errors; if it finds one in an InnoDB table, the server \
                 may shut down to keep the error from spreading.",
                "Reads the whole table; other sessions may be blocked while it runs.",
                "CHECK TABLE {object}",
            ),
        ],
    };
    Page::actions(
        "Maintenance",
        "Table maintenance",
        "MySQL's and MariaDB's maintenance statements work on one table: Analyze, \
         Optimize and Check are in a table's menu in the catalog (Maintenance…), each \
         saying what it does and locks on InnoDB, and asking first. They aren't run while a \
         transaction is open: each would commit it.",
        actions,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use tablecli_core::Dialect;
    use tablecli_core::dashboard::Content;

    fn server(flavour: Flavour) -> Server {
        Server {
            flavour,
            performance_schema: true,
            process: true,
            locks: Locks::Ready,
            digests: Digests::Ready,
            replica: Replica::No,
            source: false,
        }
    }

    /// Every server shape the pages are written for.
    fn shapes() -> Vec<Server> {
        let mut out = Vec::new();
        for flavour in [Flavour::MySql, Flavour::MariaDb] {
            for replica in [Replica::No, Replica::Tables, Replica::Show] {
                for performance_schema in [true, false] {
                    out.push(Server {
                        replica,
                        performance_schema,
                        source: true,
                        ..server(flavour)
                    });
                }
            }
        }
        out
    }

    #[test]
    fn every_query_passes_the_read_only_guard_as_it_is() {
        for s in shapes() {
            for p in pages(&s).pages {
                if let Some(sql) = p.sql() {
                    assert_eq!(
                        tablecli_core::read_only_violation(sql, Dialect::MySql),
                        None,
                        "{:?} {}: {sql}",
                        s.flavour,
                        p.name
                    );
                }
            }
        }
    }

    #[test]
    fn pages_follow_what_the_server_has() {
        let names =
            |s: &Server| -> Vec<String> { pages(s).pages.into_iter().map(|p| p.name).collect() };
        let plain = server(Flavour::MySql);
        assert_eq!(
            names(&plain),
            [
                "Overview",
                "Sessions",
                "Locks",
                "Tables",
                "Queries",
                "Maintenance"
            ]
        );
        let both = Server {
            replica: Replica::Tables,
            source: true,
            ..plain.clone()
        };
        assert!(names(&both).contains(&"Replication".to_owned()));
        assert!(names(&both).contains(&"Replicas".to_owned()));
        let page = |s: &Server, name: &str| {
            pages(s)
                .pages
                .into_iter()
                .find(|p| p.name == name)
                .expect("page")
        };
        let note = |s: &Server, name: &str| match page(s, name).content {
            Content::Note(n) => n,
            other => panic!("{name} isn't a note: {other:?}"),
        };
        // Performance schema off: the note says how to turn it on.
        let off = Server {
            performance_schema: false,
            digests: Digests::PerformanceSchemaOff,
            locks: Locks::PerformanceSchemaOff,
            ..plain.clone()
        };
        assert!(note(&off, "Queries").contains("performance_schema = ON"));
        assert!(note(&off, "Locks").contains("performance_schema = ON"));
        assert!(
            page(&off, "Sessions")
                .sql()
                .unwrap_or_default()
                .contains("information_schema.PROCESSLIST")
        );
        assert!(
            page(&plain, "Sessions")
                .sql()
                .unwrap_or_default()
                .contains("performance_schema.processlist")
        );
        let no_grant = Server {
            digests: Digests::NoGrant,
            ..plain.clone()
        };
        assert!(note(&no_grant, "Queries").contains("GRANT SELECT ON performance_schema"));
        let consumer = Server {
            digests: Digests::ConsumerOff,
            ..plain.clone()
        };
        assert!(note(&consumer, "Queries").contains("statements_digest"));
        // Without PROCESS: Locks is a note, Sessions says what it misses.
        let limited = Server {
            process: false,
            locks: Locks::NoProcess,
            ..plain.clone()
        };
        assert!(note(&limited, "Locks").contains("GRANT PROCESS"));
        assert!(page(&limited, "Sessions").about.contains("PROCESS"));
        assert!(!page(&plain, "Sessions").about.contains("PROCESS"));
        // Each flavour reads its own tables.
        let maria = server(Flavour::MariaDb);
        let sql = |s: &Server, name: &str| page(s, name).sql().unwrap_or_default().to_owned();
        assert!(sql(&maria, "Overview").contains("information_schema.GLOBAL_STATUS"));
        assert!(sql(&plain, "Overview").contains("performance_schema.global_status"));
        assert!(sql(&maria, "Locks").contains("INNODB_LOCK_WAITS"));
        assert!(sql(&plain, "Locks").contains("data_lock_waits"));
    }

    #[test]
    fn queries_per_second_is_a_counter() {
        for flavour in [Flavour::MySql, Flavour::MariaDb] {
            let d = pages(&server(flavour));
            let Content::Figures(f) = &d.pages[0].content else {
                panic!("the overview is figures");
            };
            let questions = f
                .figures
                .iter()
                .find(|f| f.column == "questions")
                .expect("questions");
            assert!(questions.counter);
            let connections = f
                .figures
                .iter()
                .find(|f| f.column == "connections")
                .expect("connections");
            assert!(!connections.counter);
            assert_eq!(connections.max.as_deref(), Some("max_connections"));
        }
    }

    /// The pages of a server that replicates both ways, and the other
    /// flavour-specific forms, run on a real server (skipped without one):
    /// the test servers don't replicate, so these queries would otherwise
    /// never run. They give no rows there, but their tables and columns
    /// exist.
    #[tokio::test]
    async fn every_form_of_every_page_runs_on_this_server() {
        let Some(db) = tablecli_testdb::mysql().await else {
            return;
        };
        let url = db.url.split('?').next().unwrap_or_default().to_owned();
        let opts = mysql_async::Opts::from_url(&url).expect("test URL");
        let mut conn = tablecli_testdb::eventually(|| async {
            Conn::new(opts.clone())
                .await
                .map_err(|e| tablecli_core::Error::Connect(e.to_string()))
        })
        .await;
        let real = super::server(&mut conn).await.expect("the server");
        assert_eq!(real.replica, Replica::No);
        assert!(!real.source);
        // MariaDB before 11.6 has no information_schema.SLAVE_STATUS, and
        // is read with SHOW ALL SLAVES STATUS instead.
        let slave_status: Option<u64> = conn
            .query_first(
                "SELECT COUNT(*) FROM information_schema.TABLES \
                  WHERE TABLE_SCHEMA = 'information_schema' AND TABLE_NAME = 'SLAVE_STATUS'",
            )
            .await
            .expect("information_schema");
        let mut forms = vec![Server {
            source: true,
            ..real.clone()
        }];
        if real.flavour == Flavour::MySql || slave_status.unwrap_or(0) > 0 {
            forms.push(Server {
                replica: Replica::Tables,
                ..real.clone()
            });
        }
        if real.flavour == Flavour::MariaDb {
            forms.push(Server {
                replica: Replica::Show,
                ..real.clone()
            });
        }
        if real.performance_schema {
            forms.push(Server {
                performance_schema: false,
                ..real.clone()
            });
        }
        for s in forms {
            for p in pages(&s).pages {
                if let Some(sql) = p.sql()
                    && let Err(e) = conn.query::<mysql_async::Row, _>(sql).await
                {
                    panic!("{}: {e}\n{sql}", p.name);
                }
            }
        }
    }

    #[test]
    fn maintenance_names_its_table_and_says_what_it_locks() {
        for flavour in [Flavour::MySql, Flavour::MariaDb] {
            let d = pages(&server(flavour));
            let m = d.pages.last().expect("a page");
            let Content::Actions(actions) = &m.content else {
                panic!("maintenance is actions");
            };
            let statements: Vec<&str> = actions.iter().map(|a| a.statement.as_str()).collect();
            assert_eq!(
                statements,
                [
                    "ANALYZE TABLE {object}",
                    "OPTIMIZE TABLE {object}",
                    "CHECK TABLE {object}"
                ]
            );
            assert!(actions.iter().all(|a| !a.locks.is_empty()
                && a.scope == tablecli_core::dashboard::ActionScope::Table
                && a.outside_transaction));
        }
    }
}
