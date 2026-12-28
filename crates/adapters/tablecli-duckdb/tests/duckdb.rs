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
                ResultEvent::ColumnsAdded(_) | ResultEvent::Message(_) => {}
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
    // (see also `a_result_named_count_is_a_result`).
    let (s, _, rows) = run(&conn, "SELECT count(*) AS n FROM t", None)
        .await
        .expect("count");
    assert!(s.has_result_set);
    assert_eq!(rows, vec![vec![Value::Int(4999)]]);
}

/// A row count is told from a result by what the statement is, not by the
/// result's shape: a query may name its one BIGINT column "Count", which is
/// what DuckDB calls the count of an INSERT, UPDATE or DELETE.
#[tokio::test]
async fn a_result_named_count_is_a_result() {
    let conn = memory().await;
    let (s, cols, rows) = run(&conn, r#"SELECT count(*) AS "Count" FROM range(42)"#, None)
        .await
        .expect("count");
    assert!(s.has_result_set, "{s:?}");
    assert_eq!(s.rows_affected, None);
    assert_eq!(cols[0].name, "Count");
    assert_eq!(rows, vec![vec![Value::Int(42)]]);

    let (s, _, rows) = run(&conn, r#"SELECT range AS "Count" FROM range(5)"#, None)
        .await
        .expect("range");
    assert!(s.has_result_set, "{s:?}");
    assert_eq!(rows.len(), 5);
    assert_eq!(rows[4], vec![Value::Int(4)]);

    let (s, _, rows) = run(
        &conn,
        r#"WITH c AS (SELECT 7::BIGINT AS "Count") FROM c"#,
        None,
    )
    .await
    .expect("cte");
    assert!(s.has_result_set, "{s:?}");
    assert_eq!(rows, vec![vec![Value::Int(7)]]);

    // Statements that change rows still say how many.
    run(&conn, "CREATE TABLE t (id BIGINT)", None)
        .await
        .expect("create");
    for (sql, n) in [
        ("INSERT INTO t SELECT range FROM range(3)", Some(3)),
        (
            "WITH s AS (SELECT 10 AS id) INSERT INTO t SELECT id FROM s",
            Some(1),
        ),
        ("UPDATE t SET id = id + 1 WHERE id < 2", Some(2)),
        ("DELETE FROM t WHERE id = 10", Some(1)),
        ("DELETE FROM t WHERE id = 99", None),
    ] {
        let (s, _, _) = run(&conn, sql, None).await.expect(sql);
        assert!(!s.has_result_set, "{sql}: {s:?}");
        assert_eq!(s.rows_affected, n, "{sql}");
    }
    let (s, cols, rows) = run(
        &conn,
        r#"INSERT INTO t VALUES (5) RETURNING id AS "Count""#,
        None,
    )
    .await
    .expect("returning");
    assert!(s.has_result_set, "{s:?}");
    assert_eq!(cols[0].name, "Count");
    assert_eq!(rows, vec![vec![Value::Int(5)]]);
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

/// Every DuckDB type, alone and nested in lists, arrays, structs, maps and
/// unions, gives a value, never a panic: the driver's own conversion panics
/// on some (a NULL-typed part, `TIME_NS`), which ends the plugin, or the
/// whole app when DuckDB is built in.
#[tokio::test]
async fn no_type_panics() {
    let conn = memory().await;
    let one = |sql: &'static str| {
        let conn = conn.clone();
        async move {
            let (_, cols, rows) = run(&conn, sql, None)
                .await
                .unwrap_or_else(|e| panic!("{sql}: {e}"));
            assert_eq!(rows.len(), 1, "{sql}");
            assert_eq!(rows[0].len(), cols.len(), "{sql}");
            rows[0].clone()
        }
    };

    // What the driver could not convert, and what is shown for it.
    for (sql, shown) in [
        ("SELECT [NULL]", "[NULL]"),
        ("SELECT [[NULL]]", "[[NULL]]"),
        ("SELECT [NULL, NULL]::INTEGER[2]", "[NULL, NULL]"),
        ("SELECT {'a': NULL}", "{a: NULL}"),
        ("SELECT [{'a': NULL}]", "[{a: NULL}]"),
        ("SELECT {'a': [NULL]}", "{a: [NULL]}"),
        ("SELECT MAP {'k': NULL}", "{k=NULL}"),
        ("SELECT union_value(n := NULL)", "NULL"),
        ("SELECT [union_value(n := NULL)]", "[NULL]"),
        ("SELECT TIME_NS '12:34:56.123456789'", "12:34:56.123456"),
        ("SELECT [TIME_NS '12:34:56']", "[12:34:56]"),
        ("SELECT {'t': TIME_NS '01:02:03'}", "{t: 01:02:03}"),
        ("SELECT '101'::BIT", "101"),
        ("SELECT ['0'::BIT, '11110000'::BIT]", "[0, 11110000]"),
        ("SELECT 123::BIGNUM", "123"),
        ("SELECT -123::BIGNUM", "-123"),
        ("SELECT 0::BIGNUM", "0"),
        (
            "SELECT 1234567890123456789012345678901234567890::BIGNUM",
            "1234567890123456789012345678901234567890",
        ),
        (
            "SELECT -1234567890123456789012345678901234567890::BIGNUM",
            "-1234567890123456789012345678901234567890",
        ),
        // Arrow gives HUGEINT, UHUGEINT and DECIMAL(38,0) the same shape;
        // DuckDB's type tells them apart at any depth.
        (
            "SELECT [340282366920938463463374607431768211455::UHUGEINT]",
            "[340282366920938463463374607431768211455]",
        ),
        (
            "SELECT {'h': (-170141183460469231731687303715884105728)::HUGEINT}",
            "{h: -170141183460469231731687303715884105728}",
        ),
        ("SELECT [12.50::DECIMAL(10,2), NULL]", "[12.50, NULL]"),
        ("SELECT [1::DECIMAL(38,0)]", "[1]"),
        (
            "SELECT [uuid '12345678-9abc-def0-1234-56789abcdef0']",
            "[12345678-9abc-def0-1234-56789abcdef0]",
        ),
        ("SELECT ['b'::ENUM('a', 'b')]", "[b]"),
        (
            "SELECT [TIMESTAMP_S '2026-11-09 16:15:00']",
            "[2026-11-09 16:15:00]",
        ),
        ("SELECT MAP {[1]: {'x': [NULL]}}", "{[1]={x: [NULL]}}"),
    ] {
        let row = one(sql).await;
        assert_eq!(row[0].to_string(), shown, "{sql}");
    }
    assert_eq!(
        one("SELECT 340282366920938463463374607431768211455::UHUGEINT").await[0],
        Value::Decimal("340282366920938463463374607431768211455".into())
    );
    assert_eq!(
        one("SELECT [7::UHUGEINT], [7::HUGEINT]").await,
        vec![
            Value::List(vec![Value::UInt(7)].into()),
            Value::List(vec![Value::Int(7)].into())
        ]
    );
    assert_eq!(
        one("SELECT uuid '12345678-9abc-def0-1234-56789abcdef0'").await[0],
        Value::Uuid("12345678-9abc-def0-1234-56789abcdef0".into())
    );

    // A JSON file with NULLs below the top level.
    let dir = std::env::temp_dir().join(format!("tablecli-duckdb-types-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("dir");
    let file = dir.join("nulls.json");
    std::fs::write(&file, r#"{"a":[null],"b":{"c":null}}"#).expect("file");
    let (_, _, rows) = run(
        &conn,
        &format!("SELECT * FROM read_json('{}')", file.display()),
        None,
    )
    .await
    .expect("json file");
    let _ = std::fs::remove_dir_all(&dir);
    let shown: Vec<String> = rows[0].iter().map(ToString::to_string).collect();
    assert_eq!(shown, ["[NULL]", "{c: NULL}"]);

    // Every type DuckDB has (`test_all_types()`: the smallest, the largest
    // and NULL of each), alone and inside every kind of nesting.
    let (_, cols, _) = run(&conn, "SELECT * FROM test_all_types() LIMIT 0", None)
        .await
        .expect("types");
    assert!(cols.len() > 50, "{cols:?}");
    for col in &cols {
        let c = format!("\"{}\"", col.name.replace('"', "\"\""));
        for expr in [
            c.clone(),
            format!("[{c}]"),
            format!("[[{c}], NULL]"),
            format!("array_value({c}, {c})"),
            format!("{{'f': {c}, 'g': NULL}}"),
            format!("[{{'f': {c}}}]"),
            format!("MAP {{'k': {c}}}"),
            format!("MAP {{'k': [{c}]}}"),
            format!("union_value(u := {c})"),
            format!("[union_value(u := {c})]"),
        ] {
            let sql = format!("SELECT {expr} FROM test_all_types()");
            let (_, out, rows) = run(&conn, &sql, None)
                .await
                .unwrap_or_else(|e| panic!("{sql}: {e}"));
            assert_eq!(rows.len(), 3, "{sql}");
            assert!(rows.iter().all(|r| r.len() == out.len()), "{sql}");
        }
    }

    // Top-level types the driver does read, still read.
    for sql in [
        "SELECT NULL, 1",
        "SELECT TIMETZ '16:15:00+02'",
        "SELECT [1, 2]::INTEGER[2]",
        "SELECT TIMESTAMP_NS '2026-11-09 16:15:00.123456789'",
        r#"SELECT '{"a": 1}'::JSON"#,
        "SELECT []::INTEGER[]",
        "SELECT NULL::STRUCT(a INTEGER)",
        "SELECT 0.5::FLOAT",
    ] {
        one(sql).await;
    }
    let (_, _, rows) = run(&conn, "SELECT NULL AS nothing, 2", None)
        .await
        .expect("null column");
    assert_eq!(rows[0], vec![Value::Null, Value::Int(2)]);

    // Settings that change the Arrow types DuckDB gives (string and list
    // views, 64-bit offsets, UUID and HUGEINT as bytes) don't change what
    // is shown.
    let conn = memory().await;
    for set in [
        "SET produce_arrow_string_view = true",
        "SET arrow_output_list_view = true",
        "SET arrow_large_buffer_size = true",
        "SET arrow_lossless_conversion = true",
    ] {
        run(&conn, set, None).await.expect(set);
    }
    let (_, _, rows) = run(
        &conn,
        "SELECT 'a', [1, NULL], uuid '12345678-9abc-def0-1234-56789abcdef0', \
                -5::HUGEINT, 340282366920938463463374607431768211455::UHUGEINT, \
                [NULL], {'a': NULL}, [uuid '12345678-9abc-def0-1234-56789abcdef0']",
        None,
    )
    .await
    .expect("views");
    let shown: Vec<String> = rows[0].iter().map(ToString::to_string).collect();
    assert_eq!(
        shown,
        [
            "a",
            "[1, NULL]",
            "12345678-9abc-def0-1234-56789abcdef0",
            "-5",
            "340282366920938463463374607431768211455",
            "[NULL]",
            "{a: NULL}",
            "[12345678-9abc-def0-1234-56789abcdef0]"
        ]
    );
    assert_eq!(rows[0][3], Value::Int(-5));
    let (_, _, rows) = run(&conn, "SELECT * FROM test_all_types()", None)
        .await
        .expect("all types with views");
    assert_eq!(rows.len(), 3);
}

/// Keys as the core reads them (`table_info`, `referencing`), with a second
/// database attached whose schemas and tables have the same names: each
/// key is read once, from the database the table is in. Two schemas with
/// tables of the same name; a key of two columns declared in another order
/// than the primary key of the table it references (DuckDB keeps a key
/// within its schema, and wants a UNIQUE on the referenced columns in the
/// key's order).
#[tokio::test]
async fn keys_are_read_from_their_own_database() {
    use tablecli_core::{Dialect, IncomingKey, referencing, table_info};
    let conn = memory().await;
    run(&conn, "ATTACH ':memory:' AS other", None)
        .await
        .expect("attach");
    for db in ["memory", "other"] {
        for s in ["crm", "sales"] {
            for sql in [
                format!("CREATE SCHEMA {db}.{s}"),
                format!("CREATE TABLE {db}.{s}.customers (id INTEGER PRIMARY KEY, name VARCHAR)"),
                format!(
                    "CREATE TABLE {db}.{s}.products (region VARCHAR, sku VARCHAR, name VARCHAR, \
                     PRIMARY KEY (region, sku), UNIQUE (sku, region))"
                ),
                format!(
                    "CREATE TABLE {db}.{s}.orders (id INTEGER PRIMARY KEY, \
                     customer_id INTEGER REFERENCES {db}.{s}.customers (id))"
                ),
                format!(
                    "CREATE TABLE {db}.{s}.order_lines (order_id INTEGER \
                     REFERENCES {db}.{s}.orders (id), line INTEGER, sku VARCHAR, region VARCHAR, \
                     PRIMARY KEY (order_id, line), \
                     FOREIGN KEY (sku, region) REFERENCES {db}.{s}.products (sku, region))"
                ),
            ] {
                run(&conn, &sql, None).await.expect(&sql);
            }
        }
    }
    // Only in the attached database: not to be listed for `memory`.
    run(
        &conn,
        "CREATE TABLE other.sales.invoices (id INTEGER PRIMARY KEY, \
         customer_id INTEGER REFERENCES other.sales.customers (id))",
        None,
    )
    .await
    .expect("invoices");

    let sales = |db: &str| {
        ObjectPath::root()
            .child(ObjectKind::Database, db)
            .child(ObjectKind::Schema, "sales")
    };
    for db in ["memory", "other"] {
        let lines = sales(db).child(ObjectKind::Table, "order_lines");
        let info = table_info(conn.as_ref(), Dialect::DuckDb, &lines)
            .await
            .expect("structure")
            .expect("a table");
        assert_eq!(info.primary_key(), ["order_id", "line"], "{db}");
        let keys: Vec<String> = info
            .foreign_keys
            .iter()
            .map(|k| {
                format!(
                    "({}) -> {}{}({})",
                    k.columns.join(", "),
                    k.ref_schema
                        .as_ref()
                        .map_or(String::new(), |s| format!("{s}.")),
                    k.ref_table,
                    k.ref_columns.join(", ")
                )
            })
            .collect();
        assert_eq!(
            keys,
            [
                "(order_id) -> orders(id)",
                "(sku, region) -> products(sku, region)"
            ],
            "{db}"
        );
    }

    let customers = |db: &str| sales(db).child(ObjectKind::Table, "customers");
    let orders = IncomingKey {
        schema: Some("sales".into()),
        table: "orders".into(),
        columns: vec!["customer_id".into()],
        ref_columns: vec!["id".into()],
    };
    let incoming = referencing(conn.as_ref(), Dialect::DuckDb, &customers("memory"))
        .await
        .expect("incoming");
    assert_eq!(incoming, std::slice::from_ref(&orders));
    let incoming = referencing(conn.as_ref(), Dialect::DuckDb, &customers("other"))
        .await
        .expect("incoming");
    let invoices = IncomingKey {
        table: "invoices".into(),
        ..orders.clone()
    };
    assert_eq!(incoming, [invoices, orders]);
    let products = sales("memory").child(ObjectKind::Table, "products");
    let incoming = referencing(conn.as_ref(), Dialect::DuckDb, &products)
        .await
        .expect("incoming");
    assert_eq!(
        incoming,
        [IncomingKey {
            schema: Some("sales".into()),
            table: "order_lines".into(),
            columns: vec!["sku".into(), "region".into()],
            ref_columns: vec!["sku".into(), "region".into()],
        }]
    );
}

/// A schema diff's script, run: two schemas read as core reads them
/// (`table_info`), compared, and the script run on the left one makes it
/// the right one, but for what it leaves commented out (data it would
/// lose); running those too leaves nothing to tell them apart. Written for
/// the current database, the script names none, so it runs as well on a
/// copy under another name (`copy`, made current); written for an attached
/// database that isn't the current one, it names that one, and changes it.
#[tokio::test]
async fn a_schema_diff_script_makes_one_schema_the_other() {
    use tablecli_core::schema_diff::{Snapshot, StepKind, diff, script_database, script_in};
    use tablecli_core::{Dialect, split_statements, table_info};
    let conn = memory().await;
    let left = [
        "CREATE TABLE main.users (id INTEGER PRIMARY KEY, email VARCHAR, \
         n INTEGER DEFAULT 1, legacy VARCHAR, opt VARCHAR NOT NULL)",
        "CREATE TABLE main.old_table (x INTEGER)",
        "INSERT INTO main.users VALUES (1, 'a@x.dev', 5, 'l', 'o')",
    ];
    run(&conn, "ATTACH ':memory:' AS copy", None)
        .await
        .expect("attach");
    for sql in left {
        run(&conn, sql, None).await.expect(sql);
        let in_copy = sql.replace("main.", "copy.main.");
        run(&conn, &in_copy, None).await.expect(&in_copy);
    }
    for sql in [
        "CREATE SCHEMA r",
        // The right side.
        "CREATE TABLE r.users (id INTEGER PRIMARY KEY, email VARCHAR, \
         n BIGINT DEFAULT 2, opt VARCHAR, name VARCHAR DEFAULT 'anon')",
        // Named so that it sorts before the table its key points to.
        "CREATE TABLE r.orders (id INTEGER PRIMARY KEY, total INTEGER)",
        "CREATE TABLE r.items (id INTEGER PRIMARY KEY, \
         order_id INTEGER REFERENCES r.orders (id), sku VARCHAR NOT NULL)",
        "CREATE TABLE r.a_notes (id INTEGER PRIMARY KEY, \
         item_id INTEGER REFERENCES r.items (id))",
    ] {
        run(&conn, sql, None).await.expect(sql);
    }
    let at = |db: &str, schema: &str| {
        ObjectPath::root()
            .child(ObjectKind::Database, db)
            .child(ObjectKind::Schema, schema)
    };
    let snapshot = async |db: &str, schema: &str| -> Snapshot {
        let (_, _, rows) = run(
            &conn,
            &format!(
                "SELECT table_name FROM information_schema.tables \
                 WHERE table_catalog = '{db}' AND table_schema = '{schema}' \
                 AND table_type = 'BASE TABLE' ORDER BY table_name"
            ),
            None,
        )
        .await
        .expect("tables");
        let mut tables = Vec::new();
        for r in rows {
            let name = r[0].to_string();
            let path = at(db, schema).child(ObjectKind::Table, &name);
            let info = table_info(conn.as_ref(), Dialect::DuckDb, &path)
                .await
                .expect("structure")
                .expect("a table");
            tables.push((name, info));
        }
        Snapshot::new(schema, tables)
    };
    let right = snapshot("memory", "r").await;
    // Written from `memory`, the current database: no database named.
    let database = script_database(conn.as_ref(), Dialect::DuckDb, &at("memory", "main")).await;
    assert_eq!(database, None);
    let d = diff(&snapshot("memory", "main").await, &right);
    let s = script_in(&d, Dialect::DuckDb, None).expect("a script");
    assert_eq!(s.counts().cannot, 0, "{:#?}", s.steps);
    let text = s.render();
    assert!(!text.contains("\"memory\""), "{text}");
    // Run on `copy`, a database of another name.
    run(&conn, "USE copy", None).await.expect("use");
    let run_all = async |text: &str| {
        for st in split_statements(text, Dialect::DuckDb) {
            run(&conn, st.text(text), None)
                .await
                .unwrap_or_else(|e| panic!("{}: {e}", st.text(text)));
        }
    };
    run_all(&text).await;
    let left_over = async |db: &str| -> Vec<(String, usize)> {
        diff(&snapshot(db, "main").await, &right)
            .tables
            .iter()
            .map(|t| (t.name.clone(), t.counts().total()))
            .collect()
    };
    // The type of `n` and the column `legacy` wait, commented out.
    let waiting = [("old_table".to_owned(), 0), ("users".to_owned(), 2)];
    assert_eq!(left_over("copy").await, waiting);
    for st in &s.steps {
        if let StepKind::Commented { sql, .. } = &st.kind {
            run(&conn, sql, None).await.expect(sql);
        }
    }
    assert!(diff(&snapshot("copy", "main").await, &right).is_empty());
    let (_, _, rows) = run(&conn, "SELECT n, opt, name FROM copy.main.users", None)
        .await
        .expect("rows");
    assert_eq!(
        rows,
        [vec![Value::Int(5), Value::text("o"), Value::text("anon")]]
    );
    // `memory`, now not the current database, untouched; a script for it
    // names it, and runs there from `copy`.
    assert_eq!(left_over("memory").await.len(), 5);
    let database = script_database(conn.as_ref(), Dialect::DuckDb, &at("memory", "main")).await;
    assert_eq!(database.as_deref(), Some("memory"));
    let d = diff(&snapshot("memory", "main").await, &right);
    let s = script_in(&d, Dialect::DuckDb, database.as_deref()).expect("a script");
    run_all(&s.render()).await;
    assert_eq!(left_over("memory").await, waiting);
}

/// `main` holds the user's tables, so it is not a system schema, and a
/// diagram of the whole connection takes its tables.
#[tokio::test]
async fn main_is_not_a_system_schema() {
    let conn = memory().await;
    run(&conn, "CREATE TABLE parent (id INTEGER PRIMARY KEY)", None)
        .await
        .expect("create parent");
    run(
        &conn,
        "CREATE TABLE child (id INTEGER, parent_id INTEGER REFERENCES parent (id))",
        None,
    )
    .await
    .expect("create child");

    let dbs = conn.children(&ObjectPath::root()).await.expect("databases");
    let db = ObjectPath::root().child(ObjectKind::Database, &dbs[0].name);
    let schemas = conn.children(&db).await.expect("schemas");
    let main = schemas.iter().find(|e| e.name == "main").expect("main");
    assert_eq!(main.detail, None);

    let tables = tablecli_core::erd::tables_under(conn.as_ref(), &ObjectPath::root())
        .await
        .expect("tables");
    let names: Vec<String> = tables.iter().map(|p| p.to_string()).collect();
    assert_eq!(names.len(), 2, "{names:?}");
    assert!(
        names[0].ends_with("child") && names[1].ends_with("parent"),
        "{names:?}"
    );
}
