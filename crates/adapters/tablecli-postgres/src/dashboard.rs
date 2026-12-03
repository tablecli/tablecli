//! The Postgres dashboard (milestone 28.4): its pages, written for the
//! server the connection reaches.
//!
//! Before writing them it looks at the version (`server_version_num`),
//! at what the role may read (`pg_read_all_stats`, which `pg_monitor`
//! grants: without it `pg_stat_activity` hides other users' queries and
//! states), at whether `pg_stat_statements` is installed in this
//! database and loaded, and at whether the server replicates. A page the
//! role or the server can't give is a note saying how to get it, or says
//! in its line what it can't show. Every query is a plain `SELECT` that
//! passes the read-only guard as it is; the row actions that act on the
//! server (`pg_cancel_backend`, `pg_terminate_backend`) say they write.
//!
//! Written for Postgres 15 to 19 (the versions supported upstream when
//! this was written) and tested on the oldest and the newest of them;
//! the `pg_stat_statements` page also reads the column names before 13.

use tablecli_core::dashboard::{Dashboard, Figure, Maintenance, Page, Unit};
use tablecli_core::{Dialect, Result};
use tokio_postgres::Client;

use crate::query_error;

/// What the dashboard depends on, as the server says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Server {
    /// `server_version_num` (170006 for 17.6).
    pub(crate) version: i32,
    /// The role sees every session (`pg_read_all_stats`, a superuser).
    pub(crate) all_stats: bool,
    /// `pg_stat_statements`: where it is and whether it can be read.
    pub(crate) statements: Statements,
    /// The server has replication to show: senders, slots, or it is a
    /// standby.
    pub(crate) replication: Replication,
    /// The database the connection is on (`current_database()`).
    pub(crate) database: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Statements {
    /// Not installed in this database.
    Missing,
    /// Installed (in this schema) but not loaded at server start.
    NotLoaded(String),
    /// Readable, in this schema.
    Ready(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Replication {
    None,
    Primary,
    Standby,
}

/// What the role can't see without `pg_read_all_stats`, said on the
/// pages it affects.
const HIDDEN: &str = "Your role sees the queries and states of its own sessions only: \
     grant it pg_monitor (or pg_read_all_stats) to see every session.";

/// Learns what [`pages`] depends on.
pub(crate) async fn server(client: &Client) -> Result<Server> {
    let row = client
        .query_one(
            "SELECT current_setting('server_version_num')::int, \
                    pg_has_role(current_user, 'pg_read_all_stats', 'USAGE'), \
                    (SELECT n.nspname FROM pg_extension e \
                       JOIN pg_namespace n ON n.oid = e.extnamespace \
                      WHERE e.extname = 'pg_stat_statements'), \
                    pg_is_in_recovery(), \
                    EXISTS (SELECT 1 FROM pg_stat_replication) \
                      OR EXISTS (SELECT 1 FROM pg_replication_slots), \
                    current_database()::text",
            &[],
        )
        .await
        .map_err(query_error)?;
    let version: i32 = row.try_get(0).map_err(query_error)?;
    let all_stats: bool = row.try_get(1).map_err(query_error)?;
    let schema: Option<String> = row.try_get(2).map_err(query_error)?;
    let standby: bool = row.try_get(3).map_err(query_error)?;
    let primary: bool = row.try_get(4).map_err(query_error)?;
    let database: String = row.try_get(5).map_err(query_error)?;
    let statements = match schema {
        None => Statements::Missing,
        Some(schema) => {
            // Installed but not in `shared_preload_libraries`: reading it
            // fails (the setting itself may be hidden from the role).
            let probe = format!(
                "SELECT 1 FROM {}.pg_stat_statements LIMIT 1",
                Dialect::Postgres.quote_ident(&schema)
            );
            match client.simple_query(&probe).await {
                Ok(_) => Statements::Ready(schema),
                Err(_) => Statements::NotLoaded(schema),
            }
        }
    };
    let replication = if standby {
        Replication::Standby
    } else if primary {
        Replication::Primary
    } else {
        Replication::None
    };
    Ok(Server {
        version,
        all_stats,
        statements,
        replication,
        database,
    })
}

/// `about`, with what the role can't see when it can't.
fn about(text: &str, server: &Server) -> String {
    if server.all_stats {
        text.to_owned()
    } else {
        format!("{text} {HIDDEN}")
    }
}

/// The pages for `server`.
pub(crate) fn pages(server: &Server) -> Dashboard {
    let mut pages = vec![
        overview(server),
        sessions(server),
        locks(server),
        tables(),
        indexes(),
        queries(server),
    ];
    if let Some(p) = replication(server) {
        pages.push(p);
    }
    pages.push(roles());
    pages.push(maintenance(server));
    Dashboard { pages }
}

/// The client sessions, not the server's own processes. A role without
/// `pg_read_all_stats` sees other users' sessions with most columns empty,
/// `backend_type` too, but with their user.
const CLIENTS: &str =
    "(backend_type = 'client backend' OR (backend_type IS NULL AND usename IS NOT NULL))";

fn overview(server: &Server) -> Page {
    let sql = format!(
        "SELECT current_setting('server_version') AS version,
       extract(epoch FROM now() - pg_postmaster_start_time())::bigint AS uptime,
       (SELECT count(*) FROM pg_stat_activity WHERE {CLIENTS}) AS connections,
       current_setting('max_connections')::int AS max_connections,
       (SELECT count(*) FROM pg_stat_activity WHERE {CLIENTS} AND state = 'active') AS active,
       (SELECT count(*) FROM pg_stat_activity WHERE {CLIENTS} AND state = 'idle') AS idle,
       (SELECT count(*) FROM pg_stat_activity
         WHERE {CLIENTS} AND state LIKE 'idle in transaction%') AS idle_in_transaction,
       (SELECT sum(xact_commit + xact_rollback)::bigint FROM pg_stat_database) AS transactions,
       (SELECT round(100.0 * sum(blks_hit) / nullif(sum(blks_hit + blks_read), 0), 2)
          FROM pg_stat_database) AS cache_hit_ratio,
       pg_database_size(current_database()) AS database_size,
       d.deadlocks,
       d.temp_files,
       d.temp_bytes,
       (SELECT extract(epoch FROM now() - min(xact_start))::bigint FROM pg_stat_activity
         WHERE {CLIENTS} AND pid <> pg_backend_pid()) AS oldest_transaction,
       (SELECT round(100.0 * max(age(datfrozenxid)) / 2147483648, 1)
          FROM pg_database) AS wraparound
  FROM pg_stat_database d
 WHERE d.datname = current_database()"
    );
    Page::figures(
        "Overview",
        "The server at a glance",
        &about(
            "Connections by state, transactions per second, the cache, this database's \
             size, deadlocks and temporary files since the statistics were reset, the \
             oldest open transaction and the distance to transaction ID wraparound.",
            server,
        ),
        &sql,
        vec![
            Figure::new("version", "Version", Unit::Text),
            Figure::new("uptime", "Up for", Unit::Seconds),
            Figure::new("connections", "Connections", Unit::Count).of("max_connections"),
            Figure::new("active", "Active", Unit::Count),
            Figure::new("idle", "Idle", Unit::Count),
            Figure::new("idle_in_transaction", "Idle in transaction", Unit::Count),
            Figure::new("transactions", "Transactions", Unit::Count).counter(),
            Figure::new("cache_hit_ratio", "Cache hits", Unit::Percent),
            Figure::new("database_size", "Database size", Unit::Bytes),
            Figure::new("deadlocks", "Deadlocks", Unit::Count),
            Figure::new("temp_files", "Temporary files", Unit::Count),
            Figure::new("temp_bytes", "Temporary bytes", Unit::Bytes),
            Figure::new("oldest_transaction", "Oldest transaction", Unit::Seconds),
            Figure::new("wraparound", "To XID wraparound", Unit::Percent),
        ],
    )
}

fn sessions(server: &Server) -> Page {
    let sql = format!(
        "SELECT pid,
       usename AS \"user\",
       CASE WHEN pid = pg_backend_pid() THEN 'tablecli (this dashboard)'
            ELSE application_name END AS application,
       coalesce(client_hostname, client_addr::text, 'local') AS client,
       state,
       concat_ws(': ', wait_event_type, wait_event) AS waiting_for,
       date_trunc('second', now() - CASE WHEN state = 'active' THEN query_start
                                         ELSE state_change END) AS duration,
       query
  FROM pg_stat_activity
 WHERE {CLIENTS}
 ORDER BY state IS DISTINCT FROM 'active', duration DESC NULLS LAST"
    );
    Page::rows(
        "Sessions",
        "Who is connected and what runs",
        &about(
            "One row per client session (pg_stat_activity): the longest running first.",
            server,
        ),
        &sql,
    )
    .action(
        "Cancel the query",
        "Stops the statement the session runs; the session stays connected",
        "SELECT pg_cancel_backend({pid})",
        true,
    )
    .action(
        "End the session",
        "Disconnects the session; its open transaction is rolled back",
        "SELECT pg_terminate_backend({pid})",
        true,
    )
}

fn locks(server: &Server) -> Page {
    let sql = "SELECT w.pid AS waiting_pid,
       w.usename AS waiting_user,
       date_trunc('second', now() - w.state_change) AS waiting_for,
       b.pid AS blocking_pid,
       b.usename AS blocking_user,
       b.state AS blocking_state,
       w.query AS waiting_query,
       b.query AS blocking_query
  FROM pg_stat_activity w
 CROSS JOIN LATERAL unnest(pg_blocking_pids(w.pid)) AS blocker(pid)
  JOIN pg_stat_activity b ON b.pid = blocker.pid
 ORDER BY waiting_for DESC NULLS LAST, w.pid";
    Page::rows(
        "Locks",
        "Who waits for whom",
        &about(
            "Each session waiting for a lock and a session it waits for \
             (pg_blocking_pids), the longest wait first. No rows: nobody waits.",
            server,
        ),
        sql,
    )
    .action(
        "End the blocking session",
        "Disconnects the session holding the lock; its transaction is rolled back",
        "SELECT pg_terminate_backend({blocking_pid})",
        true,
    )
    .action(
        "Cancel the blocking query",
        "Stops the statement of the session holding the lock",
        "SELECT pg_cancel_backend({blocking_pid})",
        true,
    )
    .action(
        "Cancel the waiting query",
        "Stops the statement that waits",
        "SELECT pg_cancel_backend({waiting_pid})",
        true,
    )
}

fn tables() -> Page {
    let sql = "SELECT s.schemaname AS schema,
       s.relname AS \"table\",
       pg_size_pretty(pg_total_relation_size(s.relid)) AS size,
       pg_total_relation_size(s.relid) AS bytes,
       c.reltuples::bigint AS rows_estimated,
       s.n_dead_tup AS dead_rows,
       s.seq_scan AS sequential_scans,
       s.idx_scan AS index_scans,
       greatest(s.last_vacuum, s.last_autovacuum) AS last_vacuum,
       greatest(s.last_analyze, s.last_autoanalyze) AS last_analyze
  FROM pg_stat_user_tables s
  JOIN pg_class c ON c.oid = s.relid
 ORDER BY bytes DESC, schema, \"table\"";
    Page::rows(
        "Tables",
        "Tables by size",
        "Size with indexes and TOAST, the planner's row estimate, dead rows, sequential \
         against index scans, and the last vacuum and analyze (by hand or by autovacuum).",
        sql,
    )
}

fn indexes() -> Page {
    let sql = "SELECT s.schemaname AS schema,
       s.relname AS \"table\",
       s.indexrelname AS \"index\",
       pg_size_pretty(pg_relation_size(s.indexrelid)) AS size,
       pg_relation_size(s.indexrelid) AS bytes,
       s.idx_scan AS scans,
       CASE WHEN NOT i.indisvalid THEN 'invalid'
            WHEN s.idx_scan = 0 AND NOT i.indisunique THEN 'never used'
            ELSE '' END AS status
  FROM pg_stat_user_indexes s
  JOIN pg_index i ON i.indexrelid = s.indexrelid
 ORDER BY NOT i.indisvalid DESC, s.idx_scan = 0 AND NOT i.indisunique DESC, bytes DESC";
    Page::rows(
        "Indexes",
        "Indexes by use",
        "Size and scans since the statistics were reset: invalid ones first (a failed \
         CREATE INDEX CONCURRENTLY), then those never used (unique ones are kept: they \
         enforce a constraint).",
        sql,
    )
}

fn queries(server: &Server) -> Page {
    const TITLE: &str = "Statements by time spent";
    match &server.statements {
        Statements::Missing => Page::note(
            "Queries",
            TITLE,
            "pg_stat_statements isn't installed in this database.",
            "This page reads the extension pg_stat_statements, which isn't installed in \
             this database. To add it, a superuser (or a role allowed to) runs:\n\n    \
             CREATE EXTENSION pg_stat_statements;\n\nIt must also be loaded when the server \
             starts: shared_preload_libraries = 'pg_stat_statements' in postgresql.conf, \
             then a restart.",
        ),
        Statements::NotLoaded(_) => Page::note(
            "Queries",
            TITLE,
            "pg_stat_statements is installed but not loaded.",
            "The extension pg_stat_statements is installed in this database, but the server \
             didn't load it when it started. Add it to shared_preload_libraries in \
             postgresql.conf (shared_preload_libraries = 'pg_stat_statements') and restart \
             the server.",
        ),
        Statements::Ready(schema) => {
            let (total, mean) = if server.version >= 130_000 {
                ("total_exec_time", "mean_exec_time")
            } else {
                ("total_time", "mean_time")
            };
            let view = format!(
                "{}.pg_stat_statements",
                Dialect::Postgres.quote_ident(schema)
            );
            let sql = format!(
                "SELECT pg_get_userbyid(userid) AS \"user\",
       calls,
       round({total}::numeric, 1) AS total_ms,
       round({mean}::numeric, 2) AS mean_ms,
       rows,
       query
  FROM {view}
 ORDER BY {total} DESC"
            );
            Page::rows(
                "Queries",
                TITLE,
                &about(
                    "pg_stat_statements: calls, total and mean time, rows, the most time first.",
                    server,
                ),
                &sql,
            )
        }
    }
}

fn replication(server: &Server) -> Option<Page> {
    match server.replication {
        Replication::None => None,
        Replication::Primary => Some(Page::rows(
            "Replication",
            "Standbys and slots",
            &about(
                "The standbys this server sends to (pg_stat_replication) and its \
                 replication slots, with how far behind each is in WAL.",
                server,
            ),
            "SELECT 'standby' AS kind,
       application_name AS name,
       coalesce(client_hostname, client_addr::text) AS client,
       state,
       sync_state AS mode,
       pg_size_pretty(pg_wal_lsn_diff(pg_current_wal_lsn(), replay_lsn)) AS lag,
       replay_lag::text AS replay_lag
  FROM pg_stat_replication
UNION ALL
SELECT 'slot',
       slot_name,
       NULL,
       CASE WHEN active THEN 'active' ELSE 'inactive' END,
       slot_type,
       pg_size_pretty(pg_wal_lsn_diff(pg_current_wal_lsn(), restart_lsn)),
       NULL
  FROM pg_replication_slots",
        )),
        Replication::Standby => Some(Page::rows(
            "Replication",
            "This standby",
            &about(
                "This server is a standby: where it receives WAL from, and how far its \
                 replay is behind.",
                server,
            ),
            "SELECT status,
       sender_host,
       sender_port,
       date_trunc('second', now() - pg_last_xact_replay_timestamp()) AS replay_delay
  FROM pg_stat_wal_receiver",
        )),
    }
}

/// What `VACUUM` and `ANALYZE` lock (`SHARE UPDATE EXCLUSIVE`), and
/// `REINDEX CONCURRENTLY` too.
const LIGHT: &str = "Reads and writes go on; another vacuum, analyze or change to the \
     table's structure waits until it is done with that table.";

/// What `VACUUM FULL` locks (`ACCESS EXCLUSIVE`, one table at a time).
const FULL: &str = "Locks the table completely while it is rewritten: nothing can read or \
     write it until it is done.";

/// Whether a materialized view can be refreshed `CONCURRENTLY`: it is
/// populated and has a unique index on columns only, without a `WHERE`.
const CONCURRENT_REFRESH: &str = "SELECT c.relispopulated AND EXISTS (\
       SELECT 1 FROM pg_index i WHERE i.indrelid = c.oid AND i.indisunique \
          AND i.indisvalid AND i.indpred IS NULL AND i.indexprs IS NULL) \
       FROM pg_class c WHERE c.oid = {object_text}::regclass";

/// The maintenance actions: those on the whole database (the page lists
/// them, naming it), and those on a table or a materialized view (its
/// catalog menu lists them). Each runs in its verbose form, so what it
/// does is shown as messages.
fn maintenance(server: &Server) -> Page {
    let db = &server.database;
    let quoted = Dialect::Postgres.quote_ident(db);
    let on_db = format!("in the database {quoted}");
    let mut actions = vec![
        Maintenance::new(
            "Analyze",
            &format!(
                "Refreshes the statistics the planner uses to choose how to run queries, \
                 for every table you may analyze {}.",
                on_db
            ),
            LIGHT,
            "ANALYZE (VERBOSE)",
        ),
        Maintenance::new(
            "Vacuum",
            &format!(
                "Makes the space of deleted and updated rows reusable, in every table you \
                 may vacuum {}; the files don't shrink.",
                on_db
            ),
            LIGHT,
            "VACUUM (VERBOSE)",
        )
        .outside_transaction(),
        Maintenance::new(
            "Vacuum and analyze",
            &format!(
                "Both in one pass over every table you may vacuum {}.",
                on_db
            ),
            LIGHT,
            "VACUUM (VERBOSE, ANALYZE)",
        )
        .outside_transaction(),
        Maintenance::new(
            "Vacuum full",
            &format!(
                "Rewrites every table you may vacuum {} without its dead rows and gives \
                 the space back to the system; needs free disk space for a copy of the \
                 largest table.",
                on_db
            ),
            "Locks each table completely while it is rewritten, one after another: \
             nothing can read or write a table until it is done.",
            "VACUUM (FULL, VERBOSE)",
        )
        .outside_transaction(),
        Maintenance::new(
            "Reindex concurrently",
            &format!(
                "Rebuilds every index {} but the system catalogs', without blocking writes; \
                 slower than a plain rebuild, and needs room for a second copy of each \
                 index while it works.",
                on_db
            ),
            "Reads and writes go on; a vacuum or a change to a table's structure waits \
             while its indexes are rebuilt.",
            &format!("REINDEX (VERBOSE) DATABASE CONCURRENTLY {quoted}"),
        )
        .outside_transaction(),
    ];
    actions.extend([
        Maintenance::new(
            "Analyze",
            "Refreshes the statistics the planner uses to choose how to run queries on \
             this table.",
            LIGHT,
            "ANALYZE (VERBOSE) {object}",
        )
        .for_table(),
        Maintenance::new(
            "Vacuum",
            "Makes the space of deleted and updated rows reusable; the file doesn't \
             shrink.",
            LIGHT,
            "VACUUM (VERBOSE) {object}",
        )
        .for_table()
        .outside_transaction(),
        Maintenance::new(
            "Vacuum and analyze",
            "Both in one pass over the table.",
            LIGHT,
            "VACUUM (VERBOSE, ANALYZE) {object}",
        )
        .for_table()
        .outside_transaction(),
        Maintenance::new(
            "Vacuum full",
            "Rewrites the table without its dead rows and gives the space back to the \
             system; needs free disk space for a copy of the table.",
            FULL,
            "VACUUM (FULL, VERBOSE) {object}",
        )
        .for_table()
        .outside_transaction(),
        Maintenance::new(
            "Reindex concurrently",
            "Rebuilds the table's indexes without blocking writes; slower than a plain \
             rebuild, and needs room for a second copy of each index while it works.",
            "Reads and writes go on; a vacuum or a change to the table's structure waits \
             until it is done.",
            "REINDEX (VERBOSE) TABLE CONCURRENTLY {object}",
        )
        .for_table()
        .outside_transaction(),
        Maintenance::new(
            "Refresh materialized view",
            "Runs the view's query again and replaces its rows with the result.",
            "Locks the view completely until it is done: nothing can read it meanwhile.",
            "REFRESH MATERIALIZED VIEW {object}",
        )
        .for_materialized_view(),
        Maintenance::new(
            "Refresh concurrently",
            "Runs the view's query again and updates its rows in place; offered because \
             the view has a unique index.",
            "Reads of the view go on (they see the old rows until it is done); another \
             refresh or a change to the view waits.",
            "REFRESH MATERIALIZED VIEW CONCURRENTLY {object}",
        )
        .for_materialized_view()
        .only_if(CONCURRENT_REFRESH),
        Maintenance::new(
            "Analyze",
            "Refreshes the statistics the planner uses to choose how to run queries on \
             this view.",
            LIGHT,
            "ANALYZE (VERBOSE) {object}",
        )
        .for_materialized_view(),
    ]);
    Page::actions(
        "Maintenance",
        "Maintenance",
        &format!(
            "On the database {quoted}: each action shows its statement and asks first, \
             then runs in a tab on this connection's session, with what it says. A table's \
             or a materialized view's own are in its menu in the catalog (Maintenance…)."
        ),
        actions,
    )
}

fn roles() -> Page {
    let sql = "SELECT r.rolname AS role,
       r.rolcanlogin AS can_log_in,
       r.rolsuper AS superuser,
       r.rolcreaterole AS creates_roles,
       r.rolcreatedb AS creates_databases,
       r.rolreplication AS replication,
       r.rolconnlimit AS connection_limit,
       r.rolvaliduntil AS valid_until,
       coalesce((SELECT string_agg(g.rolname, ', ' ORDER BY g.rolname)
                   FROM pg_auth_members m JOIN pg_roles g ON g.oid = m.roleid
                  WHERE m.member = r.oid), '') AS member_of
  FROM pg_roles r
 WHERE r.rolname !~ '^pg_'
 ORDER BY r.rolcanlogin DESC, r.rolname";
    Page::rows(
        "Roles",
        "Roles",
        "Who can log in, superusers, and what each role is a member of (the predefined \
         pg_ roles left out).",
        sql,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server(all_stats: bool, statements: Statements, replication: Replication) -> Server {
        Server {
            version: 170_006,
            all_stats,
            statements,
            replication,
            database: "app".into(),
        }
    }

    #[test]
    fn every_query_passes_the_read_only_guard_as_it_is() {
        for s in [
            server(
                true,
                Statements::Ready("public".into()),
                Replication::Primary,
            ),
            server(false, Statements::Ready("ext".into()), Replication::Standby),
            Server {
                version: 120_000,
                ..server(true, Statements::Ready("public".into()), Replication::None)
            },
        ] {
            for p in pages(&s).pages {
                if let Some(sql) = p.sql() {
                    assert_eq!(
                        tablecli_core::read_only_violation(sql, Dialect::Postgres),
                        None,
                        "{}",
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
        let plain = server(true, Statements::Missing, Replication::None);
        assert_eq!(
            names(&plain),
            [
                "Overview",
                "Sessions",
                "Locks",
                "Tables",
                "Indexes",
                "Queries",
                "Roles",
                "Maintenance"
            ]
        );
        let replicating = server(true, Statements::Missing, Replication::Primary);
        assert!(names(&replicating).contains(&"Replication".to_owned()));
        // Without the extension: how to add it.
        let q = pages(&plain).pages.remove(5);
        assert!(
            matches!(&q.content, tablecli_core::dashboard::Content::Note(n)
                if n.contains("CREATE EXTENSION pg_stat_statements")),
            "{q:?}"
        );
        // Before 13, the old column names.
        let old = Server {
            version: 120_000,
            ..server(true, Statements::Ready("public".into()), Replication::None)
        };
        let sql = pages(&old).pages[5].sql().unwrap_or_default().to_owned();
        assert!(sql.contains("total_time") && !sql.contains("total_exec_time"));
        // Without the privilege, the pages it affects say so.
        let limited = server(false, Statements::Missing, Replication::None);
        let d = pages(&limited);
        for name in ["Overview", "Sessions", "Locks"] {
            let p = d.pages.iter().find(|p| p.name == name).expect("page");
            assert!(p.about.contains("pg_monitor"), "{name}: {}", p.about);
        }
    }
}
