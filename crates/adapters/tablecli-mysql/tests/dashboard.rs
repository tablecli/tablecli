//! The MySQL and MariaDB dashboard against a real server (skipped without
//! one, as `mysql.rs`): every page reads, the Locks page shows who waits
//! for whom and its action frees the waiter, a user without `PROCESS` is
//! told what it can't see, and the Queries page follows the performance
//! schema.
//!
//! `TABLECLI_TEST_MYSQL_IMAGE` picks the server (`mysql:8.4` by default,
//! `mariadb:11`): every test runs on both.

use std::sync::Arc;
use std::time::{Duration, Instant};

use tablecli_core::dashboard::{Content, Dashboard, Page};
use tablecli_core::secrecy::SecretString;
use tablecli_core::{
    Adapter, Column, ConnectConfig, Connection, Dialect, ResultEvent, RowSink, Value,
};
use tablecli_mysql::MySqlAdapter;
use tablecli_testdb::TestDb;

async fn connect_as(db: &TestDb, user: Option<(&str, &str)>) -> Arc<dyn Connection> {
    tablecli_testdb::eventually(|| async {
        let mut parsed = MySqlAdapter.parse_target(&db.url).expect("valid test URL");
        if let Some((name, password)) = user {
            parsed.values.insert("user".into(), name.into());
            parsed.values.insert("database".into(), "app".into());
            parsed
                .secrets
                .insert("password".into(), SecretString::from(password.to_owned()));
        }
        let config = ConnectConfig::new(MySqlAdapter.options(), parsed.values, parsed.secrets)
            .expect("config");
        MySqlAdapter.connect(config).await
    })
    .await
}

async fn server(options: &[&str]) -> Option<(TestDb, Arc<dyn Connection>)> {
    let db = tablecli_testdb::mysql_with(options).await?;
    let conn = connect_as(&db, None).await;
    exec(&conn, "CREATE DATABASE IF NOT EXISTS app").await;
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
                ResultEvent::Message(_) => {}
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
        .expect("MySQL has one")
}

fn page<'a>(d: &'a Dashboard, name: &str) -> &'a Page {
    d.pages
        .iter()
        .find(|p| p.name == name)
        .unwrap_or_else(|| panic!("no page {name}"))
}

fn note(d: &Dashboard, name: &str) -> String {
    match &page(d, name).content {
        Content::Note(n) => n.clone(),
        other => panic!("{name} isn't a note: {other:?}"),
    }
}

fn cell<'a>(columns: &[Column], row: &'a [Value], name: &str) -> &'a Value {
    let i = columns
        .iter()
        .position(|c| c.name == name)
        .unwrap_or_else(|| panic!("no column {name}"));
    &row[i]
}

fn int(v: &Value) -> i64 {
    match v {
        Value::Int(n) => *n,
        Value::UInt(n) => i64::try_from(*n).expect("an id"),
        other => panic!("not a number: {other:?}"),
    }
}

async fn id(conn: &Arc<dyn Connection>) -> i64 {
    let (_, rows) = read(conn, "SELECT CONNECTION_ID()").await;
    int(&rows[0][0])
}

async fn mariadb(conn: &Arc<dyn Connection>) -> bool {
    let (_, rows) = read(conn, "SELECT version()").await;
    rows[0][0]
        .to_string()
        .to_ascii_lowercase()
        .contains("mariadb")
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
            "Queries",
            "Maintenance"
        ],
        "no Replication on a server without it"
    );
    exec(
        &conn,
        "CREATE TABLE app.things (id INT PRIMARY KEY, name TEXT)",
    )
    .await;
    exec(&conn, "INSERT INTO app.things VALUES (1, 'a'), (2, 'b')").await;
    for p in &d.pages {
        let Some(sql) = p.sql() else {
            continue;
        };
        let (columns, rows) = read(&conn, sql).await;
        if let Content::Figures(f) = &p.content {
            assert_eq!(rows.len(), 1, "one row");
            for fig in &f.figures {
                let v = cell(&columns, &rows[0], &fig.column);
                assert_ne!(*v, Value::Null, "{}", fig.column);
                if let Some(max) = &fig.max {
                    assert_ne!(*cell(&columns, &rows[0], max), Value::Null, "{max}");
                }
            }
        }
    }
    let (columns, rows) = read(&conn, page(&d, "Sessions").sql().unwrap_or_default()).await;
    assert!(
        rows.iter()
            .any(|r| cell(&columns, r, "command").to_string() == "tablecli (this dashboard)"),
        "{rows:?}"
    );
    let (columns, rows) = read(&conn, page(&d, "Tables").sql().unwrap_or_default()).await;
    assert!(
        rows.iter()
            .any(|r| cell(&columns, r, "table").to_string() == "things"),
        "{rows:?}"
    );
    // Queries per second: a counter, read from `Questions`.
    let Content::Figures(f) = &page(&d, "Overview").content else {
        panic!("figures");
    };
    let questions = f
        .figures
        .iter()
        .find(|f| f.label == "Queries")
        .expect("Queries");
    assert!(questions.counter && questions.column == "questions");
    // Each maintenance statement runs on a table of this server.
    let Content::Actions(actions) = &page(&d, "Maintenance").content else {
        panic!("actions");
    };
    for a in actions {
        exec(&conn, &a.statement.replace("{table}", "app.things")).await;
    }
}

/// A session holding a row lock and one waiting for it are a row of
/// Locks; killing the first with the page's action (the row's value
/// written as a literal) frees the second.
#[tokio::test]
async fn locks_show_who_waits_and_killing_the_holder_frees_the_waiter() {
    let Some((db, dash)) = server(&[]).await else {
        return;
    };
    exec(&dash, "CREATE TABLE app.held (id INT PRIMARY KEY, n INT)").await;
    exec(&dash, "INSERT INTO app.held VALUES (1, 0)").await;
    let holder = connect_as(&db, None).await;
    let waiter = connect_as(&db, None).await;
    let (holder_id, waiter_id) = (id(&holder).await, id(&waiter).await);
    exec(&holder, "BEGIN").await;
    exec(&holder, "SELECT * FROM app.held WHERE id = 1 FOR UPDATE").await;
    let waiting = tokio::spawn({
        let waiter = waiter.clone();
        async move { try_read(&waiter, "UPDATE app.held SET n = 1 WHERE id = 1").await }
    });
    let d = dashboard(&dash).await;
    let locks = page(&d, "Locks");
    let sql = locks.sql().expect("Locks reads").to_owned();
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
    assert_eq!(int(cell(&columns, &row, "waiting_id")), waiter_id);
    assert_eq!(int(cell(&columns, &row, "blocking_id")), holder_id);
    assert!(
        cell(&columns, &row, "waiting_query")
            .to_string()
            .contains("UPDATE app.held"),
        "{row:?}"
    );
    assert!(
        cell(&columns, &row, "locked_table")
            .to_string()
            .contains("held")
    );
    let Content::Rows(r) = &locks.content else {
        panic!("a rows page");
    };
    let kill = r
        .actions
        .iter()
        .find(|a| a.label == "Kill the blocking session")
        .expect("the action");
    assert!(kill.writes);
    let statement = kill
        .statement_for(Dialect::MySql, &columns, &row)
        .expect("a statement");
    assert_eq!(statement, format!("KILL {holder_id}"));
    exec(&dash, &statement).await;
    let freed = tokio::time::timeout(Duration::from_secs(20), waiting)
        .await
        .expect("the waiter is freed")
        .expect("task");
    assert!(freed.is_ok(), "{freed:?}");
}

/// A user without `PROCESS`: Sessions says what it misses and lists only
/// the user's own sessions, Locks says what to grant, and every page that
/// reads still reads.
#[tokio::test]
async fn a_user_without_process_is_told_what_it_cannot_see() {
    let Some((db, admin)) = server(&[]).await else {
        return;
    };
    exec(&admin, "CREATE USER limited@'%' IDENTIFIED BY 'limited'").await;
    exec(&admin, "GRANT ALL ON app.* TO limited@'%'").await;
    let limited = connect_as(&db, Some(("limited", "limited"))).await;
    let d = dashboard(&limited).await;
    assert!(page(&d, "Sessions").about.contains("GRANT PROCESS"));
    assert!(note(&d, "Locks").contains("GRANT PROCESS"));
    for p in &d.pages {
        if let Some(sql) = p.sql() {
            read(&limited, sql).await;
        }
    }
    let (columns, rows) = read(&limited, page(&d, "Sessions").sql().unwrap_or_default()).await;
    let users: Vec<String> = rows
        .iter()
        .map(|r| cell(&columns, r, "user").to_string())
        .collect();
    assert!(!users.is_empty());
    assert!(users.iter().all(|u| u == "limited"), "{users:?}");
    // With PROCESS (a global privilege: for sessions opened after the
    // grant), every session, and nothing to say.
    exec(&admin, "GRANT PROCESS ON *.* TO limited@'%'").await;
    let limited = connect_as(&db, Some(("limited", "limited"))).await;
    let d = dashboard(&limited).await;
    assert!(!page(&d, "Sessions").about.contains("GRANT PROCESS"));
    assert!(page(&d, "Locks").sql().is_some() || !note(&d, "Locks").contains("GRANT PROCESS"));
    let (columns, rows) = read(&limited, page(&d, "Sessions").sql().unwrap_or_default()).await;
    assert!(
        rows.iter()
            .any(|r| cell(&columns, r, "user").to_string() == "root"),
        "{rows:?}"
    );
}

/// With the performance schema off, Queries says how to turn it on (and,
/// on MySQL, so does Locks, whose waits live there); the pages that read
/// still read.
#[tokio::test]
async fn with_the_performance_schema_off_queries_is_a_note() {
    let Some((_db, conn)) = server(&["--performance-schema=OFF"]).await else {
        return;
    };
    let d = dashboard(&conn).await;
    assert!(note(&d, "Queries").contains("performance_schema = ON"));
    if mariadb(&conn).await {
        assert!(page(&d, "Locks").sql().is_some(), "MariaDB's are elsewhere");
    } else {
        assert!(note(&d, "Locks").contains("performance_schema = ON"));
    }
    for p in &d.pages {
        if let Some(sql) = p.sql() {
            read(&conn, sql).await;
        }
    }
}

/// With the performance schema on (MariaDB's is off by default), Queries
/// reads the statement digests.
#[tokio::test]
async fn with_the_performance_schema_on_queries_reads_the_digests() {
    let Some((_db, conn)) = server(&["--performance-schema=ON"]).await else {
        return;
    };
    let d = dashboard(&conn).await;
    let Some(sql) = page(&d, "Queries").sql() else {
        panic!("a note: {}", note(&d, "Queries"));
    };
    exec(&conn, "SELECT 42 AS answer").await;
    let (columns, rows) = read(&conn, sql).await;
    assert!(!rows.is_empty());
    assert!(columns.iter().any(|c| c.name == "mean_ms"));
    assert!(
        rows.iter()
            .any(|r| cell(&columns, r, "query").to_string().contains("42")
                || cell(&columns, r, "query").to_string().contains("answer")),
        "{rows:?}"
    );
}
