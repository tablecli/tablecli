//! Integration tests against a real ClickHouse: a container when Docker is
//! running, or `TABLECLI_TEST_CLICKHOUSE_URL` (e.g.
//! `clickhouse://default:pw@127.0.0.1:8123/default`); skipped otherwise. See
//! `tablecli-testdb`.

use std::sync::Arc;
use std::time::Duration;

use tablecli_clickhouse::ClickHouseAdapter;
use tablecli_core::{
    Adapter, Column, ConnectConfig, Connection, Error, ExecSummary, ObjectKind, ObjectPath,
    ResultEvent, RowSink, Value,
};

async fn connect_url(url: &str, read_only: bool) -> Arc<dyn Connection> {
    tablecli_testdb::eventually(|| async {
        let mut parsed = ClickHouseAdapter.parse_target(url).expect("valid test URL");
        if read_only {
            parsed
                .values
                .insert(tablecli_core::READ_ONLY_OPTION.into(), "true".into());
        }
        let config = ConnectConfig::new(ClickHouseAdapter.options(), parsed.values, parsed.secrets)
            .expect("config");
        ClickHouseAdapter.connect(config).await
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
            }
        }
        (cols, rows)
    });
    let summary = conn.execute(sql, sink).await?;
    let (cols, rows) = collector.await.expect("collector");
    Ok((summary, cols, rows))
}

#[tokio::test]
async fn queries_types_catalog_ddl_cancel_and_read_only() {
    let Some(db) = tablecli_testdb::clickhouse().await else {
        return;
    };
    let conn = connect_url(&db.url, false).await;
    let name = format!("tablecli_test_{}", std::process::id());
    for sql in [
        format!("DROP DATABASE IF EXISTS {name}"),
        format!("CREATE DATABASE {name}"),
        format!(
            "CREATE TABLE {name}.events (id UInt64, at DateTime, amount Decimal(10, 2), \
             tags Array(String), note Nullable(String)) ENGINE = MergeTree ORDER BY id"
        ),
        format!("CREATE VIEW {name}.recent AS SELECT id FROM {name}.events"),
    ] {
        run(&conn, &sql, None).await.expect(&sql);
    }
    let (summary, _, _) = run(
        &conn,
        &format!(
            "INSERT INTO {name}.events VALUES (1, '2026-11-16 10:00:00', 12.5, ['a','b'], NULL), \
             (18446744073709551615, '2026-11-16 11:00:00', 0, [], 'it''s')"
        ),
        None,
    )
    .await
    .expect("insert");
    assert!(!summary.has_result_set);
    assert_eq!(summary.rows_affected, Some(2));

    let (summary, cols, rows) = run(
        &conn,
        &format!("SELECT * FROM {name}.events ORDER BY id"),
        None,
    )
    .await
    .expect("select");
    assert!(summary.has_result_set);
    assert_eq!(cols[3].type_name, "Array(String)");
    assert_eq!(rows[0][0], Value::Int(1));
    assert_eq!(rows[0][1], Value::Timestamp("2026-11-16 10:00:00".into()));
    assert_eq!(rows[0][2], Value::Decimal("12.50".into()));
    assert_eq!(rows[0][3], Value::Json("[\"a\",\"b\"]".into()));
    assert_eq!(rows[0][4], Value::Null);
    assert_eq!(rows[1][0], Value::UInt(u64::MAX));
    assert_eq!(rows[1][4], Value::text("it's"));

    // Row limit stops reading.
    let (summary, _, rows) = run(
        &conn,
        "SELECT number FROM system.numbers LIMIT 100000",
        Some(10),
    )
    .await
    .expect("limited");
    assert_eq!(rows.len(), 10);
    assert!(summary.truncated);

    // Errors carry the server's message.
    let err = run(&conn, "SELECT * FROM nope_missing", None)
        .await
        .expect_err("error");
    assert!(err.to_string().contains("UNKNOWN_TABLE"), "{err}");

    // Catalog and DDL.
    let root = conn.children(&ObjectPath::root()).await.expect("dbs");
    assert!(root.iter().any(|e| e.name == name));
    assert!(
        root.iter()
            .any(|e| e.name == "system" && e.detail.as_deref() == Some("system"))
    );
    let dbp = ObjectPath::root().child(ObjectKind::Database, &name);
    let rels = conn.children(&dbp).await.expect("tables");
    assert_eq!(
        rels.iter()
            .map(|e| (e.kind, e.name.as_str()))
            .collect::<Vec<_>>(),
        [(ObjectKind::Table, "events"), (ObjectKind::View, "recent")]
    );
    let cols = conn
        .children(&dbp.child(ObjectKind::Table, "events"))
        .await
        .expect("columns");
    assert_eq!(cols[0].detail.as_deref(), Some("UInt64 pk"));
    let ddl = conn
        .ddl(&dbp.child(ObjectKind::Table, "events"))
        .await
        .expect("ddl")
        .expect("some");
    assert!(ddl.contains("MergeTree"), "{ddl}");

    // The structure page's catalog queries (standard information_schema).
    let info = tablecli_core::table_info(
        conn.as_ref(),
        ClickHouseAdapter.info().dialect,
        &dbp.child(ObjectKind::Table, "events"),
    )
    .await
    .expect("structure")
    .expect("a table");
    assert_eq!(info.columns.len(), 5, "{info:?}");

    // Cancel a long query.
    let canceller = conn.canceller().expect("cancel");
    let c2 = conn.clone();
    let long = tokio::spawn(async move {
        run(
            &c2,
            "SELECT sleepEachRow(1) FROM numbers(30) SETTINGS max_block_size = 1",
            None,
        )
        .await
    });
    tokio::time::sleep(Duration::from_millis(1500)).await;
    canceller.cancel().await.expect("kill");
    let result = tokio::time::timeout(Duration::from_secs(10), long)
        .await
        .expect("stopped")
        .expect("task");
    assert!(result.is_err(), "{result:?}");

    // Read-only refuses writes.
    let ro = connect_url(&db.url, true).await;
    run(&ro, "SELECT 1", None).await.expect("reads");
    let err = run(&ro, &format!("DROP TABLE {name}.events"), None)
        .await
        .expect_err("read-only");
    assert!(err.to_string().to_lowercase().contains("readonly"), "{err}");

    run(&conn, &format!("DROP DATABASE {name}"), None)
        .await
        .expect("cleanup");
}

/// Literals and names written by `tablecli_core` for the ClickHouse dialect,
/// read by a real server: a text with a backslash before a quote stays one
/// string, so a statement built around it reaches one row and not all.
#[tokio::test]
async fn literals_with_backslashes_stay_inside_their_string() {
    use tablecli_core::{Dialect, quote_literal};
    let Some(db) = tablecli_testdb::clickhouse().await else {
        return;
    };
    let conn = connect_url(&db.url, false).await;
    let dialect = ClickHouseAdapter.info().dialect;
    assert_eq!(dialect, Dialect::ClickHouse);
    // A name with a backtick and a backslash in it.
    let table = dialect.quote_ident(&format!(r"lit`\{}", std::process::id()));
    // Read with backslash escapes, the plain-quoted form of this text ends
    // the string after the first quote and leaves `OR 1=1` as SQL.
    let hostile = r"\' OR 1=1 -- ";
    let texts = [hostile, r"C:\dir\file", r"ends with \", "it's", r#"q"b`c"#];
    let lit = |s: &str| quote_literal(dialect, s).expect("a literal");

    run(&conn, &format!("DROP TABLE IF EXISTS {table}"), None)
        .await
        .expect("drop");
    run(
        &conn,
        &format!("CREATE TABLE {table} (id UInt32, t String) ENGINE = MergeTree ORDER BY id"),
        None,
    )
    .await
    .expect("create");
    let values: Vec<String> = texts
        .iter()
        .enumerate()
        .map(|(i, t)| format!("({i}, {})", lit(t)))
        .collect();
    run(
        &conn,
        &format!("INSERT INTO {table} VALUES {}", values.join(", ")),
        None,
    )
    .await
    .expect("insert");

    // Each text comes back as it went in, and matches only its own row.
    for (i, text) in texts.iter().enumerate() {
        let (_, _, rows) = run(
            &conn,
            &format!("SELECT id, t FROM {table} WHERE t = {}", lit(text)),
            None,
        )
        .await
        .expect("select");
        assert_eq!(rows.len(), 1, "{text:?}");
        assert_eq!(rows[0][0].to_string(), i.to_string(), "{text:?}");
        assert_eq!(rows[0][1].to_string(), *text);
    }
    // The grid's "contains" filter for this dialect.
    let (_, _, rows) = run(
        &conn,
        &format!(
            "SELECT id FROM {table} WHERE toString(t) ILIKE {}",
            lit("%or 1=1%")
        ),
        None,
    )
    .await
    .expect("contains");
    assert_eq!(rows.len(), 1);

    // What an edit sends: one row deleted, the others still there.
    run(
        &conn,
        &format!(
            "ALTER TABLE {table} DELETE WHERE t = {} SETTINGS mutations_sync = 1",
            lit(hostile)
        ),
        None,
    )
    .await
    .expect("delete");
    let (_, _, rows) = run(&conn, &format!("SELECT count() FROM {table}"), None)
        .await
        .expect("count");
    assert_eq!(rows[0][0].to_string(), (texts.len() - 1).to_string());
    run(&conn, &format!("DROP TABLE {table}"), None)
        .await
        .expect("drop");
}
