//! The Postgres dashboard's maintenance actions against a real server
//! (skipped without one, as `postgres.rs`): each runs, its verbose lines
//! arrive as messages, names that need quoting are quoted, a materialized
//! view is refreshed concurrently only with a unique index, a vacuum full
//! waits for a reader (and shows on Locks) and can be cancelled, and a
//! role that doesn't own the table is told so.
//!
//! `TABLECLI_TEST_POSTGRES_IMAGE` picks the server, as for `dashboard.rs`.

use std::sync::Arc;
use std::time::{Duration, Instant};

use tablecli_core::dashboard::{ActionScope, Content, Maintenance};
use tablecli_core::secrecy::SecretString;
use tablecli_core::{
    Adapter, ConnectConfig, Connection, Dialect, Error, Message, ObjectKind, ObjectPath,
    ResultEvent, RowSink, Value,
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

/// Runs `sql` as a tab does: its rows and the server's messages.
async fn run(
    conn: &Arc<dyn Connection>,
    sql: &str,
) -> (Result<(), Error>, Vec<Vec<Value>>, Vec<Message>) {
    let (sink, mut rx) = RowSink::channel(None);
    let collect = async move {
        let (mut rows, mut messages) = (Vec::new(), Vec::new());
        while let Some(ev) = rx.recv().await {
            match ev {
                ResultEvent::Rows(r) => rows.extend(r.into_iter().map(|r| r.into_vec())),
                ResultEvent::Message(m) => messages.push(m),
                ResultEvent::Columns(_) | ResultEvent::ColumnsAdded(_) => {}
            }
        }
        (rows, messages)
    };
    let (done, (rows, messages)) = tokio::join!(conn.execute(sql, sink), collect);
    (done.map(|_| ()), rows, messages)
}

async fn ok(conn: &Arc<dyn Connection>, sql: &str) -> (Vec<Vec<Value>>, Vec<Message>) {
    let (done, rows, messages) = run(conn, sql).await;
    done.unwrap_or_else(|e| panic!("{e}\n{sql}"));
    (rows, messages)
}

/// Every maintenance action of the dashboard.
async fn actions(conn: &Arc<dyn Connection>) -> Vec<Maintenance> {
    let d = conn
        .dashboard()
        .await
        .expect("read")
        .expect("Postgres has one");
    d.pages
        .into_iter()
        .filter_map(|p| match p.content {
            Content::Actions(a) => Some(a),
            _ => None,
        })
        .flatten()
        .collect()
}

fn path(schema: &str, kind: ObjectKind, name: &str) -> ObjectPath {
    ObjectPath::root()
        .child(ObjectKind::Schema, schema)
        .child(kind, name)
}

/// The actions of `scope` offered for `object` (their `only_if` asked).
async fn offered(
    conn: &Arc<dyn Connection>,
    all: &[Maintenance],
    scope: ActionScope,
    object: &ObjectPath,
) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for a in all.iter().filter(|a| a.scope == scope) {
        if let Some(cond) = &a.only_if {
            let sql = a
                .for_object(cond, Dialect::Postgres, object)
                .expect("named");
            let (rows, _) = ok(conn, &sql).await;
            if rows.first().and_then(|r| r.first()) != Some(&Value::Bool(true)) {
                continue;
            }
        }
        let sql = a
            .for_object(&a.statement, Dialect::Postgres, object)
            .expect("named");
        out.push((a.name.clone(), sql));
    }
    out
}

/// Each action on a table with dead rows (in a schema and under a name
/// that need quoting) and on the database runs; the verbose ones say what
/// they did, as messages; none of these statements is accepted inside a
/// transaction where the action says so.
#[tokio::test]
async fn every_action_runs_and_says_what_it_did() {
    let Some(db) = tablecli_testdb::postgres().await else {
        return;
    };
    let conn = connect_as(&db, None).await;
    ok(&conn, r#"CREATE SCHEMA "sales data""#).await;
    ok(
        &conn,
        r#"CREATE TABLE "sales data"."Odd Name" (id int PRIMARY KEY, note text)"#,
    )
    .await;
    ok(
        &conn,
        r#"INSERT INTO "sales data"."Odd Name" SELECT g, 'x' FROM generate_series(1, 2000) g"#,
    )
    .await;
    ok(
        &conn,
        r#"DELETE FROM "sales data"."Odd Name" WHERE id % 2 = 0"#,
    )
    .await;
    let all = actions(&conn).await;
    let table = path("sales data", ObjectKind::Table, "Odd Name");
    let names: Vec<String> = offered(&conn, &all, ActionScope::Table, &table)
        .await
        .into_iter()
        .map(|(n, _)| n)
        .collect();
    assert_eq!(
        names,
        [
            "Analyze",
            "Vacuum",
            "Vacuum and analyze",
            "Vacuum full",
            "Reindex concurrently"
        ]
    );
    for (name, sql) in offered(&conn, &all, ActionScope::Table, &table).await {
        assert!(sql.contains(r#""sales data"."Odd Name""#), "{sql}");
        let (_, messages) = ok(&conn, &sql).await;
        assert!(!messages.is_empty(), "{name} says what it did");
        if name == "Vacuum" {
            assert!(
                messages
                    .iter()
                    .any(|m| m.severity == "INFO" && m.text.contains("Odd Name")),
                "{messages:?}"
            );
        }
    }
    // The database's, as the dashboard lists them.
    for a in all.iter().filter(|a| a.scope == ActionScope::Database) {
        ok(&conn, &a.statement).await;
    }
    // Those that say so can't run in a transaction.
    for a in all.iter().filter(|a| a.outside_transaction) {
        let sql = a
            .for_object(&a.statement, Dialect::Postgres, &table)
            .expect("named");
        ok(&conn, "BEGIN").await;
        let (done, _, _) = run(&conn, &sql).await;
        ok(&conn, "ROLLBACK").await;
        let e = done.expect_err("refused in a transaction");
        assert!(
            e.to_string().contains("transaction block"),
            "{}: {e}",
            a.name
        );
    }
}

/// A materialized view: refreshed concurrently only with a unique index.
#[tokio::test]
async fn a_materialized_view_is_refreshed_concurrently_only_with_a_unique_index() {
    let Some(db) = tablecli_testdb::postgres().await else {
        return;
    };
    let conn = connect_as(&db, None).await;
    ok(
        &conn,
        "CREATE MATERIALIZED VIEW plain AS SELECT g AS n FROM generate_series(1, 10) g",
    )
    .await;
    ok(
        &conn,
        "CREATE MATERIALIZED VIEW keyed AS SELECT g AS n FROM generate_series(1, 10) g",
    )
    .await;
    ok(&conn, "CREATE UNIQUE INDEX keyed_n ON keyed (n)").await;
    let all = actions(&conn).await;
    for (name, concurrently) in [("plain", false), ("keyed", true)] {
        let view = path("public", ObjectKind::MaterializedView, name);
        let got = offered(&conn, &all, ActionScope::MaterializedView, &view).await;
        let has = got.iter().any(|(n, _)| n == "Refresh concurrently");
        assert_eq!(has, concurrently, "{name}: {got:?}");
        for (_, sql) in got {
            ok(&conn, &sql).await;
        }
    }
}

/// A vacuum full waits for a session reading the table, shows on Locks
/// while it waits, and can be cancelled.
#[tokio::test]
async fn vacuum_full_waits_for_a_reader_and_can_be_cancelled() {
    let Some(db) = tablecli_testdb::postgres().await else {
        return;
    };
    let conn = connect_as(&db, None).await;
    ok(
        &conn,
        "CREATE TABLE busy AS SELECT g AS n FROM generate_series(1, 100) g",
    )
    .await;
    let reader = connect_as(&db, None).await;
    ok(&reader, "BEGIN").await;
    ok(&reader, "SELECT count(*) FROM busy").await;
    let all = actions(&conn).await;
    let full = all
        .iter()
        .find(|a| a.scope == ActionScope::Table && a.name == "Vacuum full")
        .expect("vacuum full");
    let sql = full
        .for_object(
            &full.statement,
            Dialect::Postgres,
            &path("public", ObjectKind::Table, "busy"),
        )
        .expect("named");
    let worker = connect_as(&db, None).await;
    let canceller = worker.canceller().expect("Postgres cancels");
    let waiting = tokio::spawn({
        let worker = worker.clone();
        async move { run(&worker, &sql).await.0 }
    });
    let d = conn.dashboard().await.expect("read").expect("one");
    let locks = d
        .pages
        .iter()
        .find(|p| p.name == "Locks")
        .and_then(|p| p.sql())
        .expect("Locks")
        .to_owned();
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let (rows, _) = ok(&conn, &locks).await;
        if rows
            .iter()
            .any(|r| r.iter().any(|v| v.to_string().contains("VACUUM (FULL")))
        {
            break;
        }
        assert!(Instant::now() < deadline, "the vacuum full doesn't wait");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    canceller.cancel().await.expect("cancel sent");
    let done = tokio::time::timeout(Duration::from_secs(20), waiting)
        .await
        .expect("it ends")
        .expect("task");
    assert!(matches!(done, Err(Error::Cancelled)), "{done:?}");
    ok(&reader, "ROLLBACK").await;
}

/// A role that doesn't own the table: the server's warning (vacuum,
/// analyze skip it) or its refusal (reindex) is what comes back.
#[tokio::test]
async fn a_role_that_does_not_own_the_table_is_told_so() {
    let Some(db) = tablecli_testdb::postgres().await else {
        return;
    };
    let admin = connect_as(&db, None).await;
    ok(&admin, "CREATE TABLE owned (n int)").await;
    ok(&admin, "CREATE ROLE other LOGIN PASSWORD 'other'").await;
    ok(&admin, "GRANT SELECT ON owned TO other").await;
    let other = connect_as(&db, Some(("other", "other"))).await;
    let all = actions(&other).await;
    let table = path("public", ObjectKind::Table, "owned");
    for (name, sql) in offered(&other, &all, ActionScope::Table, &table).await {
        let (done, _, messages) = run(&other, &sql).await;
        match done {
            Ok(()) => assert!(
                messages
                    .iter()
                    .any(|m| m.severity == "WARNING" && m.text.contains("skipping")),
                "{name}: {messages:?}"
            ),
            Err(e) => assert!(
                e.to_string().contains("owner") || e.to_string().contains("permission"),
                "{name}: {e}"
            ),
        }
    }
}
