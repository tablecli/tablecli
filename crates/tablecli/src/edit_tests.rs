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

/// Opens table `t` of the connected session in a tab, as `Enter` on it in
/// the catalog does, and waits for its rows and keys.
async fn open_t(app: &mut App, rx: &mut UnboundedReceiver<Msg>) {
    let session = app.active.expect("connected");
    app.open_path_in_tab(session, table_t(), "t".into());
    idle(app, rx).await;
    until(app, rx, "the table's keys", |a| {
        a.structure(session, &table_t()).is_some()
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
