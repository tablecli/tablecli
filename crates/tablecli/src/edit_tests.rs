//! Editing rows end to end: the real `App`, driven by key events, against
//! SQLite files made by each test.

#![cfg(feature = "sqlite")]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use tablecli_core::{ConnectConfig, Connection, ObjectKind, ObjectPath, ResultEvent, RowSink};
use tablecli_store::{Profile, Profiles};
use tokio::sync::mpsc::UnboundedReceiver;

use crate::app::{App, Focus, Msg, Overlay};

/// A directory removed when dropped.
struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "tablecli-{tag}-{}-{}",
            std::process::id(),
            tablecli_store::new_profile_id()
        ));
        std::fs::create_dir_all(&dir).expect("temporary directory");
        Self(dir)
    }

    fn join(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// How long any one wait may take before the test fails.
const WAIT: Duration = Duration::from_secs(20);

/// Hands the app its messages until `done` holds; fails the test after
/// [`WAIT`].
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

/// Waits until no statement runs in the current tab.
async fn idle(app: &mut App, rx: &mut UnboundedReceiver<Msg>) {
    until(app, rx, "the run to finish", |a| {
        a.tabs[a.tab].running.is_none()
    })
    .await;
}

fn key(app: &mut App, code: KeyCode) {
    app.on_event(Event::Key(KeyEvent::new(code, KeyModifiers::NONE)));
}

/// Types `text`: `\n` is Enter, `\x08` Backspace, `\x1b` Esc.
fn typing(app: &mut App, text: &str) {
    for c in text.chars() {
        key(
            app,
            match c {
                '\n' => KeyCode::Enter,
                '\x08' => KeyCode::Backspace,
                '\x1b' => KeyCode::Esc,
                c => KeyCode::Char(c),
            },
        );
    }
}

/// A connection of its own to the SQLite file at `path` (created).
async fn open(path: &Path) -> Arc<dyn Connection> {
    let adapter = crate::registry::by_id("sqlite").expect("sqlite");
    let parsed = adapter
        .parse_target(&path.display().to_string())
        .expect("target");
    let mut values = parsed.values.clone();
    values.insert("create".into(), "true".into());
    let config = ConnectConfig::new(adapter.options(), values, Default::default()).expect("config");
    adapter.connect(config).await.expect("connect")
}

async fn exec(conn: &dyn Connection, sql: &str) {
    let (sink, _rx) = RowSink::channel(None);
    conn.execute(sql, sink).await.expect(sql);
}

/// Rows of `sql`, each as its cells joined with `|`.
async fn rows(conn: &dyn Connection, sql: &str) -> Vec<String> {
    let (sink, mut rx) = RowSink::channel(None);
    conn.execute(sql, sink).await.expect(sql);
    let mut out = Vec::new();
    while let Some(ev) = rx.recv().await {
        if let ResultEvent::Rows(batch) = ev {
            for r in batch {
                let cells: Vec<_> = r.iter().map(ToString::to_string).collect();
                out.push(cells.join("|"));
            }
        }
    }
    out
}

/// The grid's rows as [`rows`] writes them.
fn shown(app: &App) -> Vec<String> {
    app.tabs[app.tab]
        .results()
        .shown_rows()
        .iter()
        .map(|r| {
            r.iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("|")
        })
        .collect()
}

fn table_t() -> ObjectPath {
    ObjectPath::root()
        .child(ObjectKind::Database, "main")
        .child(ObjectKind::Table, "t")
}

/// A saved SQLite connection named `name` to the file `path`.
fn profile(name: &str, path: &Path) -> Profile {
    let mut options = tablecli_core::OptionValues::new();
    options.insert("path".into(), path.display().to_string());
    Profile {
        id: tablecli_store::new_profile_id(),
        name: name.into(),
        adapter: "sqlite".into(),
        options,
        password_command: None,
    }
}

/// An app with the saved connections `profiles`, connected to the first.
async fn app_with(
    dir: &TempDir,
    profiles: Vec<Profile>,
) -> (App, UnboundedReceiver<Msg>, Vec<String>) {
    let ids: Vec<String> = profiles.iter().map(|p| p.id.clone()).collect();
    let mut saved = Profiles::from_text(&dir.0, None).expect("profiles");
    for p in profiles {
        saved.upsert(p).expect("profile");
    }
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let mut app = App::new(
        tx,
        None,
        Some(saved),
        Arc::new(tablecli_store::MemoryStore::default()),
    );
    app.init_connections(Some(crate::connections::StartTarget::Profile(
        ids[0].clone(),
    )));
    until(&mut app, &mut rx, "the first connection", |a| {
        a.active
            .and_then(|s| a.sessions.get(s))
            .is_some_and(|s| s.conn.is_some())
    })
    .await;
    app.dismiss_overlays();
    (app, rx, ids)
}

/// An app connected to the SQLite file `path` given on the command line.
async fn app_on(path: &Path) -> (App, UnboundedReceiver<Msg>) {
    app_on_target("sqlite", &path.display().to_string()).await
}

/// An app connected to `target` (a URL or a path) given on the command
/// line, with adapter `adapter`.
async fn app_on_target(adapter: &str, target: &str) -> (App, UnboundedReceiver<Msg>) {
    app_limited(adapter, target, None).await
}

/// [`app_on_target`], with the row limit `limit` (`--limit`) for queries
/// run from the editor.
async fn app_limited(
    adapter: &str,
    target: &str,
    limit: Option<u64>,
) -> (App, UnboundedReceiver<Msg>) {
    let adapter = crate::registry::by_id(adapter).expect("adapter");
    let parsed = adapter.parse_target(target).expect("target");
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

/// Opens table `t` of the connected session in a tab, as `Enter` on it in
/// the catalog does, and waits for its rows and keys.
async fn open_t(app: &mut App, rx: &mut UnboundedReceiver<Msg>) {
    open_table(app, rx, table_t()).await;
}

/// [`open_t`] for the table at `path`.
async fn open_table(app: &mut App, rx: &mut UnboundedReceiver<Msg>, path: ObjectPath) {
    let session = app.active.expect("connected");
    app.open_path_in_tab(session, path.clone(), "t".into());
    idle(app, rx).await;
    until(app, rx, "the table's keys", |a| {
        a.structure(session, &path).is_some()
    })
    .await;
}

/// The error in the status line, or "".
fn error(app: &App) -> String {
    match &app.status {
        Some(crate::app::Outcome::Error(e)) => e.clone(),
        _ => String::new(),
    }
}

/// The message of the confirmation shown, if one is.
fn confirm_text(app: &App) -> Option<String> {
    match &app.overlay {
        Some(Overlay::Confirm { message, .. }) => Some(message.clone()),
        _ => None,
    }
}

/// 25.9: a tab opened on connection A, run again with the catalog on
/// connection B (the same schema), shows B's rows; they can't be edited
/// as if they were A's, and neither file changes.
#[tokio::test]
async fn rows_run_on_another_connection_are_not_edited_on_the_first() {
    let dir = TempDir::new("edit-other-db");
    let (a_path, b_path) = (dir.join("a.db"), dir.join("b.db"));
    let a = open(&a_path).await;
    let b = open(&b_path).await;
    for (conn, name) in [(&a, "a-one"), (&b, "b-one")] {
        exec(
            conn.as_ref(),
            "create table t(id integer primary key, name text)",
        )
        .await;
        exec(
            conn.as_ref(),
            &format!("insert into t values (1, '{name}')"),
        )
        .await;
    }
    let (mut app, mut rx, _) =
        app_with(&dir, vec![profile("a", &a_path), profile("b", &b_path)]).await;
    let session_a = app.active.expect("connected");
    open_t(&mut app, &mut rx).await;
    assert_eq!(shown(&app), ["1|a-one"]);

    // The catalog: the cursor to connection b (the last entry), which
    // connects it.
    app.set_focus(Focus::Catalog);
    typing(&mut app, "Gl");
    let session_b = app.active.expect("a connection");
    assert_ne!(session_b, session_a, "the catalog cursor is on b");
    until(&mut app, &mut rx, "connection b", |a| {
        a.sessions[session_b].conn.is_some()
    })
    .await;
    // The tab's query again (`R` in the editor): b's rows.
    app.set_focus(Focus::Editor);
    typing(&mut app, "\x1bR");
    idle(&mut app, &mut rx).await;
    assert_eq!(shown(&app), ["1|b-one"], "{:?}", app.status);

    // An edit is refused, with a message that says why.
    app.set_focus(Focus::Results);
    typing(&mut app, "le");
    assert!(
        !matches!(app.overlay, Some(Overlay::EditCell { .. })),
        "the cell editor opened on rows from b for a table of a"
    );
    let status = error(&app);
    assert!(
        status.contains("from \"b\", not \"a\" where the table was opened"),
        "{status}"
    );
    typing(&mut app, "w");
    assert_eq!(confirm_text(&app), None, "no review of edits to a");
    // Nothing reached either file.
    assert_eq!(
        rows(a.as_ref(), "select id, name from t").await,
        ["1|a-one"]
    );
    assert_eq!(
        rows(b.as_ref(), "select id, name from t").await,
        ["1|b-one"]
    );

    // Back on a (the first entry of the catalog), the same query shows the
    // table's rows again, and the review names the connection.
    app.set_focus(Focus::Catalog);
    typing(&mut app, "g");
    assert_eq!(app.active, Some(session_a));
    app.set_focus(Focus::Editor);
    typing(&mut app, "\x1bR");
    idle(&mut app, &mut rx).await;
    assert_eq!(shown(&app), ["1|a-one"]);
    app.set_focus(Focus::Results);
    typing(&mut app, "le\x08\x08\x08\x08\x08EDITED\nw");
    let review = confirm_text(&app).expect("the review");
    assert!(
        review.starts_with("Apply 1 change to \"main\".\"t\" on a?"),
        "{review}"
    );
    typing(&mut app, "y");
    idle(&mut app, &mut rx).await;
    assert_eq!(
        rows(a.as_ref(), "select id, name from t").await,
        ["1|EDITED"]
    );
    assert_eq!(
        rows(b.as_ref(), "select id, name from t").await,
        ["1|b-one"]
    );
}

/// 25.9: applying edits on a production connection asks what running the
/// statements would ask; declining applies nothing and keeps the edits.
#[tokio::test]
async fn applying_edits_on_production_asks_first() {
    let dir = TempDir::new("edit-prod");
    let path = dir.join("p.db");
    let conn = open(&path).await;
    exec(
        conn.as_ref(),
        "create table t(id integer primary key, name text)",
    )
    .await;
    exec(conn.as_ref(), "insert into t values (1, 'one')").await;
    let mut prod = profile("live", &path);
    prod.options
        .insert(crate::protect::ENVIRONMENT_OPTION.into(), "prod".into());
    let (mut app, mut rx, _) = app_with(&dir, vec![prod]).await;
    open_t(&mut app, &mut rx).await;
    typing(&mut app, "le\x08\x08\x08two\nw");
    let review = confirm_text(&app).expect("the review");
    assert!(review.contains("on PROD live?"), "{review}");
    typing(&mut app, "y");
    let prompt = confirm_text(&app).expect("the production prompt");
    assert!(prompt.starts_with("Run on PROD live?"), "{prompt}");
    assert!(prompt.contains("UPDATE"), "{prompt}");
    // Declined: nothing ran, the edit is still there to apply.
    typing(&mut app, "\x1b");
    idle(&mut app, &mut rx).await;
    assert_eq!(
        rows(conn.as_ref(), "select id, name from t").await,
        ["1|one"]
    );
    assert_eq!(app.tabs[app.tab].results().pending().count(), 1);
    // Both answered: applied.
    typing(&mut app, "wyy");
    idle(&mut app, &mut rx).await;
    assert_eq!(
        rows(conn.as_ref(), "select id, name from t").await,
        ["1|two"]
    );
    assert_eq!(app.tabs[app.tab].results().pending().count(), 0);
}

/// 25.10: a number typed into a numeric cell reaches the SQL digit for
/// digit, not through a 64-bit float.
#[tokio::test]
async fn a_typed_number_is_written_as_typed() {
    let dir = TempDir::new("edit-number");
    let path = dir.join("n.db");
    let conn = open(&path).await;
    exec(
        conn.as_ref(),
        "create table t(id integer primary key, d decimal(30,10), n numeric)",
    )
    .await;
    exec(conn.as_ref(), "insert into t values (1, 1.5, 2)").await;
    let (mut app, mut rx) = app_on(&path).await;
    open_t(&mut app, &mut rx).await;
    typing(&mut app, "le\x08\x08\x08123456789.123456789\n");
    typing(&mut app, "le\x08\x0812345678901234567890\n");
    typing(&mut app, "w");
    let review = confirm_text(&app).expect("the review");
    assert!(
        review.contains(
            "SET \"d\" = 123456789.123456789, \"n\" = 12345678901234567890 WHERE \"id\" = 1"
        ),
        "{review}"
    );
    typing(&mut app, "\x1b");
    // Text that isn't a number stays quoted.
    typing(
        &mut app,
        "e\x08\x08\x08\x08\x08\x08\x08\x08\x08\x08\x08\x08\x08\x08\x08\x08\x08\x08\x08\x081 or 1=1\nw",
    );
    let review = confirm_text(&app).expect("the review");
    assert!(review.contains("\"n\" = '1 or 1=1'"), "{review}");
}

/// 25.10: opening a cell and pressing Enter without a change changes
/// nothing: a decimal isn't turned into another number, and a BLOB isn't
/// replaced by its display text; a BLOB can't be edited in the cell, and
/// stays a BLOB when another column of its row is applied.
#[tokio::test]
async fn enter_without_a_change_leaves_no_edit() {
    let dir = TempDir::new("edit-unchanged");
    let path = dir.join("u.db");
    let conn = open(&path).await;
    exec(
        conn.as_ref(),
        "create table t(id integer primary key, d decimal(30,10), b blob, name text)",
    )
    .await;
    exec(
        conn.as_ref(),
        "insert into t values (1, 0.1, X'00010203', 'one')",
    )
    .await;
    let (mut app, mut rx) = app_on(&path).await;
    open_t(&mut app, &mut rx).await;
    // The decimal: opened, Enter.
    typing(&mut app, "le\n");
    assert_eq!(app.tabs[app.tab].results().pending().count(), 0);
    // The BLOB: opening it says how to change it instead.
    typing(&mut app, "le");
    assert!(
        !matches!(app.overlay, Some(Overlay::EditCell { .. })),
        "a binary value opened as text"
    );
    let status = error(&app);
    assert!(status.contains("UPDATE"), "{status}");
    typing(&mut app, "\n\x1b");
    assert_eq!(app.tabs[app.tab].results().pending().count(), 0);
    // Another column of the row, applied: the BLOB is untouched.
    typing(&mut app, "le\x08\x08\x08uno\nwy");
    idle(&mut app, &mut rx).await;
    assert_eq!(
        rows(conn.as_ref(), "select typeof(b), hex(b), name from t").await,
        ["blob|00010203|uno"],
        "{:?}",
        app.status
    );
}

/// 25.10: Postgres sends a `numeric` as its exact text: opened and left,
/// it is no change; typed, it is written as typed.
#[cfg(feature = "postgres")]
#[tokio::test]
async fn a_postgres_decimal_is_kept_exactly() {
    let Some((db, other)) = crate::testdb::postgres().await else {
        return;
    };
    let schema = format!("tablecli_edit_decimal_{}", std::process::id());
    exec(
        other.as_ref(),
        &format!("drop schema if exists {schema} cascade"),
    )
    .await;
    exec(other.as_ref(), &format!("create schema {schema}")).await;
    exec(
        other.as_ref(),
        &format!("create table {schema}.t(id int primary key, d numeric(30,10))"),
    )
    .await;
    exec(
        other.as_ref(),
        &format!("insert into {schema}.t values (1, 1.5)"),
    )
    .await;
    let (mut app, mut rx) = app_on_target("postgres", &db.url).await;
    let path = ObjectPath::root()
        .child(ObjectKind::Schema, &schema)
        .child(ObjectKind::Table, "t");
    open_table(&mut app, &mut rx, path).await;
    assert_eq!(shown(&app), ["1|1.5000000000"]);
    typing(&mut app, "le\n");
    assert_eq!(
        app.tabs[app.tab].results().pending().count(),
        0,
        "Enter without a change"
    );
    typing(
        &mut app,
        "e\x08\x08\x08\x08\x08\x08\x08\x08\x08\x08\x08\x08123456789.123456789\nwy",
    );
    idle(&mut app, &mut rx).await;
    assert_eq!(
        rows(other.as_ref(), &format!("select d::text from {schema}.t")).await,
        ["123456789.1234567890"],
        "{:?}",
        app.status
    );
    exec(other.as_ref(), &format!("drop schema {schema} cascade")).await;
}

/// 25.11: a row deleted by another connection before the apply: the
/// `UPDATE` for it changes nothing, so the transaction is rolled back (the
/// other row's change too), the edits stay, and the status line names the
/// statement.
#[tokio::test]
async fn an_update_that_changes_no_row_is_not_applied() {
    let dir = TempDir::new("edit-gone");
    let path = dir.join("g.db");
    let conn = open(&path).await;
    exec(
        conn.as_ref(),
        "create table t(id integer primary key, name text)",
    )
    .await;
    exec(conn.as_ref(), "insert into t values (1, 'one'), (2, 'two')").await;
    let (mut app, mut rx) = app_on(&path).await;
    let session = app.active.expect("connected");
    open_t(&mut app, &mut rx).await;
    typing(&mut app, "le\x08\x08\x08uno\n");
    typing(&mut app, "je\x08\x08\x08dos\n");
    assert_eq!(app.tabs[app.tab].results().pending().count(), 2);
    exec(conn.as_ref(), "delete from t where id = 2").await;
    typing(&mut app, "wy");
    idle(&mut app, &mut rx).await;
    let status = error(&app);
    assert!(
        status.contains("Not applied, nothing was changed")
            && status.contains("WHERE \"id\" = 2 changed no row"),
        "{status}"
    );
    assert_eq!(app.tabs[app.tab].results().pending().count(), 2);
    assert!(!app.tx_state(session).open, "no transaction left open");
    assert_eq!(
        rows(conn.as_ref(), "select id, name from t").await,
        ["1|one"]
    );
}

/// 25.11: MySQL counts the rows an `UPDATE` matched, as the other
/// databases do, not only those whose value differed: setting a cell to a
/// value equal to the stored one (`1.5` for `1.50`) is applied, not
/// taken for a row that is gone.
#[cfg(feature = "mysql")]
#[tokio::test]
async fn a_mysql_update_to_an_equal_value_is_applied() {
    let Some((db, other)) = crate::testdb::mysql().await else {
        return;
    };
    let name = format!("tablecli_edit_equal_{}", std::process::id());
    exec(other.as_ref(), &format!("drop database if exists {name}")).await;
    exec(other.as_ref(), &format!("create database {name}")).await;
    exec(
        other.as_ref(),
        &format!("create table {name}.t(id int primary key, d decimal(10,2))"),
    )
    .await;
    exec(
        other.as_ref(),
        &format!("insert into {name}.t values (1, 1.50)"),
    )
    .await;
    let (mut app, mut rx) = app_on_target("mysql", &db.url).await;
    let path = ObjectPath::root()
        .child(ObjectKind::Database, &name)
        .child(ObjectKind::Table, "t");
    open_table(&mut app, &mut rx, path).await;
    assert_eq!(shown(&app), ["1|1.50"]);
    typing(&mut app, "le\x08\x08\x08\x081.5\nwy");
    idle(&mut app, &mut rx).await;
    assert_eq!(error(&app), "");
    assert_eq!(app.tabs[app.tab].results().pending().count(), 0);
    exec(other.as_ref(), &format!("drop database {name}")).await;
}

/// 25.11: what counts as one row: a count of one; more is reported; no
/// count is none where the connection's adapter reports counts above zero
/// only, and unknown (applied) where it may report none at all.
#[test]
fn each_generated_statement_must_change_one_row() {
    use crate::app::OneRowEach;
    let done = |rows_affected| tablecli_core::ExecSummary {
        has_result_set: false,
        rows: 0,
        truncated: false,
        rows_affected,
        memory_capped: false,
        messages_dropped: 0,
    };
    let check = OneRowEach {
        statements: 1..3,
        missing_count_is_zero: true,
    };
    let sql = "UPDATE t SET a = 1 WHERE id = 2";
    assert_eq!(check.violation(1, sql, &done(Some(1))), None);
    assert_eq!(
        check.violation(2, sql, &done(Some(2))).as_deref(),
        Some("UPDATE t SET a = 1 WHERE id = 2 changed 2 rows, not one")
    );
    assert!(
        check
            .violation(1, sql, &done(None))
            .is_some_and(|why| why.contains("changed no row"))
    );
    assert_eq!(
        check.violation(0, "BEGIN", &done(None)),
        None,
        "not checked"
    );
    assert_eq!(
        check.violation(3, "COMMIT", &done(None)),
        None,
        "not checked"
    );
    let unknown = OneRowEach {
        statements: 0..1,
        missing_count_is_zero: false,
    };
    assert_eq!(unknown.violation(0, sql, &done(None)), None);
    assert!(unknown.violation(0, sql, &done(Some(0))).is_some());
}

/// 25.12: `s` on a browsed table with an unapplied edit asks first;
/// declined, the tab is as it was (the edit can be reviewed, the editor
/// holds the query that ran, the next run is recorded as usual); accepted,
/// the sort runs. `s` while the tab runs a statement changes nothing.
#[tokio::test]
async fn declining_a_sort_over_unapplied_edits_leaves_the_tab_as_it_was() {
    let dir = TempDir::new("edit-sort");
    let path = dir.join("s.db");
    let conn = open(&path).await;
    exec(
        conn.as_ref(),
        "create table t(id integer primary key, name text)",
    )
    .await;
    exec(conn.as_ref(), "insert into t values (1, 'b'), (2, 'a')").await;
    let (mut app, mut rx) = app_on(&path).await;
    open_t(&mut app, &mut rx).await;
    let query = app.tabs[app.tab].editor.text();
    typing(&mut app, "le\x08c\n");
    assert_eq!(app.tabs[app.tab].results().pending().count(), 1);

    typing(&mut app, "s");
    let question = confirm_text(&app).expect("asks before dropping the edit");
    assert!(question.contains("not applied will be lost"), "{question}");
    typing(&mut app, "\x1b");
    assert_eq!(app.tabs[app.tab].results().pending().count(), 1);
    typing(&mut app, "w");
    let review = confirm_text(&app).unwrap_or_else(|| panic!("no review: {:?}", app.status));
    assert!(review.contains("SET \"name\" = 'c'"), "{review}");
    assert_eq!(
        app.tabs[app.tab].editor.text(),
        query,
        "the editor as it was"
    );
    assert!(!app.tabs[app.tab].quiet, "the next run goes to history");

    // Applied; `s` while the apply runs is refused and changes nothing:
    // the rows read again afterwards are still the table's.
    typing(&mut app, "y");
    assert!(app.tabs[app.tab].running.is_some());
    typing(&mut app, "s");
    idle(&mut app, &mut rx).await;
    assert_eq!(shown(&app), ["1|c", "2|a"]);
    assert!(app.browsing().is_some(), "still the table's rows");
    assert_eq!(app.tabs[app.tab].editor.text(), query);

    // Edited again: yes drops the edit and sorts.
    typing(&mut app, "0le\x08z\n");
    typing(&mut app, "s");
    assert!(confirm_text(&app).is_some());
    typing(&mut app, "y");
    idle(&mut app, &mut rx).await;
    assert_eq!(app.tabs[app.tab].results().pending().count(), 0);
    assert_eq!(shown(&app), ["2|a", "1|c"], "sorted by name on the server");
    assert!(
        app.tabs[app.tab]
            .editor
            .text()
            .contains("ORDER BY \"name\""),
        "{}",
        app.tabs[app.tab].editor.text()
    );
}

/// 25.12: `p` (preview) in the catalog over a tab with an unapplied edit,
/// declined, leaves the tab's edit applicable too.
#[tokio::test]
async fn declining_a_preview_over_unapplied_edits_leaves_the_tab_as_it_was() {
    let dir = TempDir::new("edit-preview");
    let path = dir.join("p.db");
    let conn = open(&path).await;
    exec(
        conn.as_ref(),
        "create table t(id integer primary key, name text)",
    )
    .await;
    exec(conn.as_ref(), "insert into t values (1, 'one')").await;
    let (mut app, mut rx) = app_on(&path).await;
    open_t(&mut app, &mut rx).await;
    typing(&mut app, "le\x08\x08\x08uno\n");
    // The table in the catalog (found with `/`), previewed.
    app.set_focus(Focus::Catalog);
    typing(&mut app, "/");
    // The table itself, not just any hit: the database's node is found
    // before its tables are loaded.
    let t = table_t();
    until(
        &mut app,
        &mut rx,
        "the table in the catalog search",
        |a| matches!(&a.overlay, Some(Overlay::CatalogSearch { hits, .. }) if hits.iter().any(|h| h.path == t)),
    )
    .await;
    typing(&mut app, "t\n");
    assert_eq!(
        app.catalog.selection().map(|s| s.path),
        Some(table_t()),
        "{:?}",
        app.overlay
    );
    typing(&mut app, "p");
    let question = confirm_text(&app).expect("asks before dropping the edit");
    assert!(question.contains("not applied will be lost"), "{question}");
    typing(&mut app, "\x1b");
    app.set_focus(Focus::Results);
    typing(&mut app, "w");
    let review = confirm_text(&app).unwrap_or_else(|| panic!("no review: {:?}", app.status));
    assert!(review.contains("SET \"name\" = 'uno'"), "{review}");
}

/// Every tab is idle.
fn all_idle(app: &App) -> bool {
    app.tabs.iter().all(|t| t.running.is_none())
}

/// A connection of its own to the test Postgres at `url`.
#[cfg(feature = "postgres")]
async fn pg_connect(url: &str) -> Arc<dyn Connection> {
    let adapter = crate::registry::by_id("postgres").expect("postgres");
    let parsed = adapter.parse_target(url).expect("url");
    let config =
        ConnectConfig::new(adapter.options(), parsed.values, parsed.secrets).expect("config");
    adapter.connect(config).await.expect("connect")
}

/// Waits until a session of the test Postgres waits for a lock.
#[cfg(feature = "postgres")]
async fn until_blocked(watcher: &dyn Connection) {
    let deadline = Instant::now() + WAIT;
    loop {
        let waiting = rows(
            watcher,
            "select count(*) from pg_stat_activity where wait_event_type = 'Lock' \
             and datname = current_database()",
        )
        .await;
        if waiting.first().is_some_and(|n| n != "0") {
            return;
        }
        assert!(Instant::now() < deadline, "no session waits for the lock");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// 26.3: two tabs on one Postgres connection share its one session. Tab 2
/// runs a query (Postgres wraps it in a cursor, inside a `BEGIN … COMMIT`
/// of its own) that a third connection holds still; tab 1 applies two
/// edits meanwhile, the second of which breaks a check. All of tab 1's
/// edits are applied or none, and the message says which: the apply waits
/// for tab 2's run to end. (Before, tab 2's `COMMIT` often committed the
/// first edit, and the message said nothing was changed.) The runtime has
/// several threads, as the application's does: the interleaving that
/// commits depends on it.
#[cfg(feature = "postgres")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_apply_and_a_run_in_another_tab_take_turns_on_one_postgres_session() {
    let Some((db, other)) = crate::testdb::postgres().await else {
        return;
    };
    let schema = format!("tablecli_turns_{}", std::process::id());
    for sql in [
        format!("drop schema if exists {schema} cascade"),
        format!("create schema {schema}"),
        format!("create table {schema}.t(id int primary key, n int check (n < 10))"),
        format!("insert into {schema}.t values (1, 1), (2, 2)"),
        format!("create table {schema}.gate(id int primary key)"),
        format!("insert into {schema}.gate values (1)"),
    ] {
        exec(other.as_ref(), &sql).await;
    }
    let watcher = pg_connect(&db.url).await;
    // A row limit, as the application has by default: Postgres reads a
    // query run from the editor through a cursor.
    let (mut app, mut rx) = app_limited("postgres", &db.url, Some(1000)).await;
    let path = ObjectPath::root()
        .child(ObjectKind::Schema, &schema)
        .child(ObjectKind::Table, "t");
    open_table(&mut app, &mut rx, path).await;
    let first = app.tab;
    // Row 1: n → 5 (fine); row 2: n → 50 (breaks the check).
    typing(&mut app, "le\x08\x08\x085\n");
    typing(&mut app, "je\x08\x08\x0850\n");
    assert_eq!(app.tabs[first].results().pending().count(), 2);

    // A third connection holds the gate's row; tab 2 waits for it.
    exec(other.as_ref(), "begin").await;
    exec(
        other.as_ref(),
        &format!("select id from {schema}.gate for update"),
    )
    .await;
    app.new_tab(None);
    let second = app.tab;
    app.run(vec![format!("select id from {schema}.gate for update")]);
    assert!(app.tabs[second].running.is_some(), "{:?}", app.status);
    until_blocked(watcher.as_ref()).await;

    // Tab 1 applies its edits while tab 2's query is held.
    app.select_tab(first);
    app.set_focus(Focus::Results);
    typing(&mut app, "w");
    assert!(confirm_text(&app).is_some(), "{:?}", app.status);
    typing(&mut app, "y");
    // It waits for its turn, and says so; nothing of it is sent.
    assert!(
        app.tabs[first]
            .running
            .as_ref()
            .is_some_and(|r| r.waiting.is_some()),
        "{:?}",
        app.status
    );
    // Time is the subject: while tab 2's query is held, the apply keeps
    // waiting however long that lasts; half a second stands for it.
    crate::test_support::pump_for(&mut app, &mut rx, Duration::from_millis(500)).await;
    assert!(
        app.tabs[first]
            .running
            .as_ref()
            .is_some_and(|r| r.waiting.is_some()),
        "still waiting"
    );
    exec(other.as_ref(), "commit").await;
    until(&mut app, &mut rx, "both tabs to finish", all_idle).await;

    let status = error(&app);
    let stored = rows(
        other.as_ref(),
        &format!("select id, n from {schema}.t order by id"),
    )
    .await;
    assert_eq!(
        stored,
        ["1|1", "2|2"],
        "an edit was committed; the status line says: {status}"
    );
    assert!(
        status.contains("Not applied, nothing was changed") && status.contains("check"),
        "{status}"
    );
    assert_eq!(app.tabs[first].results().pending().count(), 2);
    exec(other.as_ref(), &format!("drop schema {schema} cascade")).await;
}

/// 26.3: on SQLite (whose adapter already runs one statement at a time),
/// Esc in a tab whose run waits for the connection gives up the wait; it
/// used to cancel the other tab's statement.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn esc_on_a_waiting_sqlite_run_leaves_the_running_one_alone() {
    let dir = TempDir::new("turns-esc");
    let path = dir.join("e.db");
    let _ = open(&path).await;
    let (mut app, mut rx) = app_on(&path).await;
    let first = app.tab;
    app.run(vec![
        "with recursive c(n) as (select 1 union all select n + 1 from c where n < 2000000) \
         select count(*) from c"
            .into(),
    ]);
    let second = app.new_tab(None);
    app.run(vec!["select 1".into()]);
    assert!(
        app.tabs[second]
            .running
            .as_ref()
            .is_some_and(|r| r.waiting.is_some()),
        "{:?}",
        app.status
    );
    app.cancel();
    assert!(app.tabs[second].running.is_none());
    until(&mut app, &mut rx, "the first tab's count", |a| {
        a.tabs[first].running.is_none()
    })
    .await;
    app.select_tab(first);
    assert_eq!(shown(&app), ["2000000"], "{:?}", app.status);
}

/// SQLite as a database without transactions (as ClickHouse, DynamoDB and
/// ODBC connections are to tablecli): the same files, the capability off.
struct WithoutTransactions;

static WITHOUT_TRANSACTIONS: tablecli_core::AdapterInfo = tablecli_core::AdapterInfo {
    id: "sqlite-without-transactions",
    name: "SQLite without transactions",
    dialect: tablecli_core::Dialect::Sqlite,
    capabilities: tablecli_core::Capabilities {
        cancel: true,
        ddl: true,
        transactions: false,
        dashboard: tablecli_core::DashboardSupport::None,
        diagram: false,
    },
    url_schemes: &[],
    file_extensions: &[],
};

#[tablecli_core::async_trait]
impl tablecli_core::Adapter for WithoutTransactions {
    fn info(&self) -> &'static tablecli_core::AdapterInfo {
        &WITHOUT_TRANSACTIONS
    }

    fn options(&self) -> &'static [tablecli_core::OptionSpec] {
        crate::registry::by_id("sqlite").expect("sqlite").options()
    }

    fn parse_target(&self, target: &str) -> Option<tablecli_core::ParsedTarget> {
        crate::registry::by_id("sqlite")?.parse_target(target)
    }

    async fn connect(&self, config: ConnectConfig) -> tablecli_core::Result<Arc<dyn Connection>> {
        crate::registry::by_id("sqlite")
            .expect("sqlite")
            .connect(config)
            .await
    }
}

/// An app connected to the SQLite file `path` through
/// [`WithoutTransactions`].
async fn app_without_transactions(path: &Path) -> (App, UnboundedReceiver<Msg>) {
    let adapter: &'static dyn tablecli_core::Adapter = &WithoutTransactions;
    let parsed = adapter
        .parse_target(&path.display().to_string())
        .expect("target");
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

/// 26.4: on a connection without transactions the edits run one by one;
/// when the second fails, the first stays applied, and the message says
/// so. The rows are read again (the changes not made are made again by
/// hand).
#[tokio::test]
async fn an_apply_without_a_transaction_says_what_was_applied() {
    let dir = TempDir::new("edit-no-tx");
    let path = dir.join("n.db");
    let conn = open(&path).await;
    exec(
        conn.as_ref(),
        "create table t(id integer primary key, n integer check (n < 10))",
    )
    .await;
    exec(conn.as_ref(), "insert into t values (1, 1), (2, 2), (3, 3)").await;
    let (mut app, mut rx) = app_without_transactions(&path).await;
    open_t(&mut app, &mut rx).await;
    // Row 1: n → 5 (fine); row 2: n → 50 (breaks the check); row 3: n → 6.
    typing(&mut app, "le\x08\x08\x085\n");
    typing(&mut app, "je\x08\x08\x0850\n");
    typing(&mut app, "je\x08\x08\x086\n");
    typing(&mut app, "w");
    let review = confirm_text(&app).expect("the review");
    assert!(review.contains("no transactions"), "{review}");
    typing(&mut app, "y");
    idle(&mut app, &mut rx).await;

    assert_eq!(
        rows(conn.as_ref(), "select id, n from t order by id").await,
        ["1|5", "2|2", "3|3"],
        "the first change was made, the others not"
    );
    let status = error(&app);
    assert!(
        status.starts_with("Partly applied")
            && status.contains("CHECK")
            && status.contains("1 of 3 changes were made")
            && status.contains("the other 2 were not"),
        "{status}"
    );
    assert_eq!(
        app.tabs[app.tab].results().pending().count(),
        0,
        "the rows are read again"
    );
    assert_eq!(shown(&app), ["1|5", "2|2", "3|3"]);

    // The first change failing: nothing was made, the edits are kept.
    typing(&mut app, "g0le\x08\x08\x0870\n");
    typing(&mut app, "je\x08\x08\x087\n");
    typing(&mut app, "wy");
    idle(&mut app, &mut rx).await;
    let status = error(&app);
    assert!(
        status.contains("Not applied, nothing was changed") && status.contains("CHECK"),
        "{status}"
    );
    assert_eq!(app.tabs[app.tab].results().pending().count(), 2);
    assert_eq!(
        rows(conn.as_ref(), "select id, n from t order by id").await,
        ["1|5", "2|2", "3|3"]
    );
}

/// 39.6: a ClickHouse row isn't edited or deleted in the grid (a key
/// doesn't make rows unique, and a change is a mutation): `e` and `d`
/// open a panel with the `ALTER TABLE … UPDATE` (`DELETE`) for the row the
/// cursor is on, named by the sorting key; Enter puts it in a new tab,
/// and nothing is sent. Run by the test, the statement changes exactly
/// the value it was written for. Read-only mode says so first.
#[cfg(feature = "clickhouse")]
#[tokio::test]
async fn a_clickhouse_row_is_changed_by_the_mutation_the_panel_writes() {
    let Some((db, other)) = crate::testdb::clickhouse().await else {
        return;
    };
    let name = format!("tablecli_edit_ch_{}", std::process::id());
    exec(other.as_ref(), &format!("DROP DATABASE IF EXISTS {name}")).await;
    exec(other.as_ref(), &format!("CREATE DATABASE {name}")).await;
    exec(
        other.as_ref(),
        &format!(
            "CREATE TABLE {name}.t (k UInt32, ts DateTime, v String, f Float64) \
             ENGINE = MergeTree ORDER BY (k, ts)"
        ),
    )
    .await;
    exec(
        other.as_ref(),
        &format!(
            "INSERT INTO {name}.t VALUES (1, '2026-01-01 00:00:00', 'a', 0.5), \
             (1, '2026-01-02 00:00:00', 'it''s \\\\ b', 1.5), (2, '2026-01-03 00:00:00', 'c', 2.5)"
        ),
    )
    .await;
    let table = |sql: &str| sql.replace("{T}", &format!("{name}.t"));
    let (mut app, mut rx) = app_on_target("clickhouse", &db.url).await;
    let path = ObjectPath::root()
        .child(ObjectKind::Database, &name)
        .child(ObjectKind::Table, "t");
    open_table(&mut app, &mut rx, path).await;
    let before = rows(other.as_ref(), &table("SELECT * FROM {T} ORDER BY k, ts")).await;
    assert_eq!(before.len(), 3);
    assert_eq!(shown(&app), before, "the grid in the table's order");

    // `e` on the second row's `v`.
    app.tabs[app.tab].results_mut().jump_to(1, 2);
    typing(&mut app, "e");
    let Some(Overlay::Mutation(m)) = app.overlay.clone() else {
        panic!("the panel: {:?} {:?}", app.overlay, app.status);
    };
    let q = format!("`{name}`.`t`");
    assert_eq!(
        m.written.statement,
        format!(
            "ALTER TABLE {q}\nUPDATE `v` = 'it\\'s \\\\ b'\n\
             WHERE `k` = 1 AND `ts` = '2026-01-02 00:00:00'"
        )
    );
    assert_eq!(m.written.by_key, ["k", "ts"]);
    assert_eq!(app.tabs[app.tab].results().pending().count(), 0);
    // Enter: in a new tab, not run.
    let tabs = app.tabs.len();
    key(&mut app, KeyCode::Enter);
    assert_eq!(app.tabs.len(), tabs + 1);
    assert_eq!(
        app.tabs[app.tab].editor.text(),
        format!("{};", m.written.statement)
    );
    assert!(app.tabs[app.tab].running.is_none());
    // `d` on the third row.
    app.select_tab(app.tab - 1);
    app.set_focus(Focus::Results);
    app.tabs[app.tab].results_mut().jump_to(2, 0);
    typing(&mut app, "d");
    let Some(Overlay::Mutation(d)) = app.overlay.clone() else {
        panic!("the panel: {:?} {:?}", app.overlay, app.status);
    };
    assert_eq!(
        d.written.statement,
        format!("ALTER TABLE {q}\nDELETE WHERE `k` = 2 AND `ts` = '2026-01-03 00:00:00'")
    );
    key(&mut app, KeyCode::Esc);
    assert!(app.overlay.is_none());
    assert_eq!(app.tabs[app.tab].results().pending().count(), 0);
    // Nothing was sent.
    assert_eq!(
        rows(other.as_ref(), &table("SELECT * FROM {T} ORDER BY k, ts")).await,
        before
    );
    assert_eq!(
        rows(
            other.as_ref(),
            &format!("SELECT count() FROM system.mutations WHERE database = '{name}'")
        )
        .await,
        ["0"]
    );
    // Run by hand (waiting for the mutation here only), they change
    // exactly what they were written for.
    let sync = " SETTINGS mutations_sync = 1";
    exec(
        other.as_ref(),
        &format!(
            "{}{sync}",
            m.written
                .statement
                .replace("UPDATE `v` = 'it\\'s \\\\ b'", "UPDATE `v` = 'B'")
        ),
    )
    .await;
    exec(other.as_ref(), &format!("{}{sync}", d.written.statement)).await;
    assert_eq!(
        rows(other.as_ref(), &table("SELECT v FROM {T} ORDER BY k, ts")).await,
        ["a", "B"]
    );

    // Read-only: its message comes first, as on every database.
    app.read_only = true;
    typing(&mut app, "e");
    assert!(app.overlay.is_none());
    assert!(error(&app).contains("Read-only"), "{}", error(&app));
    exec(other.as_ref(), &format!("DROP DATABASE {name}")).await;
}

/// 39.6: rows are added to a ClickHouse table: the review names the
/// `INSERT` and says it can't be rolled back; cells left empty are left
/// out (the table's defaults apply), a `MATERIALIZED` column is never in
/// it, values are ClickHouse literals for the common types, a duplicated
/// row's array and map are written as ClickHouse literals, and a row left
/// empty is all defaults. Rows added are edited and dropped without a
/// key; the table's own rows still open the panel.
#[cfg(feature = "clickhouse")]
#[tokio::test]
async fn rows_are_inserted_into_a_clickhouse_table_with_its_defaults() {
    let Some((db, other)) = crate::testdb::clickhouse().await else {
        return;
    };
    let name = format!("tablecli_insert_ch_{}", std::process::id());
    exec(other.as_ref(), &format!("DROP DATABASE IF EXISTS {name}")).await;
    exec(other.as_ref(), &format!("CREATE DATABASE {name}")).await;
    exec(
        other.as_ref(),
        &format!(
            "CREATE TABLE {name}.t (id UInt64, ts DateTime64(3), name String, \
             n Nullable(Int32), tags Array(String), m Map(String, UInt8), ok Bool, \
             kind Enum8('a' = 1, 'b' = 2), ip IPv4, u UUID, d Decimal(9, 2), \
             day Date MATERIALIZED toDate(ts), cnt UInt32 DEFAULT 42, \
             label LowCardinality(String) DEFAULT 'none') \
             ENGINE = MergeTree ORDER BY (id, ts)"
        ),
    )
    .await;
    exec(
        other.as_ref(),
        &format!(
            "INSERT INTO {name}.t (id, ts, name, tags, m, ok, kind, ip, u, d) VALUES \
             (1, '2026-01-02 03:04:05.678', 'ada', ['a', 'it''s'], {{'k': 5}}, true, 'a', \
             '1.2.3.4', '61f0c404-5cb3-11e7-907b-a6006ad3dba0', 12.50)"
        ),
    )
    .await;
    let (mut app, mut rx) = app_on_target("clickhouse", &db.url).await;
    let path = ObjectPath::root()
        .child(ObjectKind::Database, &name)
        .child(ObjectKind::Table, "t");
    open_table(&mut app, &mut rx, path).await;
    assert_eq!(shown(&app).len(), 1);
    let columns: Vec<String> = app.tabs[app.tab]
        .results()
        .columns()
        .iter()
        .map(|c| c.name.clone())
        .collect();
    assert!(!columns.contains(&"day".to_owned()), "{columns:?}");
    let col = |c: &str| columns.iter().position(|n| n == c).expect(c);
    // Edits a cell of row `row`: Backspace clears what was there.
    let set = |app: &mut App, row: usize, c: &str, text: &str| {
        app.tabs[app.tab].results_mut().jump_to(row, col(c));
        typing(app, "e");
        assert!(
            matches!(app.overlay, Some(Overlay::EditCell { .. })),
            "{c}: {:?} {:?}",
            app.overlay,
            app.status
        );
        typing(app, &format!("{}\n", text));
    };

    // The table's row: the panel, as before.
    app.tabs[app.tab].results_mut().jump_to(0, col("name"));
    typing(&mut app, "e");
    assert!(matches!(app.overlay, Some(Overlay::Mutation(_))));
    key(&mut app, KeyCode::Esc);

    // A new row, some cells typed, the rest left to the defaults.
    typing(&mut app, "a");
    assert_eq!(app.tabs[app.tab].results().pending().count(), 1);
    for (c, text) in [
        ("id", "5"),
        ("ts", "2026-02-03 04:05:06.789"),
        ("name", "it's \\ x"),
        ("tags", "['p','q']"),
        ("ok", "true"),
        ("kind", "b"),
        ("ip", "10.0.0.1"),
        ("u", "00000000-0000-0000-0000-000000000005"),
        ("d", "1.25"),
    ] {
        set(&mut app, 1, c, text);
    }
    typing(&mut app, "w");
    let review = confirm_text(&app).expect("the review");
    let q = format!("`{name}`.`t`");
    let insert = format!(
        "INSERT INTO {q} (`id`, `ts`, `name`, `tags`, `ok`, `kind`, `ip`, `u`, `d`) VALUES \
         (5, '2026-02-03 04:05:06.789', 'it\\'s \\\\ x', '[\\'p\\',\\'q\\']', 'true', 'b', \
         '10.0.0.1', '00000000-0000-0000-0000-000000000005', 1.25)"
    );
    assert!(review.contains(&insert), "{insert}\nin\n{review}");
    assert!(review.contains("can't be rolled back"), "{review}");
    assert!(
        !review.contains("`day`") && !review.contains("`cnt`"),
        "{review}"
    );
    typing(&mut app, "y");
    idle(&mut app, &mut rx).await;
    let select = |cols: &str, filter: &str| {
        format!("SELECT {cols} FROM {name}.t WHERE {filter} ORDER BY id, ts")
    };
    assert_eq!(
        rows(
            other.as_ref(),
            &select(
                "id, name, n, tags, m, ok, kind, ip, d, day, cnt, label",
                "id = 5"
            )
        )
        .await,
        ["5|it's \\ x|NULL|[\"p\",\"q\"]|{}|true|b|10.0.0.1|1.25|2026-02-03|42|none"],
        "{:?}",
        app.status
    );
    assert_eq!(app.tabs[app.tab].results().pending().count(), 0);
    assert_eq!(shown(&app).len(), 2, "read again");

    // A duplicate of the first row: its array and map as literals.
    app.tabs[app.tab].results_mut().jump_to(0, 0);
    typing(&mut app, "D");
    typing(&mut app, "w");
    let review = confirm_text(&app).expect("the review");
    assert!(
        review.contains("['a', 'it\\'s'], {'k': 5}, TRUE, 'a', '1.2.3.4'"),
        "{review}"
    );
    typing(&mut app, "y");
    idle(&mut app, &mut rx).await;
    assert_eq!(
        rows(other.as_ref(), &select("id, tags, m, d, cnt", "id = 1")).await,
        [
            "1|[\"a\",\"it's\"]|{\"k\":5}|12.50|42",
            "1|[\"a\",\"it's\"]|{\"k\":5}|12.50|42"
        ],
        "{:?}",
        app.status
    );

    // A row left empty: every column's default. One added and dropped
    // again (`d`) is not inserted.
    typing(&mut app, "a");
    typing(&mut app, "a");
    typing(&mut app, "d");
    assert_eq!(app.tabs[app.tab].results().pending().count(), 1);
    typing(&mut app, "w");
    let review = confirm_text(&app).expect("the review");
    assert!(
        review.contains(&format!("INSERT INTO {q} (`id`) VALUES (DEFAULT)")),
        "{review}"
    );
    typing(&mut app, "y");
    idle(&mut app, &mut rx).await;
    assert_eq!(
        rows(other.as_ref(), &select("id, name, cnt, label", "id = 0")).await,
        ["0||42|none"],
        "{:?}",
        app.status
    );
    exec(other.as_ref(), &format!("DROP DATABASE {name}")).await;
}

/// 39.6: a table without a primary key takes new rows (they need no key
/// to be written), edited before they are; its own rows are still not
/// edited or deleted, and say why in the status line (no panel there).
#[tokio::test]
async fn a_table_without_a_key_takes_new_rows_and_keeps_its_own() {
    let dir = TempDir::new("insert-no-key");
    let path = dir.join("k.db");
    let other = open(&path).await;
    exec(
        other.as_ref(),
        "create table t(name text, n integer default 7)",
    )
    .await;
    exec(other.as_ref(), "insert into t values ('ada', 1)").await;
    let (mut app, mut rx) = app_on(&path).await;
    open_t(&mut app, &mut rx).await;
    typing(&mut app, "e");
    assert!(app.overlay.is_none());
    assert!(error(&app).contains("no primary key"), "{}", error(&app));
    typing(&mut app, "d");
    assert!(error(&app).contains("no primary key"), "{}", error(&app));
    assert_eq!(app.tabs[app.tab].results().pending().count(), 0);
    typing(&mut app, "a");
    app.tabs[app.tab].results_mut().jump_to(1, 0);
    typing(&mut app, "ebob\n");
    typing(&mut app, "w");
    let review = confirm_text(&app).expect("the review");
    assert!(
        review.contains("INSERT INTO \"main\".\"t\" (\"name\") VALUES ('bob')"),
        "{review}"
    );
    assert!(review.contains("one transaction"), "{review}");
    typing(&mut app, "y");
    idle(&mut app, &mut rx).await;
    assert_eq!(
        rows(other.as_ref(), "select name, n from t order by name").await,
        ["ada|1", "bob|7"],
        "{:?}",
        app.status
    );
}
