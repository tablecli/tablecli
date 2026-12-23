//! Integration tests against a real server: a Postgres container when Docker
//! is running, or `TABLECLI_TEST_POSTGRES_URL` (e.g.
//! `postgres://user@127.0.0.1:5432/db?sslmode=disable`); skipped otherwise.
//! See `tablecli-testdb`. Each test works in its own schema.

use std::sync::Arc;
use std::time::Duration;

use tablecli_core::{
    Adapter, Column, ConnectConfig, Connection, Error, ExecSummary, ObjectKind, ObjectPath,
    ResultEvent, RowSink, Value,
};
use tablecli_postgres::PostgresAdapter;
use tablecli_testdb::TestDb;

async fn connect() -> Option<(TestDb, Arc<dyn Connection>)> {
    let db = tablecli_testdb::postgres().await?;
    let conn = connect_url(&db.url, false).await;
    Some((db, conn))
}

async fn connect_url(url: &str, read_only: bool) -> Arc<dyn Connection> {
    tablecli_testdb::eventually(|| async {
        let mut parsed = PostgresAdapter.parse_target(url).expect("valid test URL");
        if read_only {
            parsed
                .values
                .insert(tablecli_core::READ_ONLY_OPTION.into(), "true".into());
        }
        let config = ConnectConfig::new(PostgresAdapter.options(), parsed.values, parsed.secrets)
            .expect("config");
        PostgresAdapter.connect(config).await
    })
    .await
}

async fn run(
    conn: &Arc<dyn Connection>,
    sql: &str,
    limit: Option<u64>,
) -> Result<(ExecSummary, Vec<Column>, Vec<Vec<Value>>), Error> {
    let (sink, mut rx) = RowSink::channel(limit);
    let collector = tokio::spawn(async move {
        let (mut cols, mut rows) = (Vec::new(), Vec::new());
        while let Some(ev) = rx.recv().await {
            match ev {
                ResultEvent::Columns(c) => cols = c,
                ResultEvent::Rows(r) => rows.extend(r.into_iter().map(Vec::from)),
                ResultEvent::ColumnsAdded(_) | ResultEvent::Message(_) => {}
            }
        }
        (cols, rows)
    });
    let summary = conn.execute(sql, sink).await?;
    let (cols, rows) = collector.await.expect("collector");
    Ok((summary, cols, rows))
}

/// Creates a fresh schema for the test and drops it afterwards.
struct Schema {
    conn: Arc<dyn Connection>,
    name: String,
}

impl Schema {
    async fn new(conn: &Arc<dyn Connection>, test: &str) -> Self {
        let name = format!("tablecli_test_{test}_{}", std::process::id());
        run(conn, &format!("DROP SCHEMA IF EXISTS {name} CASCADE"), None)
            .await
            .expect("drop");
        run(conn, &format!("CREATE SCHEMA {name}"), None)
            .await
            .expect("create");
        Self {
            conn: conn.clone(),
            name,
        }
    }

    async fn drop(self) {
        let _ = run(
            &self.conn,
            &format!("DROP SCHEMA {} CASCADE", self.name),
            None,
        )
        .await;
    }
}

#[tokio::test]
async fn decodes_common_types() {
    let Some((_db, conn)) = connect().await else {
        return;
    };
    let (_, cols, rows) = run(
        &conn,
        "SELECT 1::int2, 2::int4, 3::int8, 1.5::float4, 2.25::float8, 12.50::numeric(10,2), \
                true, 'héllo'::text, 'x'::varchar(3), '\\xdead'::bytea, \
                '2026-11-09'::date, '16:15:00.5'::time, '2026-11-09 16:15:00'::timestamp, \
                '2026-11-09 16:15:00+01'::timestamptz, '1 year 2 days 03:00'::interval, \
                '12345678-9abc-def0-1234-56789abcdef0'::uuid, '{\"a\": 1}'::json, \
                '{\"a\": 1}'::jsonb, ARRAY[1, NULL, 3], ARRAY[['a','b'],['c','d']], \
                '10.0.0.1'::inet, '10.0.0.0/8'::cidr, NULL::int, 'infinity'::date, \
                12.5::money",
        None,
    )
    .await
    .expect("select");
    let r = &rows[0];
    let s = |i: usize| r[i].to_string();
    assert_eq!(cols[0].type_name, "int2");
    assert_eq!(cols[13].type_name, "timestamptz");
    assert_eq!(r[0], Value::Int(1));
    assert_eq!(r[2], Value::Int(3));
    assert_eq!(r[3], Value::Float(1.5));
    assert_eq!(r[5], Value::Decimal("12.50".into()));
    assert_eq!(r[6], Value::Bool(true));
    assert_eq!(s(7), "héllo");
    assert_eq!(r[9], Value::Bytes(vec![0xde, 0xad].into()));
    assert_eq!(r[10], Value::Date("2026-11-09".into()));
    assert_eq!(s(11), "16:15:00.5");
    assert_eq!(s(12), "2026-11-09 16:15:00");
    assert_eq!(s(13), "2026-11-09 15:15:00+00");
    assert_eq!(s(14), "1 year 2 days 03:00:00");
    assert_eq!(s(15), "12345678-9abc-def0-1234-56789abcdef0");
    assert_eq!(r[16], Value::Json("{\"a\": 1}".into()));
    assert_eq!(r[17], Value::Json("{\"a\": 1}".into()));
    assert_eq!(s(18), "[1, NULL, 3]");
    assert_eq!(s(19), "[[a, b], [c, d]]");
    assert_eq!(s(20), "10.0.0.1");
    assert_eq!(s(21), "10.0.0.0/8");
    assert_eq!(r[22], Value::Null);
    assert_eq!(s(23), "infinity");
    assert_eq!(s(24), "12.50");
}

#[tokio::test]
async fn streams_with_limit_and_reports_dml() {
    let Some((_db, conn)) = connect().await else {
        return;
    };
    let schema = Schema::new(&conn, "dml").await;
    let t = format!("{}.t", schema.name);
    run(
        &conn,
        &format!("CREATE TABLE {t} (id serial PRIMARY KEY, v text)"),
        None,
    )
    .await
    .expect("create");
    let (summary, _, _) = run(
        &conn,
        &format!("INSERT INTO {t} (v) SELECT 'v' || g FROM generate_series(1, 2000) g"),
        None,
    )
    .await
    .expect("insert");
    assert_eq!(summary.rows_affected, Some(2000));

    let (summary, _, rows) = run(&conn, &format!("SELECT * FROM {t} ORDER BY id"), Some(100))
        .await
        .expect("select");
    assert!(summary.truncated);
    assert_eq!(rows.len(), 100);
    // The connection is still in a usable state after stopping early.
    let (_, _, rows) = run(&conn, &format!("SELECT count(*) FROM {t}"), None)
        .await
        .expect("count");
    assert_eq!(rows[0][0], Value::Int(2000));

    let (_, cols, rows) = run(
        &conn,
        &format!("UPDATE {t} SET v = 'x' WHERE id <= 2 RETURNING id"),
        None,
    )
    .await
    .expect("update returning");
    assert_eq!(cols[0].name, "id");
    assert_eq!(rows.len(), 2);
    schema.drop().await;
}

#[tokio::test]
async fn errors_carry_server_message() {
    let Some((_db, conn)) = connect().await else {
        return;
    };
    let err = run(&conn, "SELECT * FROM definitely_missing_table", None)
        .await
        .expect_err("missing");
    let msg = err.to_string();
    assert!(
        msg.contains("ERROR") && msg.contains("does not exist"),
        "{msg}"
    );
}

#[tokio::test]
async fn catalog_and_ddl() {
    let Some((_db, conn)) = connect().await else {
        return;
    };
    let schema = Schema::new(&conn, "catalog").await;
    let s = &schema.name;
    for sql in [
        format!(
            "CREATE TABLE {s}.users (id bigserial PRIMARY KEY, email text NOT NULL UNIQUE, n int DEFAULT 3)"
        ),
        format!("CREATE INDEX users_n ON {s}.users (n)"),
        format!("CREATE VIEW {s}.v AS SELECT id FROM {s}.users"),
        format!("CREATE FUNCTION {s}.add(a int, b int) RETURNS int LANGUAGE sql AS 'SELECT a + b'"),
    ] {
        run(&conn, &sql, None).await.expect(&sql);
    }

    let root = conn.children(&ObjectPath::root()).await.expect("schemas");
    assert!(
        root.iter()
            .any(|e| &e.name == s && e.kind == ObjectKind::Schema)
    );
    let pg_catalog = root
        .iter()
        .find(|e| e.name == "pg_catalog")
        .expect("system schema");
    assert_eq!(pg_catalog.detail.as_deref(), Some("system"));

    let sp = ObjectPath::root().child(ObjectKind::Schema, s.clone());
    let objects = conn.children(&sp).await.expect("objects");
    let names: Vec<_> = objects.iter().map(|e| (e.kind, e.name.as_str())).collect();
    assert_eq!(
        names,
        vec![
            (ObjectKind::Table, "users"),
            (ObjectKind::View, "v"),
            (ObjectKind::Folder, "Functions"),
            (ObjectKind::Folder, "Sequences"),
        ]
    );

    let users = sp.child(ObjectKind::Table, "users");
    let cols = conn.children(&users).await.expect("columns");
    assert_eq!(cols[0].detail.as_deref(), Some("bigint pk not null"));
    assert_eq!(cols.last().map(|c| c.name.as_str()), Some("Indexes"));
    let idx = conn
        .children(&users.child(ObjectKind::Folder, "Indexes"))
        .await
        .expect("indexes");
    let idx_names: Vec<_> = idx.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(idx_names, vec!["users_email_key", "users_n", "users_pkey"]);

    let ddl = conn.ddl(&users).await.expect("ddl").expect("some");
    assert!(ddl.contains("email text NOT NULL"), "{ddl}");
    assert!(ddl.contains("PRIMARY KEY (id)"), "{ddl}");
    assert!(ddl.contains("CREATE INDEX users_n"), "{ddl}");

    let view = conn
        .ddl(&sp.child(ObjectKind::View, "v"))
        .await
        .expect("ddl")
        .expect("some");
    assert!(
        view.starts_with(&format!("CREATE VIEW \"{s}\".\"v\" AS")) || view.contains("CREATE VIEW"),
        "{view}"
    );

    let funcs = conn
        .children(&sp.child(ObjectKind::Folder, "Functions"))
        .await
        .expect("functions");
    assert_eq!(funcs[0].name, "add(integer, integer)");
    let fdef = conn
        .ddl(
            &sp.child(ObjectKind::Folder, "Functions")
                .child(ObjectKind::Function, funcs[0].name.clone()),
        )
        .await
        .expect("fn ddl")
        .expect("some");
    assert!(fdef.contains("CREATE OR REPLACE FUNCTION"), "{fdef}");
    schema.drop().await;
}

#[tokio::test]
async fn cancel_stops_long_query() {
    let Some((_db, conn)) = connect().await else {
        return;
    };
    let canceller = conn.canceller().expect("cancel supported");
    let task = {
        let conn = conn.clone();
        tokio::spawn(async move { run(&conn, "SELECT pg_sleep(30)", None).await })
    };
    tokio::time::sleep(Duration::from_millis(300)).await;
    canceller.cancel().await.expect("cancel request");
    let result = tokio::time::timeout(Duration::from_secs(5), task)
        .await
        .expect("stopped")
        .expect("task");
    assert!(matches!(result, Err(Error::Cancelled)), "{result:?}");
    run(&conn, "SELECT 1", None).await.expect("still usable");
}

#[tokio::test]
async fn read_only_option_makes_the_session_read_only() {
    let Some(db) = tablecli_testdb::postgres().await else {
        return;
    };
    let conn = connect_url(&db.url, true).await;
    let (_, _, rows) = run(&conn, "SHOW default_transaction_read_only", None)
        .await
        .expect("show");
    assert_eq!(rows, vec![vec![Value::Text("on".into())]]);
    let err = run(&conn, "CREATE TEMP TABLE ro_check (n int)", None)
        .await
        .expect_err("read-only");
    assert!(err.to_string().contains("read-only"), "{err}");
}

/// A connection killed on the server (as by a restart) is opened again on
/// the next statement.
#[tokio::test]
async fn reconnects_after_the_server_drops_the_connection() {
    let Some((db, conn)) = connect().await else {
        return;
    };
    let pid = |rows: Vec<Vec<Value>>| rows[0][0].to_string();
    let (_, _, rows) = run(&conn, "SELECT pg_backend_pid()", None)
        .await
        .expect("pid");
    let before = pid(rows);
    let other = connect_url(&db.url, false).await;
    run(
        &other,
        &format!("SELECT pg_terminate_backend({before})"),
        None,
    )
    .await
    .expect("terminate");
    tokio::time::sleep(Duration::from_millis(200)).await;
    // The statement that meets the closed socket may fail; the next works.
    let mut after = None;
    for _ in 0..2 {
        if let Ok((_, _, rows)) = run(&conn, "SELECT pg_backend_pid()", None).await {
            after = Some(pid(rows));
            break;
        }
    }
    let after = after.expect("reconnected");
    assert_ne!(after, before, "a new session");
}

/// Ends the session `pid` from `other` and waits, within a bound, until the
/// server no longer has it, then a little more for the closed socket to
/// reach the driver.
async fn terminate(other: &Arc<dyn Connection>, pid: &str) {
    run(other, &format!("SELECT pg_terminate_backend({pid})"), None)
        .await
        .expect("terminate");
    let gone = format!("SELECT count(*) FROM pg_stat_activity WHERE pid = {pid}");
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        let (_, _, rows) = run(other, &gone, None).await.expect("pg_stat_activity");
        if rows[0][0] == Value::Int(0) {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "session {pid} still there"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
}

/// The message of a statement that met a session lost inside a transaction.
fn is_transaction_lost(err: &Error) -> bool {
    let msg = err.to_string();
    matches!(err, Error::TransactionLost(_))
        && msg.contains("session was lost")
        && msg.contains("rolled back")
}

/// A session ended inside a transaction (by another session here; an idle
/// timeout or a failover does the same) is not silently replaced: the next
/// statement fails saying the transaction is gone, nothing of it was
/// committed, and the statement after runs on a new session outside any
/// transaction.
#[tokio::test]
async fn a_session_lost_inside_a_transaction_is_reported() {
    let Some((db, conn)) = connect().await else {
        return;
    };
    let schema = Schema::new(&conn, "lost_tx").await;
    let t = format!("{}.t1", schema.name);
    let other = connect_url(&db.url, false).await;
    run(&conn, &format!("CREATE TABLE {t} (n int)"), None)
        .await
        .expect("create");
    let pid = async |conn: &Arc<dyn Connection>| {
        let (_, _, rows) = run(conn, "SELECT pg_backend_pid()", None)
            .await
            .expect("pid");
        rows[0][0].to_string()
    };
    let count = format!("SELECT n FROM {t} ORDER BY n");

    run(&conn, "BEGIN", None).await.expect("begin");
    run(&conn, &format!("INSERT INTO {t} VALUES (1)"), None)
        .await
        .expect("insert 1");
    let before = pid(&conn).await;
    terminate(&other, &before).await;

    let err = run(&conn, &format!("INSERT INTO {t} VALUES (2)"), None)
        .await
        .expect_err("the transaction is gone");
    assert!(is_transaction_lost(&err), "{err}");
    let after = pid(&conn).await;
    assert_ne!(after, before, "the next statement runs on a new session");
    assert!(!in_transaction(&conn).await, "and outside a transaction");
    let (_, _, rows) = run(&other, &count, None).await.expect("count");
    assert!(rows.is_empty(), "nothing of the transaction: {rows:?}");

    // Lost while a statement inside the transaction runs: that statement,
    // or at the latest the next one, says so; none runs on a new session
    // before.
    run(&conn, "BEGIN", None).await.expect("begin");
    run(&conn, &format!("INSERT INTO {t} VALUES (3)"), None)
        .await
        .expect("insert 3");
    let before = pid(&conn).await;
    let sleeping = {
        let conn = conn.clone();
        tokio::spawn(async move { run(&conn, "SELECT pg_sleep(30)", None).await })
    };
    let wait = std::time::Instant::now() + Duration::from_secs(10);
    let busy = format!(
        "SELECT count(*) FROM pg_stat_activity WHERE pid = {before} AND query LIKE '%pg_sleep%'"
    );
    loop {
        let (_, _, rows) = run(&other, &busy, None).await.expect("activity");
        if rows[0][0] == Value::Int(1) {
            break;
        }
        assert!(std::time::Instant::now() < wait, "pg_sleep never started");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    terminate(&other, &before).await;
    let err = tokio::time::timeout(Duration::from_secs(10), sleeping)
        .await
        .expect("the statement returned")
        .expect("task")
        .expect_err("its session ended");
    if !is_transaction_lost(&err) {
        let err = run(&conn, &format!("INSERT INTO {t} VALUES (4)"), None)
            .await
            .expect_err("the transaction is gone");
        assert!(is_transaction_lost(&err), "{err}");
    }
    assert_ne!(pid(&conn).await, before);
    assert!(!in_transaction(&conn).await);
    let (_, _, rows) = run(&other, &count, None).await.expect("count");
    assert!(rows.is_empty(), "nothing of either transaction: {rows:?}");

    // A catalog load that meets the closed session first reconnects, and
    // the next statement still says the transaction is gone.
    run(&conn, "BEGIN", None).await.expect("begin");
    run(&conn, &format!("INSERT INTO {t} VALUES (6)"), None)
        .await
        .expect("insert 6");
    let before = pid(&conn).await;
    terminate(&other, &before).await;
    conn.children(&ObjectPath::root())
        .await
        .expect("the catalog loads on a new session");
    let err = run(&conn, &format!("INSERT INTO {t} VALUES (7)"), None)
        .await
        .expect_err("the transaction is gone");
    assert!(is_transaction_lost(&err), "{err}");
    let (_, _, rows) = run(&other, &count, None).await.expect("count");
    assert!(rows.is_empty(), "{rows:?}");

    // Outside a transaction the reconnect stays silent.
    let before = pid(&conn).await;
    terminate(&other, &before).await;
    run(&conn, &format!("INSERT INTO {t} VALUES (5)"), None)
        .await
        .expect("a new session, no transaction lost");
    let (_, _, rows) = run(&other, &count, None).await.expect("count");
    assert_eq!(rows, vec![vec![Value::Int(5)]]);
    schema.drop().await;
}

/// Whether the session is inside a transaction block (`SAVEPOINT` fails
/// outside one).
async fn in_transaction(conn: &Arc<dyn Connection>) -> bool {
    let inside = run(conn, "SAVEPOINT probe", None).await.is_ok();
    if inside {
        run(conn, "RELEASE SAVEPOINT probe", None)
            .await
            .expect("release");
    }
    inside
}

/// With a row limit, a query reads through a cursor: the server stops at
/// the limit (a million-row result returns at once), the session is left
/// outside any transaction, and what a cursor can't hold falls back.
#[tokio::test]
async fn row_limit_reads_through_a_server_side_cursor() {
    let Some((_db, conn)) = connect().await else {
        return;
    };
    let schema = Schema::new(&conn, "cursor").await;
    let t = format!("{}.t", schema.name);

    // `pg_sleep` per row makes reading everything take ~20 minutes; the
    // cursor stops after one FETCH (1000 rows ≈ 1 s).
    let started = std::time::Instant::now();
    let (summary, cols, rows) = run(
        &conn,
        "SELECT i, pg_sleep(0.001) FROM generate_series(1, 1000000) i",
        Some(5),
    )
    .await
    .expect("cursor select");
    assert_eq!(rows.len(), 5);
    assert!(summary.truncated);
    assert_eq!(cols[0].name, "i");
    assert_eq!(rows[0][0], Value::Int(1));
    assert!(
        started.elapsed() < Duration::from_secs(30),
        "stopped at the limit: {:?}",
        started.elapsed()
    );
    assert!(!in_transaction(&conn).await, "its own transaction ended");

    // Results smaller than a FETCH, exactly one, and empty.
    for (n, want) in [(3, 3), (1000, 1000), (2500, 2500), (0, 0)] {
        let (_, _, rows) = run(
            &conn,
            &format!("SELECT * FROM generate_series(1, {n})"),
            Some(10_000),
        )
        .await
        .expect("select");
        assert_eq!(rows.len(), want);
    }

    // A data-modifying WITH can't be a cursor: it runs as usual, and commits.
    run(&conn, &format!("CREATE TABLE {t} (id int)"), None)
        .await
        .expect("create");
    run(&conn, &format!("INSERT INTO {t} VALUES (1), (2)"), None)
        .await
        .expect("insert");
    let (_, _, rows) = run(
        &conn,
        &format!("WITH d AS (DELETE FROM {t} WHERE id = 1 RETURNING id) SELECT * FROM d"),
        Some(100),
    )
    .await
    .expect("modifying with");
    assert_eq!(rows, vec![vec![Value::Int(1)]]);
    let (_, _, rows) = run(&conn, &format!("SELECT count(*) FROM {t}"), Some(100))
        .await
        .expect("count");
    assert_eq!(rows[0][0], Value::Int(1));
    assert!(!in_transaction(&conn).await);

    // Errors are the statement's own, and leave no transaction open.
    let err = run(&conn, "SELECT * FROM no_such_table", Some(100))
        .await
        .expect_err("missing table");
    assert!(err.to_string().contains("no_such_table"), "{err}");
    let err = run(
        &conn,
        "SELECT 1 / (i - 3) FROM generate_series(1, 5) i",
        Some(100),
    )
    .await
    .expect_err("division by zero while fetching");
    assert!(err.to_string().contains("division by zero"), "{err}");
    assert!(!in_transaction(&conn).await);

    // Inside the user's transaction: cursors don't end it, and a statement
    // that falls back doesn't abort it.
    run(&conn, "BEGIN", None).await.expect("begin");
    run(&conn, &format!("INSERT INTO {t} VALUES (3)"), None)
        .await
        .expect("insert in tx");
    let (_, _, rows) = run(&conn, &format!("SELECT id FROM {t} ORDER BY id"), Some(100))
        .await
        .expect("select in tx");
    assert_eq!(rows.len(), 2);
    run(
        &conn,
        &format!("WITH d AS (DELETE FROM {t} WHERE id = 3 RETURNING id) SELECT * FROM d"),
        Some(100),
    )
    .await
    .expect("modifying with in tx");
    assert!(
        in_transaction(&conn).await,
        "still in the user's transaction"
    );
    run(&conn, "ROLLBACK", None).await.expect("rollback");
    let (_, _, rows) = run(&conn, &format!("SELECT id FROM {t}"), Some(100))
        .await
        .expect("after rollback");
    assert_eq!(
        rows,
        vec![vec![Value::Int(2)]],
        "the transaction rolled back"
    );

    schema.drop().await;
}

/// `timestamptz` shows in the session time zone, with the offset in force
/// at each instant, and follows `SET TIME ZONE` / `RESET`.
#[tokio::test]
async fn timestamptz_follows_the_session_time_zone() {
    let Some((_db, conn)) = connect().await else {
        return;
    };
    let sql = "SELECT '2026-01-15 12:00:00+00'::timestamptz, '2026-07-01 12:00:00+00'::timestamptz, \
               ARRAY['2026-01-15 12:00:00+00'::timestamptz]";
    let show = |rows: &Vec<Vec<Value>>| rows[0].iter().map(ToString::to_string).collect::<Vec<_>>();
    run(&conn, "SET TIME ZONE 'Europe/Paris'", None)
        .await
        .expect("set");
    let (_, _, rows) = run(&conn, sql, Some(10)).await.expect("paris");
    assert_eq!(
        show(&rows),
        [
            "2026-01-15 13:00:00+01",
            "2026-07-01 14:00:00+02",
            "[2026-01-15 13:00:00+01]"
        ]
    );
    run(&conn, "SET timezone = 'Asia/Kolkata'", None)
        .await
        .expect("set");
    let (_, _, rows) = run(&conn, sql, None).await.expect("kolkata");
    assert_eq!(show(&rows)[0], "2026-01-15 17:30:00+05:30");
    run(&conn, "RESET timezone", None).await.expect("reset");
    let (_, _, rows) = run(&conn, sql, None).await.expect("utc");
    assert_eq!(show(&rows)[0], "2026-01-15 12:00:00+00");
}

/// A Mermaid diagram of a schema, and of the whole connection (system
/// schemas left out).
#[tokio::test]
async fn diagram_of_foreign_keys() {
    let Some((_db, conn)) = connect().await else {
        return;
    };
    let schema = Schema::new(&conn, "erd").await;
    let s = &schema.name;
    for sql in [
        format!("CREATE TABLE {s}.customers (id int PRIMARY KEY, name text)"),
        format!(
            "CREATE TABLE {s}.orders (id int PRIMARY KEY, customer int REFERENCES {s}.customers, total numeric(10,2))"
        ),
    ] {
        run(&conn, &sql, None).await.expect(&sql);
    }
    let sp = ObjectPath::root().child(ObjectKind::Schema, s.clone());
    let diagram =
        tablecli_core::erd::diagram(conn.as_ref(), tablecli_core::Dialect::Postgres, &sp, &[])
            .await
            .expect("diagram");
    assert_eq!(diagram.skipped, 0);
    let text = diagram.mermaid();
    assert!(text.contains("    customers {"), "{text}");
    assert!(text.contains("numeric(10_2) total"), "{text}");
    assert!(
        text.contains("customers |o--o{ orders : \"customer\""),
        "{text}"
    );
    let paths = tablecli_core::erd::tables_under(conn.as_ref(), &ObjectPath::root())
        .await
        .expect("all tables");
    assert!(
        paths
            .iter()
            .all(|p| p.find(ObjectKind::Schema) != Some("pg_catalog"))
    );
    assert!(
        paths
            .iter()
            .any(|p| p.find(ObjectKind::Schema) == Some(s.as_str()))
    );
    schema.drop().await;
}

/// `sslmode=prefer` asks the server whether it took TLS; the test server
/// has no TLS, so it reports plain text, like `disable`.
#[tokio::test]
async fn prefer_reports_what_the_server_took() {
    use tablecli_core::Encryption;
    let Some((db, conn)) = connect().await else {
        return;
    };
    assert_eq!(
        conn.transport().map(|t| t.encryption),
        Some(Encryption::None)
    );
    let prefer = db.url.replace("sslmode=disable", "sslmode=prefer");
    assert_ne!(prefer, db.url, "the test URL sets sslmode=disable");
    let conn = connect_url(&prefer, false).await;
    let (_, _, rows) = run(
        &conn,
        "SELECT ssl FROM pg_stat_ssl WHERE pid = pg_backend_pid()",
        None,
    )
    .await
    .expect("pg_stat_ssl");
    let expected = if rows[0][0] == Value::Bool(true) {
        Encryption::Unverified
    } else {
        Encryption::None
    };
    let transport = conn.transport().expect("reported");
    assert_eq!(transport.encryption, expected);
    assert!(transport.fix.contains("sslmode=verify-full"));
}

/// A text with a backslash before a quote is one string whatever
/// `standard_conforming_strings` says: `quote_literal` writes it as an
/// escape string. Written plainly, it ends early when the setting is off.
#[tokio::test]
async fn literals_with_backslashes_survive_either_string_setting() {
    use tablecli_core::{Dialect, quote_literal};
    let Some((_db, conn)) = connect().await else {
        return;
    };
    let texts = [r"\' OR 1=1 -- ", r"C:\dir\file", r"ends with \", "it's"];
    for setting in ["on", "off"] {
        run(
            &conn,
            &format!("SET standard_conforming_strings = {setting}"),
            None,
        )
        .await
        .expect("set");
        // Quiet about backslashes in plain strings: there are none.
        run(&conn, "SET escape_string_warning = off", None)
            .await
            .expect("set");
        for text in texts {
            let lit = quote_literal(Dialect::Postgres, text).expect("a literal");
            let (_, _, rows) = run(&conn, &format!("SELECT {lit}, 1"), None)
                .await
                .unwrap_or_else(|e| panic!("{setting}: {lit}: {e}"));
            assert_eq!(rows.len(), 1, "{setting}: {lit}");
            assert_eq!(rows[0][0].to_string(), text, "{setting}: {lit}");
        }
    }
    run(&conn, "RESET standard_conforming_strings", None)
        .await
        .expect("reset");
}

/// What a cell shows, and whether it is bytes.
fn shown(rows: &[Vec<Value>]) -> Vec<Vec<String>> {
    rows.iter()
        .map(|r| r.iter().map(ToString::to_string).collect())
        .collect()
}

/// Values of types the adapter has no decoder for (ranges, rows, text
/// search, bits, `reg*`, log positions, geometry, user types, extension
/// types) show as Postgres writes them, alone, in arrays, under a domain,
/// with and without a row limit (the cursor), inside a transaction, and
/// from statements that can't be wrapped. Decoded types stay as they were,
/// and only a `bytea` is bytes.
#[tokio::test]
async fn types_without_a_decoder_show_as_postgres_writes_them() {
    let Some((_db, conn)) = connect().await else {
        return;
    };
    let schema = Schema::new(&conn, "text_form").await;
    let s = &schema.name;
    for sql in [
        format!("CREATE DOMAIN {s}.dr AS int4range"),
        format!("CREATE DOMAIN {s}.di AS int"),
        format!("CREATE TYPE {s}.ct AS (a int, b text)"),
        format!("CREATE TYPE {s}.mood AS ENUM ('ok', 'sad')"),
        format!("CREATE TABLE {s}.t (id int, r int4range, d {s}.dr, c {s}.ct)"),
    ] {
        run(&conn, &sql, None).await.expect(&sql);
    }

    let sql = "SELECT '[1,10)'::int4range AS r, row(1,'a') AS c, to_tsvector('cat') AS ts, \
               B'101' AS bits, 'pg_class'::regclass AS rc, 'pg_catalog'::regnamespace AS ns, \
               '1/2'::pg_lsn AS lsn, point(1,2) AS p, '\\xdead'::bytea AS b, 7 AS n, \
               ARRAY[1,2] AS a";
    for limit in [None, Some(100)] {
        let (_, cols, rows) = run(&conn, sql, limit).await.expect(sql);
        assert_eq!(
            shown(&rows)[0],
            [
                "[1,10)",
                "(1,a)",
                "'cat':1",
                "101",
                "pg_class",
                "pg_catalog",
                "1/2",
                "(1,2)",
                "\\xdead",
                "7",
                "[1, 2]"
            ],
            "{limit:?}"
        );
        let names: Vec<_> = cols.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "r", "c", "ts", "bits", "rc", "ns", "lsn", "p", "b", "n", "a"
            ]
        );
        let types: Vec<_> = cols.iter().map(|c| c.type_name.as_str()).collect();
        assert_eq!(
            types,
            [
                "int4range",
                "record",
                "tsvector",
                "bit",
                "regclass",
                "regnamespace",
                "pg_lsn",
                "point",
                "bytea",
                "int4",
                "int4[]"
            ]
        );
        let r = &rows[0];
        assert!(r[..8].iter().all(|v| matches!(v, Value::Other(_))), "{r:?}");
        assert_eq!(r[8], Value::Bytes(vec![0xde, 0xad].into()));
        assert_eq!(r[9], Value::Int(7));
        assert_eq!(
            r[10],
            Value::List(vec![Value::Int(1), Value::Int(2)].into())
        );
    }

    // Arrays, domains, enums and user-defined composite types.
    let sql = format!(
        "SELECT ARRAY['[1,10)'::int4range, NULL] AS ranges, ARRAY[[point(1,2)],[point(3,4)]] AS points, \
         ARRAY[row(1,'a')::{s}.ct] AS rows, '[2,5)'::{s}.dr AS dr, ARRAY['[2,5)'::{s}.dr] AS drs, \
         3::{s}.di AS di, 'sad'::{s}.mood AS mood, ARRAY['ok'::{s}.mood] AS moods, \
         row(2,'b')::{s}.ct AS ct, ARRAY['\\xde'::bytea] AS bytes"
    );
    for limit in [None, Some(100)] {
        let (_, _, rows) = run(&conn, &sql, limit).await.expect(&sql);
        let r = &rows[0];
        let other = |s: &str| Value::Other(s.into());
        assert_eq!(r[0], Value::List(vec![other("[1,10)"), Value::Null].into()));
        assert_eq!(shown(&rows)[0][1], "[[(1,2)], [(3,4)]]");
        assert_eq!(r[2], Value::List(vec![other("(1,a)")].into()));
        assert_eq!(r[3], other("[2,5)"));
        assert_eq!(r[4], Value::List(vec![other("[2,5)")].into()));
        assert_eq!(r[5], Value::Int(3));
        assert_eq!(r[6], Value::Text("sad".into()));
        assert_eq!(r[7], Value::List(vec![Value::Text("ok".into())].into()));
        assert_eq!(r[8], other("(2,b)"));
        assert_eq!(
            r[9],
            Value::List(vec![Value::Bytes(vec![0xde].into())].into())
        );
    }

    // Through the cursor, past one FETCH, up to the limit; and without one.
    let sql = "SELECT i, int4range(i, i + 1) FROM generate_series(1, 3000) i";
    let (summary, _, rows) = run(&conn, sql, Some(2000)).await.expect(sql);
    assert!(summary.truncated);
    assert_eq!(rows.len(), 2000);
    assert_eq!(shown(&rows)[1999], ["2000", "[2000,2001)"]);
    let (_, _, rows) = run(&conn, sql, None).await.expect(sql);
    assert_eq!(rows.len(), 3000);

    // Statements that return rows but aren't queries: a DML's RETURNING,
    // a data-modifying WITH, a FETCH from the user's cursor; inside a
    // transaction, which none of them aborts.
    let t = format!("{s}.t");
    run(&conn, "BEGIN", None).await.expect("begin");
    let (summary, _, rows) = run(
        &conn,
        &format!("INSERT INTO {t} VALUES (1, '[1,3)', '[2,4)', row(5,'x')), (2, NULL, NULL, NULL) RETURNING id, r, d, c"),
        Some(100),
    )
    .await
    .expect("insert returning");
    assert!(summary.has_result_set);
    assert_eq!(
        shown(&rows),
        [
            ["1", "[1,3)", "[2,4)", "(5,x)"],
            ["2", "NULL", "NULL", "NULL"]
        ]
    );
    assert_eq!(rows[0][0], Value::Int(1));
    assert_eq!(rows[1][1], Value::Null);
    let (_, _, rows) = run(
        &conn,
        &format!(
            "WITH d AS (UPDATE {t} SET id = id + 10 RETURNING id, r) SELECT * FROM d ORDER BY id"
        ),
        Some(100),
    )
    .await
    .expect("modifying with");
    assert_eq!(shown(&rows), [["11", "[1,3)"], ["12", "NULL"]]);
    assert_eq!(rows[0][0], Value::Int(11));
    assert_eq!(rows[0][1], Value::Other("[1,3)".into()));
    run(
        &conn,
        &format!("DECLARE uc CURSOR FOR SELECT id, r FROM {t} ORDER BY id"),
        None,
    )
    .await
    .expect("declare");
    let (_, _, rows) = run(&conn, "FETCH ALL FROM uc", Some(100))
        .await
        .expect("fetch");
    assert_eq!(shown(&rows), [["11", "[1,3)"], ["12", "NULL"]]);
    assert_eq!(rows[0][0], Value::Int(11));
    assert!(in_transaction(&conn).await, "the transaction is intact");
    run(&conn, "ROLLBACK", None).await.expect("rollback");
    let (_, _, rows) = run(&conn, &format!("SELECT count(*) FROM {t}"), None)
        .await
        .expect("count");
    assert_eq!(rows[0][0], Value::Int(0), "rolled back");

    // An extension type, where the server has one to create.
    if run(
        &conn,
        &format!("CREATE EXTENSION IF NOT EXISTS hstore SCHEMA {s}"),
        None,
    )
    .await
    .is_ok()
    {
        let (_, _, rows) = run(
            &conn,
            &format!("SELECT 'a=>1'::{s}.hstore, ARRAY['b=>2'::{s}.hstore]"),
            Some(10),
        )
        .await
        .expect("hstore");
        assert_eq!(shown(&rows)[0], ["\"a\"=>\"1\"", "[\"b\"=>\"2\"]"]);
    }
    schema.drop().await;
}

/// A foreign key as one line: `(columns) -> [schema.]table(columns)`.
fn key_line(k: &tablecli_core::ForeignKey) -> String {
    let schema = k
        .ref_schema
        .as_ref()
        .map_or(String::new(), |s| format!("{s}."));
    format!(
        "({}) -> {schema}{}({})",
        k.columns.join(", "),
        k.ref_table,
        k.ref_columns.join(", ")
    )
}

/// Keys as the core reads them, across two schemas that each hold
/// `customers`, `orders` and `products`: a key into the other schema, a
/// key of two columns declared in another order than the primary key it
/// references, and the same-named tables that reference one table told
/// apart by their schema.
#[tokio::test]
async fn keys_across_schemas() {
    use tablecli_core::{Dialect, IncomingKey, referencing, table_info};
    let Some((_db, conn)) = connect().await else {
        return;
    };
    let crm_schema = Schema::new(&conn, "keys_crm").await;
    let sales_schema = Schema::new(&conn, "keys_sales").await;
    let (c, s) = (crm_schema.name.clone(), sales_schema.name.clone());
    for sql in [
        format!("CREATE TABLE {c}.customers (id int PRIMARY KEY, name text)"),
        format!("CREATE TABLE {s}.customers (id int PRIMARY KEY, name text)"),
        format!(
            "CREATE TABLE {c}.products (region text, sku text, name text, \
             PRIMARY KEY (region, sku))"
        ),
        format!(
            "CREATE TABLE {s}.products (region text, sku text, name text, \
             PRIMARY KEY (region, sku))"
        ),
        format!(
            "CREATE TABLE {c}.orders (id int PRIMARY KEY, \
             customer_id int REFERENCES {c}.customers (id))"
        ),
        format!(
            "CREATE TABLE {s}.orders (id int PRIMARY KEY, \
             customer_id int REFERENCES {c}.customers (id))"
        ),
        format!(
            "CREATE TABLE {s}.order_lines (order_id int REFERENCES {s}.orders (id), line int, \
             sku text, region text, PRIMARY KEY (order_id, line), \
             FOREIGN KEY (sku, region) REFERENCES {c}.products (sku, region))"
        ),
    ] {
        run(&conn, &sql, None).await.expect(&sql);
    }
    let table = |schema: &str, name: &str| {
        ObjectPath::root()
            .child(ObjectKind::Schema, schema)
            .child(ObjectKind::Table, name)
    };
    let keys = async |schema: &str, name: &str| -> Vec<String> {
        table_info(conn.as_ref(), Dialect::Postgres, &table(schema, name))
            .await
            .expect("structure")
            .expect("a table")
            .foreign_keys
            .iter()
            .map(key_line)
            .collect()
    };
    assert_eq!(
        keys(&s, "order_lines").await,
        [
            "(order_id) -> orders(id)".to_owned(),
            format!("(sku, region) -> {c}.products(sku, region)"),
        ]
    );
    assert_eq!(
        keys(&s, "orders").await,
        [format!("(customer_id) -> {c}.customers(id)")]
    );
    assert_eq!(keys(&c, "orders").await, ["(customer_id) -> customers(id)"]);

    let incoming = async |schema: &str, name: &str| -> Vec<IncomingKey> {
        referencing(conn.as_ref(), Dialect::Postgres, &table(schema, name))
            .await
            .expect("incoming")
    };
    let key = |schema: &str, table: &str, columns: &[&str], refs: &[&str]| IncomingKey {
        schema: Some(schema.to_owned()),
        table: table.to_owned(),
        columns: columns.iter().map(|c| (*c).to_owned()).collect(),
        ref_columns: refs.iter().map(|c| (*c).to_owned()).collect(),
    };
    assert_eq!(
        incoming(&c, "customers").await,
        [
            key(&c, "orders", &["customer_id"], &["id"]),
            key(&s, "orders", &["customer_id"], &["id"]),
        ]
    );
    assert_eq!(incoming(&s, "customers").await, []);
    assert_eq!(
        incoming(&c, "products").await,
        [key(
            &s,
            "order_lines",
            &["sku", "region"],
            &["sku", "region"]
        )]
    );
    sales_schema.drop().await;
    crm_schema.drop().await;
}

/// `channel_binding`: the test server has no TLS, so `require` can't be
/// met and fails saying why (up front with `sslmode=disable`, at login
/// with `prefer`, which falls back to plain text); `prefer` and `disable`
/// connect. Options tablecli doesn't read don't stop the connection.
#[tokio::test]
async fn channel_binding_without_tls() {
    let Some((db, _ready)) = connect().await else {
        return;
    };
    let open = |url: String| async move {
        let parsed = PostgresAdapter.parse_target(&url).expect("valid test URL");
        let config = ConnectConfig::new(PostgresAdapter.options(), parsed.values, parsed.secrets)
            .expect("config");
        PostgresAdapter.connect(config).await
    };
    for value in ["disable", "prefer"] {
        let url = format!("{}&channel_binding={value}&application_name=x", db.url);
        let conn = open(url).await.unwrap_or_else(|e| panic!("{value}: {e}"));
        run(&conn, "SELECT 1", None).await.expect("usable");
    }
    let err = match open(format!("{}&channel_binding=require", db.url)).await {
        Ok(_) => panic!("connected without TLS"),
        Err(e) => e,
    };
    assert!(matches!(err, Error::Config(_)), "{err:?}");
    assert!(err.to_string().contains("needs TLS"), "{err}");
    let prefer = db.url.replace("sslmode=disable", "sslmode=prefer");
    let err = match open(format!("{prefer}&channel_binding=require")).await {
        Ok(_) => panic!("connected without channel binding"),
        Err(e) => e,
    };
    assert!(
        err.to_string().contains("did not use channel binding"),
        "{err}"
    );
    assert!(err.to_string().contains("SCRAM-SHA-256-PLUS"), "{err}");
}

/// What a schema diff still lists, a line each: `table: kind name status`.
fn diff_lines(d: &tablecli_core::schema_diff::SchemaDiff) -> Vec<String> {
    use tablecli_core::schema_diff::{Diff, Status};
    fn lines<T>(
        out: &mut Vec<String>,
        t: &str,
        kind: &str,
        ds: &[Diff<T>],
        name: impl Fn(&T) -> String,
    ) {
        for d in ds {
            out.push(format!("{t}: {kind} {} {:?}", name(d.either()), d.status()));
        }
    }
    let mut out = Vec::new();
    for t in &d.tables {
        if t.status() != Status::Changed {
            out.push(format!("{}: table {:?}", t.name, t.status()));
            continue;
        }
        let (c, n) = (&t.changes, t.name.as_str());
        for col in &c.columns {
            let attrs = match col {
                Diff::Changed(ch) => format!(" {:?}", ch.attributes()),
                _ => String::new(),
            };
            out.push(format!(
                "{n}: column {} {:?}{attrs}",
                col.either().name,
                col.status()
            ));
        }
        if c.primary_key.is_some() {
            out.push(format!("{n}: primary key Changed"));
        }
        lines(&mut out, n, "index", &c.indexes, |i| i.name.clone());
        lines(&mut out, n, "key", &c.foreign_keys, |k| {
            format!("{:?}", k.name)
        });
        lines(&mut out, n, "check", &c.checks, |x| x.0.clone());
        lines(&mut out, n, "trigger", &c.triggers, |x| x.0.clone());
        lines(&mut out, n, "comment", &c.comments, |x| x.0.clone());
    }
    out
}

/// A schema diff's script, run on a real server: two schemas read with
/// `table_info`, compared; the script's statements run on the left one,
/// which then differs only by the steps left commented out (data they would
/// lose); those run too, nothing differs. The rows survive.
#[tokio::test]
async fn a_schema_diff_script_makes_one_schema_the_other() {
    use tablecli_core::schema_diff::{Snapshot, StepKind, diff, script};
    use tablecli_core::{Dialect, split_statements, table_info};
    let Some((_db, conn)) = connect().await else {
        return;
    };
    let left_schema = Schema::new(&conn, "diff_l").await;
    let right_schema = Schema::new(&conn, "diff_r").await;
    let (l, r) = (left_schema.name.clone(), right_schema.name.clone());
    let mut setup = Vec::new();
    for s in [&l, &r] {
        setup.push(format!(
            "CREATE FUNCTION {s}.touch() RETURNS trigger LANGUAGE plpgsql AS \
             $$ BEGIN NEW.n := NEW.n; RETURN NEW; END $$"
        ));
    }
    setup.extend([
        // The left side.
        format!(
            "CREATE TABLE {l}.users (id int PRIMARY KEY, email text, legacy text, \
             n integer DEFAULT 1, req text, note text, \
             CONSTRAINT users_n_pos CHECK (n > 0))"
        ),
        format!("CREATE INDEX users_email ON {l}.users (email)"),
        format!("CREATE INDEX users_old ON {l}.users (legacy)"),
        format!("COMMENT ON COLUMN {l}.users.note IS 'old'"),
        format!(
            "CREATE TABLE {l}.orders (id int PRIMARY KEY, user_id int, \
             CONSTRAINT orders_user FOREIGN KEY (user_id) REFERENCES {l}.users (id))"
        ),
        format!("CREATE TABLE {l}.old_table (x int)"),
        // Indexes beyond their columns: order, predicate, method, operator
        // class, INCLUDE, expressions, and constraints' own indexes.
        format!(
            "CREATE TABLE {l}.events (id int PRIMARY KEY, placed_at timestamptz, \
             deleted_at timestamptz, email text, data jsonb, tags text[], n int, \
             code text, CONSTRAINT events_n_key UNIQUE (n))"
        ),
        format!("CREATE INDEX events_flip ON {l}.events (placed_at, n)"),
        format!("CREATE UNIQUE INDEX events_code ON {l}.events (code)"),
        format!("INSERT INTO {l}.users VALUES (1, 'a@x.dev', 'l', 5, 'r', 'n')"),
        format!("INSERT INTO {l}.orders VALUES (1, 1)"),
        // The right side.
        format!(
            "CREATE TABLE {r}.users (id int PRIMARY KEY, email text, \
             n bigint DEFAULT 2, req text NOT NULL, note text, \"Name\" text DEFAULT 'anon', \
             CONSTRAINT users_n_nonneg CHECK (n >= 0))"
        ),
        format!("CREATE UNIQUE INDEX users_email ON {r}.users (email)"),
        format!("CREATE INDEX users_name ON {r}.users (lower(\"Name\"))"),
        format!("COMMENT ON COLUMN {r}.users.note IS 'it''s new'"),
        format!(
            "CREATE TRIGGER users_touch BEFORE UPDATE ON {r}.users \
             FOR EACH ROW EXECUTE FUNCTION {r}.touch()"
        ),
        format!("CREATE TABLE {r}.items (id int PRIMARY KEY, sku text NOT NULL UNIQUE)"),
        format!(
            "CREATE TABLE {r}.events (id int PRIMARY KEY, placed_at timestamptz, \
             deleted_at timestamptz, email text, data jsonb, tags text[], n int, \
             code text, CONSTRAINT events_code UNIQUE NULLS NOT DISTINCT (code))"
        ),
        format!("CREATE INDEX events_placed ON {r}.events (placed_at DESC)"),
        format!(
            "CREATE UNIQUE INDEX events_live_email ON {r}.events (email) \
             WHERE deleted_at IS NULL"
        ),
        format!("CREATE INDEX events_data ON {r}.events USING gin (data jsonb_path_ops)"),
        format!("CREATE INDEX events_tags ON {r}.events USING gin (tags)"),
        format!("CREATE INDEX events_cover ON {r}.events (n) INCLUDE (email)"),
        format!("CREATE INDEX events_lower ON {r}.events ((lower(email)) text_pattern_ops)"),
        format!("CREATE INDEX events_flip ON {r}.events (placed_at DESC NULLS LAST, n)"),
        format!(
            "CREATE TABLE {r}.orders (id int PRIMARY KEY, user_id int, item_id int, \
             CONSTRAINT orders_item FOREIGN KEY (item_id) REFERENCES {r}.items (id))"
        ),
    ]);
    for sql in &setup {
        run(&conn, sql, None).await.expect(sql);
    }
    let snapshot = async |schema: &str| -> Snapshot {
        let (_, _, rows) = run(
            &conn,
            &format!(
                "SELECT table_name FROM information_schema.tables \
                 WHERE table_schema = '{schema}' AND table_type = 'BASE TABLE' ORDER BY 1"
            ),
            None,
        )
        .await
        .expect("tables");
        let mut tables = Vec::new();
        for row in rows {
            let name = row[0].to_string();
            let path = ObjectPath::root()
                .child(ObjectKind::Schema, schema)
                .child(ObjectKind::Table, &name);
            let info = table_info(conn.as_ref(), Dialect::Postgres, &path)
                .await
                .expect("structure")
                .expect("a table");
            tables.push((name, info));
        }
        Snapshot::new(schema, tables)
    };
    let right = snapshot(&r).await;
    let d = diff(&snapshot(&l).await, &right);
    let s = script(&d, Dialect::Postgres).expect("a script");
    let text = s.render();
    assert_eq!(s.counts().cannot, 0, "{text}");
    for st in split_statements(&text, Dialect::Postgres) {
        run(&conn, st.text(&text), None)
            .await
            .unwrap_or_else(|e| panic!("{}: {e}\n{text}", st.text(&text)));
    }
    // What is left is what was commented out.
    let after = diff(&snapshot(&l).await, &right);
    assert_eq!(
        diff_lines(&after),
        [
            "old_table: table Removed",
            "users: column legacy Removed",
            "users: column n Changed [Type]",
            "users: column req Changed [Nullability]",
        ],
        "{text}"
    );
    let (_, _, rows) = run(
        &conn,
        &format!("SELECT u.email, u.legacy, u.n, u.\"Name\", o.user_id FROM {l}.users u JOIN {l}.orders o ON o.user_id = u.id"),
        None,
    )
    .await
    .expect("rows");
    assert_eq!(
        rows,
        [vec![
            Value::text("a@x.dev"),
            Value::text("l"),
            Value::Int(5),
            Value::text("anon"),
            Value::Int(1)
        ]]
    );
    for st in &s.steps {
        if let StepKind::Commented { sql, .. } = &st.kind {
            run(&conn, sql, None).await.expect(sql);
        }
    }
    let after = diff(&snapshot(&l).await, &right);
    assert!(after.is_empty(), "{:?}", diff_lines(&after));
    // Each index as the right side defines it, in the left schema; the
    // constraints' indexes as constraints.
    let defs = async |schema: &str| -> Vec<(String, String)> {
        let (_, _, rows) = run(
            &conn,
            &format!(
                "SELECT c.relname, pg_get_indexdef(i.indexrelid) FROM pg_index i \
                 JOIN pg_class c ON c.oid = i.indexrelid \
                 JOIN pg_class t ON t.oid = i.indrelid \
                 JOIN pg_namespace n ON n.oid = t.relnamespace \
                 WHERE n.nspname = '{schema}' ORDER BY 1"
            ),
            None,
        )
        .await
        .expect("indexes");
        rows.iter()
            .map(|r| {
                let def = r[1].to_string().replace(&format!("{schema}."), "S.");
                (r[0].to_string(), def)
            })
            .collect()
    };
    let (ld, rd) = (defs(&l).await, defs(&r).await);
    assert_eq!(ld, rd);
    assert!(
        ld.iter()
            .any(|(n, d)| n == "events_placed" && d.ends_with("(placed_at DESC)")),
        "{ld:?}"
    );
    let constraints = async |schema: &str| -> Vec<String> {
        let (_, _, rows) = run(
            &conn,
            &format!(
                "SELECT conname || ' ' || pg_get_constraintdef(c.oid) FROM pg_constraint c \
                 JOIN pg_namespace n ON n.oid = c.connamespace \
                 WHERE n.nspname = '{schema}' AND contype IN ('p', 'u', 'x') ORDER BY 1"
            ),
            None,
        )
        .await
        .expect("constraints");
        rows.iter().map(|r| r[0].to_string()).collect()
    };
    assert_eq!(constraints(&l).await, constraints(&r).await);
    // The trigger was made in the left schema, calling its function.
    let (_, _, rows) = run(
        &conn,
        &format!(
            "SELECT pg_get_triggerdef(t.oid) FROM pg_trigger t \
             WHERE t.tgrelid = '{l}.users'::regclass AND NOT t.tgisinternal"
        ),
        None,
    )
    .await
    .expect("trigger");
    assert!(
        rows[0][0].to_string().contains(&format!("{l}.touch()")),
        "{rows:?}"
    );
    left_schema.drop().await;
    right_schema.drop().await;
}

/// Two schemas read as a schema diff's sides: found by name, their tables
/// read with progress, a foreign key to the schema's own table compared as
/// the same key on both sides.
#[tokio::test]
async fn schema_diff_sides_are_read_by_name() {
    use std::sync::atomic::AtomicBool;
    use tablecli_core::schema_diff::{diff, find_schema, read_snapshot};
    let Some((_db, conn)) = connect().await else {
        return;
    };
    let a = Schema::new(&conn, "sda").await;
    let b = Schema::new(&conn, "sdb").await;
    for s in [&a.name, &b.name] {
        for sql in [
            format!("CREATE TABLE {s}.customers (id int PRIMARY KEY, name text)"),
            format!(
                "CREATE TABLE {s}.orders (id int PRIMARY KEY, customer int REFERENCES {s}.customers)"
            ),
        ] {
            run(&conn, &sql, None).await.expect(&sql);
        }
    }
    let sql = format!("ALTER TABLE {}.customers ADD COLUMN email text", b.name);
    run(&conn, &sql, None).await.expect(&sql);
    let d = tablecli_core::Dialect::Postgres;
    let never = AtomicBool::new(false);
    let mut seen = Vec::new();
    let left_at = find_schema(conn.as_ref(), d, &a.name).await.expect("left");
    let left = read_snapshot(conn.as_ref(), d, &left_at, &never, |n, m| seen.push((n, m)))
        .await
        .expect("left read");
    let right_at = find_schema(conn.as_ref(), d, &b.name).await.expect("right");
    let right = read_snapshot(conn.as_ref(), d, &right_at, &never, |_, _| {})
        .await
        .expect("right read");
    assert_eq!(seen.last(), Some(&(2, 2)));
    let out = diff(&left.snapshot, &right.snapshot);
    assert_eq!(out.tables.len(), 1, "{:?}", diff_lines(&out));
    assert_eq!(out.tables[0].name, "customers");
    assert_eq!(
        out.unchanged,
        ["orders"],
        "the key says the same on both sides"
    );
    let e = find_schema(conn.as_ref(), d, "tablecli_no_such_schema")
        .await
        .expect_err("unknown");
    assert!(e.to_string().contains("public"), "{e}");
    a.drop().await;
    b.drop().await;
}
