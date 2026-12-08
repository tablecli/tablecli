//! MongoDB statements through the app, against a real server (MongoDB
//! 7.0 in a container, or `TABLECLI_TEST_MONGODB_URL`; skipped without
//! either): keys pressed in the editor, and what ran. The statement under
//! the cursor among several, a statement over several lines, `use`,
//! read-only mode, and the confirmation on a production connection.
//! Needs the `mongodb` feature (the adapter built in):
//! `cargo test -p tablecli --features mongodb --bin tablecli mongodb_tests`.

#![cfg(feature = "mongodb")]

use std::sync::Arc;
use std::time::{Duration, Instant};

use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use tablecli_core::{ConnectConfig, Connection, RowSink};
use tokio::sync::mpsc::UnboundedReceiver;

use crate::app::{App, Focus, Msg, Outcome, Overlay};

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
    let adapter = crate::registry::by_id("mongodb").expect("built in");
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
    let adapter = crate::registry::by_id("mongodb").expect("built in");
    let mut parsed = adapter.parse_target(url).expect("a URL");
    for (k, v) in extra {
        parsed.values.insert((*k).to_owned(), (*v).to_owned());
    }
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let mut app = App::new(
        tx,
        None,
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
    for write in [
        "db.orders.insertOne({_id: 9})",
        "db.orders.aggregate([{$out: 'copy'}])",
        "{drop: 'orders'}",
    ] {
        run_at(&mut app, &mut rx, write, 0).await;
        assert!(
            error(&app).starts_with("Not run: read-only"),
            "{write}: {}",
            error(&app)
        );
    }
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
}
