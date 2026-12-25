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

/// `SOURCE(CLICKHOUSE(…))` for a dictionary over `db.table`, as the test
/// URL's user.
fn dictionary_source(url: &str, db: &str, table: &str) -> String {
    let u = tablecli_core::ServerUrl::parse(url).expect("test URL");
    format!(
        "SOURCE(CLICKHOUSE(DB '{db}' TABLE '{table}' USER '{}' PASSWORD '{}'))",
        u.user.unwrap_or_else(|| "default".into()),
        u.password.unwrap_or_default()
    )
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

/// A String that isn't UTF-8 (a hash, say) is shown as its bytes, with the
/// rest of the result; integers wider than 64 bits keep every digit, alone
/// and inside arrays, tuples, maps, `Nullable` and `LowCardinality`.
#[tokio::test]
async fn bytes_that_are_not_text_and_wide_integers() {
    let Some(db) = tablecli_testdb::clickhouse().await else {
        return;
    };
    let conn = connect_url(&db.url, false).await;

    let (_, cols, rows) = run(
        &conn,
        "SELECT number, MD5(toString(number)) AS h, toString(number) AS s, \
                unhex('ff00') AS b, 'héllo' AS t, [unhex('fe'), 'ok'] AS a \
         FROM numbers(3)",
        None,
    )
    .await
    .expect("bytes");
    assert_eq!(cols[1].type_name, "FixedString(16)");
    assert_eq!(rows.len(), 3);
    // md5('0') = cfcd208495d565ef66e7dff9f98764da
    assert_eq!(
        rows[0][1],
        Value::Bytes(
            [
                0xcf, 0xcd, 0x20, 0x84, 0x95, 0xd5, 0x65, 0xef, 0x66, 0xe7, 0xdf, 0xf9, 0xf9, 0x87,
                0x64, 0xda
            ]
            .into()
        )
    );
    assert_eq!(rows[2][2], Value::text("2"));
    assert_eq!(rows[0][3], Value::Bytes([0xff, 0x00].into()));
    assert_eq!(rows[0][4], Value::text("héllo"));
    // Inside a container the invalid part is marked.
    assert_eq!(rows[0][5], Value::Json("[\"\u{fffd}\",\"ok\"]".into()));

    const I128_MAX: &str = "170141183460469231731687303715884105727";
    const I128_MIN: &str = "-170141183460469231731687303715884105728";
    const U128_MAX: &str = "340282366920938463463374607431768211455";
    const U256_MAX: &str =
        "115792089237316195423570985008687907853269984665640564039457584007913129639935";
    const I256_MIN: &str =
        "-57896044618658097711785492504343953926634992332820282019728792003956564819968";
    let (_, _, rows) = run(
        &conn,
        &format!(
            "SELECT toInt128('{I128_MAX}'), toUInt256('{U256_MAX}'), \
                    [toInt128('{I128_MIN}'), 0], tuple(toUInt128('{U128_MAX}'), 'x'), \
                    map('k', toInt256('{I256_MIN}')), \
                    CAST(toInt128('{I128_MAX}') AS Nullable(Int128)), \
                    CAST(toUInt128('{U128_MAX}') AS LowCardinality(Nullable(UInt128))), \
                    [CAST(toInt256('{I256_MIN}') AS Nullable(Int256)), NULL], \
                    toInt64(-9223372036854775808), toUInt64(18446744073709551615), \
                    [toUInt64(18446744073709551615)], \
                    toDecimal128('1.5', 30), \
                    toDecimal256('-12345678901234567890123456789012345678901234567890.5', 1), \
                    [toDecimal128('1.5', 2)], toUInt8(7) \
             SETTINGS allow_suspicious_low_cardinality_types = 1"
        ),
        None,
    )
    .await
    .expect("wide integers");
    let r = &rows[0];
    assert_eq!(r[0], Value::Decimal(I128_MAX.into()));
    assert_eq!(r[1], Value::Decimal(U256_MAX.into()));
    assert_eq!(r[2], Value::Json(format!("[{I128_MIN},0]").into()));
    assert_eq!(r[3], Value::Json(format!("[{U128_MAX},\"x\"]").into()));
    assert_eq!(r[4], Value::Json(format!("{{\"k\":{I256_MIN}}}").into()));
    assert_eq!(r[5], Value::Decimal(I128_MAX.into()));
    assert_eq!(r[6], Value::Decimal(U128_MAX.into()));
    assert_eq!(r[7], Value::Json(format!("[{I256_MIN},null]").into()));
    assert_eq!(r[8], Value::Int(i64::MIN));
    assert_eq!(r[9], Value::UInt(u64::MAX));
    assert_eq!(r[10], Value::Json("[18446744073709551615]".into()));
    assert_eq!(
        r[11],
        Value::Decimal("1.500000000000000000000000000000".into())
    );
    assert_eq!(
        r[12],
        Value::Decimal("-12345678901234567890123456789012345678901234567890.5".into())
    );
    assert_eq!(r[13], Value::Json("[\"1.50\"]".into()));
    assert_eq!(r[14], Value::Int(7));

    // The catalog reads names that aren't UTF-8, marked.
    let name = format!("tablecli_bytes_{}", std::process::id());
    run(
        &conn,
        &format!("CREATE DATABASE IF NOT EXISTS {name}"),
        None,
    )
    .await
    .expect("db");
    run(
        &conn,
        &format!("CREATE TABLE {name}.`bad\\xFFname` (s String) ENGINE = Memory"),
        None,
    )
    .await
    .expect("table");
    let tables = conn
        .children(&ObjectPath::root().child(ObjectKind::Database, &name))
        .await
        .expect("tables");
    assert_eq!(tables[0].name, "bad\u{fffd}name");
    run(&conn, &format!("DROP DATABASE {name}"), None)
        .await
        .expect("cleanup");
}

/// An error is the server's message, once: before the result started (an
/// error status) and after rows were sent (in the body, after them): the
/// rows received are delivered, never an error shown as a row.
#[tokio::test]
async fn errors_are_the_servers_message() {
    let Some(db) = tablecli_testdb::clickhouse().await else {
        return;
    };
    let conn = connect_url(&db.url, false).await;
    let err = run(&conn, "SELECT nope FROM system.one", None)
        .await
        .expect_err("unknown column");
    let text = err.to_string();
    assert!(
        text.starts_with("Code: 47. DB::Exception: ") && text.ends_with("(UNKNOWN_IDENTIFIER)"),
        "{text}"
    );
    assert!(!text.contains('\n') && !text.contains("[]"), "{text}");

    // Thrown after many blocks were sent: the rows before it arrive, then
    // the error, and no row holds the message.
    let (sink, mut rx) = RowSink::channel(None);
    let collector = tokio::spawn(async move {
        let mut rows: Vec<Vec<Value>> = Vec::new();
        while let Some(ev) = rx.recv().await {
            if let ResultEvent::Rows(r) = ev {
                rows.extend(r.into_iter().map(Vec::from));
            }
        }
        rows
    });
    let err = conn
        .execute(
            "SELECT number, toString(number) FROM numbers(1000000) \
             WHERE throwIf(number = 300000) = 0 \
             SETTINGS max_block_size = 1000, output_format_parallel_formatting = 0",
            sink,
        )
        .await
        .expect_err("thrown mid-stream");
    let rows = collector.await.expect("collector");
    let text = err.to_string();
    assert!(
        text.starts_with("Code: 395. DB::Exception: ")
            && text.ends_with("(FUNCTION_THROW_IF_VALUE_IS_NON_ZERO)"),
        "{text}"
    );
    assert!(!rows.is_empty(), "rows sent before the error are kept");
    assert!(rows.len() <= 300_000, "{}", rows.len());
    assert!(
        rows.iter()
            .all(|r| r.len() == 2 && !r[1].to_string().contains("Exception")),
        "the error is not a row"
    );
    // A text that looks like an error is a row like any other.
    let (_, _, rows) = run(
        &conn,
        "SELECT 'Code: 1. DB::Exception: not really' AS s",
        None,
    )
    .await
    .expect("a row");
    assert_eq!(rows, [[Value::text("Code: 1. DB::Exception: not really")]]);
}

/// The catalog: the URL's database first and opened; a materialized
/// view's hidden table not listed; a dictionary as a dictionary, opened
/// with `SELECT *` and described with `SHOW CREATE DICTIONARY`.
#[tokio::test]
async fn catalog_current_database_inner_tables_and_dictionaries() {
    let Some(db) = tablecli_testdb::clickhouse().await else {
        return;
    };
    let admin = connect_url(&db.url, false).await;
    let name = format!("tablecli_cat_{}", std::process::id());
    let source = dictionary_source(&db.url, &name, "src");
    for sql in [
        format!("DROP DATABASE IF EXISTS {name}"),
        format!("CREATE DATABASE {name}"),
        format!("CREATE TABLE {name}.src (k UInt64, v String) ENGINE = MergeTree ORDER BY k"),
        format!("INSERT INTO {name}.src VALUES (1, 'one'), (2, 'two')"),
        format!(
            "CREATE MATERIALIZED VIEW {name}.agg ENGINE = SummingMergeTree ORDER BY k AS SELECT k, count() AS n FROM {name}.src GROUP BY k"
        ),
        format!(
            "CREATE DICTIONARY {name}.names (k UInt64, v String) PRIMARY KEY k \
             {source} \
             LAYOUT(HASHED()) LIFETIME(MIN 0 MAX 300)"
        ),
    ] {
        run(&admin, &sql, None).await.expect(&sql);
    }
    let url = db
        .url
        .strip_suffix("/default")
        .map(|base| format!("{base}/{name}"))
        .expect("the test URL names the default database");
    let conn = connect_url(&url, false).await;
    let root = conn.children(&ObjectPath::root()).await.expect("dbs");
    assert_eq!(root[0].name, name, "the URL's database first");
    assert!(root[0].open, "and opened");
    assert!(root.iter().skip(1).all(|e| !e.open));

    let dbp = ObjectPath::root().child(ObjectKind::Database, &name);
    let rels = conn.children(&dbp).await.expect("objects");
    assert_eq!(
        rels.iter()
            .map(|e| (e.kind, e.name.as_str()))
            .collect::<Vec<_>>(),
        [
            (ObjectKind::Table, "src"),
            (ObjectKind::MaterializedView, "agg"),
            (ObjectKind::Dictionary, "names"),
        ],
        "no .inner_id. table"
    );
    let dict = dbp.child(ObjectKind::Dictionary, "names");
    let sql = tablecli_core::Dialect::ClickHouse
        .preview_sql(&dict, 10)
        .expect("a SELECT");
    let (_, _, rows) = run(&conn, &sql, None).await.expect(&sql);
    assert_eq!(rows.len(), 2);
    let ddl = conn.ddl(&dict).await.expect("ddl").expect("some");
    assert!(ddl.starts_with("CREATE DICTIONARY"), "{ddl}");
    let cols = conn.children(&dict).await.expect("columns");
    assert_eq!(cols.len(), 2);

    run(&admin, &format!("DROP DATABASE {name}"), None)
        .await
        .expect("cleanup");
}

/// The structure page's facts: columns with the kind of their default,
/// comments, keys, skip indexes and projections, and as properties the
/// engine, keys, TTL, settings, sizes and parts; a view's query, a
/// materialized view's query and target (its own table or `TO`), a
/// dictionary's source, layout and lifetime.
#[tokio::test]
async fn structure_of_tables_views_and_dictionaries() {
    let Some(db) = tablecli_testdb::clickhouse().await else {
        return;
    };
    let conn = connect_url(&db.url, false).await;
    let name = format!("tablecli_struct_{}", std::process::id());
    let source = dictionary_source(&db.url, &name, "users");
    for sql in [
        format!("DROP DATABASE IF EXISTS {name}"),
        format!("CREATE DATABASE {name}"),
        format!(
            "CREATE TABLE {name}.events (\
               ts DateTime CODEC(Delta, ZSTD(3)), \
               day Date MATERIALIZED toDate(ts) COMMENT 'Day of the event', \
               user_id UInt64, kind LowCardinality(String) DEFAULT 'view', \
               note Nullable(String), \
               label String ALIAS concat(kind, ':', toString(user_id)), \
               raw String EPHEMERAL, \
               INDEX idx_user user_id TYPE minmax GRANULARITY 4, \
               PROJECTION by_user (SELECT * ORDER BY user_id)) \
             ENGINE = MergeTree PARTITION BY toYYYYMM(ts) ORDER BY (kind, user_id, ts) \
             PRIMARY KEY (kind, user_id) SAMPLE BY user_id TTL ts + INTERVAL 1 YEAR \
             SETTINGS index_granularity = 4096 COMMENT 'Things users did'"
        ),
        format!(
            "INSERT INTO {name}.events (ts, user_id, kind) \
             SELECT now() - number, number % 10, 'buy' FROM numbers(1000)"
        ),
        format!(
            "CREATE TABLE {name}.users (id UInt64, name String, version UInt32) \
             ENGINE = ReplacingMergeTree(version) ORDER BY id"
        ),
        format!("INSERT INTO {name}.users VALUES (1, 'one', 1), (2, 'two', 1)"),
        format!("CREATE VIEW {name}.recent AS SELECT user_id FROM {name}.events"),
        format!(
            "CREATE MATERIALIZED VIEW {name}.daily ENGINE = SummingMergeTree ORDER BY day \
             AS SELECT toDate(ts) AS day, count() AS n FROM {name}.events GROUP BY day"
        ),
        format!(
            "CREATE TABLE {name}.totals (kind String, n UInt64) ENGINE = SummingMergeTree ORDER BY kind"
        ),
        format!(
            "CREATE MATERIALIZED VIEW {name}.to_totals TO {name}.totals \
             AS SELECT kind, count() AS n FROM {name}.events GROUP BY kind"
        ),
        format!(
            "CREATE DICTIONARY {name}.names (id UInt64, name String) PRIMARY KEY id \
             {source} LAYOUT(HASHED()) LIFETIME(MIN 0 MAX 300) COMMENT 'Names by id'"
        ),
    ] {
        run(&conn, &sql, None).await.expect(&sql);
    }
    let dbp = ObjectPath::root().child(ObjectKind::Database, &name);
    let info = |kind, rel: &str| {
        let path = dbp.child(kind, rel);
        let conn = conn.clone();
        async move {
            tablecli_core::table_info(conn.as_ref(), tablecli_core::Dialect::ClickHouse, &path)
                .await
                .expect("structure")
                .expect("some")
        }
    };
    let prop = |info: &tablecli_core::TableInfo, label: &str| {
        info.properties
            .iter()
            .find(|(k, _)| k == label)
            .map(|(_, v)| v.clone())
    };

    let events = info(ObjectKind::Table, "events").await;
    assert!(events.unread.is_empty(), "{:?}", events.unread);
    let col = |n: &str| {
        events
            .columns
            .iter()
            .find(|c| c.name == n)
            .unwrap_or_else(|| panic!("{n}"))
            .clone()
    };
    assert_eq!(col("ts").default, None, "no default");
    assert_eq!(col("kind").default.as_deref(), Some("'view'"));
    assert_eq!(
        col("day").default_note().as_deref(),
        Some("materialized toDate(ts)")
    );
    assert_eq!(
        col("label").default.as_deref(),
        Some("ALIAS concat(kind, ':', toString(user_id))")
    );
    assert!(
        col("raw")
            .default
            .as_deref()
            .is_some_and(|d| d.starts_with("EPHEMERAL"))
    );
    assert!(col("note").nullable && !col("ts").nullable);
    assert!(col("kind").primary_key && col("user_id").primary_key && !col("ts").primary_key);
    assert!(
        events
            .comments
            .contains(&("day".to_owned(), "Day of the event".to_owned()))
    );
    assert_eq!(events.primary_key(), ["kind", "user_id"]);
    assert!(events.row_key().is_empty(), "the primary key isn't unique");
    let skip = events
        .indexes
        .iter()
        .find(|i| i.name == "idx_user")
        .expect("skip index");
    assert_eq!(skip.columns, ["user_id"]);
    assert_eq!(
        skip.spec.as_deref(),
        Some("skip index minmax, granularity 4")
    );
    assert_eq!(prop(&events, "Engine").as_deref(), Some("MergeTree"));
    assert_eq!(
        prop(&events, "Sorting key").as_deref(),
        Some("kind, user_id, ts")
    );
    assert_eq!(
        prop(&events, "Primary key").as_deref(),
        Some("kind, user_id")
    );
    assert_eq!(
        prop(&events, "Partition key").as_deref(),
        Some("toYYYYMM(ts)")
    );
    assert_eq!(prop(&events, "Sampling key").as_deref(), Some("user_id"));
    assert!(
        prop(&events, "TTL").is_some_and(|t| t.starts_with("ts + ")),
        "{events:?}"
    );
    assert_eq!(
        prop(&events, "Settings").as_deref(),
        Some("index_granularity = 4096")
    );
    assert_eq!(
        prop(&events, "Comment").as_deref(),
        Some("Things users did")
    );
    assert_eq!(prop(&events, "Rows").as_deref(), Some("1000"));
    assert!(prop(&events, "Size on disk").is_some());
    assert!(
        prop(&events, "Uncompressed").is_some_and(|u| u.contains("compression ratio")),
        "{events:?}"
    );
    assert!(prop(&events, "Parts (active)").is_some_and(|p| p != "0"));
    assert!(prop(&events, "Partitions").is_some());
    assert_eq!(
        prop(&events, "Projection by_user").as_deref(),
        Some("SELECT * ORDER BY user_id")
    );
    assert!(prop(&events, "Codec of ts").is_some_and(|c| c.contains("ZSTD(3)")));

    let users = info(ObjectKind::Table, "users").await;
    assert_eq!(
        prop(&users, "Engine").as_deref(),
        Some("ReplacingMergeTree(version)")
    );
    assert_eq!(
        prop(&users, "Primary key"),
        None,
        "the same as the sorting key"
    );
    assert_eq!(prop(&users, "Settings"), None, "only the default");

    let recent = info(ObjectKind::View, "recent").await;
    assert!(prop(&recent, "Query").is_some_and(|q| q.starts_with("SELECT user_id FROM")));
    assert!(recent.indexes.is_empty());

    let daily = info(ObjectKind::MaterializedView, "daily").await;
    assert!(prop(&daily, "Query").is_some_and(|q| q.contains("GROUP BY day")));
    assert!(
        prop(&daily, "Target").is_some_and(|t| t.starts_with(".inner_id.")),
        "{daily:?}"
    );
    assert_eq!(
        prop(&daily, "Target engine").as_deref(),
        Some("SummingMergeTree ORDER BY day")
    );
    let to_totals = info(ObjectKind::MaterializedView, "to_totals").await;
    assert_eq!(
        prop(&to_totals, "Target"),
        Some(format!("{name}.totals")),
        "{to_totals:?}"
    );

    // Not loaded yet: what its definition says.
    let names = info(ObjectKind::Dictionary, "names").await;
    assert_eq!(prop(&names, "Status").as_deref(), Some("NOT_LOADED"));
    assert_eq!(
        prop(&names, "Layout").as_deref(),
        Some("HASHED()"),
        "{names:?}"
    );
    assert_eq!(prop(&names, "Source").as_deref(), Some("CLICKHOUSE"));
    assert_eq!(prop(&names, "Lifetime").as_deref(), Some("MIN 0 MAX 300"));
    // Loaded: what the server says of it.
    run(
        &conn,
        &format!("SYSTEM RELOAD DICTIONARY {name}.names"),
        None,
    )
    .await
    .expect("reload");
    let names = info(ObjectKind::Dictionary, "names").await;
    assert_eq!(prop(&names, "Layout").as_deref(), Some("Hashed"));
    assert!(prop(&names, "Source").is_some_and(|s| s.contains("users")));
    assert_eq!(prop(&names, "Lifetime").as_deref(), Some("0 to 300 s"));
    assert_eq!(prop(&names, "Elements").as_deref(), Some("2"));
    assert_eq!(prop(&names, "Key").as_deref(), Some("id"));
    assert_eq!(prop(&names, "Comment").as_deref(), Some("Names by id"));
    assert_eq!(names.primary_key(), ["id"]);

    // No foreign keys to look for.
    let incoming = tablecli_core::referencing(
        conn.as_ref(),
        tablecli_core::Dialect::ClickHouse,
        &dbp.child(ObjectKind::Table, "users"),
    )
    .await
    .expect("referencing");
    assert!(incoming.is_empty());

    run(&conn, &format!("DROP DATABASE {name}"), None)
        .await
        .expect("cleanup");
}

/// The page named `name` of `conn`'s dashboard.
async fn dashboard_page(conn: &Arc<dyn Connection>, name: &str) -> tablecli_core::dashboard::Page {
    conn.dashboard()
        .await
        .expect("pages")
        .expect("a dashboard")
        .pages
        .into_iter()
        .find(|p| p.name == name)
        .unwrap_or_else(|| panic!("no page {name}"))
}

/// The rows of a rows page, read as the dashboard reads them; the row
/// whose column `column` satisfies `pred`, if one does, waiting up to
/// `wait` for it.
async fn row_where(
    conn: &Arc<dyn Connection>,
    page: &tablecli_core::dashboard::Page,
    column: &str,
    pred: impl Fn(&Value) -> bool,
    wait: Duration,
) -> Option<(Vec<Column>, Vec<Value>)> {
    let sql = page.sql().expect("a query");
    let deadline = tokio::time::Instant::now() + wait;
    loop {
        let (_, cols, rows) = run(conn, sql, None).await.expect(sql);
        let i = cols.iter().position(|c| c.name == column).expect(column);
        if let Some(row) = rows.into_iter().find(|r| pred(&r[i])) {
            return Some((cols, row));
        }
        if tokio::time::Instant::now() >= deadline {
            return None;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// The value of `column` in `row`.
fn cell<'a>(cols: &[Column], row: &'a [Value], column: &str) -> &'a Value {
    &row[cols.iter().position(|c| c.name == column).expect(column)]
}

/// A long query shows on Queries with its progress, the dashboard's own
/// doesn't, and Kill stops it; a mutation that keeps failing shows on
/// Mutations with its reason and Kill removes it; a user who may read
/// only some system tables gets notes for the others.
#[tokio::test]
async fn dashboard_running_queries_mutations_and_a_limited_user() {
    use tablecli_core::dashboard::Content;
    let Some(db) = tablecli_testdb::clickhouse().await else {
        return;
    };
    let conn = connect_url(&db.url, false).await;
    // The dashboard's connection is one of its own.
    let dash = connect_url(&db.url, false).await;

    // A query of about a minute that knows how many rows it will read.
    let marker = format!("tablecli_dash_{}", std::process::id());
    let long = format!(
        "SELECT sleepEachRow(0.5), '{marker}'\nFROM numbers(120)\nSETTINGS max_block_size = 1"
    );
    let runner = {
        let conn = conn.clone();
        tokio::spawn(async move { run(&conn, &long, None).await.map(|_| ()) })
    };
    let queries = dashboard_page(&dash, "Queries").await;
    let (cols, row) = row_where(
        &dash,
        &queries,
        "full_query",
        |v| v.to_string().contains(&marker),
        Duration::from_secs(20),
    )
    .await
    .expect("the long query is listed");
    assert_eq!(cell(&cols, &row, "total_rows_approx").to_string(), "120");
    assert!(!matches!(cell(&cols, &row, "progress_pct"), Value::Null));
    // Its first line, and all of it.
    assert_eq!(
        cell(&cols, &row, "query").to_string(),
        format!("SELECT sleepEachRow(0.5), '{marker}'")
    );
    assert!(
        cell(&cols, &row, "full_query")
            .to_string()
            .ends_with("SETTINGS max_block_size = 1")
    );
    // Not the dashboard's own query.
    assert!(
        row_where(
            &dash,
            &queries,
            "full_query",
            |v| v.to_string().contains("FROM system.processes"),
            Duration::ZERO,
        )
        .await
        .is_none()
    );
    let Content::Rows(rows) = &queries.content else {
        panic!("rows");
    };
    let kill = rows.actions[0]
        .statement_for(tablecli_core::Dialect::ClickHouse, &cols, &row)
        .expect("statement");
    let (_, _, said) = run(&dash, &kill, None).await.expect(&kill);
    assert_eq!(said[0][0], Value::text("finished"), "{said:?}");
    let outcome = tokio::time::timeout(Duration::from_secs(20), runner)
        .await
        .expect("stopped")
        .expect("task");
    assert!(outcome.is_err(), "the long query was killed");

    // A mutation that fails on every part.
    let name = format!("tablecli_dash_{}", std::process::id());
    for sql in [
        format!("DROP DATABASE IF EXISTS {name}"),
        format!("CREATE DATABASE {name}"),
        format!("CREATE TABLE {name}.t (x UInt32, y UInt32) ENGINE = MergeTree ORDER BY x"),
        format!("INSERT INTO {name}.t SELECT number, number FROM numbers(1000)"),
        format!("ALTER TABLE {name}.t UPDATE y = y + throwIf(x >= 0) WHERE 1"),
    ] {
        run(&conn, &sql, None).await.expect(&sql);
    }
    let mutations = dashboard_page(&dash, "Mutations").await;
    let (cols, row) = row_where(
        &dash,
        &mutations,
        "latest_fail_reason",
        |v| v.to_string().contains("throwIf"),
        Duration::from_secs(30),
    )
    .await
    .expect("the failing mutation with its reason");
    assert_eq!(cell(&cols, &row, "database"), &Value::text(name.as_str()));
    let Content::Rows(rows) = &mutations.content else {
        panic!("rows");
    };
    let kill = rows.actions[0]
        .statement_for(tablecli_core::Dialect::ClickHouse, &cols, &row)
        .expect("statement");
    run(&dash, &kill, None).await.expect(&kill);
    assert!(
        row_where(
            &dash,
            &mutations,
            "database",
            |v| v.to_string() == name,
            Duration::ZERO,
        )
        .await
        .is_none(),
        "killed"
    );
    // The table shows among the tables and their parts.
    let tables = dashboard_page(&dash, "Tables").await;
    let (cols, row) = row_where(
        &dash,
        &tables,
        "database",
        |v| v.to_string() == name,
        Duration::ZERO,
    )
    .await
    .expect("the table");
    assert_eq!(cell(&cols, &row, "rows").to_string(), "1000");

    // A user who may read system.processes only: notes for the rest, with
    // the server's reason, and an overview that reads what it may.
    let user = format!("tablecli_limited_{}", std::process::id());
    for sql in [
        // The query log exists only after its first flush: then it is
        // refused, not missing.
        "SYSTEM FLUSH LOGS".to_owned(),
        format!("DROP USER IF EXISTS {user}"),
        format!("CREATE USER {user} IDENTIFIED WITH plaintext_password BY 'limited'"),
        format!("GRANT SELECT ON system.processes TO {user}"),
    ] {
        run(&conn, &sql, None).await.expect(&sql);
    }
    let mut u = tablecli_core::ServerUrl::parse(&db.url).expect("url");
    let url = format!(
        "clickhouse://{user}:limited@{}:{}/default",
        u.host.take().unwrap_or_default(),
        u.port.unwrap_or(8123)
    );
    let limited = connect_url(&url, false).await;
    let pages = limited
        .dashboard()
        .await
        .expect("pages")
        .expect("a dashboard");
    for p in &pages.pages {
        match (p.name.as_str(), &p.content) {
            ("Queries", Content::Rows(_))
            | ("Overview", Content::Figures(_))
            | ("Maintenance", Content::Actions(_)) => {}
            (_, Content::Note(note)) => {
                assert!(note.contains("ACCESS_DENIED"), "{}: {note}", p.name);
            }
            (name, other) => panic!("{name}: {other:?}"),
        }
        if let Some(sql) = p.sql() {
            run(&limited, sql, None)
                .await
                .unwrap_or_else(|e| panic!("{}: {e}", p.name));
        }
    }
    let overview = pages
        .pages
        .iter()
        .find(|p| p.name == "Overview")
        .expect("overview");
    assert!(
        overview.about.contains("system.metrics"),
        "{}",
        overview.about
    );

    for sql in [format!("DROP USER {user}"), format!("DROP DATABASE {name}")] {
        run(&conn, &sql, None).await.expect(&sql);
    }
}

/// On a node that replicates (the embedded ClickHouse Keeper, one
/// `ReplicatedMergeTree` table): the dashboard has Replication and Queue,
/// their queries run, Replication lists the table, and the Overview reads
/// the replica figures.
#[tokio::test]
async fn dashboard_replication_on_a_node_with_keeper() {
    use tablecli_core::dashboard::Content;
    let Some(db) = tablecli_testdb::clickhouse_with_keeper().await else {
        return;
    };
    let conn = connect_url(&db.url, false).await;
    let name = format!("tablecli_repl_{}", std::process::id());
    for sql in [
        format!("DROP DATABASE IF EXISTS {name} SYNC"),
        format!("CREATE DATABASE {name}"),
    ] {
        run(&conn, &sql, None).await.expect(&sql);
    }
    // Keeper answers a moment after the server does.
    let create = format!(
        "CREATE TABLE IF NOT EXISTS {name}.events (id UInt64, at DateTime) \
         ENGINE = ReplicatedMergeTree ORDER BY id"
    );
    tablecli_testdb::eventually(|| run(&conn, &create, None)).await;
    let insert = format!("INSERT INTO {name}.events SELECT number, now() FROM numbers(100)");
    run(&conn, &insert, None).await.expect(&insert);

    let dash = connect_url(&db.url, false).await;
    let pages = dash.dashboard().await.expect("pages").expect("a dashboard");
    let names: Vec<&str> = pages.pages.iter().map(|p| p.name.as_str()).collect();
    assert!(
        names.contains(&"Replication") && names.contains(&"Queue"),
        "{names:?}"
    );

    // Replication: the table, its replica and where it is in Keeper.
    let replication = dashboard_page(&dash, "Replication").await;
    let (cols, row) = row_where(
        &dash,
        &replication,
        "database",
        |v| v.to_string() == name,
        Duration::from_secs(10),
    )
    .await
    .expect("the replicated table is listed");
    for c in [
        "database",
        "table",
        "is_readonly",
        "is_session_expired",
        "delay_seconds",
        "queue_size",
        "mutations_in_queue",
        "keeper_exception",
        "replica_name",
        "keeper_path",
    ] {
        assert!(cols.iter().any(|x| x.name == c), "Replication: no {c}");
    }
    assert_eq!(cell(&cols, &row, "table"), &Value::text("events"));
    assert_eq!(cell(&cols, &row, "is_readonly").to_string(), "0");
    assert_eq!(cell(&cols, &row, "replica_name"), &Value::text("replica_1"));
    assert_eq!(
        cell(&cols, &row, "keeper_path"),
        &Value::text(format!("/clickhouse/tables/{name}/events").as_str())
    );
    assert!(matches!(cell(&cols, &row, "keeper_exception"), Value::Null));

    // Queue: its query runs; it may be empty (the replica is up to date).
    let queue = dashboard_page(&dash, "Queue").await;
    let sql = queue.sql().expect("a query");
    let (_, cols, _) = run(&dash, sql, None).await.expect(sql);
    for c in [
        "database",
        "table",
        "type",
        "create_time",
        "last_exception",
        "part",
    ] {
        assert!(cols.iter().any(|x| x.name == c), "Queue: no {c}");
    }
    assert!(
        cols.iter()
            .find(|x| x.name == "type")
            .is_some_and(|x| x.type_name == "String"),
        "{cols:?}"
    );

    // The Overview, with the replica figures, read (the server computes
    // them every second or so).
    let overview = dashboard_page(&dash, "Overview").await;
    let Content::Figures(figures) = &overview.content else {
        panic!("figures");
    };
    for c in ["replica_delay", "replica_queue"] {
        assert!(
            figures.figures.iter().any(|f| f.column == c),
            "Overview: no {c}"
        );
    }
    let sql = overview.sql().expect("a query");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    loop {
        let (_, cols, rows) = run(&dash, sql, None).await.expect(sql);
        let read = ["replica_delay", "replica_queue"]
            .iter()
            .all(|c| !matches!(cell(&cols, &rows[0], c), Value::Null));
        if read {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "replica figures not read: {cols:?} {rows:?}"
        );
        tokio::time::sleep(Duration::from_millis(500)).await;
    }

    let drop = format!("DROP DATABASE {name} SYNC");
    run(&conn, &drop, None).await.expect(&drop);
}
