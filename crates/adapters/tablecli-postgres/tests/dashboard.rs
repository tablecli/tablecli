//! The Postgres dashboard against a real server (skipped without one, as
//! `postgres.rs`): every page reads, the Locks page shows who waits for
//! whom and its action frees the waiter, a role without `pg_monitor` is
//! told what it can't see, and the Queries page follows what is installed.
//!
//! `TABLECLI_TEST_POSTGRES_IMAGE` picks the server (`postgres:15-alpine`,
//! `postgres:19-alpine`): the pages are written for the oldest version
//! supported upstream and the newest.

use std::sync::Arc;
use std::time::{Duration, Instant};

use tablecli_core::dashboard::{Content, Dashboard, Page};
use tablecli_core::secrecy::SecretString;
use tablecli_core::{
    Adapter, Column, ConnectConfig, Connection, Dialect, ResultEvent, RowSink, Value,
};
use tablecli_postgres::PostgresAdapter;
use tablecli_testdb::TestDb;

async fn connect_as(db: &TestDb, user: Option<(&str, &str)>) -> Arc<dyn Connection> {
    tablecli_testdb::eventually(|| async {
        let mut parsed = PostgresAdapter
            .parse_target(&db.url)
            .expect("valid test URL");
        if let Some((name, password)) = user {
            parsed.values.insert("user".into(), name.into());
            parsed
                .secrets
                .insert("password".into(), SecretString::from(password.to_owned()));
        }
        let config = ConnectConfig::new(PostgresAdapter.options(), parsed.values, parsed.secrets)
            .expect("config");
        PostgresAdapter.connect(config).await
    })
    .await
}

async fn server(settings: &[&str]) -> Option<(TestDb, Arc<dyn Connection>)> {
    let db = tablecli_testdb::postgres_with(settings).await?;
    let conn = connect_as(&db, None).await;
    Some((db, conn))
}

/// Runs `sql` as the dashboard does (at most 1,000 rows): its columns and
/// rows.
async fn read(conn: &Arc<dyn Connection>, sql: &str) -> (Vec<Column>, Vec<Vec<Value>>) {
    try_read(conn, sql)
        .await
        .unwrap_or_else(|e| panic!("{e}\n{sql}"))
}

async fn try_read(
    conn: &Arc<dyn Connection>,
    sql: &str,
) -> Result<(Vec<Column>, Vec<Vec<Value>>), String> {
    let (sink, mut rx) = RowSink::channel(Some(1000));
    let collect = async move {
        let (mut columns, mut rows) = (Vec::new(), Vec::new());
        while let Some(ev) = rx.recv().await {
            match ev {
                ResultEvent::Columns(c) => columns = c,
                ResultEvent::Rows(r) => rows.extend(r.into_iter().map(|r| r.into_vec())),
                ResultEvent::ColumnsAdded(_) | ResultEvent::Message(_) => {}
            }
        }
        (columns, rows)
    };
    let (done, got) = tokio::join!(conn.execute(sql, sink), collect);
    done.map_err(|e| e.to_string())?;
    Ok(got)
}

async fn exec(conn: &Arc<dyn Connection>, sql: &str) {
    read(conn, sql).await;
}

async fn dashboard(conn: &Arc<dyn Connection>) -> Dashboard {
    conn.dashboard()
        .await
        .expect("the dashboard is read")
        .expect("Postgres has one")
}

fn page<'a>(d: &'a Dashboard, name: &str) -> &'a Page {
    d.pages
        .iter()
        .find(|p| p.name == name)
        .unwrap_or_else(|| panic!("no page {name}"))
}

fn cell<'a>(columns: &[Column], row: &'a [Value], name: &str) -> &'a Value {
    let i = columns
        .iter()
        .position(|c| c.name == name)
        .unwrap_or_else(|| panic!("no column {name}"));
    &row[i]
}

async fn pid(conn: &Arc<dyn Connection>) -> i64 {
    let (_, rows) = read(conn, "SELECT pg_backend_pid()::bigint").await;
    match rows[0][0] {
        Value::Int(n) => n,
        ref other => panic!("pid {other:?}"),
    }
}

/// Every page's query runs on this server; the overview reads every
/// figure from one row; the Sessions page marks the dashboard's own.
#[tokio::test]
async fn every_page_reads_on_this_server() {
    let Some((_db, conn)) = server(&[]).await else {
        return;
    };
    let d = dashboard(&conn).await;
    let names: Vec<&str> = d.pages.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "Overview",
            "Sessions",
            "Locks",
            "Tables",
            "Indexes",
            "Queries",
            "Roles",
            "Maintenance"
        ],
        "no Replication on a server without it"
    );
    exec(&conn, "CREATE TABLE things (id int PRIMARY KEY, name text)").await;
    exec(
        &conn,
        "INSERT INTO things SELECT g, 'n' FROM generate_series(1, 50) g",
    )
    .await;
    for p in &d.pages {
        let Some(sql) = p.sql() else {
            continue;
        };
        let (columns, rows) = read(&conn, sql).await;
        if let Content::Figures(f) = &p.content {
            assert_eq!(rows.len(), 1, "one row");
            for fig in &f.figures {
                let v = cell(&columns, &rows[0], &fig.column);
                if fig.column != "oldest_transaction" {
                    assert_ne!(*v, Value::Null, "{}", fig.column);
                }
            }
        }
    }
    let (columns, rows) = read(&conn, page(&d, "Sessions").sql().unwrap_or_default()).await;
    assert!(
        rows.iter()
            .any(|r| cell(&columns, r, "application").to_string() == "tablecli (this dashboard)"),
        "{rows:?}"
    );
    let (columns, rows) = read(&conn, page(&d, "Tables").sql().unwrap_or_default()).await;
    assert!(
        rows.iter()
            .any(|r| cell(&columns, r, "table").to_string() == "things"),
        "{rows:?}"
    );
}

/// A session holding a lock and one waiting for it are a row of Locks;
/// ending the first with the page's action (the row's value written as a
/// literal) frees the second.
#[tokio::test]
async fn locks_show_who_waits_and_ending_the_holder_frees_the_waiter() {
    let Some((db, dash)) = server(&[]).await else {
        return;
    };
    exec(&dash, "CREATE TABLE held (n int)").await;
    let holder = connect_as(&db, None).await;
    let waiter = connect_as(&db, None).await;
    let (holder_pid, waiter_pid) = (pid(&holder).await, pid(&waiter).await);
    exec(&holder, "BEGIN").await;
    exec(&holder, "LOCK TABLE held IN ACCESS EXCLUSIVE MODE").await;
    let waiting = tokio::spawn({
        let waiter = waiter.clone();
        async move { try_read(&waiter, "SELECT count(*) FROM held").await }
    });
    let d = dashboard(&dash).await;
    let locks = page(&d, "Locks");
    let sql = locks.sql().unwrap_or_default().to_owned();
    // The waiter reaches the lock a moment after it is sent.
    let deadline = Instant::now() + Duration::from_secs(20);
    let (columns, row) = loop {
        let (columns, rows) = read(&dash, &sql).await;
        if let Some(row) = rows.into_iter().next() {
            break (columns, row);
        }
        assert!(Instant::now() < deadline, "no one waits");
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    assert_eq!(*cell(&columns, &row, "waiting_pid"), Value::Int(waiter_pid));
    assert_eq!(
        *cell(&columns, &row, "blocking_pid"),
        Value::Int(holder_pid)
    );
    assert!(
        cell(&columns, &row, "waiting_query")
            .to_string()
            .contains("FROM held")
    );
    let Content::Rows(r) = &locks.content else {
        panic!("a rows page");
    };
    let end = r
        .actions
        .iter()
        .find(|a| a.label == "End the blocking session")
        .expect("the action");
    assert!(end.writes);
    let statement = end
        .statement_for(Dialect::Postgres, &columns, &row)
        .expect("a statement");
    assert_eq!(
        statement,
        format!("SELECT pg_terminate_backend({holder_pid})")
    );
    exec(&dash, &statement).await;
    let freed = tokio::time::timeout(Duration::from_secs(20), waiting)
        .await
        .expect("the waiter is freed")
        .expect("task");
    assert!(freed.is_ok(), "{freed:?}");
}

/// A role without `pg_monitor`: the pages that can't show everything say
/// so, they all still read, and other users' queries are hidden by the
/// server (`<insufficient privilege>`).
#[tokio::test]
async fn a_role_without_pg_monitor_is_told_what_it_cannot_see() {
    let Some((db, admin)) = server(&[]).await else {
        return;
    };
    exec(&admin, "CREATE ROLE limited LOGIN PASSWORD 'limited'").await;
    exec(&admin, "GRANT CONNECT ON DATABASE tablecli_test TO limited").await;
    let limited = connect_as(&db, Some(("limited", "limited"))).await;
    // The admin runs something the limited role may not see.
    exec(&admin, "SELECT 'secret statement'").await;
    let d = dashboard(&limited).await;
    for name in ["Overview", "Sessions", "Locks"] {
        assert!(page(&d, name).about.contains("pg_monitor"), "{name}");
    }
    for p in &d.pages {
        if let Some(sql) = p.sql() {
            read(&limited, sql).await;
        }
    }
    let (columns, rows) = read(&limited, page(&d, "Sessions").sql().unwrap_or_default()).await;
    let queries: Vec<String> = rows
        .iter()
        .map(|r| cell(&columns, r, "query").to_string())
        .collect();
    assert!(
        queries.iter().any(|q| q == "<insufficient privilege>"),
        "{queries:?}"
    );
    assert!(!queries.iter().any(|q| q.contains("secret statement")));
    // With pg_monitor, nothing to say.
    exec(&admin, "GRANT pg_monitor TO limited").await;
    let d = dashboard(&limited).await;
    assert!(!page(&d, "Sessions").about.contains("pg_monitor"));
}

/// Without `pg_stat_statements` the Queries page says how to add it;
/// installed but not loaded, how to load it.
#[tokio::test]
async fn the_queries_page_says_how_to_get_pg_stat_statements() {
    let Some((_db, conn)) = server(&[]).await else {
        return;
    };
    let note = |d: &Dashboard| match &page(d, "Queries").content {
        Content::Note(n) => n.clone(),
        other => panic!("not a note: {other:?}"),
    };
    let d = dashboard(&conn).await;
    if !matches!(page(&d, "Queries").content, Content::Note(_)) {
        eprintln!("skipping: the test server has pg_stat_statements");
        return;
    }
    assert!(note(&d).contains("CREATE EXTENSION pg_stat_statements"));
    exec(&conn, "CREATE EXTENSION pg_stat_statements").await;
    let d = dashboard(&conn).await;
    assert!(
        note(&d).contains("shared_preload_libraries"),
        "{}",
        note(&d)
    );
}

/// With `pg_stat_statements` loaded and installed, the Queries page reads
/// it.
#[tokio::test]
async fn with_pg_stat_statements_the_queries_page_reads_it() {
    let Some((_db, conn)) = server(&["shared_preload_libraries=pg_stat_statements"]).await else {
        return;
    };
    exec(&conn, "CREATE EXTENSION IF NOT EXISTS pg_stat_statements").await;
    let d = dashboard(&conn).await;
    let queries = page(&d, "Queries");
    let Some(sql) = queries.sql() else {
        eprintln!("skipping: the test server doesn't load pg_stat_statements");
        return;
    };
    exec(&conn, "SELECT 42 AS answer").await;
    let (columns, rows) = read(&conn, sql).await;
    assert!(!rows.is_empty());
    assert!(columns.iter().any(|c| c.name == "mean_ms"));
}
