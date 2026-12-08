//! Integration tests against real MongoDB servers: 6.0 and 7.0 standalone
//! and 8.0 as a replica set of one member, all with authentication, in
//! containers when Docker is running, or `TABLECLI_TEST_MONGODB_URL` /
//! `TABLECLI_TEST_MONGODB_REPLICA_SET_URL`; skipped otherwise. See
//! `tablecli-testdb`. Each server runs the same scenario, in a database
//! of its own.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tablecli_core::{
    Adapter, Column, ConnectConfig, Connection, Error, ExecSummary, Message, ObjectKind,
    ObjectPath, OptionValues, ResultEvent, RowSink, Value,
};
use tablecli_mongodb::MongoAdapter;

/// Documents in the test collection: more than a first batch (101).
const ORDERS: i64 = 300;

async fn connect_with(url: &str, extra: &[(&str, &str)]) -> Result<Arc<dyn Connection>, Error> {
    let parsed = MongoAdapter.parse_target(url).expect("a MongoDB URL");
    let mut values: OptionValues = parsed.values;
    for (k, v) in extra {
        values.insert((*k).to_owned(), (*v).to_owned());
    }
    let secrets: BTreeMap<_, _> = parsed.secrets;
    let config = ConnectConfig::new(MongoAdapter.options(), values, secrets)?;
    MongoAdapter.connect(config).await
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
                ResultEvent::Rows(r) => rows.extend(r.into_iter().map(Vec::from)),
                ResultEvent::Message(m) => messages.push(m),
            }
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

fn names(columns: &[Column]) -> Vec<&str> {
    columns.iter().map(|c| c.name.as_str()).collect()
}

fn cell<'a>(ran: &'a Ran, row: usize, column: &str) -> &'a Value {
    let i = ran
        .columns
        .iter()
        .position(|c| c.name == column)
        .unwrap_or_else(|| panic!("no column {column} in {:?}", names(&ran.columns)));
    &ran.rows[row][i]
}

fn int(v: &Value) -> i64 {
    match v {
        Value::Int(i) => *i,
        Value::Float(f) => *f as i64,
        other => panic!("not a number: {other:?}"),
    }
}

/// The operations whose command carries `comment`, as the server lists
/// them.
async fn operations_with(conn: &Arc<dyn Connection>, comment: &str) -> usize {
    let sql = format!(
        "{{aggregate: 1, $db: 'admin', pipeline: [{{$currentOp: {{}}}}, \
         {{$match: {{'command.comment': '{comment}'}}}}], cursor: {{}}}}"
    );
    ok(conn, &sql).await.rows.len()
}

async fn scenario(url: &str, tag: &str) {
    let started = Instant::now();
    let conn = tablecli_testdb::eventually(|| connect_with(url, &[])).await;
    let db = format!("tablecli_test_{tag}");
    let at = |sql: &str| sql.replacen('{', &format!("{{$db: '{db}', "), 1);

    // The data: orders past a first batch, a view, a time-series
    // collection, an index, and the profiler on (system.profile).
    ok(&conn, &at("{dropDatabase: 1}")).await;
    let docs: Vec<String> = (1..=ORDERS)
        .map(|i| {
            let status = if i % 3 == 0 { "open" } else { "closed" };
            format!(
                "{{_id: {i}, status: '{status}', total: NumberDecimal('{i}.50'), \
                 at: ISODate('2026-12-0{}T10:00:00Z'), tags: ['a', {{n: {i}}}]}}",
                i % 9 + 1
            )
        })
        .collect();
    let inserted = ok(
        &conn,
        &at(&format!(
            "{{insert: 'orders', documents: [{}]}}",
            docs.join(",")
        )),
    )
    .await;
    assert_eq!(int(cell(&inserted, 0, "n")), ORDERS);
    // A document with a field the first batch doesn't have.
    ok(
        &conn,
        &at("{insert: 'orders', documents: [{_id: 1000, status: 'late', extra: true}]}"),
    )
    .await;
    ok(
        &conn,
        &at("{createIndexes: 'orders', indexes: [{key: {status: 1, at: -1}, name: 'status_at', unique: false}]}"),
    )
    .await;
    ok(
        &conn,
        &at("{create: 'open_orders', viewOn: 'orders', pipeline: [{$match: {status: 'open'}}]}"),
    )
    .await;
    ok(
        &conn,
        &at("{create: 'events', timeseries: {timeField: 'at', metaField: 'm'}}"),
    )
    .await;
    ok(&conn, &at("{profile: 2}")).await;

    // The catalog.
    let root = conn.children(&ObjectPath::root()).await.expect("databases");
    assert!(
        root.iter()
            .any(|e| e.name == db && e.kind == ObjectKind::Database),
        "{root:?}"
    );
    let dbp = ObjectPath::root().child(ObjectKind::Database, &db);
    let colls = conn.children(&dbp).await.expect("collections");
    let find = |n: &str| colls.iter().find(|e| e.name == n);
    let orders = find("orders").expect("orders");
    assert_eq!(orders.kind, ObjectKind::Collection);
    let view = find("open_orders").expect("the view");
    assert_eq!(view.kind, ObjectKind::View);
    let events = find("events").expect("the time-series collection");
    assert_eq!(events.kind, ObjectKind::Collection);
    assert_eq!(events.detail.as_deref(), Some("time series"));
    let listed = ok(&conn, &at("{listCollections: 1, nameOnly: true}")).await;
    assert!(
        listed
            .rows
            .iter()
            .any(|r| r.iter().any(|v| v.to_string() == "system.profile")),
        "the server has system collections"
    );
    assert!(
        !colls.iter().any(|e| e.name.starts_with("system.")),
        "{colls:?}"
    );
    let ordp = dbp.child(ObjectKind::Collection, "orders");
    let under = conn.children(&ordp).await.expect("under orders");
    assert_eq!(names_of(&under), ["Indexes"]);
    let indexes = conn
        .children(&ordp.child(ObjectKind::Folder, "Indexes"))
        .await
        .expect("indexes");
    let status = indexes
        .iter()
        .find(|e| e.name == "status_at")
        .expect("the index");
    assert_eq!(status.detail.as_deref(), Some("status: 1, at: -1"));
    assert!(indexes.iter().any(|e| e.name == "_id_"));

    // find, past the first batch, with every row and the types kept.
    let all = ok(
        &conn,
        &at("{find: 'orders', filter: {_id: {$lt: 1000}}, sort: {_id: 1}}"),
    )
    .await;
    assert_eq!(all.rows.len() as i64, ORDERS);
    assert_eq!(
        names(&all.columns),
        ["_id", "status", "total", "at", "tags"]
    );
    assert_eq!(all.columns[2].type_name, "decimal");
    assert_eq!(*cell(&all, 0, "_id"), Value::Int(1));
    assert_eq!(*cell(&all, 0, "total"), Value::Decimal("1.50".into()));
    assert_eq!(
        *cell(&all, 0, "at"),
        Value::TimestampTz("2026-12-02 10:00:00+00".into())
    );
    assert_eq!(
        *cell(&all, 0, "tags"),
        Value::Json(r#"["a", {"n": 1}]"#.into())
    );
    assert!(!all.summary.truncated);

    // A field first seen after the first batch is said, not lost silently.
    let late = ok(&conn, &at("{find: 'orders', sort: {_id: 1}}")).await;
    assert_eq!(late.rows.len() as i64, ORDERS + 1);
    assert!(
        late.messages.iter().any(|m| m.text.contains("extra")),
        "{:?}",
        late.messages
    );

    // aggregate, past the first batch.
    let agg = ok(
        &conn,
        &at("{aggregate: 'orders', pipeline: [{$match: {_id: {$lt: 1000}}}, {$sort: {_id: -1}}, {$project: {total: 1}}], cursor: {batchSize: 50}}"),
    )
    .await;
    assert_eq!(agg.rows.len() as i64, ORDERS);
    assert_eq!(*cell(&agg, 0, "_id"), Value::Int(ORDERS));
    // On the database (`aggregate: 1`), and on the view.
    let docs1 = ok(
        &conn,
        &at("{aggregate: 1, pipeline: [{$documents: [{a: 1}, {a: 2}]}], cursor: {}}"),
    )
    .await;
    assert_eq!(docs1.rows.len(), 2);
    let open = ok(&conn, &at("{find: 'open_orders'}")).await;
    assert_eq!(open.rows.len() as i64, ORDERS / 3);

    // A command's reply is one row.
    let count = ok(&conn, &at("{count: 'orders', query: {status: 'open'}}")).await;
    assert_eq!(count.rows.len(), 1);
    assert_eq!(int(cell(&count, 0, "n")), ORDERS / 3);

    // The row limit: no more is read than the limit and one more, and the
    // cursor is closed. The profiler (on above) shows what the server did.
    let limited = run(
        &conn,
        &at("{find: 'orders', sort: {_id: 1}, batchSize: 10, comment: 'limit-test'}"),
        Some(25),
    )
    .await
    .expect("limited find");
    assert_eq!(limited.rows.len(), 25);
    assert!(limited.summary.truncated);
    let profile = ok(
        &conn,
        &at("{find: 'system.profile', filter: {$or: [{'command.comment': 'limit-test'}, {'originatingCommand.comment': 'limit-test'}]}, sort: {ts: 1}}"),
    )
    .await;
    let mut returned = 0;
    let mut killed = false;
    let mut cursor_id = None;
    for i in 0..profile.rows.len() {
        let command = cell(&profile, i, "command").to_string();
        if command.contains("\"killCursors\"") {
            killed = true;
            continue;
        }
        if command.contains("\"find\"") {
            cursor_id = Some(cell(&profile, i, "cursorid").to_string());
        }
        returned += int(cell(&profile, i, "nreturned"));
    }
    assert!(killed, "the cursor was closed: {:?}", profile.rows);
    assert_eq!(
        returned, 26,
        "the limit and one more were read, not the rest"
    );
    // The server has forgotten the cursor: it was closed.
    let cursor_id = cursor_id.expect("the find was profiled");
    let gone = ok(
        &conn,
        &at(&format!(
            "{{killCursors: 'orders', cursors: [NumberLong('{cursor_id}')]}}"
        )),
    )
    .await;
    assert_eq!(
        *cell(&gone, 0, "cursorsNotFound"),
        Value::Json(format!(r#"[{{"$numberLong": "{cursor_id}"}}]"#).into())
    );
    ok(&conn, &at("{profile: 0}")).await;

    // Cancel ends the operation on the server, for find and aggregate.
    let slow_find =
        at("{find: 'orders', filter: {$where: 'sleep(100) || true'}, comment: 'slow-find'}");
    let slow_aggregate = at(
        "{aggregate: 'orders', pipeline: [{$match: {$expr: {$function: {body: 'function() { sleep(100); return true; }', args: [], lang: 'js'}}}}], cursor: {}, comment: 'slow-aggregate'}",
    );
    // A second connection watches, as the app's own statements don't run
    // beside the user's on one connection.
    let watcher = connect_with(url, &[]).await.expect("a second connection");
    for (sql, comment) in [(slow_find, "slow-find"), (slow_aggregate, "slow-aggregate")] {
        let canceller = conn.canceller().expect("cancel");
        let runner = conn.clone();
        let task = tokio::spawn(async move { run(&runner, &sql, None).await.map(|_| ()) });
        // Until the server runs it.
        let deadline = Instant::now() + Duration::from_secs(20);
        while operations_with(&watcher, comment).await == 0 {
            assert!(Instant::now() < deadline, "{comment} never ran");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let cancelled = Instant::now();
        canceller.cancel().await.expect("cancel");
        let result = tokio::time::timeout(Duration::from_secs(10), task)
            .await
            .expect("the statement ended")
            .expect("task");
        assert!(
            matches!(result, Err(Error::Cancelled)),
            "{comment}: {result:?}"
        );
        // Sooner than the adapter would stop waiting by itself (5 s), and
        // long before the 10 s the first batch would take: the server
        // ended it.
        assert!(
            cancelled.elapsed() < Duration::from_secs(4),
            "{comment}: {:?}",
            cancelled.elapsed()
        );
        eprintln!(
            "{tag}: {comment} ended {:?} after cancel",
            cancelled.elapsed()
        );
        assert_eq!(
            operations_with(&watcher, comment).await,
            0,
            "{comment} ended on the server"
        );
    }
    // The connection still works.
    ok(&conn, "{ping: 1}").await;

    // A statement that isn't a document, said where.
    let Err(Error::Query(e)) = run(&conn, "{find: 'orders', filter: {a: }}", None).await else {
        panic!("a parse error")
    };
    assert!(e.starts_with("line 1, column 30"), "{e}");
    let Err(Error::Query(e)) = run(&conn, &at("{noSuchCommand: 1}"), None).await else {
        panic!("a server error")
    };
    assert!(e.contains("CommandNotFound"), "{e}");

    // A read-only connection refuses what writes.
    let ro = connect_with(url, &[(tablecli_core::READ_ONLY_OPTION, "true")])
        .await
        .expect("read-only");
    let refused = run(&ro, &at("{insert: 'orders', documents: [{}]}"), None).await;
    assert!(
        matches!(&refused, Err(Error::Query(m)) if m.contains("read-only")),
        "{:?}",
        refused.map(|_| ())
    );
    ok(&ro, &at("{find: 'orders', limit: 1}")).await;

    // A wrong password: a readable error, without the password.
    let wrong = url.replacen(":tablecli@", ":not-the-password@", 1);
    assert_ne!(wrong, url, "the URL has the test password");
    let err = connect_with(&wrong, &[])
        .await
        .map(|_| ())
        .expect_err("refused");
    let text = err.to_string();
    assert!(text.contains("Authentication failed"), "{text}");
    assert!(!text.contains("not-the-password"), "{text}");
    eprintln!("{tag}: {text}");

    ok(&conn, &at("{dropDatabase: 1}")).await;
    eprintln!("{tag}: scenario took {:?}", started.elapsed());
}

fn names_of(entries: &[tablecli_core::CatalogEntry]) -> Vec<&str> {
    entries.iter().map(|e| e.name.as_str()).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn mongodb_6() {
    let Some(server) = tablecli_testdb::mongodb("6.0").await else {
        return;
    };
    scenario(&server.url, "v6").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn mongodb_7() {
    let Some(server) = tablecli_testdb::mongodb("7.0").await else {
        return;
    };
    scenario(&server.url, "v7").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn mongodb_8_replica_set() {
    let Some(server) = tablecli_testdb::mongodb_replica_set("8.0").await else {
        return;
    };
    assert!(
        server.url.contains("replicaSet=rs0")
            || std::env::var("TABLECLI_TEST_MONGODB_REPLICA_SET_URL").is_ok()
    );
    scenario(&server.url, "v8rs").await;
    // Connected as a set: the driver found the member from the server's
    // own list, and it is the primary.
    let conn = connect_with(&server.url, &[]).await.expect("connect");
    let hello = ok(&conn, "{hello: 1}").await;
    assert_eq!(*cell(&hello, 0, "setName"), Value::Text("rs0".into()));
    assert_eq!(*cell(&hello, 0, "isWritablePrimary"), Value::Bool(true));
}

#[tokio::test]
async fn unreachable_host_is_a_readable_error() {
    let started = Instant::now();
    let err = connect_with(
        "mongodb://someone:secret-word@127.0.0.1:1/?serverSelectionTimeoutMS=1500",
        &[],
    )
    .await
    .map(|_| ())
    .expect_err("nothing listens on port 1");
    let text = err.to_string();
    assert!(text.contains("no server answered at 127.0.0.1:1"), "{text}");
    // The reason when the driver has one in time (a refusal is known at
    // once on Linux and macOS, later than this wait on Windows), else
    // how long was waited; never the driver's topology.
    assert!(
        text.to_lowercase().contains("refused") || text.contains("within 1.5 s"),
        "{text}"
    );
    assert!(!text.contains("Topology"), "{text}");
    assert!(!text.contains("secret-word"), "{text}");
    assert!(started.elapsed() < Duration::from_secs(10));
    eprintln!("{text}");
}
