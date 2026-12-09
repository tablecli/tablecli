//! The MongoDB plugin, driven through the plugin host exactly as tablecli
//! does, against a real server (MongoDB 7.0 in a container when Docker is
//! running, or `TABLECLI_TEST_MONGODB_URL`; skipped otherwise): connect,
//! the catalog, a `find` past the first batch with a row limit, cancel of
//! a slow operation, and what the adapter tells the host besides rows
//! (the transport, warnings). Needs the `mongodb-plugin` feature:
//! `cargo test -p tablecli --features mongodb-plugin --test mongodb_plugin`.

#![cfg(feature = "mongodb-plugin")]

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tablecli_core::{
    Adapter, Column, ConnectConfig, Connection, Encryption, Error, ExecSummary, Message,
    ObjectKind, ObjectPath, ResultEvent, RowSink, Value,
};
use tablecli_plugin::host::PluginAdapter;

fn plugin() -> &'static PluginAdapter {
    PluginAdapter::probe(Path::new(env!("CARGO_BIN_EXE_tablecli-mongodb")))
        .expect("plugin answers hello")
}

async fn connect(adapter: &dyn Adapter, url: &str) -> Result<Arc<dyn Connection>, Error> {
    let parsed = adapter.parse_target(url).expect("a MongoDB URL");
    let config = ConnectConfig::new(adapter.options(), parsed.values, parsed.secrets)?;
    adapter.connect(config).await
}

struct Ran {
    summary: ExecSummary,
    columns: Vec<Column>,
    rows: Vec<Vec<Value>>,
    messages: Vec<Message>,
}

async fn run(conn: &Arc<dyn Connection>, sql: &str, limit: Option<u64>) -> Result<Ran, Error> {
    let (sink, mut rx) = RowSink::channel(limit);
    let collector = tokio::spawn(async move {
        let (mut columns, mut rows, mut messages) = (Vec::new(), Vec::new(), Vec::new());
        while let Some(ev) = rx.recv().await {
            match ev {
                ResultEvent::Columns(c) => columns = c,
                ResultEvent::ColumnsAdded(c) => columns.extend(c),
                ResultEvent::Rows(r) => rows.extend(r.into_iter().map(Vec::from)),
                ResultEvent::Message(m) => messages.push(m),
            }
        }
        // Rows sent before a column was added lack it, as the grid reads.
        for row in &mut rows {
            row.resize(columns.len(), Value::Absent);
        }
        (columns, rows, messages)
    });
    let summary = conn.execute(sql, sink).await?;
    let (columns, rows, messages) = collector.await.expect("collector");
    Ok(Ran {
        summary,
        columns,
        rows,
        messages,
    })
}

async fn ok(conn: &Arc<dyn Connection>, sql: &str) -> Ran {
    run(conn, sql, None)
        .await
        .unwrap_or_else(|e| panic!("{sql}: {e}"))
}

fn cell<'a>(ran: &'a Ran, row: usize, column: &str) -> &'a Value {
    let i = ran
        .columns
        .iter()
        .position(|c| c.name == column)
        .unwrap_or_else(|| panic!("no column {column}"));
    // As shown (an exact value carries its Extended JSON too).
    ran.rows[row][i].plain()
}

/// How many operations carrying `comment` the server is running.
async fn operations_with(conn: &Arc<dyn Connection>, comment: &str) -> usize {
    let sql = format!(
        "{{aggregate: 1, $db: 'admin', pipeline: [{{$currentOp: {{}}}}, \
         {{$match: {{'command.comment': '{comment}'}}}}], cursor: {{}}}}"
    );
    ok(conn, &sql).await.rows.len()
}

#[test]
fn describes_itself_as_the_adapter_does() {
    let p = plugin();
    let ours = tablecli_mongodb::MongoAdapter;
    assert_eq!((p.info().id, p.info().name), ("mongodb", "MongoDB"));
    assert_eq!(p.info().dialect, ours.info().dialect);
    assert_eq!(p.info().url_schemes, ["mongodb", "mongodb+srv"]);
    assert!(p.info().capabilities.cancel);
    assert!(p.info().capabilities.ddl, "s shows the statements");
    assert!(!p.info().capabilities.diagram);
    assert_eq!(
        p.options().iter().map(|o| o.key).collect::<Vec<_>>(),
        ours.options().iter().map(|o| o.key).collect::<Vec<_>>()
    );
    let url = "mongodb://app:secret@db.example:27018/shop?replicaSet=rs0";
    let theirs = p.parse_target(url).expect("ours");
    assert_eq!(theirs.values, ours.parse_target(url).expect("ours").values);
    assert!(theirs.secrets.contains_key("password"));
    assert_eq!(p.describe(&theirs.values), ours.describe(&theirs.values));
    assert!(p.parse_target("postgres://x").is_none());
    // The statement that opens a collection comes from the dialect, whose
    // name crosses the protocol: the same on both sides.
    let path = ObjectPath::root()
        .child(ObjectKind::Database, "shop")
        .child(ObjectKind::Collection, "orders");
    assert_eq!(p.preview_sql(&path, 100), ours.preview_sql(&path, 100));
    assert!(p.preview_sql(&path, 100).is_some());
}

#[tokio::test(flavor = "multi_thread")]
async fn through_the_plugin() {
    let Some(server) = tablecli_testdb::mongodb("7.0").await else {
        return;
    };
    let started = Instant::now();
    let p = plugin();
    let conn = tablecli_testdb::eventually(|| connect(p, &server.url)).await;
    let db = "tablecli_plugin";
    let at = |sql: &str| sql.replacen('{', &format!("{{$db: '{db}', "), 1);

    // What the adapter learned when connecting crosses too: no TLS here.
    let transport = conn.transport().expect("the plugin says");
    assert_eq!(transport.encryption, Encryption::None);
    assert!(transport.fix.contains("tls=true"), "{}", transport.fix);

    ok(&conn, &at("{dropDatabase: 1}")).await;
    let docs: Vec<String> = (1..=300)
        .map(|i| {
            format!(
                "{{_id: {i}, n: NumberLong({i}), total: NumberDecimal('{i}.25'), \
                 at: ISODate('2026-12-08T10:00:00Z'), id: UUID('123e4567-e89b-12d3-a456-4266141740{:02}'), \
                 tags: ['a', {{k: {i}}}], ok: {}}}",
                i % 100,
                i % 2 == 0
            )
        })
        .collect();
    ok(
        &conn,
        &at(&format!(
            "{{insert: 'orders', documents: [{}]}}",
            docs.join(",")
        )),
    )
    .await;
    // A field the first batch doesn't have: the warning crosses.
    ok(
        &conn,
        &at("{insert: 'orders', documents: [{_id: 1000, late: true}]}"),
    )
    .await;

    // The catalog.
    let root = conn.children(&ObjectPath::root()).await.expect("databases");
    assert!(root.iter().any(|e| e.name == db), "{root:?}");
    let dbp = ObjectPath::root().child(ObjectKind::Database, db);
    let colls = conn.children(&dbp).await.expect("collections");
    let orders = colls
        .iter()
        .find(|e| e.name == "orders")
        .expect("orders listed");
    assert_eq!(orders.kind, ObjectKind::Collection);
    let indexes = conn
        .children(
            &dbp.child(ObjectKind::Collection, "orders")
                .child(ObjectKind::Folder, "Indexes"),
        )
        .await
        .expect("indexes");
    assert!(indexes.iter().any(|e| e.name == "_id_"), "{indexes:?}");
    // Its fields, from the sample, with their types.
    let under = conn
        .children(&dbp.child(ObjectKind::Collection, "orders"))
        .await
        .expect("under orders");
    let late = under.iter().find(|e| e.name == "late").expect("late");
    assert_eq!(
        (late.kind, late.detail.as_deref()),
        (ObjectKind::Column, Some("bool"))
    );
    assert_eq!(
        under
            .iter()
            .find(|e| e.name == "n")
            .and_then(|e| e.detail.as_deref()),
        Some("long")
    );

    // Every value type the adapter makes, the same through the plugin as
    // in process.
    let local = connect(&tablecli_mongodb::MongoAdapter, &server.url)
        .await
        .expect("in process");
    let one = at("{find: 'orders', filter: {_id: 7}}");
    let theirs = ok(&conn, &one).await;
    let ours = ok(&local, &one).await;
    assert_eq!(theirs.columns, ours.columns);
    assert_eq!(format!("{:?}", theirs.rows), format!("{:?}", ours.rows));
    assert_eq!(*cell(&theirs, 0, "total"), Value::Decimal("7.25".into()));
    assert!(matches!(cell(&theirs, 0, "id"), Value::Uuid(_)));
    // With its Extended JSON, for an export `mongoimport` reads back.
    let total = theirs.columns.iter().position(|c| c.name == "total");
    assert!(
        matches!(
            total.map(|i| &theirs.rows[0][i]),
            Some(Value::Exact(e)) if &*e.json == r#"{"$numberDecimal": "7.25"}"#
        ),
        "{:?}",
        theirs.rows[0]
    );

    // A find past the first batch (101), stopped by the row limit.
    let limited = run(&conn, &at("{find: 'orders', sort: {_id: 1}}"), Some(150))
        .await
        .expect("limited");
    assert_eq!(limited.rows.len(), 150);
    assert!(limited.summary.truncated);
    assert_eq!(*cell(&limited, 149, "_id"), Value::Int(150));
    // All of it: the field first seen in the last document crosses the
    // protocol as a column added late, absent from the documents before.
    let all = ok(&conn, &at("{find: 'orders', sort: {_id: 1}}")).await;
    assert_eq!(all.rows.len(), 301);
    assert_eq!(all.columns.last().map(|c| c.name.as_str()), Some("late"));
    assert_eq!(*cell(&all, 0, "late"), Value::Absent);
    assert_eq!(*cell(&all, 0, "total"), Value::Decimal("1.25".into()));
    assert_eq!(*cell(&all, 300, "late"), Value::Bool(true));
    assert_eq!(*cell(&all, 300, "total"), Value::Absent);
    assert!(all.messages.is_empty(), "{:?}", all.messages);

    // Cancel ends a slow operation on the server.
    let watcher = connect(p, &server.url).await.expect("a second connection");
    let slow =
        at("{find: 'orders', filter: {$where: 'sleep(100) || true'}, comment: 'plugin-slow'}");
    let canceller = conn.canceller().expect("cancel");
    let runner = conn.clone();
    let task = tokio::spawn(async move { run(&runner, &slow, None).await.map(|_| ()) });
    let deadline = Instant::now() + Duration::from_secs(20);
    while operations_with(&watcher, "plugin-slow").await == 0 {
        assert!(Instant::now() < deadline, "the slow find never ran");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let cancelled = Instant::now();
    canceller.cancel().await.expect("cancel");
    let result = tokio::time::timeout(Duration::from_secs(10), task)
        .await
        .expect("the statement ended")
        .expect("task");
    assert!(matches!(result, Err(Error::Cancelled)), "{result:?}");
    assert!(
        cancelled.elapsed() < Duration::from_secs(4),
        "{:?}",
        cancelled.elapsed()
    );
    assert_eq!(operations_with(&watcher, "plugin-slow").await, 0);
    eprintln!("the slow find ended {:?} after cancel", cancelled.elapsed());
    // The plugin's connection still works.
    ok(&conn, "{ping: 1}").await;

    // The shell's syntax, and its refusal of a method that writes.
    let shell = |s: &str| format!("db.getSiblingDB('{db}').{s}");
    let r = ok(
        &conn,
        &shell("orders.find({ok: true})\n  .sort({_id: -1})\n  .limit(2)"),
    )
    .await;
    assert_eq!(
        r.rows.iter().map(|r| r[0].clone()).collect::<Vec<_>>(),
        [Value::Int(300), Value::Int(298)]
    );
    let r = ok(&conn, &shell("orders.countDocuments({ok: true})")).await;
    assert_eq!(*cell(&r, 0, "count"), Value::Int(150));
    let Err(Error::Query(e)) = run(&conn, &shell("orders.insertOne({})"), None).await else {
        panic!("refused")
    };
    assert!(e.contains("reads only"), "{e}");

    // Browsing: the statements the dialect writes run through the plugin,
    // and the collection's indexes (the header's marks) are read with it.
    let path = ObjectPath::root()
        .child(ObjectKind::Database, db)
        .child(ObjectKind::Collection, "orders");
    let browser = tablecli_core::Dialect::MongoDb.browser();
    let paid = tablecli_core::Condition::Compare {
        field: tablecli_core::Field {
            kind: tablecli_core::Kind::Bool,
            ..tablecli_core::Field::new("ok")
        },
        op: tablecli_core::Op::Eq,
        value: "true".into(),
    };
    let view = tablecli_core::View {
        filter: Some(&paid),
        sort: Some(("n", true)),
        ..tablecli_core::View::new(&path, 100)
    };
    let select = browser.select(&view).expect("a statement");
    assert_eq!(
        select,
        format!("db.getSiblingDB(\"{db}\").orders.find({{ok: true}}).sort({{n: -1}}).limit(101)")
    );
    let r = ok(&conn, &select).await;
    assert_eq!(r.rows.len(), 101);
    assert_eq!(*cell(&r, 0, "_id"), Value::Int(300));
    let count = browser.count(&view).expect("a count");
    let r = ok(&conn, &count).await;
    assert_eq!(*cell(&r, 0, "count"), Value::Int(150));
    let estimate = browser.quick_count(&view).expect("an estimate");
    let r = ok(&conn, &estimate.statement).await;
    assert_eq!(*cell(&r, 0, "count"), Value::Int(301));
    ok(
        &conn,
        &at("{createIndexes: 'orders', indexes: [{key: {ok: 1, n: -1}, name: 'ok_n'}]}"),
    )
    .await;
    let info = tablecli_core::table_info(conn.as_ref(), tablecli_core::Dialect::MongoDb, &path)
        .await
        .expect("indexes")
        .expect("a collection's");
    assert_eq!(info.primary_key(), ["_id"]);
    let ok_n = info
        .indexes
        .iter()
        .find(|i| i.name == "ok_n")
        .expect("ok_n");
    assert_eq!(ok_n.columns, ["ok", "n"]);
    // The rest of the structure crosses too, the same as in process: the
    // fields of all 301 documents (fewer than a sample), index sizes and
    // uses.
    let sample = info.sample.clone().expect("a sample");
    assert_eq!((sample.documents, sample.estimate), (301, Some(301)));
    let late = sample.fields.iter().find(|f| f.name() == "late");
    assert_eq!(late.map(|f| f.documents), Some(1));
    assert!(sample.fields.iter().any(|f| f.name() == "tags.k"));
    assert!(
        info.indexes
            .iter()
            .all(|i| i.size.is_some() && i.uses.is_some() && i.spec.is_some()),
        "{:?}",
        info.indexes
    );
    let ours = tablecli_core::table_info(local.as_ref(), tablecli_core::Dialect::MongoDb, &path)
        .await
        .expect("in process")
        .expect("a collection's");
    assert_eq!(ours.sample, info.sample);
    // `s`: the statements that would create it again, the same.
    let theirs = conn.ddl(&path).await.expect("ddl").expect("statements");
    assert_eq!(Some(theirs.clone()), local.ddl(&path).await.expect("ddl"));
    assert!(
        theirs.contains(".createIndex({ok: 1, n: -1}, {name: \"ok_n\"})"),
        "{theirs}"
    );
    assert_eq!(
        ours.indexes.iter().map(|i| &i.spec).collect::<Vec<_>>(),
        info.indexes.iter().map(|i| &i.spec).collect::<Vec<_>>()
    );

    // A plan: the explain reply crosses as one row, which makes the same
    // document as in process (the app reads its tree from that); run, it
    // carries the figures.
    for analyze in [false, true] {
        let explain =
            tablecli_core::mongo::explain_statement(&select, analyze).expect("an explain");
        let document = |conn: Arc<dyn Connection>| {
            let explain = explain.clone();
            async move {
                let (names, rows) =
                    tablecli_core::collect_columns_and_rows(conn.as_ref(), &explain)
                        .await
                        .unwrap_or_else(|e| panic!("{explain}: {e}"));
                assert_eq!(rows.len(), 1, "{explain}");
                tablecli_core::row_document(&names, &rows[0])
            }
        };
        let theirs = document(conn.clone()).await;
        assert!(theirs.contains("\"winningPlan\": {"), "{theirs}");
        assert_eq!(
            analyze,
            theirs.contains("\"executionStats\": {"),
            "{theirs}"
        );
        if !analyze {
            assert_eq!(theirs, document(local.clone()).await);
        }
    }

    // Errors cross with their place.
    let Err(Error::Query(e)) = run(&conn, "{find: 'orders', filter: {a: }}", None).await else {
        panic!("a parse error")
    };
    assert!(e.starts_with("line 1, column 30"), "{e}");

    ok(&conn, &at("{dropDatabase: 1}")).await;
    eprintln!("through the plugin: {:?}", started.elapsed());
}
