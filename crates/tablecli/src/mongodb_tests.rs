//! MongoDB statements through the app, against a real server (MongoDB
//! 7.0 in a container, or `TABLECLI_TEST_MONGODB_URL`; skipped without
//! either): keys pressed in the editor, and what ran. The statement under
//! the cursor among several, a statement over several lines, `use`,
//! read-only mode, the confirmation on a production connection, documents
//! that differ, a collection browsed as a table (filter, sort, count), its
//! structure, plans, completion and the words on screen. They run in the
//! default build (the `mongodb-plugin` feature compiles the adapter for
//! the plugin binary, and the tests use it in the process, as the DuckDB
//! tests do) and with `--features mongodb`:
//! `cargo test -p tablecli --bin tablecli mongodb_tests`.

#![cfg(any(feature = "mongodb", feature = "mongodb-plugin"))]

use std::sync::Arc;
use std::time::{Duration, Instant};

use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use tablecli_core::{Adapter, ConnectConfig, Connection, RowSink};
use tokio::sync::mpsc::UnboundedReceiver;

use crate::app::{App, Focus, Msg, Outcome, Overlay};

/// The MongoDB adapter, in this process whether it is built in or not.
fn mongodb() -> &'static dyn Adapter {
    static MONGODB: tablecli_mongodb::MongoAdapter = tablecli_mongodb::MongoAdapter;
    &MONGODB
}

/// How long any one wait may take before the test fails.
const WAIT: Duration = Duration::from_secs(30);

async fn until(
    app: &mut App,
    rx: &mut UnboundedReceiver<Msg>,
    what: &str,
    done: impl Fn(&App) -> bool,
) {
    let deadline = Instant::now() + WAIT;
    while !done(app) {
        let left = deadline.saturating_duration_since(Instant::now());
        match tokio::time::timeout(left, rx.recv()).await {
            Ok(Some(msg)) => app.on_msg(msg),
            Ok(None) => panic!("message channel closed waiting for {what}"),
            Err(_) => panic!("timed out waiting for {what}; status: {:?}", app.status),
        }
    }
}

async fn idle(app: &mut App, rx: &mut UnboundedReceiver<Msg>) {
    until(app, rx, "the run to finish", |a| {
        a.tabs[a.tab].running.is_none()
    })
    .await;
}

fn key(app: &mut App, code: KeyCode) {
    app.on_event(Event::Key(KeyEvent::new(code, KeyModifiers::NONE)));
}

/// Puts `text` in the editor, the cursor on line `line` (from 0), column
/// 0, then presses F5: the statement under the cursor runs.
async fn run_at(app: &mut App, rx: &mut UnboundedReceiver<Msg>, text: &str, line: usize) {
    app.set_focus(Focus::Editor);
    app.tabs[app.tab].editor.set_text(text);
    app.tabs[app.tab].editor.jump_to(line, 0);
    key(app, KeyCode::F(5));
    idle(app, rx).await;
}

/// The grid's first column, as text.
fn first_column(app: &App) -> Vec<String> {
    app.tabs[app.tab]
        .results()
        .shown_rows()
        .iter()
        .map(|r| r.first().map(ToString::to_string).unwrap_or_default())
        .collect()
}

fn error(app: &App) -> String {
    match &app.status {
        Some(Outcome::Error(e)) => e.clone(),
        _ => String::new(),
    }
}

/// The message in the results pane (a statement's outcome, an error), or
/// "".
fn pane_message(app: &App) -> String {
    app.tabs[app.tab]
        .view
        .message()
        .map(|m| m.text.clone())
        .unwrap_or_default()
}

fn confirm_text(app: &App) -> Option<String> {
    match &app.overlay {
        Some(Overlay::Confirm { message, .. }) => Some(message.clone()),
        _ => None,
    }
}

/// Runs `sql` on a connection of the test's own.
async fn exec(conn: &dyn Connection, sql: &str) {
    let (sink, mut rx) = RowSink::channel(None);
    let drain = tokio::spawn(async move { while rx.recv().await.is_some() {} });
    conn.execute(sql, sink).await.expect(sql);
    let _ = drain.await;
}

/// A server with the database `db` holding `orders` (`_id` 1 to 5, `n`
/// the same) and `customers` (`_id` 1 and 2); its URL.
async fn server(db: &str) -> Option<tablecli_testdb::TestDb> {
    let server = tablecli_testdb::mongodb("7.0").await?;
    let adapter = mongodb();
    let parsed = adapter.parse_target(&server.url).expect("a URL");
    let conn = tablecli_testdb::eventually(|| {
        let config = ConnectConfig::new(
            adapter.options(),
            parsed.values.clone(),
            parsed.secrets.clone(),
        );
        async move { adapter.connect(config?).await }
    })
    .await;
    exec(&*conn, &format!("{{dropDatabase: 1, $db: '{db}'}}")).await;
    exec(
        &*conn,
        &format!(
            "{{insert: 'orders', $db: '{db}', documents: [{{_id: 1, n: 1}}, {{_id: 2, n: 2}}, \
             {{_id: 3, n: 3}}, {{_id: 4, n: 4}}, {{_id: 5, n: 5}}]}}"
        ),
    )
    .await;
    exec(
        &*conn,
        &format!("{{insert: 'customers', $db: '{db}', documents: [{{_id: 'a'}}, {{_id: 'b'}}]}}"),
    )
    .await;
    Some(server)
}

/// An app connected to `url` given on the command line, with the extra
/// option values `extra` (the environment, read-only).
async fn app_on(url: &str, extra: &[(&str, &str)]) -> (App, UnboundedReceiver<Msg>) {
    app_with_limit(url, extra, None).await
}

/// [`app_on`] with the row limit `limit`.
async fn app_with_limit(
    url: &str,
    extra: &[(&str, &str)],
    limit: Option<u64>,
) -> (App, UnboundedReceiver<Msg>) {
    let adapter = mongodb();
    let mut parsed = adapter.parse_target(url).expect("a URL");
    for (k, v) in extra {
        parsed.values.insert((*k).to_owned(), (*v).to_owned());
    }
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let mut app = App::new(
        tx,
        limit,
        None,
        Arc::new(tablecli_store::MemoryStore::default()),
    );
    app.init_connections(Some(crate::connections::StartTarget::Adhoc(
        adapter, parsed,
    )));
    until(&mut app, &mut rx, "the connection", |a| {
        a.active
            .and_then(|s| a.sessions.get(s))
            .is_some_and(|s| s.conn.is_some())
    })
    .await;
    app.dismiss_overlays();
    (app, rx)
}

/// The statement under the cursor among several (on one line with `;`,
/// on lines of their own, one over several lines with a comment holding a
/// quote), and `use`, seen by a second tab.
#[tokio::test(flavor = "multi_thread")]
async fn statements_under_the_cursor_and_use() {
    let db = "tablecli_app_editor";
    let Some(server) = server(db).await else {
        return;
    };
    let (mut app, mut rx) = app_on(&server.url, &[]).await;
    let text = format!(
        "use {db}\n\
         db.orders.find({{_id: 1}}); db.customers.find()\n\
         // it's the newest first\n\
         db.orders.find({{\n  n: {{$gte: 3}},\n}})\n  .sort({{n: -1}})\n  .limit(2)\n\
         db.orders.countDocuments({{}})"
    );
    // The first line: `use`, which says so.
    run_at(&mut app, &mut rx, &text, 0).await;
    let said = pane_message(&app);
    assert!(
        said.contains("OK") && said.contains(&format!("switched to db {db}")),
        "{said}"
    );
    // Line 1 holds two statements: the cursor at its start runs the first.
    run_at(&mut app, &mut rx, &text, 1).await;
    assert_eq!(first_column(&app), ["1"], "the database used: {db}");
    app.tabs[app.tab].editor.jump_to(1, 30);
    key(&mut app, KeyCode::F(5));
    idle(&mut app, &mut rx).await;
    assert_eq!(first_column(&app), ["a", "b"]);
    // Anywhere in the statement over lines 3 to 7 runs all of it.
    for line in [3, 5, 7] {
        run_at(&mut app, &mut rx, &text, line).await;
        assert_eq!(first_column(&app), ["5", "4"], "cursor on line {line}");
    }
    run_at(&mut app, &mut rx, &text, 8).await;
    assert_eq!(first_column(&app), ["5"]);
    // The comment's quote didn't hide the line breaks: F6 runs all six
    // statements.
    app.set_focus(Focus::Editor);
    key(&mut app, KeyCode::F(6));
    idle(&mut app, &mut rx).await;
    assert_eq!(error(&app), "");
    assert_eq!(first_column(&app), ["5"], "the last statement's rows");

    // A second tab on the same connection runs in the database used.
    app.new_tab(None);
    run_at(&mut app, &mut rx, "db.customers.countDocuments({})", 0).await;
    assert_eq!(first_column(&app), ["2"]);
    // An error names its line and column in the statement.
    run_at(&mut app, &mut rx, "db.orders.find({\n  n: x\n})", 0).await;
    let e = pane_message(&app);
    assert!(
        e.contains("line 2, column 6") && e.contains("mongosh"),
        "{e}"
    );
}

/// Read-only mode lets a `find` through and refuses a command that
/// writes, before it reaches the server.
#[tokio::test(flavor = "multi_thread")]
async fn read_only_mode() {
    let db = "tablecli_app_read_only";
    let Some(server) = server(db).await else {
        return;
    };
    let (mut app, mut rx) = app_on(&server.url, &[]).await;
    app.read_only = true;
    run_at(&mut app, &mut rx, &format!("use {db}"), 0).await;
    assert_eq!(error(&app), "");
    run_at(
        &mut app,
        &mut rx,
        "db.orders.find().sort({_id: 1}).limit(2)",
        0,
    )
    .await;
    assert_eq!(first_column(&app), ["1", "2"]);
    run_at(
        &mut app,
        &mut rx,
        "{count: 'orders'}\ndb.runCommand({insert: 'orders', documents: [{_id: 9}]})",
        1,
    )
    .await;
    let e = error(&app);
    assert!(
        e.starts_with("Not run: read-only connection: `insert`"),
        "{e}"
    );
    for write in ["db.orders.aggregate([{$out: 'copy'}])", "{drop: 'orders'}"] {
        run_at(&mut app, &mut rx, write, 0).await;
        assert!(
            error(&app).starts_with("Not run: read-only"),
            "{write}: {}",
            error(&app)
        );
    }
    // A method that writes isn't run on any connection in this version:
    // that is said first.
    run_at(&mut app, &mut rx, "db.orders.insertOne({_id: 9})", 0).await;
    assert!(
        error(&app).starts_with("Not run: this version of tablecli reads MongoDB only"),
        "{}",
        error(&app)
    );
    run_at(&mut app, &mut rx, "db.orders.countDocuments({})", 0).await;
    assert_eq!(first_column(&app), ["5"], "nothing was written");
}

/// A production connection asks before a command that writes, not
/// before a read; declined, nothing runs; confirmed, it does.
#[tokio::test(flavor = "multi_thread")]
async fn production_confirms_writes_only() {
    let db = "tablecli_app_production";
    let Some(server) = server(db).await else {
        return;
    };
    let (mut app, mut rx) = app_on(&server.url, &[("environment", "prod"), ("database", db)]).await;
    run_at(&mut app, &mut rx, "db.orders.find({_id: {$lt: 3}})", 0).await;
    assert!(confirm_text(&app).is_none(), "no question for a read");
    assert_eq!(first_column(&app), ["1", "2"]);
    for read in [
        "db.orders.aggregate([{$group: {_id: null, n: {$sum: 1}}}])",
        "show collections",
        "{dbStats: 1}",
    ] {
        run_at(&mut app, &mut rx, read, 0).await;
        assert!(confirm_text(&app).is_none(), "{read}");
    }

    let write = "db.runCommand({insert: 'orders', documents: [{_id: 6, n: 6}]})";
    app.set_focus(Focus::Editor);
    app.tabs[app.tab].editor.set_text(write);
    key(&mut app, KeyCode::F(5));
    let question = confirm_text(&app).expect("asks before the write");
    assert!(
        question.contains("writes: db.runCommand({insert"),
        "{question}"
    );
    key(&mut app, KeyCode::Esc);
    assert!(app.overlay.is_none());
    idle(&mut app, &mut rx).await;
    run_at(&mut app, &mut rx, "db.orders.countDocuments({})", 0).await;
    assert_eq!(first_column(&app), ["5"], "declined: nothing ran");

    app.tabs[app.tab].editor.set_text(write);
    key(&mut app, KeyCode::F(5));
    assert!(confirm_text(&app).is_some());
    key(&mut app, KeyCode::Char('y'));
    idle(&mut app, &mut rx).await;
    assert_eq!(error(&app), "");
    run_at(&mut app, &mut rx, "db.orders.countDocuments({})", 0).await;
    assert_eq!(first_column(&app), ["6"], "confirmed: it ran");

    // A method that writes isn't confirmed and then refused: refused at
    // once, as on any connection.
    app.tabs[app.tab]
        .editor
        .set_text("db.orders.insertOne({_id: 7})");
    key(&mut app, KeyCode::F(5));
    assert!(confirm_text(&app).is_none(), "no question");
    assert!(
        matches!(&app.status, Some(Outcome::Error(m))
            if m == "Not run: this version of tablecli reads MongoDB only, and `insertOne` writes"),
        "{:?}",
        app.status
    );
    run_at(&mut app, &mut rx, "db.orders.countDocuments({})", 0).await;
    assert_eq!(first_column(&app), ["6"]);
}

/// Documents that differ, with a value of every BSON type that has a
/// form `mongoimport` reads: the 2nd lacks most fields, `nul` is null in
/// the 1st and absent in the 2nd, `late` and `flag` are first seen in the
/// second batch. Each document's fields come in the order of the result's
/// columns, so that a round trip can be compared field order and all.
const DOCS: &str = "[\
    {_id: 1, name: 'f\u{ef}rst \"q\"', n32: 1, n64: NumberLong(2), dbl: 1.5, whole: 2.0, \
     inf: -Infinity, dec: NumberDecimal('1.10'), at: ISODate('2026-12-08T10:30:00.123Z'), \
     old: new Date(-1), oid: ObjectId('65a1b2c3d4e5f60718293a4b'), \
     uuid: UUID('123e4567-e89b-12d3-a456-426614174000'), bin: BinData(128, 'aGk='), \
     re: /^a.b/i, ts: Timestamp(1700000000, 3), lo: MinKey, hi: MaxKey, \
     nested: {a: NumberLong(5), b: [1, 2.0, 'x', {c: ISODate('2020-01-01T00:00:00Z')}], \
              d: ObjectId('65a1b2c3d4e5f60718293a4c')}, \
     arr: [NumberDecimal('2.5'), null, true], empty: {}, none: [], nul: null}, \
    {_id: 2, name: 'second', n32: -7}, \
    {_id: 3, name: 'third', n64: NumberLong('9007199254740993'), \
     late: {deep: {deeper: [NumberLong(1)]}}, flag: false}, \
    {_id: 4, name: 'fourth', flag: true}]";

/// The columns `DOCS` gives, in order.
const DOC_COLUMNS: [&str; 22] = [
    "_id", "name", "n32", "n64", "dbl", "whole", "inf", "dec", "at", "old", "oid", "uuid", "bin",
    "re", "ts", "lo", "hi", "nested", "arr", "empty", "none", "nul",
];

/// Waits for the running export to end; its status line.
async fn exported(app: &mut App, rx: &mut UnboundedReceiver<Msg>) -> String {
    until(app, rx, "the export", |a| a.export.is_none()).await;
    match &app.status {
        Some(Outcome::Info(m)) => m.clone(),
        other => panic!("export failed: {other:?}"),
    }
}

/// A collection whose documents differ, through the app: a column added
/// when a later batch brings a field, absent told from null, a nested
/// value in the JSON tree, a server's reply in the tree, and exports: a
/// result cut at the row limit is re-run (the late fields cross the
/// streamed export too), and the JSON Lines file, imported with
/// `mongoimport` into another collection, gives the same documents,
/// compared as canonical Extended JSON on the server.
#[tokio::test(flavor = "multi_thread")]
async fn documents_that_differ() {
    let db = "tablecli_app_documents";
    let Some(server) = server(db).await else {
        return;
    };
    let adapter = mongodb();
    let parsed = adapter.parse_target(&server.url).expect("a URL");
    let config = ConnectConfig::new(adapter.options(), parsed.values, parsed.secrets);
    let conn = adapter
        .connect(config.expect("config"))
        .await
        .expect("connect");
    exec(
        &*conn,
        &format!("{{insert: 'docs', $db: '{db}', documents: {DOCS}}}"),
    )
    .await;

    // The row limit, 3, cuts the 4 documents; batches of 2, so the 3rd
    // document comes in the second batch with `late` and `flag`.
    let (mut app, mut rx) = app_with_limit(&server.url, &[], Some(3)).await;
    run_at(&mut app, &mut rx, &format!("use {db}"), 0).await;
    let find = "db.runCommand({find: 'docs', sort: {_id: 1}, batchSize: 2})";
    run_at(&mut app, &mut rx, find, 0).await;
    assert_eq!(error(&app), "");
    let set = app.tabs[app.tab].results();
    let names: Vec<String> = set.columns().iter().map(|c| c.name.clone()).collect();
    let mut want = DOC_COLUMNS.to_vec();
    want.extend(["late", "flag"]);
    assert_eq!(names, want);
    assert_eq!(set.row_count(), 3);
    assert!(set.summary.as_ref().is_some_and(|s| s.truncated));
    let col = |name: &str| names.iter().position(|n| *n == name).expect(name);
    let text = |row: usize, name: &str| set.shown_value(row, col(name)).to_string();
    // Absent is not null: `nul` is null in the 1st, absent in the 2nd;
    // the documents before the late column lack it.
    assert_eq!(set.shown_value(0, col("nul")), &tablecli_core::Value::Null);
    assert_eq!(
        set.shown_value(1, col("nul")),
        &tablecli_core::Value::Absent
    );
    assert_eq!(
        set.shown_value(0, col("late")),
        &tablecli_core::Value::Absent
    );
    assert_eq!(
        set.shown_value(2, col("n32")),
        &tablecli_core::Value::Absent
    );
    assert_eq!(text(2, "flag"), "false");
    // Types keep their meaning in the grid.
    assert_eq!(text(0, "oid"), "65a1b2c3d4e5f60718293a4b");
    assert_eq!(text(0, "at"), "2026-12-08 10:30:00.123+00");
    assert_eq!(text(0, "dec"), "1.10");
    assert_eq!(text(0, "n64"), "2");
    assert_eq!(text(2, "n64"), "9007199254740993");
    assert_eq!(text(0, "uuid"), "123e4567-e89b-12d3-a456-426614174000");
    assert_eq!(text(0, "re"), "/^a.b/i");
    assert_eq!(text(0, "ts"), "Timestamp(1700000000, 3)");
    assert_eq!(text(0, "lo"), "MinKey");
    assert!(set.shown_value(0, col("n64")).is_numeric());
    let types: Vec<&str> = ["oid", "at", "dec", "n64", "late"]
        .iter()
        .map(|n| set.columns()[col(n)].type_name.as_str())
        .collect();
    assert_eq!(types, ["objectId", "date", "decimal", "long", "object"]);
    // Drawn: NULL, and the absent mark.
    let nul = col("nul");
    {
        let r = app.tabs[app.tab].streaming();
        for c in (0..nul).chain([nul + 1]) {
            r.set_hidden(c, true);
        }
        let area = ratatui::layout::Rect::new(0, 0, 30, 5);
        let mut buf = ratatui::buffer::Buffer::empty(area);
        r.render(area, &mut buf, &crate::ui::theme::Theme::default());
        let line = |y: u16| -> String {
            (0..30)
                .map(|x| buf[(x, y)].symbol().to_owned())
                .collect::<String>()
                .trim_end()
                .to_owned()
        };
        assert_eq!(line(0), "nul   flag");
        assert_eq!(line(2), "NULL  ·");
        assert_eq!(line(3), "·     ·");
        assert_eq!(line(4), "·     false");
        for c in (0..nul).chain([nul + 1]) {
            r.set_hidden(c, false);
        }
    }
    // The row view lists the fields the 2nd document has, not the others.
    app.tabs[app.tab].streaming().jump_row(1);
    app.view_row();
    let Some(Overlay::Cell { text, .. }) = &app.overlay else {
        panic!("the row view");
    };
    let fields: Vec<&str> = text
        .lines()
        .filter_map(|l| l.split_whitespace().next())
        .collect();
    assert_eq!(fields, ["_id", "name", "n32"]);
    app.dismiss_overlays();

    // A nested document in the JSON tree: its Extended JSON values read
    // in the shell's syntax; a sub-value is copied as shown.
    {
        let r = app.tabs[app.tab].streaming();
        r.jump_row(0);
        r.jump_col(col("nested"));
    }
    app.view_cell();
    let Some(Overlay::Cell {
        tree: Some(tree), ..
    }) = &mut app.overlay
    else {
        panic!("a JSON tree for the nested document");
    };
    let mut copied = Vec::new();
    for _ in 0..9 {
        tree.on_key(KeyCode::Down);
        if let crate::ui::json_tree::TreeAction::Copy(v, _) = tree.on_key(KeyCode::Char('y')) {
            copied.push((tree.selected_path(), v));
        }
    }
    let at = |path: &str| {
        copied
            .iter()
            .find(|(p, _)| p == path)
            .map(|(_, v)| v.as_str())
    };
    assert_eq!(at(".a"), Some("NumberLong(\"5\")"), "{copied:?}");
    assert_eq!(at(".b[1]"), Some("2.0"));
    assert_eq!(at(".b[3].c"), Some("ISODate(\"2020-01-01T00:00:00Z\")"));
    assert_eq!(at(".d"), Some("ObjectId(\"65a1b2c3d4e5f60718293a4c\")"));
    app.dismiss_overlays();

    // A command's reply is one row; its nested counters read as values.
    run_at(&mut app, &mut rx, "db.runCommand({serverStatus: 1})", 0).await;
    assert_eq!(app.tabs[app.tab].results().row_count(), 1);
    let ops = app.tabs[app.tab]
        .results()
        .columns()
        .iter()
        .position(|c| c.name == "opcounters")
        .expect("opcounters");
    app.tabs[app.tab].streaming().jump_col(ops);
    app.view_cell();
    let Some(Overlay::Cell {
        tree: Some(tree), ..
    }) = &mut app.overlay
    else {
        panic!("a JSON tree for opcounters");
    };
    tree.on_key(KeyCode::Down);
    assert_eq!(tree.selected_path(), ".insert");
    let crate::ui::json_tree::TreeAction::Copy(insert, _) = tree.on_key(KeyCode::Char('y')) else {
        panic!("copied");
    };
    assert!(insert.starts_with("NumberLong(\""), "{insert}");
    app.dismiss_overlays();

    // Exports of the result cut at the limit: re-run, every document.
    run_at(&mut app, &mut rx, find, 0).await;
    let dir = std::env::temp_dir().join(format!(
        "tablecli-mongodb-export-{}-{}",
        std::process::id(),
        tablecli_store::new_profile_id()
    ));
    std::fs::create_dir_all(&dir).expect("dir");
    let jsonl = dir.join("docs.jsonl");
    app.start_export(&jsonl.display().to_string(), crate::export::Format::Jsonl);
    let said = exported(&mut app, &mut rx).await;
    assert!(said.contains("Exported 4 rows"), "{said}");
    let lines = std::fs::read_to_string(&jsonl).expect("the export");
    let lines: Vec<&str> = lines.lines().collect();
    assert_eq!(lines.len(), 4);
    assert_eq!(lines[1], r#"{"_id":2,"name":"second","n32":-7}"#);
    assert_eq!(lines[3], r#"{"_id":4,"name":"fourth","flag":true}"#);
    assert!(
        lines[0].contains(r#""n64":{"$numberLong": "2"}"#)
            && lines[0].contains(r#""whole":2.0"#)
            && lines[0].ends_with(r#""nul":null}"#),
        "{}",
        lines[0]
    );
    let csv = dir.join("docs.csv");
    app.start_export(&csv.display().to_string(), crate::export::Format::Csv);
    exported(&mut app, &mut rx).await;
    let csv = std::fs::read_to_string(&csv).expect("the export");
    let mut csv = csv.lines();
    assert_eq!(
        csv.next(),
        Some(want.join(",").as_str()),
        "the header, with the late fields"
    );
    assert!(
        csv.next()
            .is_some_and(|l| l.starts_with("1,\"f\u{ef}rst \"\"q\"\"\",1,2,1.5,2,-inf,1.10,")),
        "the text shown"
    );
    // Its batch came before the late columns did, but was still in the
    // sink's buffer: it has a cell for each.
    assert_eq!(csv.next(), Some(&*format!("2,second,-7{}", ",".repeat(21))));
    let _ = csv.next();
    assert_eq!(
        csv.next(),
        Some(&*format!("4,fourth{}true", ",".repeat(22)))
    );

    // `mongoimport` reads the JSON Lines back as the same documents.
    let uri = format!(
        "mongodb://{0}:{0}@localhost:27017/?authSource=admin",
        tablecli_testdb::MONGODB_USER
    );
    let b64 = crate::terminal::base64(&std::fs::read(&jsonl).expect("the export"));
    let import = format!(
        "echo {b64} | base64 -d | mongoimport --quiet --uri '{uri}' --db {db} --collection back"
    );
    if server.exec(&["bash", "-c", &import]).await.is_some() {
        // Canonical Extended JSON of each collection, as the server holds
        // it: without `promoteValues: false` the shell turns a double
        // that is whole into a number, written back as `$numberInt`.
        let canonical = |c: &str| {
            format!(
                "EJSON.stringify(db.getSiblingDB('{db}').{c}.find({{}}, {{}}, \
                 {{promoteValues: false}}).sort({{_id: 1}}).toArray(), {{relaxed: false}})"
            )
        };
        let theirs = server
            .exec(&["mongosh", "--quiet", &uri, "--eval", &canonical("docs")])
            .await
            .expect("mongosh");
        let back = server
            .exec(&["mongosh", "--quiet", &uri, "--eval", &canonical("back")])
            .await
            .expect("mongosh");
        assert!(
            theirs.contains(r#""whole":{"$numberDouble":"2.0"}"#)
                && theirs.contains(r#""n32":{"$numberInt":"1"}"#)
                && theirs.contains(r#""n64":{"$numberLong":"2"}"#)
                && theirs.contains("$oid"),
            "{theirs}"
        );
        assert_eq!(back, theirs, "the documents, types and all");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Documents of `orders` for the browsing test: `_id` 1 to 2500, a field
/// of each type, a nested document, `flag` only on every fifth and
/// `note` null on every seventh.
fn browse_docs() -> String {
    let docs: Vec<String> = (1..=BROWSED)
        .map(|i| {
            let name = if i == 7 {
                "Ada. Lovelace/1".to_owned()
            } else {
                format!("Order #{i}")
            };
            let mut doc = format!(
                "{{_id: {i}, n: {}, total: {}.5, big: NumberLong('{}'), \
                 price: NumberDecimal('{}.10'), paid: {}, at: ISODate('2026-01-{:02}T00:00:00Z'), \
                 ref: ObjectId('{i:024x}'), status: '{}', name: '{name}', \
                 customer: {{name: '{}', city: 'X'}}",
                i % 100,
                i % 50,
                9_007_199_254_740_000_u64 + i,
                i % 10,
                i % 2 == 0,
                i % 28 + 1,
                ["open", "closed", "late"][(i % 3) as usize],
                ["Ada", "Grace", "Linus"][(i % 3) as usize],
            );
            if i % 5 == 0 {
                doc.push_str(", flag: true");
            }
            if i % 7 == 0 {
                doc.push_str(", note: null");
            }
            doc.push('}');
            doc
        })
        .collect();
    format!("[{}]", docs.join(", "))
}

/// Documents in `orders`.
const BROWSED: u64 = 2500;

/// How many of `orders`' documents `keep` keeps (`_id` from 1).
fn kept(keep: impl Fn(u64) -> bool) -> usize {
    (1..=BROWSED).filter(|i| keep(*i)).count()
}

/// Types `text` into the filter bar (`/`) and presses Enter.
fn filter(app: &mut App, text: &str) {
    app.set_focus(Focus::Results);
    key(app, KeyCode::Char('/'));
    // The bar opens on the filter in force: erased first.
    let before = match &app.overlay {
        Some(Overlay::Filter { text, .. }) => text.chars().count(),
        other => panic!("the filter bar, not {other:?}"),
    };
    for _ in 0..before {
        key(app, KeyCode::Backspace);
    }
    for c in text.chars() {
        key(app, KeyCode::Char(c));
    }
    key(app, KeyCode::Enter);
}

/// The editor's text, as the app wrote it.
fn editor(app: &App) -> String {
    app.tabs[app.tab].editor.text()
}

/// The index of the column `name` in the result.
fn column(app: &App, name: &str) -> usize {
    app.tabs[app.tab]
        .results()
        .columns()
        .iter()
        .position(|c| c.name == name)
        .unwrap_or_else(|| panic!("no column {name}"))
}

/// A collection browsed as a table: opened from the catalog, more rows
/// past the last, the header's marks from its indexes, the estimate, `/`
/// with each form of filter and a value of each type (and a field some
/// documents lack, a nested field, a field no document has, a filter
/// document typed as it is and one with an error), `s` then `/` then
/// `#` together, a collection with an odd name in another database, the
/// database a `use` switched to, and the edit key refused.
#[tokio::test(flavor = "multi_thread")]
async fn a_collection_is_browsed() {
    let db = "tablecli_app_browse";
    let other = "tablecli_app_browse_other";
    let Some(server) = server(db).await else {
        return;
    };
    let adapter = mongodb();
    let parsed = adapter.parse_target(&server.url).expect("a URL");
    let config = ConnectConfig::new(adapter.options(), parsed.values, parsed.secrets);
    let conn = adapter
        .connect(config.expect("config"))
        .await
        .expect("connect");
    exec(&*conn, &format!("{{dropDatabase: 1, $db: '{other}'}}")).await;
    exec(&*conn, &format!("{{drop: 'orders', $db: '{db}'}}")).await;
    exec(
        &*conn,
        &format!(
            "{{insert: 'orders', $db: '{db}', documents: {}}}",
            browse_docs()
        ),
    )
    .await;
    exec(
        &*conn,
        &format!(
            "{{createIndexes: 'orders', $db: '{db}', indexes: [\
             {{key: {{status: 1}}, name: 'status_1'}}, \
             {{key: {{total: -1, n: 1}}, name: 'total_n'}}, \
             {{key: {{'customer.name': 1}}, name: 'customer_name'}}]}}"
        ),
    )
    .await;
    exec(
        &*conn,
        &format!(
            "{{insert: 'my orders', $db: '{other}', documents: \
             [{{_id: 1, n: 1}}, {{_id: 2, n: 2}}, {{_id: 3, n: 2}}]}}"
        ),
    )
    .await;
    let (mut app, mut rx) = app_on(&server.url, &[("database", db)]).await;
    let session = app.active.expect("connected");
    let rows = |app: &App| app.tabs[app.tab].results().row_count();
    let collection = |db: &str, name: &str| {
        tablecli_core::ObjectPath::root()
            .child(tablecli_core::ObjectKind::Database, db)
            .child(tablecli_core::ObjectKind::Collection, name)
    };

    // Opened from the catalog: the first page and one more document,
    // which says there are more.
    app.open_path_in_tab(session, collection(db, "orders"), "orders".into());
    idle(&mut app, &mut rx).await;
    assert_eq!(error(&app), "");
    assert_eq!(editor(&app), "db.orders.find({}).limit(1001);");
    assert_eq!(rows(&app), 1001);
    assert!(app.browsing().is_some_and(|b| b.has_more(1001)));
    // The collection's own estimate, and its indexes in the header: `_id`
    // and the fields that lead an index, not `n` (second in one) nor
    // `customer` (its index is on `customer.name`).
    until(&mut app, &mut rx, "the estimate and the indexes", |a| {
        a.browsing().and_then(crate::browse::Browse::current_count)
            == Some(crate::browse::Count::Estimate(BROWSED))
            && a.column_marks().iter().any(Option::is_some)
    })
    .await;
    let marks = app.column_marks();
    let mark = |name: &str| marks[column(&app, name)].clone();
    assert_eq!(mark("_id").as_deref(), Some("PK int"));
    assert!(
        mark("status").is_some_and(|m| m.starts_with("IX ")),
        "{marks:?}"
    );
    assert!(
        mark("total").is_some_and(|m| m.starts_with("IX ")),
        "{marks:?}"
    );
    assert_eq!(
        (mark("n"), mark("customer"), mark("paid")),
        (None, None, None)
    );

    // Past the last row: more, the cursor where it was.
    app.set_focus(Focus::Results);
    key(&mut app, KeyCode::Char('G'));
    idle(&mut app, &mut rx).await;
    assert_eq!(rows(&app), 2001);
    assert_eq!(app.tabs[app.tab].results().cursor_row(), 1000);
    assert_eq!(editor(&app), "db.orders.find({}).limit(2001);");
    key(&mut app, KeyCode::Char('G'));
    idle(&mut app, &mut rx).await;
    assert_eq!(rows(&app), BROWSED as usize, "all of it");
    assert!(!app.browsing().is_some_and(|b| b.has_more(rows(&app))));

    // `/` with a value of each type, written as the field holds it.
    let cases: Vec<(&str, &str, usize)> = vec![
        ("status = open", "{status: \"open\"}", kept(|i| i % 3 == 0)),
        ("n > 97", "{n: {$gt: 97}}", kept(|i| i % 100 > 97)),
        ("total >= 49", "{total: {$gte: 49}}", kept(|i| i % 50 == 49)),
        // A double would also match ...992: the long is exact.
        (
            "big = 9007199254740993",
            "{big: NumberLong(\"9007199254740993\")}",
            1,
        ),
        (
            "price = 3.10",
            "{price: NumberDecimal(\"3.10\")}",
            kept(|i| i % 10 == 3),
        ),
        ("paid = true", "{paid: true}", kept(|i| i % 2 == 0)),
        (
            "at < 2026-01-03",
            "{at: {$lt: ISODate(\"2026-01-03\")}}",
            kept(|i| i % 28 < 2),
        ),
        (
            "ref = 0000000000000000000003e8",
            "{ref: ObjectId(\"0000000000000000000003e8\")}",
            1,
        ),
        ("n != 5", "{n: {$ne: 5}}", kept(|i| i % 100 != 5)),
        ("n <= 1", "{n: {$lte: 1}}", kept(|i| i % 100 <= 1)),
        ("n < 1", "{n: {$lt: 1}}", kept(|i| i % 100 < 1)),
        // Contains: a regular expression, the text escaped.
        ("name ~ a. love", "{name: /a\\. love/i}", 1),
        ("name ~ e/1", "{name: /e\\/1/i}", 1),
        // A field some documents lack.
        ("flag = true", "{flag: true}", kept(|i| i % 5 == 0)),
        ("flag is null", "{flag: null}", kept(|i| i % 5 != 0)),
        (
            "flag is not null",
            "{flag: {$ne: null}}",
            kept(|i| i % 5 == 0),
        ),
        // Null and absent are both null to MongoDB.
        ("note is not null", "{note: {$ne: null}}", 0),
        // A nested field, and one no document has.
        (
            "customer.name = Grace",
            "{\"customer.name\": \"Grace\"}",
            kept(|i| i % 3 == 1),
        ),
        ("nosuch = 3", "{nosuch: 3}", 0),
        ("nosuch is null", "{nosuch: null}", BROWSED as usize),
        // The filter document as typed.
        (
            "{n: {$lt: 2}, paid: false}",
            "{n: {$lt: 2}, paid: false}",
            kept(|i| i % 100 == 1),
        ),
    ];
    for (typed, written, want) in &cases {
        filter(&mut app, typed);
        idle(&mut app, &mut rx).await;
        assert_eq!(error(&app), "", "{typed}");
        assert_eq!(
            editor(&app),
            format!("db.orders.find({written}).limit(1001);"),
            "{typed}"
        );
        assert_eq!(rows(&app), (*want).min(1001), "{typed}");
    }
    // A bare word: in any field that holds text.
    filter(&mut app, "lovelace");
    idle(&mut app, &mut rx).await;
    let text = editor(&app);
    assert!(
        text.starts_with("db.orders.find({$or: [{status: /lovelace/i}, {name: /lovelace/i}"),
        "{text}"
    );
    // Not in a nested document, which a regular expression never matches.
    assert!(!text.contains("customer"), "{text}");
    assert_eq!(first_column(&app), ["7"]);

    // A filter document with an error: the adapter's parser says where,
    // before anything reaches the server; `/` gives the text back to
    // correct.
    filter(&mut app, "{n: {$lt: x}}");
    idle(&mut app, &mut rx).await;
    let said = pane_message(&app);
    assert!(said.contains("line 1, column 26"), "{said}");
    assert!(said.contains("{n: {$lt: x}}\n          ^"), "{said}");
    filter(&mut app, "");
    idle(&mut app, &mut rx).await;
    assert_eq!(rows(&app), 1001, "the filter's gone: {}", error(&app));

    // Sort, then filter, then count: together.
    let total = column(&app, "total");
    app.tabs[app.tab].streaming().jump_col(total);
    key(&mut app, KeyCode::Char('s'));
    idle(&mut app, &mut rx).await;
    assert_eq!(
        editor(&app),
        "db.orders.find({}).sort({total: 1}).limit(1001);"
    );
    // The rows came again, the cursor still on total: `s` turns it round.
    assert_eq!(app.tabs[app.tab].results().cursor_col(), total);
    key(&mut app, KeyCode::Char('s'));
    idle(&mut app, &mut rx).await;
    assert_eq!(
        editor(&app),
        "db.orders.find({}).sort({total: -1}).limit(1001);"
    );
    filter(&mut app, "status = late");
    idle(&mut app, &mut rx).await;
    assert_eq!(app.tabs[app.tab].results().cursor_col(), total);
    assert_eq!(
        editor(&app),
        "db.orders.find({status: \"late\"}).sort({total: -1}).limit(1001);"
    );
    let set = app.tabs[app.tab].results();
    assert_eq!(
        set.shown_value(0, column(&app, "total")).to_string(),
        "49.5"
    );
    assert_eq!(rows(&app), kept(|i| i % 3 == 2));
    key(&mut app, KeyCode::Char('#'));
    until(&mut app, &mut rx, "the count", |a| {
        a.browsing().and_then(crate::browse::Browse::current_count)
            == Some(crate::browse::Count::Exact(kept(|i| i % 3 == 2) as u64))
    })
    .await;

    // Editing is refused, saying why; nothing is written.
    key(&mut app, KeyCode::Char('e'));
    assert!(
        error(&app).contains("reads MongoDB only"),
        "{}",
        error(&app)
    );
    assert!(app.overlay.is_none());

    // An odd name in another database.
    app.open_path_in_tab(session, collection(other, "my orders"), "my orders".into());
    idle(&mut app, &mut rx).await;
    assert_eq!(
        editor(&app),
        format!(
            "db.getSiblingDB(\"{other}\").getCollection(\"my orders\").find({{}}).limit(1001);"
        )
    );
    assert_eq!(first_column(&app), ["1", "2", "3"]);
    filter(&mut app, "n = 2");
    idle(&mut app, &mut rx).await;
    assert_eq!(first_column(&app), ["2", "3"]);
    key(&mut app, KeyCode::Char('#'));
    until(&mut app, &mut rx, "the count", |a| {
        a.browsing().and_then(crate::browse::Browse::current_count)
            == Some(crate::browse::Count::Exact(2))
    })
    .await;

    // After `use`, the connection's statements run elsewhere: a
    // collection of the first database names it.
    run_at(&mut app, &mut rx, &format!("use {other}"), 0).await;
    app.open_path_in_tab(session, collection(other, "my orders"), "again".into());
    idle(&mut app, &mut rx).await;
    assert_eq!(
        editor(&app),
        "db.getCollection(\"my orders\").find({}).limit(1001);"
    );
    app.open_path_in_tab(session, collection(db, "orders"), "orders".into());
    idle(&mut app, &mut rx).await;
    assert_eq!(
        editor(&app),
        format!("db.getSiblingDB(\"{db}\").orders.find({{}}).limit(1001);")
    );
    assert_eq!(rows(&app), 1001);
}

/// Selects `path` in the catalog of `session`, expanding what leads to
/// it as the keys would.
async fn select_in_catalog(
    app: &mut App,
    rx: &mut UnboundedReceiver<Msg>,
    session: crate::ui::catalog::SessionId,
    path: &tablecli_core::ObjectPath,
) {
    let deadline = Instant::now() + WAIT;
    let segments = path.segments();
    for depth in 1..=segments.len() {
        let mut prefix = tablecli_core::ObjectPath::root();
        for s in &segments[..depth] {
            prefix = prefix.child(s.kind, &s.name);
        }
        while !app.catalog.reveal(session, &prefix) {
            let left = deadline.saturating_duration_since(Instant::now());
            match tokio::time::timeout(left, rx.recv()).await {
                Ok(Some(msg)) => app.on_msg(msg),
                _ => panic!("{prefix} never showed in the catalog"),
            }
        }
        if depth < segments.len()
            && let Some(request) = app.catalog.expand()
        {
            app.spawn_load(request);
        }
    }
}

/// `I` on the catalog's selection: the structure page's text.
async fn structure_page(app: &mut App, rx: &mut UnboundedReceiver<Msg>) -> String {
    app.overlay = None;
    app.status = None;
    app.set_focus(Focus::Catalog);
    key(app, KeyCode::Char('I'));
    until(app, rx, "the structure page", |a| {
        matches!(&a.overlay, Some(Overlay::Cell { title, .. }) if title.ends_with("— structure"))
            || matches!(a.status, Some(Outcome::Error(_)))
    })
    .await;
    match &app.overlay {
        Some(Overlay::Cell { text, .. }) => text.clone(),
        _ => panic!("no page: {:?}", app.status),
    }
}

/// `I` on a collection, a view and an empty collection through the app:
/// fields from the sample (mixed types, nested, arrays, fields some
/// documents lack), indexes with their options, sizes and uses, the
/// validation rule.
#[tokio::test(flavor = "multi_thread")]
async fn a_collections_structure() {
    let db = "tablecli_app_structure";
    let Some(server) = server(db).await else {
        return;
    };
    let adapter = mongodb();
    let parsed = adapter.parse_target(&server.url).expect("a URL");
    let config = ConnectConfig::new(adapter.options(), parsed.values, parsed.secrets);
    let conn = adapter
        .connect(config.expect("config"))
        .await
        .expect("connect");
    let people: Vec<String> = (0..20)
        .map(|i| {
            let age = if i % 4 == 3 {
                format!("'{i}'")
            } else {
                i.to_string()
            };
            let nick = if i % 2 == 0 { ", nick: 'n'" } else { "" };
            format!(
                "{{_id: {i}, age: {age}, address: {{city: 'c', geo: {{lat: 1.5}}}}, \
                 tags: ['a', {i}], items: [{{sku: 's'}}]{nick}}}"
            )
        })
        .collect();
    for sql in [
        format!(
            "{{create: 'people', $db: '{db}', validator: {{age: {{$exists: true}}}}, \
             validationAction: 'warn'}}"
        ),
        format!(
            "{{insert: 'people', $db: '{db}', documents: [{}]}}",
            people.join(", ")
        ),
        format!(
            "{{createIndexes: 'people', $db: '{db}', indexes: [\
             {{key: {{age: 1, nick: -1}}, name: 'age_nick', unique: true, \
             partialFilterExpression: {{age: {{$gt: 5}}}}}}, \
             {{key: {{nick: 'hashed'}}, name: 'nick_hashed'}}]}}"
        ),
        format!(
            "{{create: 'grown', $db: '{db}', viewOn: 'people', \
             pipeline: [{{$match: {{age: {{$gte: 10}}}}}}]}}"
        ),
        format!("{{create: 'nothing', $db: '{db}'}}"),
    ] {
        exec(&*conn, &sql).await;
    }
    let (mut app, mut rx) = app_on(&server.url, &[("database", db)]).await;
    let session = app.active.expect("connected");
    let dbp = tablecli_core::ObjectPath::root().child(tablecli_core::ObjectKind::Database, db);

    select_in_catalog(
        &mut app,
        &mut rx,
        session,
        &dbp.child(tablecli_core::ObjectKind::Collection, "people"),
    )
    .await;
    let page = structure_page(&mut app, &mut rx).await;
    eprintln!("{page}");
    for line in [
        "Fields (from 20 documents, picked at random)",
        "  _id              100%  int",
        "  address          100%  object",
        "  address.geo      100%  object",
        "  address.geo.lat  100%  double",
        "  age              100%  int 75%, string 25%",
        "  items            100%  array of object",
        "  items.sku        100%  string",
        "  nick              50%  string",
        "  tags             100%  array of int, string",
        "Indexes (3, uses since ",
        "{age: 1, nick: -1}",
        "unique, partial {age: {$gt: 5}}",
        "{nick: \"hashed\"}",
        "Validation (level strict, action warn)",
        "  {age: {$exists: true}}",
    ] {
        assert!(page.contains(line), "{line:?} in\n{page}");
    }
    // Sizes and uses (this user may read them).
    assert!(page.contains(" KiB  0 uses  unique"), "{page}");
    assert!(!page.contains("Not read"), "{page}");

    // Expanded, the collection lists its top-level fields with their
    // type from the same sample, then its indexes; they are kept.
    let people = dbp.child(tablecli_core::ObjectKind::Collection, "people");
    select_in_catalog(
        &mut app,
        &mut rx,
        session,
        &people.child(tablecli_core::ObjectKind::Column, "age"),
    )
    .await;
    app.overlay = None;
    let mut term =
        ratatui::Terminal::new(ratatui::backend::TestBackend::new(140, 50)).expect("a terminal");
    term.draw(|f| crate::ui::draw(f, &mut app)).expect("draw");
    let screen: Vec<String> = {
        let b = term.backend().buffer();
        (0..b.area.height)
            .map(|y| (0..b.area.width).map(|x| b[(x, y)].symbol()).collect())
            .collect()
    };
    for (name, kind) in [
        ("_id", "int"),
        ("address", "object"),
        ("age", "mixed"),
        ("items", "array"),
        ("nick", "string"),
        ("tags", "array"),
    ] {
        assert!(
            screen.iter().any(|l| {
                let words: Vec<&str> = l
                    .split(|c: char| c.is_whitespace() || "┃│".contains(c))
                    .filter(|w| !w.is_empty())
                    .collect();
                let at = words.iter().position(|w| *w == name);
                at.is_some_and(|i| words[i + 1..].contains(&kind))
            }),
            "{name} {kind} in the catalog:\n{}",
            screen.join("\n")
        );
    }
    assert!(
        screen.iter().any(|l| l.contains("Indexes")),
        "{}",
        screen.join("\n")
    );
    assert!(app.catalog.is_loaded(session, &people));

    select_in_catalog(
        &mut app,
        &mut rx,
        session,
        &dbp.child(tablecli_core::ObjectKind::View, "grown"),
    )
    .await;
    let page = structure_page(&mut app, &mut rx).await;
    assert!(
        page.starts_with("Fields (from 7 documents, picked at random)"),
        "{page}"
    );
    assert!(
        page.contains("\nView of people\n  [{$match: {age: {$gte: 10}}}]"),
        "{page}"
    );
    assert!(!page.contains("Indexes"), "{page}");

    select_in_catalog(
        &mut app,
        &mut rx,
        session,
        &dbp.child(tablecli_core::ObjectKind::Collection, "nothing"),
    )
    .await;
    let page = structure_page(&mut app, &mut rx).await;
    assert!(
        page.starts_with("Fields: none, the collection is empty\n\nIndexes (1, uses since ")
            && page.contains("  _id_  {_id: 1}  ")
            && page.ends_with(" KiB  0 uses  primary key"),
        "{page}"
    );

    // `s`: the statements that would create the collection again, shown
    // in the shell's colours; nothing runs.
    select_in_catalog(&mut app, &mut rx, session, &people).await;
    app.overlay = None;
    app.set_focus(Focus::Catalog);
    key(&mut app, KeyCode::Char('s'));
    until(&mut app, &mut rx, "the statements", |a| {
        matches!(&a.overlay, Some(Overlay::Cell { title, .. }) if title == "people")
            || matches!(a.status, Some(Outcome::Error(_)))
    })
    .await;
    let Some(Overlay::Cell { text, kind, .. }) = &app.overlay else {
        panic!("no statements: {:?}", app.status)
    };
    eprintln!("{text}");
    assert_eq!(
        text,
        &format!(
            "use {db}\n\
             db.createCollection(\"people\", {{\n  validator: {{age: {{$exists: true}}}},\n  \
             validationAction: \"warn\"\n}})\n\
             db.people.createIndex({{age: 1, nick: -1}}, {{\n  \
             name: \"age_nick\",\n  unique: true,\n  partialFilterExpression: {{age: {{$gt: 5}}}}\n}})\n\
             db.people.createIndex({{nick: \"hashed\"}}, {{name: \"nick_hashed\"}})"
        )
    );
    assert!(
        matches!(
            kind,
            crate::app::CellKind::Sql(tablecli_core::Dialect::MongoDb)
        ),
        "{kind:?}"
    );
}

/// Explains the statement under the cursor (`X`, or `:explain analyze`)
/// and waits for the plan: its title and text, or the error.
async fn plan_of(
    app: &mut App,
    rx: &mut UnboundedReceiver<Msg>,
    statement: Option<&str>,
    analyze: bool,
) -> Result<(String, String), String> {
    app.overlay = None;
    app.status = None;
    app.set_focus(Focus::Editor);
    if let Some(statement) = statement {
        app.tabs[app.tab].editor.set_text(statement);
        app.tabs[app.tab].editor.jump_to(0, 0);
    }
    key(app, KeyCode::Esc);
    if analyze {
        key(app, KeyCode::Char(':'));
        for c in "explain analyze".chars() {
            key(app, KeyCode::Char(c));
        }
        key(app, KeyCode::Enter);
    } else {
        key(app, KeyCode::Char('X'));
    }
    until(app, rx, "the plan", |a| {
        matches!(&a.overlay, Some(Overlay::Cell { .. }))
            || matches!(a.status, Some(Outcome::Error(_)))
    })
    .await;
    match &app.overlay {
        Some(Overlay::Cell {
            title, text, kind, ..
        }) => {
            assert_eq!(*kind, crate::app::CellKind::Plan);
            Ok((title.clone(), text.clone()))
        }
        _ => Err(error(app)),
    }
}

/// Plans through the app: `X` on a find that reads every document and on
/// one an index answers, `:explain analyze` on a find and on an aggregate,
/// a count and a distinct; the refusal of an analysed `$out`, whose plan
/// alone writes nothing; and `X` on a browsed collection's statement, as
/// `s` and `/` wrote it.
#[tokio::test(flavor = "multi_thread")]
async fn plans_as_trees() {
    let db = "tablecli_app_plans";
    let Some(server) = server(db).await else {
        return;
    };
    let adapter = mongodb();
    let parsed = adapter.parse_target(&server.url).expect("a URL");
    let config = ConnectConfig::new(adapter.options(), parsed.values, parsed.secrets);
    let conn = adapter
        .connect(config.expect("config"))
        .await
        .expect("connect");
    let docs: Vec<String> = (1..=2000)
        .map(|i| {
            let status = if i % 50 == 0 { "returned" } else { "open" };
            format!(
                "{{_id: {i}, status: '{status}', total: {}, customer: {}}}",
                i % 100,
                i % 7
            )
        })
        .collect();
    exec(&*conn, &format!("{{drop: 'orders', $db: '{db}'}}")).await;
    exec(
        &*conn,
        &format!(
            "{{insert: 'orders', $db: '{db}', documents: [{}]}}",
            docs.join(", ")
        ),
    )
    .await;
    exec(
        &*conn,
        &format!(
            "{{createIndexes: 'orders', $db: '{db}', indexes: [{{key: {{status: 1}}, name: 'status_1'}}]}}"
        ),
    )
    .await;
    let (mut app, mut rx) = app_on(&server.url, &[("database", db)]).await;

    // A collection scan, its plan alone: nothing marked, no figures.
    let scan = "db.orders.find({total: {$gt: 98}})";
    let (title, text) = plan_of(&mut app, &mut rx, Some(scan), false)
        .await
        .expect("a plan");
    assert_eq!(title, "Plan");
    assert_eq!(
        text,
        "reads every document (COLLSCAN)  (filter {total: {$gt: 98}})\n\nEngine: classic"
    );
    // Run: what it read, and the index that would help.
    let (title, text) = plan_of(&mut app, &mut rx, None, true)
        .await
        .expect("a plan");
    assert_eq!(title, "Plan (analyzed)");
    assert!(
        text.starts_with(
            "Reads 2,000 documents to return 20: an index on `total` would help\n\n\
             reads every document (COLLSCAN)  ("
        ),
        "{text}"
    );
    assert!(
        text.contains(
            " · 20 returned · 2000 documents examined · filter {total: {$gt: 98}})  ◀ most work"
        ),
        "{text}"
    );
    assert!(text.contains("\n\nExecution time: "), "{text}");

    // An index scan with a fetch and a sort, among several statements.
    let text = plan_of(
        &mut app,
        &mut rx,
        Some("db.orders.find({status: 'returned'}).sort({total: -1});\n// next\ndb.orders.find()"),
        false,
    )
    .await
    .expect("a plan")
    .1;
    assert_eq!(
        text,
        "sorts in memory (SORT)  (by {total: -1})\n\
         └─ fetches the documents (FETCH)\n   \
            └─ index scan (IXSCAN) on status_1  (keys {status: 1} · bounds status [\"returned\", \"returned\"])\n\n\
         Engine: classic"
    );

    // An aggregate, run: each stage's figures, the heaviest marked.
    let (title, text) = plan_of(
        &mut app,
        &mut rx,
        Some("db.orders.aggregate([{$match: {status: 'returned'}}, {$group: {_id: '$customer', n: {$sum: 1}}}])"),
        true,
    )
    .await
    .expect("a plan");
    assert_eq!(title, "Plan (analyzed)");
    let steps: Vec<&str> = text.lines().collect();
    assert!(steps[0].starts_with("groups ("), "{text}");
    assert!(steps[0].contains(" · 7 returned"), "{text}");
    assert!(
        text.contains("index scan (IXSCAN) on status_1  ("),
        "{text}"
    );
    assert!(
        text.contains(" · 40 returned · 40 keys examined · "),
        "{text}"
    );
    assert_eq!(text.matches("◀ most work").count().min(1), 1, "{text}");

    // Counts and a distinct.
    for (statement, words) in [
        (
            "db.orders.countDocuments({status: 'returned'})",
            "counts index keys (COUNT_SCAN) on status_1",
        ),
        (
            "db.orders.estimatedDocumentCount()",
            "count from the collection's metadata (RECORD_STORE_FAST_COUNT)",
        ),
        ("db.orders.find({status: 'open'}).count()", "counts (COUNT)"),
        (
            "db.orders.distinct('status')",
            "distinct values from the index (DISTINCT_SCAN) on status_1",
        ),
    ] {
        for analyze in [false, true] {
            let text = plan_of(&mut app, &mut rx, Some(statement), analyze)
                .await
                .unwrap_or_else(|e| panic!("{statement}: {e}"));
            assert!(text.1.contains(words), "{statement}: {}", text.1);
        }
    }

    // What has no plan says so; an analysed `$out` is refused before
    // anything is sent, and its plan alone writes nothing.
    let e = plan_of(&mut app, &mut rx, Some("db.orders.getIndexes()"), false)
        .await
        .expect_err("no plan");
    assert!(
        e.starts_with("`getIndexes` has no plan: find, aggregate"),
        "{e}"
    );
    let out = "db.orders.aggregate([{$match: {}}, {$out: 'copied'}])";
    let e = plan_of(&mut app, &mut rx, Some(out), true)
        .await
        .expect_err("refused");
    assert_eq!(
        e,
        "explain(\"executionStats\") runs the statement, so only for reads"
    );
    let text = plan_of(&mut app, &mut rx, Some(out), false)
        .await
        .expect("a plan")
        .1;
    assert!(
        text.starts_with("writes the documents to copied ($out)"),
        "{text}"
    );
    let (sink, mut rows) = RowSink::channel(None);
    let drain = tokio::spawn(async move {
        let mut n = 0;
        while let Some(ev) = rows.recv().await {
            if let tablecli_core::ResultEvent::Rows(r) = ev {
                n += r.len();
            }
        }
        n
    });
    conn.execute(
        &format!("{{listCollections: 1, $db: '{db}', filter: {{name: 'copied'}}}}"),
        sink,
    )
    .await
    .expect("listCollections");
    assert_eq!(drain.await.expect("drained"), 0, "nothing was written");

    // A browsed collection: the statement `/` and `s` wrote.
    let session = app.active.expect("connected");
    app.overlay = None;
    app.open_path_in_tab(
        session,
        tablecli_core::ObjectPath::root()
            .child(tablecli_core::ObjectKind::Database, db)
            .child(tablecli_core::ObjectKind::Collection, "orders"),
        "orders".into(),
    );
    idle(&mut app, &mut rx).await;
    filter(&mut app, "status = returned");
    idle(&mut app, &mut rx).await;
    let total = column(&app, "total");
    app.tabs[app.tab].streaming().jump_col(total);
    key(&mut app, KeyCode::Char('s'));
    idle(&mut app, &mut rx).await;
    assert_eq!(
        editor(&app),
        "db.orders.find({status: \"returned\"}).sort({total: 1}).limit(1001);"
    );
    let text = plan_of(&mut app, &mut rx, None, false)
        .await
        .expect("a plan")
        .1;
    assert!(
        text.starts_with("sorts in memory (SORT)  (by {total: 1} · limit 1001)\n"),
        "{text}"
    );
    assert!(text.contains("index scan (IXSCAN) on status_1"), "{text}");
    // The editor is as it was: the explain was sent, not written.
    assert_eq!(
        editor(&app),
        "db.orders.find({status: \"returned\"}).sort({total: 1}).limit(1001);"
    );
}

/// Types `text` in the editor, key by key, as a person does.
fn type_text(app: &mut App, text: &str) {
    for c in text.chars() {
        key(app, KeyCode::Char(c));
    }
}

/// The completion popup's candidates once `done` holds for them, the
/// catalog loading what they need meanwhile.
async fn popup(
    app: &mut App,
    rx: &mut UnboundedReceiver<Msg>,
    what: &str,
    done: impl Fn(&[String]) -> bool,
) -> Vec<String> {
    let texts = |a: &App| -> Vec<String> {
        a.completion
            .as_ref()
            .map(|c| c.items.iter().map(|i| i.text.clone()).collect())
            .unwrap_or_default()
    };
    until(app, rx, what, |a| done(&texts(a))).await;
    texts(app)
}

/// Completion on a MongoDB connection, from the catalog of a real
/// server: the database's collections after `db.`, a collection's methods,
/// the fields of its documents inside a filter (nested ones as their
/// path, loaded level by level) with the operators, stages, `show` and
/// `use`; and never a SQL keyword.
#[tokio::test(flavor = "multi_thread")]
async fn completion_from_the_catalog() {
    let db = "tablecli_app_complete";
    let Some(server) = server(db).await else {
        return;
    };
    let (mut app, mut rx) = app_on(&server.url, &[]).await;
    let conn = app.sessions[app.active.expect("connected")]
        .conn
        .clone()
        .expect("a connection");
    exec(
        &*conn,
        &format!(
            "{{insert: 'orders', $db: '{db}', documents: [{{_id: 6, status: 'open', \
             customer: {{name: 'Ada', address: {{city: 'Oslo'}}}}}}]}}"
        ),
    )
    .await;
    run_at(&mut app, &mut rx, &format!("use {db}"), 0).await;
    app.tabs[app.tab].editor.set_text("");
    app.insert = true;

    type_text(&mut app, "db.");
    let got = popup(&mut app, &mut rx, "the collections", |t| {
        t.iter().any(|x| x == "orders")
    })
    .await;
    assert_eq!(
        got,
        [
            "customers",
            "orders",
            "getCollection(",
            "getSiblingDB(",
            "runCommand(",
            "adminCommand("
        ]
    );
    type_text(&mut app, "ord");
    // Tab takes the first, `orders`.
    key(&mut app, KeyCode::Tab);
    type_text(&mut app, ".co");
    let got = popup(&mut app, &mut rx, "the methods", |t| !t.is_empty()).await;
    assert_eq!(got, ["countDocuments("]);
    key(&mut app, KeyCode::Tab);
    assert_eq!(editor(&app), "db.orders.countDocuments(");

    // Inside the filter: fields (nested ones once their level is loaded)
    // and operators.
    type_text(&mut app, "{c");
    let got = popup(&mut app, &mut rx, "the nested fields", |t| {
        t.iter().any(|x| x == "\"customer.address.city\"")
    })
    .await;
    assert_eq!(
        got,
        [
            "customer",
            "\"customer.address\"",
            "\"customer.name\"",
            "\"customer.address.city\""
        ]
    );
    app.tabs[app.tab].editor.set_text("");
    type_text(&mut app, "db.orders.find({n: {$g");
    let got = popup(&mut app, &mut rx, "the operators", |t| !t.is_empty()).await;
    assert_eq!(got, ["$gt", "$gte", "$geoWithin", "$geoIntersects"]);
    app.tabs[app.tab].editor.set_text("");
    type_text(&mut app, "db.orders.aggregate([{$gro");
    let got = popup(&mut app, &mut rx, "the stages", |t| !t.is_empty()).await;
    assert_eq!(got, ["$group"]);

    app.tabs[app.tab].editor.set_text("");
    type_text(&mut app, "show ");
    let got = popup(&mut app, &mut rx, "show's words", |t| !t.is_empty()).await;
    assert_eq!(got, ["dbs", "collections"]);
    app.tabs[app.tab].editor.set_text("");
    type_text(&mut app, "use tablecli_app_c");
    let got = popup(&mut app, &mut rx, "the databases", |t| !t.is_empty()).await;
    assert_eq!(got, [db]);

    // No SQL keyword, anywhere.
    app.tabs[app.tab].editor.set_text("");
    type_text(&mut app, "select * from or");
    assert!(app.completion.is_none(), "{:?}", app.completion);
}

/// The screen as text, drawn at 160 by 40.
fn screen(app: &mut App) -> String {
    let mut term =
        ratatui::Terminal::new(ratatui::backend::TestBackend::new(160, 40)).expect("a terminal");
    term.draw(|f| crate::ui::draw(f, app)).expect("draw");
    let b = term.backend().buffer();
    (0..b.area.height)
        .map(|y| {
            (0..b.area.width)
                .map(|x| b[(x, y)].symbol())
                .collect::<String>()
                + "\n"
        })
        .collect()
}

/// What a MongoDB user reads says MongoDB's words, not SQL's: the
/// editor's placeholder, a browsed collection's filter in the results'
/// title, `F` (which formats SQL only), the plan run on a write, and the
/// copy menu (no `INSERT` statements of documents).
#[tokio::test(flavor = "multi_thread")]
async fn mongodb_words_not_sqls() {
    let db = "tablecli_app_words";
    let Some(server) = server(db).await else {
        return;
    };
    let (mut app, mut rx) = app_on(&server.url, &[]).await;
    let session = app.active.expect("connected");
    app.set_focus(Focus::Editor);
    app.tabs[app.tab].editor.set_text("");
    let shown = screen(&mut app);
    assert!(
        shown.contains("Write MongoDB statements here") && !shown.contains("SQL"),
        "{shown}"
    );

    // A statement that ran and found no document says so: the pane does
    // not go on inviting a query as if nothing had run.
    run_at(
        &mut app,
        &mut rx,
        "db.orders.find({nobody: \"has this\"})",
        0,
    )
    .await;
    let shown = screen(&mut app);
    assert!(
        shown.contains("No rows.") && !shown.contains("Run a query"),
        "{shown}"
    );

    let path = tablecli_core::ObjectPath::root()
        .child(tablecli_core::ObjectKind::Database, db)
        .child(tablecli_core::ObjectKind::Collection, "orders");
    app.open_path_in_tab(session, path, "orders".into());
    idle(&mut app, &mut rx).await;
    filter(&mut app, "n > 2");
    idle(&mut app, &mut rx).await;
    let shown = screen(&mut app);
    assert!(shown.contains("· filter / n > 2"), "{shown}");
    assert!(!shown.contains("WHERE"), "{shown}");

    // The copy menu has no INSERT, and `i` there copies nothing.
    app.overlay = Some(Overlay::CopyAs);
    let shown = screen(&mut app);
    assert!(
        shown.contains("JSON") && !shown.contains("INSERT"),
        "{shown}"
    );
    key(&mut app, KeyCode::Char('i'));
    assert!(matches!(app.overlay, Some(Overlay::CopyAs)));
    key(&mut app, KeyCode::Esc);

    app.set_focus(Focus::Editor);
    app.insert = false;
    app.tabs[app.tab].editor.set_text("db.orders.find({n: 1})");
    app.format_sql();
    assert!(
        matches!(&app.status, Some(Outcome::Info(m))
            if m == "Formatting is for SQL: MongoDB statements are left as written"),
        "{:?}",
        app.status
    );
    app.tabs[app.tab]
        .editor
        .set_text("db.runCommand({insert: 'orders', documents: [{}]})");
    app.explain(true);
    assert_eq!(
        error(&app),
        "explain(\"executionStats\") runs the statement, so only for reads"
    );
}
