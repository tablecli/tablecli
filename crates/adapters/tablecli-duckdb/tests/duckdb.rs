//! Integration tests for the DuckDB adapter against in-memory databases.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tablecli_core::{
    Adapter, Column, ConnectConfig, Connection, Error, ExecSummary, ObjectKind, ObjectPath,
    OptionValues, ResultEvent, RowSink, Value,
};
use tablecli_duckdb::DuckDbAdapter;

async fn memory() -> Arc<dyn Connection> {
    let config = ConnectConfig::new(
        DuckDbAdapter.options(),
        OptionValues::new(),
        BTreeMap::new(),
    )
    .expect("config");
    DuckDbAdapter.connect(config).await.expect("connect")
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
            }
        }
        (cols, rows)
    });
    let summary = conn.execute(sql, sink).await?;
    let (cols, rows) = collector.await.expect("collector");
    Ok((summary, cols, rows))
}

#[tokio::test]
async fn converts_types() {
    let conn = memory().await;
    let (_, cols, rows) = run(
        &conn,
        "SELECT 1::TINYINT, 2::INTEGER, 3::BIGINT, 170141183460469231731687303715884105727::HUGEINT, \
                1.5::DOUBLE, 12.50::DECIMAL(10,2), true, 'héllo', '\\xCA\\xFE'::BLOB, \
                DATE '2026-11-09', TIME '16:15:00.5', TIMESTAMP '2026-11-09 16:15:00', \
                TIMESTAMPTZ '2026-11-09 16:15:00+00', INTERVAL '1 year 2 days 3 hours', \
                [1, NULL, 3], {'a': 1, 'b': 'x'}, MAP {'k': 1}, NULL::INTEGER, \
                'b'::ENUM('a', 'b'), uuid '12345678-9abc-def0-1234-56789abcdef0'",
        None,
    )
    .await
    .expect("select");
    let r = &rows[0];
    let s = |i: usize| r[i].to_string();
    assert_eq!(r[0], Value::Int(1));
    assert_eq!(r[2], Value::Int(3));
    assert_eq!(s(3), "170141183460469231731687303715884105727");
    assert_eq!(r[4], Value::Float(1.5));
    assert_eq!(r[5], Value::Decimal("12.50".into()));
    assert_eq!(r[6], Value::Bool(true));
    assert_eq!(s(7), "héllo");
    assert_eq!(r[8], Value::Bytes(vec![0xca, 0xfe].into()));
    assert_eq!(r[9], Value::Date("2026-11-09".into()));
    assert_eq!(s(10), "16:15:00.5");
    assert_eq!(r[11], Value::Timestamp("2026-11-09 16:15:00".into()));
    assert_eq!(r[12], Value::TimestampTz("2026-11-09 16:15:00+00".into()));
    assert_eq!(s(13), "1 year 2 days 03:00:00");
    assert_eq!(s(14), "[1, NULL, 3]");
    assert_eq!(s(15), "{a: 1, b: x}");
    assert_eq!(s(16), "{k=1}");
    assert_eq!(r[17], Value::Null);
    assert_eq!(s(18), "b");
    assert_eq!(
        r[19],
        Value::Uuid("12345678-9abc-def0-1234-56789abcdef0".into())
    );
    assert_eq!(cols[2].type_name, "bigint");
    assert_eq!(cols[12].type_name, "timestamptz");
}

#[tokio::test]
async fn dml_ddl_and_limits() {
    let conn = memory().await;
    let (s, cols, _) = run(
        &conn,
        "CREATE TABLE t (id INTEGER PRIMARY KEY, v VARCHAR)",
        None,
    )
    .await
    .expect("create");
    assert!(!s.has_result_set, "{cols:?}");
    let (s, _, _) = run(
        &conn,
        "INSERT INTO t SELECT range, 'v' || range FROM range(5000)",
        None,
    )
    .await
    .expect("insert");
    assert!(!s.has_result_set);
    assert_eq!(s.rows_affected, Some(5000));

    let (s, _, rows) = run(&conn, "SELECT * FROM t ORDER BY id", Some(10))
        .await
        .expect("select");
    assert!(s.truncated);
    assert_eq!(rows.len(), 10);

    let (s, _, _) = run(&conn, "UPDATE t SET v = 'x' WHERE id < 3", None)
        .await
        .expect("update");
    assert_eq!(s.rows_affected, Some(3));

    let (_, cols, rows) = run(&conn, "DELETE FROM t WHERE id = 4 RETURNING id", None)
        .await
        .expect("delete returning");
    assert_eq!(cols[0].name, "id");
    assert_eq!(rows, vec![vec![Value::Int(4)]]);

    // A real result that happens to be one BIGINT column is still a grid
    // unless it is named exactly "Count".
    let (s, _, rows) = run(&conn, "SELECT count(*) AS n FROM t", None)
        .await
        .expect("count");
    assert!(s.has_result_set);
    assert_eq!(rows, vec![vec![Value::Int(4999)]]);
}

#[tokio::test]
async fn streaming_stops_early_on_huge_results() {
    let conn = memory().await;
    let started = Instant::now();
    // ~10 billion rows: only possible to answer quickly if execution streams.
    let (s, _, rows) = run(&conn, "SELECT * FROM range(10000000000)", Some(100))
        .await
        .expect("select");
    assert!(s.truncated);
    assert_eq!(rows.len(), 100);
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "took {:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn catalog_and_ddl() {
    let conn = memory().await;
    run(&conn, "CREATE SCHEMA s", None).await.expect("schema");
    run(
        &conn,
        "CREATE TABLE s.users (id INTEGER PRIMARY KEY, email VARCHAR NOT NULL)",
        None,
    )
    .await
    .expect("table");
    run(&conn, "CREATE VIEW s.v AS SELECT id FROM s.users", None)
        .await
        .expect("view");

    let root = conn.children(&ObjectPath::root()).await.expect("databases");
    assert_eq!(root[0].name, "memory");
    let db = ObjectPath::root().child(ObjectKind::Database, "memory");
    let schemas = conn.children(&db).await.expect("schemas");
    assert!(schemas.iter().any(|e| e.name == "s"));
    assert!(schemas.iter().any(|e| e.name == "main"));

    let s = db.child(ObjectKind::Schema, "s");
    let rels = conn.children(&s).await.expect("relations");
    let names: Vec<_> = rels.iter().map(|e| (e.kind, e.name.as_str())).collect();
    assert_eq!(
        names,
        vec![(ObjectKind::Table, "users"), (ObjectKind::View, "v")]
    );

    let users = s.child(ObjectKind::Table, "users");
    let cols = conn.children(&users).await.expect("columns");
    assert_eq!(cols[0].detail.as_deref(), Some("integer pk not null"));
    assert_eq!(cols[1].detail.as_deref(), Some("varchar not null"));

    let ddl = conn.ddl(&users).await.expect("ddl").expect("some");
    assert!(ddl.to_uppercase().starts_with("CREATE TABLE"), "{ddl}");
    let preview = DuckDbAdapter.preview_sql(&users, 5).expect("preview");
    assert_eq!(preview, "SELECT * FROM \"memory\".\"s\".\"users\" LIMIT 5");
    run(&conn, &preview, None).await.expect("preview runs");
}

#[tokio::test]
async fn cancel_interrupts() {
    let conn = memory().await;
    let canceller = conn.canceller().expect("cancel");
    let task = {
        let conn = conn.clone();
        tokio::spawn(async move {
            run(
                &conn,
                "SELECT count(*) FROM range(100000000000) a, range(10) b WHERE a.range % 7 = b.range",
                None,
            )
            .await
        })
    };
    tokio::time::sleep(Duration::from_millis(300)).await;
    canceller.cancel().await.expect("cancel");
    let result = tokio::time::timeout(Duration::from_secs(10), task)
        .await
        .expect("stops")
        .expect("task");
    assert!(matches!(result, Err(Error::Cancelled)), "{result:?}");
    run(&conn, "SELECT 1", None)
        .await
        .expect("usable after cancel");
}

/// Every DuckDB type, alone, must give a value or an error — never a panic
/// (a panic in the driver aborts the whole app in release builds).
#[tokio::test]
async fn no_type_panics() {
    let conn = memory().await;
    for sql in [
        "SELECT NULL",
        "SELECT NULL, 1",
        "SELECT '101'::BIT",
        "SELECT TIMETZ '16:15:00+02'",
        "SELECT 12345678901234567890123456789::VARINT",
        "SELECT union_value(num := 2)",
        "SELECT [1, 2]::INTEGER[2]",
        "SELECT {'a': [1, NULL]}",
        "SELECT MAP {'k': [1]}",
        "SELECT 1::UHUGEINT",
        "SELECT 0.5::FLOAT",
        "SELECT TIMESTAMP_NS '2026-11-09 16:15:00.123456789'",
        "SELECT TIMESTAMP_S '2026-11-09 16:15:00'",
        "SELECT 'x'::JSON",
        "SELECT []::INTEGER[]",
        "SELECT NULL::STRUCT(a INTEGER)",
    ] {
        match run(&conn, sql, None).await {
            Ok((_, cols, rows)) => {
                assert_eq!(rows.len(), 1, "{sql}");
                assert_eq!(rows[0].len(), cols.len(), "{sql}");
            }
            Err(e) => eprintln!("{sql}: error (fine): {e}"),
        }
    }
    let (_, _, rows) = run(&conn, "SELECT NULL AS nothing, 2", None)
        .await
        .expect("null column");
    assert_eq!(rows[0], vec![Value::Null, Value::Int(2)]);
}
