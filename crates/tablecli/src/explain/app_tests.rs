//! The way through the application: which statement `X` and `:explain`
//! explain, what is refused before anything is sent, errors, and the
//! overlay a plan opens.

use std::sync::{Arc, Mutex};

use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use tablecli_core::{Column, Dialect, Value};

use crate::app::{Outcome, Overlay};
use crate::erd::tests::Screen;

/// A connection that answers every statement with one plan (or one
/// error) and keeps what it was sent.
struct Planner {
    sent: Arc<Mutex<Vec<String>>>,
    answer: Result<&'static str, String>,
}

#[tablecli_core::async_trait]
impl tablecli_core::Connection for Planner {
    async fn execute(
        &self,
        sql: &str,
        mut sink: tablecli_core::RowSink,
    ) -> tablecli_core::Result<tablecli_core::ExecSummary> {
        self.sent.lock().expect("not poisoned").push(sql.to_owned());
        match &self.answer {
            Ok(plan) => {
                sink.set_columns(vec![Column::new("QUERY PLAN", "json")]);
                let _ = sink.push(vec![Value::text(*plan)]).await;
                Ok(sink.finish(None).await)
            }
            Err(e) => Err(tablecli_core::Error::Query(e.clone())),
        }
    }

    async fn children(
        &self,
        _parent: &tablecli_core::ObjectPath,
    ) -> tablecli_core::Result<Vec<tablecli_core::CatalogEntry>> {
        Ok(Vec::new())
    }
}

const PLAN: &str = include_str!("postgres_plans/19-join3-estimated.json");
const ANALYZED: &str = include_str!("postgres_plans/19-join3-analyzed.json");

/// Connected through `adapter` to a [`Planner`] answering `answer`, with
/// `sql` in the editor; returns what the connection is sent.
async fn screen(
    adapter: &str,
    answer: Result<&'static str, String>,
    sql: &str,
) -> (Screen, Arc<Mutex<Vec<String>>>) {
    let mut s = Screen::new(80, 24, &[]).await;
    let sent = Arc::new(Mutex::new(Vec::new()));
    let session = &mut s.app.sessions[0];
    session.adapter = crate::registry::by_id(adapter).expect("a built-in adapter");
    session.conn = Some(Arc::new(Planner {
        sent: sent.clone(),
        answer,
    }));
    s.app.tabs[s.app.tab].editor.set_text(sql);
    s.app.set_focus(crate::app::Focus::Editor);
    s.draw();
    // Out of insert mode, where `X` and `:` are keys, not text.
    key(&mut s, KeyCode::Esc);
    (s, sent)
}

fn key(s: &mut Screen, code: KeyCode) {
    s.app
        .on_event(Event::Key(KeyEvent::new(code, KeyModifiers::NONE)));
    s.draw();
}

/// `:` and a command, as typed.
fn command(s: &mut Screen, text: &str) {
    key(s, KeyCode::Char(':'));
    for c in text.chars() {
        key(s, KeyCode::Char(c));
    }
    key(s, KeyCode::Enter);
}

fn status(s: &Screen) -> String {
    match &s.app.status {
        Some(Outcome::Error(e) | Outcome::Info(e)) => e.clone(),
        other => format!("{other:?}"),
    }
}

fn sent(log: &Arc<Mutex<Vec<String>>>) -> Vec<String> {
    log.lock().expect("not poisoned").clone()
}

/// `X` explains the statement under the cursor; `:explain` the same; with
/// a selection, its first statement.
#[tokio::test]
async fn x_and_explain_take_the_statement_under_the_cursor_or_the_selections_first() {
    let (mut s, log) = screen(
        "postgres",
        Ok(PLAN),
        "select 1;\nselect * from orders;\nselect 3;",
    )
    .await;
    key(&mut s, KeyCode::Esc);
    s.app.tabs[s.app.tab].editor.jump_to(1, 3);
    key(&mut s, KeyCode::Char('X'));
    s.settle().await;
    assert_eq!(
        sent(&log),
        ["EXPLAIN (FORMAT JSON) select * from orders"],
        "{}",
        status(&s)
    );
    s.app.dismiss_overlays();
    s.app.tabs[s.app.tab].editor.jump_to(2, 0);
    command(&mut s, "explain");
    s.settle().await;
    assert_eq!(sent(&log)[1], "EXPLAIN (FORMAT JSON) select 3");
    s.app.dismiss_overlays();
    // A selection from the middle of the first statement into the third:
    // the selection's first statement, as far as it is selected.
    let editor = &mut s.app.tabs[s.app.tab].editor;
    editor.jump_to(0, 0);
    editor.textarea_mut().start_selection();
    editor.jump_to(2, 4);
    command(&mut s, "explain");
    s.settle().await;
    assert_eq!(sent(&log)[2], "EXPLAIN (FORMAT JSON) select 1");
}

/// `:explain analyze` on a statement that writes is refused on every
/// database, and nothing is sent; a read is sent.
#[tokio::test]
async fn analyze_of_a_write_is_refused_on_every_database() {
    for adapter in crate::registry::adapters() {
        let id = adapter.info().id;
        for write in [
            "delete from orders",
            "update orders set total = 0",
            "insert into orders values (1)",
            "drop table orders",
        ] {
            let (mut s, log) = screen(id, Ok(PLAN), write).await;
            command(&mut s, "explain analyze");
            s.settle().await;
            assert_eq!(
                s.app.status,
                Some(Outcome::Error(format!(
                    "{} runs the statement, so only for reads",
                    adapter.info().dialect.analyze_name()
                ))),
                "{id}: {write}"
            );
            assert!(sent(&log).is_empty(), "{id}: {write}: {:?}", sent(&log));
            assert!(s.app.overlay.is_none(), "{id}");
        }
    }
    // And at the root of it, for every dialect, whether or not an adapter
    // here speaks it.
    for dialect in [
        Dialect::Ansi,
        Dialect::Postgres,
        Dialect::MySql,
        Dialect::Sqlite,
        Dialect::DuckDb,
        Dialect::SqlServer,
        Dialect::ClickHouse,
    ] {
        for write in [
            "delete from t",
            "update t set a = 1",
            "insert into t values (1)",
        ] {
            assert!(
                tablecli_core::read_only_violation(write, dialect).is_some(),
                "{dialect:?}: {write}"
            );
        }
        assert!(tablecli_core::read_only_violation("select * from t", dialect).is_none());
    }
    let (mut s, log) = screen("postgres", Ok(ANALYZED), "select * from orders").await;
    command(&mut s, "explain analyze");
    s.settle().await;
    assert_eq!(
        sent(&log),
        ["EXPLAIN (ANALYZE, FORMAT JSON) select * from orders"]
    );
}

/// Without a connection, or with nothing under the cursor, it says so
/// and sends nothing.
#[tokio::test]
async fn without_a_connection_or_a_statement_it_says_so() {
    let (mut s, log) = screen("postgres", Ok(PLAN), "select 1").await;
    s.app.sessions[0].conn = None;
    key(&mut s, KeyCode::Esc);
    key(&mut s, KeyCode::Char('X'));
    let label = s.app.sessions[0].label.clone();
    assert_eq!(status(&s), format!("{label} is not connected"));
    let (mut s, log2) = screen("postgres", Ok(PLAN), "").await;
    key(&mut s, KeyCode::Esc);
    key(&mut s, KeyCode::Char('X'));
    assert_eq!(status(&s), "No statement under the cursor");
    let mut s = Screen::new(80, 24, &[]).await;
    s.app.sessions.clear();
    s.app.active = None;
    s.app.tabs[s.app.tab].session = None;
    s.app.run_command("explain");
    assert_eq!(status(&s), "Not connected");
    assert!(sent(&log).is_empty() && sent(&log2).is_empty());
}

/// An error from the server is the status, whole and on one line, and
/// on an 80-column screen enough of it shows to read; no overlay opens.
#[tokio::test]
async fn an_error_from_the_server_is_the_status() {
    let error = "ERROR: relation \"ordres\" does not exist at character 15\n\
                 LINE 1: select * from ordres\n                      ^";
    let (mut s, log) = screen("postgres", Err(error.into()), "select * from ordres").await;
    key(&mut s, KeyCode::Char('X'));
    s.settle().await;
    assert_eq!(sent(&log).len(), 1);
    assert_eq!(
        status(&s),
        "Explain: ERROR: relation \"ordres\" does not exist at character 15 \
         LINE 1: select * from ordres ^"
    );
    assert!(matches!(s.app.status, Some(Outcome::Error(_))));
    assert!(s.app.overlay.is_none());
    s.draw();
    let bottom = s.row(23);
    assert!(
        bottom.contains("Explain: ERROR: relation \"ordres\" does not exist at"),
        "{bottom}"
    );
    // A plan that isn't one: the reader's error, the same way.
    let (mut s, _) = screen("postgres", Ok("not json"), "select 1").await;
    key(&mut s, KeyCode::Esc);
    key(&mut s, KeyCode::Char('X'));
    s.settle().await;
    assert!(
        status(&s).starts_with("Explain: expected"),
        "{}",
        status(&s)
    );
}

/// A plan opens the overlay titled for what it is; `c` copies the tree,
/// one line a step; `Esc` closes it.
#[tokio::test]
async fn a_plan_opens_the_overlay_and_copies_as_text() {
    for (analyze, plan, title) in [(false, PLAN, "Plan"), (true, ANALYZED, "Plan (analyzed)")] {
        let (mut s, _) = screen("postgres", Ok(plan), "select * from orders").await;
        command(
            &mut s,
            if analyze {
                "explain analyze"
            } else {
                "explain"
            },
        );
        s.settle().await;
        s.draw();
        let expected = super::plan_text(Dialect::Postgres, &[vec![Value::text(plan)]], analyze)
            .expect("a plan");
        let Some(Overlay::Cell {
            title: shown,
            text,
            kind,
            ..
        }) = &s.app.overlay
        else {
            panic!("no overlay: {}", status(&s));
        };
        assert_eq!(shown, title);
        // Drawn as a tree: a long step wraps under its own text.
        assert_eq!(*kind, crate::app::CellKind::Plan);
        assert_eq!(*text, expected);
        // The steps, then for an analysed plan the time: one line each.
        assert_eq!(text.lines().count(), if analyze { 10 } else { 8 }, "{text}");
        assert!(s.screen().contains(&format!(" {title} ")), "{}", s.screen());
        key(&mut s, KeyCode::Char('c'));
        assert_eq!(status(&s), "Copied value to clipboard");
        key(&mut s, KeyCode::Esc);
        assert!(s.app.overlay.is_none());
    }
}

/// ClickHouse: `X` asks for the JSON plan and draws it as a tree; a
/// plan of a shape not known here is asked again as text and shown as
/// it came, saying so; an `EXPLAIN` typed is sent as it is.
#[cfg(feature = "clickhouse")]
#[tokio::test]
async fn clickhouse_plans_are_trees_or_their_text() {
    const JSON: &str = include_str!("clickhouse_plans/25.8-primarykey.json");
    let (mut s, log) = screen("clickhouse", Ok(JSON), "SELECT * FROM ev WHERE id < 300").await;
    key(&mut s, KeyCode::Char('X'));
    s.settle().await;
    assert_eq!(
        sent(&log),
        ["EXPLAIN json = 1, indexes = 1, actions = 1 SELECT * FROM ev WHERE id < 300"]
    );
    let Some(Overlay::Cell { text, kind, .. }) = &s.app.overlay else {
        panic!("no overlay: {}", status(&s));
    };
    assert_eq!(*kind, crate::app::CellKind::Plan);
    assert!(text.contains("└─ ReadFromMergeTree (default.ev)"), "{text}");
    assert!(text.contains("PrimaryKey index (id)"), "{text}");

    let (mut s, log) = screen(
        "clickhouse",
        Ok("Expression\n  ReadFromMergeTree"),
        "SELECT 1",
    )
    .await;
    key(&mut s, KeyCode::Char('X'));
    s.settle().await;
    assert_eq!(
        sent(&log),
        [
            "EXPLAIN json = 1, indexes = 1, actions = 1 SELECT 1",
            "EXPLAIN SELECT 1"
        ]
    );
    let Some(Overlay::Cell { text, .. }) = &s.app.overlay else {
        panic!("no overlay: {}", status(&s));
    };
    assert_eq!(
        text,
        "The plan as ClickHouse prints it (its JSON plan isn't of a shape known here):\n\n\
         Expression\n  ReadFromMergeTree"
    );

    let typed = "EXPLAIN PIPELINE SELECT 1";
    let (mut s, log) = screen("clickhouse", Ok("(Expression)\nExpressionTransform"), typed).await;
    key(&mut s, KeyCode::Char('X'));
    s.settle().await;
    assert_eq!(sent(&log), [typed]);
    let Some(Overlay::Cell { text, .. }) = &s.app.overlay else {
        panic!("no overlay: {}", status(&s));
    };
    assert_eq!(text, "(Expression)\nExpressionTransform");
}
