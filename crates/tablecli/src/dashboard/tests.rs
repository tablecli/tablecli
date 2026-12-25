//! The dashboard in the app, against a fake adapter whose connections say
//! which of them ran what: the pages, where they run, when they ask, the
//! grid of a rows page, row actions, saving and closing.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tablecli_core::dashboard::{Dashboard as Pages, Figure, Maintenance, Page, Unit};
use tablecli_core::{
    Adapter, AdapterInfo, Capabilities, CatalogEntry, Column, ConnectConfig, Connection,
    DashboardSupport, Dialect, Error, ExecSummary, ObjectPath, OptionSpec, Result, RowSink, Value,
    async_trait,
};
use tokio::sync::mpsc::UnboundedReceiver;

use crate::app::{App, ConfirmAction, Msg, Outcome, Overlay};
use crate::test_support::{pump_until, settle};

/// What the fake connections did: (connection number, statement), and
/// which connections were closed.
#[derive(Default)]
pub(crate) struct Log {
    ran: Mutex<Vec<(usize, String)>>,
    closed: Mutex<Vec<usize>>,
    opened: AtomicUsize,
    /// Connections after this many fail to open (the server's limit).
    pub(crate) limit: AtomicUsize,
    /// Each reading of the figures adds this to the counter.
    reads: AtomicUsize,
    /// The figures read `used` as NULL (not a number).
    pub(crate) null_used: std::sync::atomic::AtomicBool,
    /// Sessions has no row (nothing else connected).
    pub(crate) no_sessions: std::sync::atomic::AtomicBool,
}

impl Log {
    pub(crate) fn ran(&self) -> Vec<(usize, String)> {
        // Never poisoned: nothing panics while holding it.
        self.ran.lock().expect("log").clone()
    }

    /// Statements run on connection `n`.
    pub(crate) fn on(&self, n: usize) -> Vec<String> {
        self.ran()
            .into_iter()
            .filter(|(c, _)| *c == n)
            .map(|(_, s)| s)
            .collect()
    }

    pub(crate) fn closed(&self) -> Vec<usize> {
        self.closed.lock().expect("log").clone()
    }
}

pub(crate) struct Fake {
    info: &'static AdapterInfo,
    pub(crate) log: Arc<Log>,
}

/// A fake adapter with a dashboard (on a connection of its own).
pub(crate) fn fake(support: DashboardSupport) -> &'static Fake {
    let info = Box::leak(Box::new(AdapterInfo {
        id: "fake",
        name: "Fake",
        dialect: Dialect::Postgres,
        capabilities: Capabilities {
            cancel: false,
            ddl: false,
            transactions: true,
            dashboard: support,
            diagram: false,
        },
        url_schemes: &[],
        file_extensions: &[],
    }));
    let log = Arc::new(Log::default());
    log.limit.store(usize::MAX, Ordering::SeqCst);
    Box::leak(Box::new(Fake { info, log }))
}

#[async_trait]
impl Adapter for Fake {
    fn info(&self) -> &'static AdapterInfo {
        self.info
    }

    fn options(&self) -> &'static [OptionSpec] {
        &[]
    }

    async fn connect(&self, _config: ConnectConfig) -> Result<Arc<dyn Connection>> {
        let n = self.log.opened.fetch_add(1, Ordering::SeqCst) + 1;
        if n > self.log.limit.load(Ordering::SeqCst) {
            return Err(Error::Connect("too many connections".into()));
        }
        Ok(Arc::new(FakeConn {
            n,
            log: self.log.clone(),
        }))
    }
}

struct FakeConn {
    n: usize,
    log: Arc<Log>,
}

pub(crate) const NASTY: &str = "x\x1b]0;PWNED\x07y\x1b[2Jz\u{9b}1m";

pub(crate) fn pages() -> Pages {
    Pages {
        pages: vec![
            Page::figures(
                "Overview",
                "The server at a glance",
                "How busy it is",
                "SELECT figures",
                vec![
                    Figure::new("version", "Version", Unit::Text),
                    Figure::new("used", "Connections", Unit::Count).of("max"),
                    Figure::new("xact", "Transactions", Unit::Count).counter(),
                    Figure::new("size", "Size", Unit::Bytes),
                ],
            ),
            Page::rows(
                "Sessions",
                "Who is connected",
                "One row per session",
                "SELECT sessions",
            )
            .action(
                "Cancel the query",
                "Stops what the session runs",
                "SELECT cancel({pid})",
                true,
            )
            .action("Look", "Reads more about it", "SELECT look({pid})", false),
            Page::rows(
                "Broken",
                "Broken",
                "A view the role can't read",
                "SELECT broken",
            ),
            Page::rows("Big", "Big", "More rows than are loaded", "SELECT big"),
            Page::note(
                "Queries",
                "Statements",
                "What ran",
                "CREATE EXTENSION pg_stat_statements",
            ),
            Page::actions(
                "Maintenance",
                "Maintenance",
                "Upkeep",
                vec![
                    Maintenance::new(
                        "Analyze",
                        "Refreshes the planner's statistics in the database app",
                        "Nothing that blocks",
                        "ANALYZE (VERBOSE)",
                    ),
                    Maintenance::new(
                        "Vacuum",
                        "Makes dead rows' space reusable in the database app",
                        "Reads and writes go on",
                        "VACUUM (VERBOSE)",
                    )
                    .outside_transaction(),
                    Maintenance::new(
                        "Vacuum",
                        "Makes the table's dead rows' space reusable",
                        "Reads and writes go on",
                        "VACUUM (VERBOSE) {object}",
                    )
                    .for_table()
                    .outside_transaction(),
                    Maintenance::new(
                        "Refresh",
                        "Runs the view's query again",
                        "Nothing can read the view meanwhile",
                        "REFRESH MATERIALIZED VIEW {object}",
                    )
                    .for_materialized_view(),
                    Maintenance::new(
                        "Refresh concurrently",
                        "Updates the view's rows in place",
                        "Reads go on",
                        "REFRESH MATERIALIZED VIEW CONCURRENTLY {object}",
                    )
                    .for_materialized_view()
                    .only_if("SELECT unique_index({object_text})"),
                ],
            ),
        ],
    }
}

#[async_trait]
impl Connection for FakeConn {
    async fn execute(&self, sql: &str, mut sink: RowSink) -> Result<ExecSummary> {
        self.log
            .ran
            .lock()
            .expect("log")
            .push((self.n, sql.to_owned()));
        match sql {
            "SELECT figures" => {
                let k = self.log.reads.fetch_add(1, Ordering::SeqCst) as i64;
                sink.set_columns(
                    ["version", "used", "max", "xact", "size"]
                        .iter()
                        .map(|c| Column::new(*c, "int8"))
                        .collect(),
                );
                let _ = sink
                    .push(vec![
                        Value::Text(format!("17.6 {NASTY}").into()),
                        if self.log.null_used.load(Ordering::SeqCst) {
                            Value::Null
                        } else {
                            Value::Int(12)
                        },
                        Value::Int(100),
                        Value::Int(1000 + 10 * k),
                        Value::Int(412 * 1024 * 1024),
                    ])
                    .await;
            }
            "SELECT sessions" => {
                sink.set_columns(vec![
                    Column::new("pid", "int4"),
                    Column::new("query", "text"),
                ]);
                let rows: &[(i64, &str)] = if self.log.no_sessions.load(Ordering::SeqCst) {
                    &[]
                } else {
                    &[(101, "select 1"), (202, "select pg_sleep(60)")]
                };
                for &(pid, q) in rows {
                    let _ = sink
                        .push(vec![Value::Int(pid), Value::Text(q.into())])
                        .await;
                }
            }
            "SELECT big" => {
                sink.set_columns(vec![Column::new("n", "int4")]);
                for i in 0..1500 {
                    if sink.push(vec![Value::Int(i)]).await.is_break() {
                        break;
                    }
                }
            }
            "SELECT broken" => {
                return Err(Error::Query(
                    "ERROR: permission denied for view secret".into(),
                ));
            }
            s if s.starts_with("SELECT unique_index(") => {
                sink.set_columns(vec![Column::new("ok", "bool")]);
                let _ = sink.push(vec![Value::Bool(s.contains("mv_unique"))]).await;
            }
            s if s.starts_with("VACUUM") => {
                sink.message(tablecli_core::Message::new("INFO", "vacuuming"))
                    .await;
            }
            s if s.starts_with("SELECT cancel(") || s.starts_with("SELECT look(") => {
                sink.set_columns(vec![Column::new("ok", "bool")]);
                let _ = sink.push(vec![Value::Bool(true)]).await;
            }
            _ => {}
        }
        Ok(sink.finish(None).await)
    }

    async fn children(&self, parent: &ObjectPath) -> Result<Vec<CatalogEntry>> {
        use tablecli_core::ObjectKind::{MaterializedView, Schema, Table};
        Ok(match parent.segments().len() {
            0 => vec![CatalogEntry::branch(Schema, "public")],
            1 => vec![
                CatalogEntry::branch(Table, "Odd Name"),
                CatalogEntry::branch(MaterializedView, "mv_plain"),
                CatalogEntry::branch(MaterializedView, "mv_unique"),
            ],
            _ => Vec::new(),
        })
    }

    async fn dashboard(&self) -> Result<Option<Pages>> {
        self.log
            .ran
            .lock()
            .expect("log")
            .push((self.n, "dashboard()".into()));
        Ok(Some(pages()))
    }

    async fn close(&self) -> Result<()> {
        self.log.closed.lock().expect("log").push(self.n);
        Ok(())
    }
}

/// An app connected to `adapter` (its connection is number 1).
pub(crate) async fn app_on(adapter: &'static Fake) -> (App, UnboundedReceiver<Msg>) {
    app_with_state(adapter, None).await
}

/// [`app_on`], with `state` as its `state.db` (tabs saved by another).
async fn app_with_state(
    adapter: &'static Fake,
    state: Option<tablecli_store::StateDb>,
) -> (App, UnboundedReceiver<Msg>) {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let mut app = App::new(
        tx,
        None,
        None,
        Arc::new(tablecli_store::MemoryStore::default()),
    );
    app.state = state;
    app.init_connections(Some(crate::connections::StartTarget::Adhoc(
        adapter,
        tablecli_core::ParsedTarget::default(),
    )));
    settle(&mut app, &mut rx).await;
    app.dismiss_overlays();
    assert!(app.sessions[0].conn.is_some(), "{:?}", app.status);
    (app, rx)
}

fn dash(app: &App) -> &crate::dashboard::Dashboard {
    app.tabs[app.tab]
        .dashboard
        .as_deref()
        .expect("a dashboard tab in front")
}

/// The figures as drawn: (label, value).
fn figures(app: &App) -> Vec<(String, String)> {
    let d = dash(app);
    let p = d.current().expect("a page");
    let tablecli_core::dashboard::Content::Figures(f) = &p.spec.content else {
        panic!("not a figures page");
    };
    crate::ui::dashboard::cells(p, f)
        .into_iter()
        .map(|c| (c.label, c.value))
        .collect()
}

fn value<'a>(figures: &'a [(String, String)], label: &str) -> &'a str {
    &figures
        .iter()
        .find(|(l, _)| l == label)
        .unwrap_or_else(|| panic!("no {label} in {figures:?}"))
        .1
}

#[tokio::test]
async fn opening_reads_the_first_page_on_a_connection_of_its_own() {
    let adapter = fake(DashboardSupport::OwnConnection);
    let (mut app, mut rx) = app_on(adapter).await;
    app.open_dashboard();
    settle(&mut app, &mut rx).await;
    assert_eq!(app.tabs.len(), 2, "a tab of its own");
    assert_eq!(app.tabs[app.tab].name, "Fake", "named after the connection");
    assert!(dash(&app).has_own_connection());
    // Nothing of the dashboard on the tab's connection: all on its own.
    assert_eq!(adapter.log.on(1), Vec::<String>::new());
    assert_eq!(adapter.log.on(2), ["dashboard()", "SELECT figures"]);
    // The editor holds the page's SQL.
    assert_eq!(app.tabs[app.tab].editor.text(), "SELECT figures");
    // A counter is a rate: not shown until the second reading.
    let f = figures(&app);
    assert_eq!(value(&f, "Transactions"), crate::ui::dashboard::PENDING);
    assert_eq!(value(&f, "Connections"), "12 of 100");
    assert_eq!(value(&f, "Size"), "412 MiB");
    assert!(!value(&f, "Version").contains('\x1b'), "harmless");
    // The second reading is due a second later, on the event loop's timer.
    let due = app.dashboard_due().expect("a second reading is due");
    let wait = due.saturating_duration_since(std::time::Instant::now());
    assert!(wait > Duration::from_millis(500) && wait <= Duration::from_secs(1));
    app.dashboard_timer();
    settle(&mut app, &mut rx).await;
    let f = figures(&app);
    assert!(value(&f, "Transactions").ends_with("/s"), "{f:?}");
    // No more is due: the repeat is off.
    assert_eq!(app.dashboard_due(), None);

    // Asking again shows the same tab.
    app.select_tab(0);
    app.open_dashboard_for(0);
    assert_eq!(app.tabs.len(), 2);
    assert_eq!(app.tab, 1);
}

#[tokio::test]
async fn a_rows_page_is_the_grid_with_its_sort_and_filter() {
    let adapter = fake(DashboardSupport::OwnConnection);
    let (mut app, mut rx) = app_on(adapter).await;
    app.open_dashboard();
    settle(&mut app, &mut rx).await;
    app.perform(crate::actions::Action::ShowResult(1));
    settle(&mut app, &mut rx).await;
    let ti = app.tab;
    assert_eq!(app.tabs[ti].editor.text(), "SELECT sessions");
    assert!(app.tabs[ti].pane().is_none(), "the grid, not a view");
    assert_eq!(app.tabs[ti].results().row_count(), 2);
    // The grid's own filter and sort work on it, and survive a refresh.
    app.tabs[ti].results_mut().set_filter("sleep");
    assert_eq!(app.tabs[ti].results().row_count(), 1);
    app.dashboard_refresh();
    settle(&mut app, &mut rx).await;
    assert_eq!(app.tabs[ti].results().row_count(), 1, "the filter stays");
    assert_eq!(app.tabs[ti].results().filter_text(), "sleep");
    assert_eq!(
        adapter.log.on(2),
        [
            "dashboard()",
            "SELECT figures",
            "SELECT sessions",
            "SELECT sessions"
        ]
    );
    // What is typed in the editor stays: the page's SQL goes there once.
    app.tabs[ti].editor.set_text("select mine");
    app.dashboard_if_needed();
    assert_eq!(app.tabs[ti].editor.text(), "select mine");
}

#[tokio::test]
async fn a_failing_page_says_why_and_the_others_still_work() {
    let adapter = fake(DashboardSupport::OwnConnection);
    let (mut app, mut rx) = app_on(adapter).await;
    app.open_dashboard();
    settle(&mut app, &mut rx).await;
    app.perform(crate::actions::Action::ShowResult(2));
    settle(&mut app, &mut rx).await;
    let text = dash(&app).message_text().expect("a message");
    assert!(text.contains("permission denied for view secret"), "{text}");
    app.perform(crate::actions::Action::ShowResult(1));
    settle(&mut app, &mut rx).await;
    assert_eq!(app.tabs[app.tab].results().row_count(), 2);
}

#[tokio::test]
async fn a_rows_page_loads_at_most_a_thousand_rows_and_says_so() {
    let adapter = fake(DashboardSupport::OwnConnection);
    let (mut app, mut rx) = app_on(adapter).await;
    app.open_dashboard();
    settle(&mut app, &mut rx).await;
    app.perform(crate::actions::Action::ShowResult(3));
    settle(&mut app, &mut rx).await;
    let r = app.tabs[app.tab].results();
    assert_eq!(r.row_count(), 1000);
    assert!(r.summary.as_ref().is_some_and(|s| s.truncated));
}

#[tokio::test]
async fn row_actions_ask_first_and_put_the_row_in_as_a_literal() {
    let adapter = fake(DashboardSupport::OwnConnection);
    let (mut app, mut rx) = app_on(adapter).await;
    app.open_dashboard();
    settle(&mut app, &mut rx).await;
    app.perform(crate::actions::Action::ShowResult(1));
    settle(&mut app, &mut rx).await;
    let labels: Vec<String> = app
        .dashboard_row_actions()
        .into_iter()
        .map(|a| a.label)
        .collect();
    assert_eq!(labels, ["Cancel the query", "Look"]);
    app.open_row_actions();
    assert!(matches!(app.overlay, Some(Overlay::RowActions { .. })));
    app.on_overlay_key(crossterm::event::KeyEvent::from(
        crossterm::event::KeyCode::Enter,
    ));
    let Some(Overlay::Confirm { message, action }) = app.overlay.clone() else {
        panic!("asks first: {:?}", app.overlay);
    };
    assert!(message.contains("SELECT cancel(101)"), "{message}");
    assert!(message.contains("Stops what the session runs"), "{message}");
    assert!(matches!(action, ConfirmAction::DashboardRow { .. }));
    assert!(!adapter.log.on(2).iter().any(|s| s.contains("cancel")));
    app.on_overlay_key(crossterm::event::KeyEvent::from(
        crossterm::event::KeyCode::Char('y'),
    ));
    settle(&mut app, &mut rx).await;
    assert!(
        adapter.log.on(2).contains(&"SELECT cancel(101)".to_owned()),
        "{:?}",
        adapter.log.ran()
    );
    assert!(
        matches!(&app.status, Some(Outcome::Info(m)) if m.contains("Cancel the query: done")),
        "{:?}",
        app.status
    );
    // The page is read again after it.
    assert_eq!(
        adapter.log.on(2).last().map(String::as_str),
        Some("SELECT sessions")
    );
}

#[tokio::test]
async fn read_only_offers_no_action_that_writes() {
    let adapter = fake(DashboardSupport::OwnConnection);
    let (mut app, mut rx) = app_on(adapter).await;
    app.read_only = true;
    app.open_dashboard();
    settle(&mut app, &mut rx).await;
    app.perform(crate::actions::Action::ShowResult(1));
    settle(&mut app, &mut rx).await;
    let labels: Vec<String> = app
        .dashboard_row_actions()
        .into_iter()
        .map(|a| a.label)
        .collect();
    assert_eq!(labels, ["Look"], "only the one that reads");
    // Nor in the hint bar.
    let hints = crate::ui::dashboard::row_hints(&app);
    assert_eq!(hints.len(), 1);
    assert_eq!(hints[0].1, "Look");
}

#[tokio::test]
async fn an_empty_page_offers_no_row_action() {
    let adapter = fake(DashboardSupport::OwnConnection);
    adapter.log.no_sessions.store(true, Ordering::SeqCst);
    let (mut app, mut rx) = app_on(adapter).await;
    app.open_dashboard();
    settle(&mut app, &mut rx).await;
    app.perform(crate::actions::Action::ShowResult(1));
    settle(&mut app, &mut rx).await;
    assert_eq!(app.tabs[app.tab].results().row_count(), 0);
    assert!(app.dashboard_row_actions().is_empty());
    // Not in the hint bar either.
    assert!(crate::ui::dashboard::row_hints(&app).is_empty());
    // `m` says why, without a menu.
    app.open_row_actions();
    assert!(app.overlay.is_none(), "{:?}", app.overlay);
    assert!(
        matches!(&app.status, Some(Outcome::Info(m)) if m == "No row to act on"),
        "{:?}",
        app.status
    );
    // A row comes with the next reading: the actions are back.
    adapter.log.no_sessions.store(false, Ordering::SeqCst);
    app.dashboard_refresh();
    settle(&mut app, &mut rx).await;
    assert_eq!(app.dashboard_row_actions().len(), 2);
    assert_eq!(crate::ui::dashboard::row_hints(&app).len(), 2);
    app.open_row_actions();
    assert!(matches!(app.overlay, Some(Overlay::RowActions { .. })));
    // It goes while the menu is open: a key closes the menu and says so.
    app.close_overlay();
    adapter.log.no_sessions.store(true, Ordering::SeqCst);
    app.open_row_actions();
    app.dashboard_refresh();
    settle(&mut app, &mut rx).await;
    app.on_overlay_key(crossterm::event::KeyEvent::from(
        crossterm::event::KeyCode::Enter,
    ));
    assert!(app.overlay.is_none(), "{:?}", app.overlay);
    assert!(
        matches!(&app.status, Some(Outcome::Info(m)) if m == "No row to act on"),
        "{:?}",
        app.status
    );
}

#[tokio::test]
async fn an_empty_page_in_read_only_mode_says_there_is_no_row() {
    let adapter = fake(DashboardSupport::OwnConnection);
    adapter.log.no_sessions.store(true, Ordering::SeqCst);
    let (mut app, mut rx) = app_on(adapter).await;
    app.read_only = true;
    app.open_dashboard();
    settle(&mut app, &mut rx).await;
    app.perform(crate::actions::Action::ShowResult(1));
    settle(&mut app, &mut rx).await;
    assert!(crate::ui::dashboard::row_hints(&app).is_empty());
    app.open_row_actions();
    assert!(app.overlay.is_none());
    assert!(
        matches!(&app.status, Some(Outcome::Info(m)) if m == "No row to act on"),
        "{:?}",
        app.status
    );
}

#[tokio::test]
async fn the_repeat_reads_only_while_the_tab_is_in_front() {
    let adapter = fake(DashboardSupport::OwnConnection);
    let (mut app, mut rx) = app_on(adapter).await;
    app.open_dashboard();
    settle(&mut app, &mut rx).await;
    app.perform(crate::actions::Action::ShowResult(1));
    settle(&mut app, &mut rx).await;
    app.perform(crate::actions::Action::DashboardRepeat);
    // Settles while repeating: no task waits for the next reading.
    settle(&mut app, &mut rx).await;
    let due = app.dashboard_due().expect("repeating");
    let wait = due.saturating_duration_since(std::time::Instant::now());
    assert!(wait > Duration::from_secs(4) && wait <= Duration::from_secs(5));
    let before = adapter.log.ran().len();
    app.dashboard_timer();
    settle(&mut app, &mut rx).await;
    assert_eq!(adapter.log.ran().len(), before + 1, "read again");
    assert!(app.dashboard_due().is_some(), "and due again");
    // Another tab in front: the repeat stops, and nothing is read.
    app.select_tab(0);
    assert_eq!(app.dashboard_due(), None);
    let before = adapter.log.ran();
    app.dashboard_timer();
    settle(&mut app, &mut rx).await;
    assert_eq!(adapter.log.ran(), before, "nothing from the tab behind");
    app.select_tab(1);
    assert!(!dash(&app).repeat, "stopped, not paused");
    assert_eq!(app.dashboard_due(), None);
}

#[tokio::test]
async fn an_error_stops_the_repeat() {
    let adapter = fake(DashboardSupport::OwnConnection);
    let (mut app, mut rx) = app_on(adapter).await;
    app.open_dashboard();
    settle(&mut app, &mut rx).await;
    app.perform(crate::actions::Action::ShowResult(2));
    settle(&mut app, &mut rx).await;
    app.perform(crate::actions::Action::DashboardRepeat);
    settle(&mut app, &mut rx).await;
    assert!(!dash(&app).repeat);
    assert_eq!(app.dashboard_due(), None);
}

#[tokio::test]
async fn closing_the_tab_closes_its_connection() {
    let adapter = fake(DashboardSupport::OwnConnection);
    let (mut app, mut rx) = app_on(adapter).await;
    app.open_dashboard();
    settle(&mut app, &mut rx).await;
    let id = app.tabs[app.tab].id;
    app.close_tab_id(id);
    // The close is a task of its own, which sends the app nothing.
    let log = adapter.log.clone();
    pump_until(
        &mut app,
        &mut rx,
        "the dashboard's connection to close",
        |_| !log.closed().is_empty(),
    )
    .await;
    assert_eq!(adapter.log.closed(), [2]);
    assert!(app.sessions[0].conn.is_some(), "the tab's connection stays");
}

#[tokio::test]
async fn disconnecting_closes_the_dashboards_connection() {
    let adapter = fake(DashboardSupport::OwnConnection);
    let (mut app, mut rx) = app_on(adapter).await;
    app.open_dashboard();
    settle(&mut app, &mut rx).await;
    app.disconnect(0);
    let log = adapter.log.clone();
    pump_until(
        &mut app,
        &mut rx,
        "the dashboard's connection to close",
        |_| log.closed().contains(&2),
    )
    .await;
    assert!(app.reconnect.is_empty());
}

#[tokio::test]
async fn without_a_connection_of_its_own_it_says_so_and_takes_the_turn() {
    let adapter = fake(DashboardSupport::OwnConnection);
    let (mut app, mut rx) = app_on(adapter).await;
    adapter.log.limit.store(1, Ordering::SeqCst);
    app.open_dashboard();
    settle(&mut app, &mut rx).await;
    let why = dash(&app).shared_why.clone().expect("says why");
    assert!(why.contains("too many connections"), "{why}");
    assert_eq!(adapter.log.on(1), ["dashboard()", "SELECT figures"]);
    let text = dash(&app).message_text().unwrap_or_default();
    assert!(text.contains("On the tab's connection"), "{text}");
    assert!(app.turns.is_empty(), "the turn is given back");
}

#[tokio::test]
async fn running_its_sql_gives_a_result_and_the_button_brings_it_back() {
    let adapter = fake(DashboardSupport::OwnConnection);
    let (mut app, mut rx) = app_on(adapter).await;
    app.open_dashboard();
    settle(&mut app, &mut rx).await;
    app.perform(crate::actions::Action::ShowResult(1));
    settle(&mut app, &mut rx).await;
    app.run(vec!["SELECT sessions".into()]);
    settle(&mut app, &mut rx).await;
    let ti = app.tab;
    assert!(
        app.tabs[ti].dashboard_shown().is_none(),
        "an ordinary result"
    );
    assert_eq!(app.tabs[ti].results().row_count(), 2);
    assert_eq!(
        adapter.log.on(1),
        ["SELECT sessions"],
        "a run, on the tab's connection"
    );
    app.perform(crate::actions::Action::Dashboard);
    assert!(app.tabs[ti].dashboard_shown().is_some());
    assert_eq!(app.tabs.len(), 2);
}

#[tokio::test]
async fn a_saved_dashboard_asks_nothing_until_shown() {
    let adapter = fake(DashboardSupport::OwnConnection);
    let (mut app, mut rx) = app_on(adapter).await;
    app.open_dashboard();
    settle(&mut app, &mut rx).await;
    app.perform(crate::actions::Action::ShowResult(1));
    settle(&mut app, &mut rx).await;
    let saved = app.tabs[app.tab].snapshot(false);
    assert_eq!(
        saved.view.as_deref(),
        Some(r#"{"kind":"dashboard","page":"Sessions"}"#)
    );

    // A new run: the tab comes back behind another one.
    let adapter = fake(DashboardSupport::OwnConnection);
    let (mut app, mut rx) = app_on(adapter).await;
    let theme = crate::ui::theme::Theme::default();
    let mut tab = crate::tabs::Tab::new(9, "Fake".into(), Some(0), &theme);
    tab.apply_saved(&saved);
    app.tabs.push(tab);
    app.select_tab(0);
    settle(&mut app, &mut rx).await;
    assert_eq!(adapter.log.ran(), Vec::new(), "nothing asked");
    // Shown, it still waits to be asked.
    app.select_tab(1);
    app.dashboard_if_needed();
    settle(&mut app, &mut rx).await;
    assert_eq!(adapter.log.ran(), Vec::new(), "nothing asked when shown");
    assert!(dash(&app).parked());
    // Asked: it loads, on the page it was on.
    app.dashboard_refresh();
    settle(&mut app, &mut rx).await;
    assert_eq!(adapter.log.on(2), ["dashboard()", "SELECT sessions"]);
    assert_eq!(dash(&app).page_name().as_deref(), Some("Sessions"));
}

/// How a restored dashboard is asked to load.
#[derive(Clone, Copy, Debug)]
enum Ask {
    Enter,
    R,
    ClickRefresh,
    ClickLabel,
}

/// With the dashboard in front when tablecli closed, the next start
/// shows what it is and how to load it, and opens no connection and
/// sends nothing until asked, by any of the ways it says.
#[tokio::test]
async fn a_restored_dashboard_waits_to_be_asked() {
    use crossterm::event::{Event, KeyCode, KeyEvent, MouseButton};
    for ask in [Ask::Enter, Ask::R, Ask::ClickRefresh, Ask::ClickLabel] {
        let first = fake(DashboardSupport::OwnConnection);
        let (mut app, mut rx) = app_with_state(
            first,
            Some(tablecli_store::StateDb::in_memory().expect("db")),
        )
        .await;
        app.open_dashboard();
        settle(&mut app, &mut rx).await;
        app.perform(crate::actions::Action::ShowResult(1));
        settle(&mut app, &mut rx).await;
        app.persist_tabs();
        let state = app.state.take();

        let adapter = fake(DashboardSupport::OwnConnection);
        let (mut app, mut rx) = app_with_state(adapter, state).await;
        let mut m = Mouse::new(100, 30);
        m.draw(&mut app);
        settle(&mut app, &mut rx).await;
        assert!(
            dash(&app).parked(),
            "{ask:?}: the dashboard tab is in front"
        );
        assert!(
            !adapter.log.ran().iter().any(|(_, s)| s == "dashboard()"),
            "{ask:?}: nothing asked: {:?}",
            adapter.log.ran()
        );
        assert_eq!(
            adapter.log.opened.load(Ordering::SeqCst),
            1,
            "no second connection"
        );
        let screen = m.screen();
        assert!(
            screen.contains("The dashboard of “Fake”, on Sessions"),
            "{screen}"
        );
        assert!(screen.contains("Enter, r, ↻"), "{screen}");
        app.set_focus(crate::app::Focus::Results);
        match ask {
            Ask::Enter => app.on_event(Event::Key(KeyEvent::from(KeyCode::Enter))),
            Ask::R => app.on_event(Event::Key(KeyEvent::from(KeyCode::Char('r')))),
            Ask::ClickRefresh => m.click(&mut app, "↻", MouseButton::Left),
            Ask::ClickLabel => m.click(&mut app, " Sessions ", MouseButton::Left),
        }
        settle(&mut app, &mut rx).await;
        assert_eq!(
            adapter.log.on(2),
            ["dashboard()", "SELECT sessions"],
            "{ask:?} loads it"
        );
    }
}

#[tokio::test]
async fn the_catalog_has_a_dashboard_row_first_only_with_a_dashboard() {
    let adapter = fake(DashboardSupport::OwnConnection);
    let (mut app, mut rx) = app_on(adapter).await;
    settle(&mut app, &mut rx).await;
    app.catalog.first();
    app.catalog.move_by(1);
    let sel = app.catalog.selection().expect("a row under the connection");
    assert_eq!(sel.name, tablecli_core::DASHBOARD);
    assert_eq!(
        crate::catalog_rows::app_row(&sel.path),
        Some(crate::catalog_rows::AppRow::Dashboard)
    );
    // Not offered to autocomplete as a name.
    assert!(
        !app.catalog
            .names(0)
            .iter()
            .any(|(_, n, _)| *n == tablecli_core::DASHBOARD)
    );
    // Opened like a table.
    app.open_selected_in_tab();
    settle(&mut app, &mut rx).await;
    assert!(app.tabs[app.tab].dashboard_shown().is_some());

    let plain = fake(DashboardSupport::None);
    let (mut app, mut rx) = app_on(plain).await;
    settle(&mut app, &mut rx).await;
    app.catalog.first();
    app.catalog.move_by(1);
    assert_eq!(
        app.catalog.selection().map(|s| s.name).as_deref(),
        Some("public")
    );
    app.open_dashboard();
    assert_eq!(app.tabs.len(), 1, "no dashboard to open");
}

// ----- with the mouse only ------------------------------------------------------

/// The app drawn on a terminal of its own, driven by clicks.
struct Mouse {
    term: ratatui::Terminal<ratatui::backend::TestBackend>,
}

impl Mouse {
    fn new(w: u16, h: u16) -> Self {
        Self {
            term: ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h))
                .expect("test terminal"),
        }
    }

    fn draw(&mut self, app: &mut App) {
        self.term.draw(|f| crate::ui::draw(f, app)).expect("draw");
    }

    fn screen(&self) -> String {
        let b = self.term.backend().buffer();
        (0..b.area.height)
            .map(|y| {
                (0..b.area.width)
                    .map(|x| b[(x, y)].symbol())
                    .collect::<String>()
                    .trim_end()
                    .to_owned()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Where `text` is on screen, from row `top` down (columns in cells).
    fn find_below(&self, text: &str, top: u16) -> Option<(u16, u16)> {
        let b = self.term.backend().buffer();
        let want: Vec<String> = text.chars().map(|c| c.to_string()).collect();
        for y in top..b.area.height {
            for x in 0..b.area.width {
                let fits = want.iter().enumerate().all(|(i, c)| {
                    let cx = x + i as u16;
                    cx < b.area.width && b[(cx, y)].symbol() == c
                });
                if fits {
                    return Some((x, y));
                }
            }
        }
        None
    }

    fn find(&self, text: &str) -> Option<(u16, u16)> {
        self.find_below(text, 0)
    }

    fn click(&mut self, app: &mut App, text: &str, button: crossterm::event::MouseButton) {
        let (x, y) = self
            .find(text)
            .unwrap_or_else(|| panic!("{text:?} not on screen:\n{}", self.screen()));
        self.click_at(app, x, y, button);
    }

    fn click_at(&mut self, app: &mut App, x: u16, y: u16, button: crossterm::event::MouseButton) {
        use crossterm::event::{Event, KeyModifiers, MouseEvent, MouseEventKind};
        for kind in [MouseEventKind::Down(button), MouseEventKind::Up(button)] {
            app.on_event(Event::Mouse(MouseEvent {
                kind,
                column: x,
                row: y,
                modifiers: KeyModifiers::NONE,
            }));
        }
        self.draw(app);
    }
}

/// Everything from something drawn on screen, at 80 × 24: the top bar's
/// button, the page labels, the refresh and the repeat at the end of the
/// strip, a right-click on a row, its menu, the confirmation; then the
/// catalog's Dashboard row.
#[tokio::test]
async fn every_part_is_reachable_with_the_mouse_at_80_by_24() {
    use crossterm::event::MouseButton::{Left, Right};
    let adapter = fake(DashboardSupport::OwnConnection);
    let (mut app, mut rx) = app_on(adapter).await;
    let mut m = Mouse::new(80, 24);
    m.draw(&mut app);
    m.click(&mut app, "Dashboard", Left);
    settle(&mut app, &mut rx).await;
    m.draw(&mut app);
    assert!(
        app.tabs[app.tab].dashboard_shown().is_some(),
        "{}",
        m.screen()
    );
    // The overview is readable at this size.
    for text in [
        "Connections",
        "12 of 100",
        "Size",
        "412 MiB",
        "Transactions",
    ] {
        assert!(
            m.find(text).is_some(),
            "{text:?} not shown:\n{}",
            m.screen()
        );
    }
    // A page label.
    m.click(&mut app, "Sessions", Left);
    settle(&mut app, &mut rx).await;
    m.draw(&mut app);
    assert!(m.find("pg_sleep").is_some(), "{}", m.screen());
    // The refresh at the end of the strip.
    let before = adapter.log.on(2).len();
    m.click(&mut app, "↻", Left);
    settle(&mut app, &mut rx).await;
    assert_eq!(adapter.log.on(2).len(), before + 1, "read again");
    // The repeat switch.
    m.draw(&mut app);
    m.click(&mut app, "5 s ", Left);
    settle(&mut app, &mut rx).await;
    m.draw(&mut app);
    assert!(dash(&app).repeat);
    assert!(m.find("● 5 s").is_some(), "{}", m.screen());
    m.click(&mut app, "5 s ", Left);
    assert!(!dash(&app).repeat, "a second click stops it");
    // The row's actions are in the hint bar.
    app.status = None;
    m.draw(&mut app);
    assert!(
        m.find("Cancel the query").is_some(),
        "in the hint bar:\n{}",
        m.screen()
    );
    // A right-click on a row: its menu.
    let (x, y) = m.find("pg_sleep").expect("the row");
    m.click_at(&mut app, x, y, Right);
    assert!(
        matches!(app.overlay, Some(Overlay::RowActions { .. })),
        "{}",
        m.screen()
    );
    m.click(&mut app, "Cancel the query", Left);
    assert!(
        matches!(app.overlay, Some(Overlay::Confirm { .. })),
        "{}",
        m.screen()
    );
    assert!(m.find("SELECT cancel(202)").is_some(), "{}", m.screen());
    m.click(&mut app, "y run", Left);
    settle(&mut app, &mut rx).await;
    assert!(
        adapter.log.on(2).contains(&"SELECT cancel(202)".to_owned()),
        "{:?}",
        adapter.log.ran()
    );
    // Closed, then opened again from the catalog's row (a double-click).
    let id = app.tabs[app.tab].id;
    app.close_tab_id(id);
    m.draw(&mut app);
    let (x, y) = m
        .find_below("Dashboard", 1)
        .unwrap_or_else(|| panic!("the catalog's row:\n{}", m.screen()));
    m.click_at(&mut app, x, y, Left);
    m.click_at(&mut app, x, y, Left);
    settle(&mut app, &mut rx).await;
    assert!(
        app.tabs[app.tab].dashboard_shown().is_some(),
        "a double-click on the row opens it:\n{}",
        m.screen()
    );
}

/// A rows page with a number column offers the grid's chart switch, and
/// its chart stays through a refresh (`r` stays the dashboard's).
#[tokio::test]
async fn a_rows_page_can_be_drawn_as_a_chart() {
    let adapter = fake(DashboardSupport::OwnConnection);
    let (mut app, mut rx) = app_on(adapter).await;
    app.open_dashboard();
    settle(&mut app, &mut rx).await;
    app.perform(crate::actions::Action::ShowResult(3));
    settle(&mut app, &mut rx).await;
    let mut m = Mouse::new(100, 30);
    m.draw(&mut app);
    m.click(&mut app, "Chart", crossterm::event::MouseButton::Left);
    assert!(app.tabs[app.tab].chart_shown(), "{}", m.screen());
    assert!(app.tabs[app.tab].pane().is_some(), "the chart is the pane");
    assert_eq!(app.scope(), crate::actions::Scope::Chart);
    let before = adapter.log.on(2).len();
    app.on_event(crossterm::event::Event::Key(
        crossterm::event::KeyEvent::from(crossterm::event::KeyCode::Char('r')),
    ));
    settle(&mut app, &mut rx).await;
    assert_eq!(adapter.log.on(2).len(), before + 1, "read again");
    assert!(app.tabs[app.tab].chart_shown(), "still a chart");
    m.draw(&mut app);
    assert!(m.find("5 s ").is_some(), "the strip stays:\n{}", m.screen());
}

/// Every entry of the row's menu shows its description; on a screen too
/// short for all of them it scrolls, and the selected one is whole.
#[tokio::test]
async fn the_row_menu_shows_every_description() {
    let adapter = fake(DashboardSupport::OwnConnection);
    let (mut app, mut rx) = app_on(adapter).await;
    app.open_dashboard();
    settle(&mut app, &mut rx).await;
    app.perform(crate::actions::Action::ShowResult(1));
    settle(&mut app, &mut rx).await;
    app.open_row_actions();
    let mut m = Mouse::new(80, 24);
    m.draw(&mut app);
    for text in [
        "Cancel the query",
        "Stops what the session runs",
        "Look",
        "Reads more about it",
    ] {
        assert!(m.find(text).is_some(), "{text:?} missing:\n{}", m.screen());
    }
    // Room for one entry: the second, selected, is the one shown, whole.
    let mut small = Mouse::new(80, 6);
    app.on_overlay_key(crossterm::event::KeyEvent::from(
        crossterm::event::KeyCode::Down,
    ));
    small.draw(&mut app);
    assert!(small.find("Look").is_some(), "{}", small.screen());
    assert!(
        small.find("Reads more about it").is_some(),
        "{}",
        small.screen()
    );
}

/// An app with a dashboard tab in front whose pages are Postgres', known.
fn app_with_postgres_pages() -> App {
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let mut app = App::new(
        tx,
        None,
        None,
        Arc::new(tablecli_store::MemoryStore::default()),
    );
    let names = [
        "Overview",
        "Sessions",
        "Locks",
        "Tables",
        "Indexes",
        "Queries",
        "Roles",
        "Maintenance",
    ];
    let pages = Pages {
        pages: names.iter().map(|n| Page::note(n, n, n, n)).collect(),
    };
    app.tabs[0].dashboard = Some(Box::new(crate::dashboard::Dashboard::with_pages(0, pages)));
    app.dismiss_overlays();
    app
}

/// The strip hides a page only when the labels truly don't fit: in a
/// 96-column pane every page shows (the repeat's words give way first);
/// at the pane width of an 80-column terminal some hide, and the marker
/// counts them right.
#[test]
fn the_strip_hides_pages_only_when_they_do_not_fit() {
    let mut app = app_with_postgres_pages();
    let mut m = Mouse::new(130, 30);
    m.draw(&mut app);
    let strip = m
        .screen()
        .lines()
        .find(|l| l.contains("↻"))
        .unwrap_or_default()
        .to_owned();
    assert!(strip.contains("Maintenance"), "{strip}");
    assert!(!strip.contains('›'), "{strip}");
    assert!(strip.contains('↻') && strip.contains("5 s"), "{strip}");
    // 80 columns: hiding, counted right.
    let mut m = Mouse::new(80, 24);
    m.draw(&mut app);
    let strip = m
        .screen()
        .lines()
        .find(|l| l.contains("↻"))
        .unwrap_or_default()
        .to_owned();
    let shown = [
        "Overview",
        "Sessions",
        "Locks",
        "Tables",
        "Indexes",
        "Queries",
        "Roles",
        "Maintenance",
    ]
    .iter()
    .filter(|n| strip.contains(&format!(" {n} ")))
    .count();
    let hidden: usize = strip
        .split(" › ")
        .next()
        .and_then(|s| s.rsplit(' ').next())
        .and_then(|n| n.parse().ok())
        .unwrap_or_else(|| panic!("a marker: {strip}"));
    assert_eq!(shown + hidden, 8, "{strip}");
    assert!(strip.contains('↻'), "{strip}");
}

// ----- figures over time (29.6) -------------------------------------------------

/// The overview's kept readings, as its lines draw them.
fn history(app: &App) -> Vec<crate::dashboard::Point> {
    dash(app)
        .current()
        .expect("a page")
        .history
        .iter()
        .cloned()
        .collect()
}

/// Whether a row of the screen has Braille dots (a drawn line).
fn dotted(m: &Mouse, row_with: &str) -> bool {
    m.screen()
        .lines()
        .filter(|l| l.contains(row_with))
        .any(|l| l.chars().any(|c| ('\u{2801}'..='\u{28ff}').contains(&c)))
}

/// Readings accumulate only while the overview is shown; a counter's
/// value is its rate, never its count; coming back after another tab was
/// in front is a gap; a value that isn't a number is a gap too.
#[tokio::test]
async fn the_overview_keeps_its_readings_while_shown() {
    let adapter = fake(DashboardSupport::OwnConnection);
    let (mut app, mut rx) = app_on(adapter).await;
    app.open_dashboard();
    settle(&mut app, &mut rx).await;
    assert_eq!(history(&app).len(), 1, "starts with the first reading");
    app.dashboard_timer();
    settle(&mut app, &mut rx).await;
    let h = history(&app);
    assert_eq!(h.len(), 2);
    // The counter (figure 2) is its rate between the two readings.
    let samples = &dash(&app).current().expect("page").samples;
    let dt = samples[1].at.duration_since(samples[0].at).as_secs_f64();
    let rate = h[1].values[2].expect("a rate");
    assert!((rate - 10.0 / dt).abs() < 1e-6, "{rate} vs {}", 10.0 / dt);
    assert!(h[0].values[2].is_none(), "no rate from one reading");
    assert_eq!(h[1].values[1], Some(12.0), "connections as they are");
    assert_eq!(h[1].values[0], None, "a plain fact gets no line");
    assert!(!h[1].gap_before);
    // Another tab in front: nothing recorded, and coming back is a gap.
    let dash_tab = app.tab;
    app.select_tab(0);
    app.dashboard_timer();
    settle(&mut app, &mut rx).await;
    app.select_tab(dash_tab);
    assert_eq!(history(&app).len(), 2, "nothing while behind");
    adapter.log.null_used.store(true, Ordering::SeqCst);
    app.dashboard_refresh();
    settle(&mut app, &mut rx).await;
    let h = history(&app);
    assert_eq!(h.len(), 3, "a refresh adds a reading");
    assert!(h[2].gap_before, "a gap after being behind");
    assert_eq!(h[2].values[2], None, "no rate across a gap");
    assert_eq!(h[2].values[1], None, "NULL is a gap");
    // Opened again in a new tab: it starts empty.
    let id = app.tabs[app.tab].id;
    app.close_tab_id(id);
    app.open_dashboard();
    settle(&mut app, &mut rx).await;
    assert_eq!(history(&app).len(), 1);
}

/// An hour of readings every 5 s keeps the last ten minutes only.
#[test]
fn the_history_keeps_ten_minutes() {
    use std::time::Instant;
    let mut page = crate::dashboard::PageState::new(pages().pages.remove(0));
    let base = Instant::now();
    let columns: Vec<Column> = ["version", "used", "max", "xact", "size"]
        .iter()
        .map(|c| Column::new(*c, "int8"))
        .collect();
    for k in 0..720u64 {
        page.samples.push(crate::dashboard::Sample {
            at: base + Duration::from_secs(5 * k),
            columns: columns.clone(),
            row: vec![
                Value::Null,
                Value::Int(5),
                Value::Int(10),
                Value::Int(i64::try_from(k).unwrap_or(0) * 50),
                Value::Int(1),
            ]
            .into(),
        });
        if page.samples.len() > 2 {
            page.samples.remove(0);
        }
        page.record();
    }
    let first = page.history.front().expect("kept").at;
    let last = page.history.back().expect("kept").at;
    assert!(last.duration_since(first) <= crate::dashboard::HISTORY);
    assert_eq!(page.history.len(), 121, "ten minutes every 5 s, both ends");
    assert!(
        page.history
            .iter()
            .skip(1)
            .all(|p| p.values[2] == Some(10.0)),
        "50 every 5 s is 10 /s"
    );
}

/// At 80 × 24 the figures win and no line is drawn; wide, the lines use
/// the room beside the counter and the figure with a maximum.
#[tokio::test]
async fn lines_show_only_where_there_is_room() {
    let adapter = fake(DashboardSupport::OwnConnection);
    let (mut app, mut rx) = app_on(adapter).await;
    app.open_dashboard();
    settle(&mut app, &mut rx).await;
    // One reading: nothing to draw, even wide.
    let mut wide = Mouse::new(200, 40);
    wide.draw(&mut app);
    assert!(!dotted(&wide, "Connections"), "{}", wide.screen());
    for _ in 0..3 {
        app.dashboard_refresh();
        settle(&mut app, &mut rx).await;
    }
    let mut small = Mouse::new(80, 24);
    small.draw(&mut app);
    assert!(small.screen().contains("12 of 100"), "{}", small.screen());
    assert!(
        !small
            .screen()
            .chars()
            .any(|c| ('\u{2801}'..='\u{28ff}').contains(&c)),
        "{}",
        small.screen()
    );
    wide.draw(&mut app);
    assert!(dotted(&wide, "Connections"), "{}", wide.screen());
    assert!(dotted(&wide, "Transactions"), "{}", wide.screen());
    // The version (a plain fact) gets none: nothing between it and the
    // next figure on its row.
    let row = wide
        .screen()
        .lines()
        .find(|l| l.contains("Version"))
        .unwrap_or_default()
        .to_owned();
    let after = &row[row.find("Version").unwrap_or(0)..];
    let before_next = after.split("Connections").next().unwrap_or(after);
    assert!(
        !before_next
            .chars()
            .any(|c| ('\u{2801}'..='\u{28ff}').contains(&c)),
        "{row}"
    );
}

// ----- maintenance ----------------------------------------------------------------

/// The page of the database's actions, with the mouse: a click on one
/// shows its name, what it does, what it locks and its statement and asks;
/// it then runs in a Maintenance tab on the connection's own session (not
/// the dashboard's), with what the server said, and is in the history.
#[tokio::test]
async fn a_maintenance_action_asks_then_runs_in_a_tab_on_the_session() {
    use crossterm::event::MouseButton::Left;
    let adapter = fake(DashboardSupport::OwnConnection);
    let (mut app, mut rx) = app_with_state(
        adapter,
        Some(tablecli_store::StateDb::in_memory().expect("db")),
    )
    .await;
    app.open_dashboard();
    settle(&mut app, &mut rx).await;
    let mut m = Mouse::new(180, 40);
    m.draw(&mut app);
    m.click(&mut app, "Maintenance", Left);
    m.draw(&mut app);
    // Only the database's actions on the page, not the table's.
    assert!(m.find("VACUUM (VERBOSE)").is_some(), "{}", m.screen());
    assert!(m.find("{object}").is_none(), "{}", m.screen());
    let (x, y) = m.find("2  Vacuum").expect("the action");
    m.click_at(&mut app, x + 4, y, Left);
    let Some(Overlay::Confirm { message, .. }) = app.overlay.clone() else {
        panic!("asks first: {:?}\n{}", app.overlay, m.screen());
    };
    for part in [
        "Vacuum on Fake?",
        "Makes dead rows' space reusable in the database app",
        "Locks: Reads and writes go on",
        "VACUUM (VERBOSE)",
        "outside a transaction",
    ] {
        assert!(message.contains(part), "{part:?} in {message}");
    }
    m.click(&mut app, "y run", Left);
    settle(&mut app, &mut rx).await;
    assert_eq!(adapter.log.on(1), ["VACUUM (VERBOSE)"], "on the session");
    assert!(!adapter.log.on(2).iter().any(|s| s.starts_with("VACUUM")));
    let tab = &app.tabs[app.tab];
    assert_eq!(tab.name, "Maintenance");
    let said = tab.view.message_text().unwrap_or_default();
    assert!(said.contains("INFO: vacuuming"), "{said}");
    let history = app
        .state
        .as_ref()
        .expect("state")
        .history("", 10)
        .expect("history");
    assert!(
        history.iter().any(|h| h.sql == "VACUUM (VERBOSE)"),
        "{history:?}"
    );
    // The next action reuses the idle Maintenance tab.
    let tabs = app.tabs.len();
    app.select_tab(1);
    app.dashboard_maintenance(Some(0));
    app.on_overlay_key(crossterm::event::KeyEvent::from(
        crossterm::event::KeyCode::Char('y'),
    ));
    settle(&mut app, &mut rx).await;
    assert_eq!(app.tabs.len(), tabs);
    assert_eq!(
        adapter.log.on(1).last().map(String::as_str),
        Some("ANALYZE (VERBOSE)")
    );
}

/// Read-only: the page, its list and a table's say none is offered.
#[tokio::test]
async fn read_only_offers_no_maintenance() {
    let adapter = fake(DashboardSupport::OwnConnection);
    let (mut app, mut rx) = app_on(adapter).await;
    app.read_only = true;
    app.open_dashboard();
    settle(&mut app, &mut rx).await;
    app.perform(crate::actions::Action::ShowResult(5));
    settle(&mut app, &mut rx).await;
    let text = dash(&app).message_text().unwrap_or_default();
    assert!(text.contains("isn't offered in read-only mode"), "{text}");
    assert!(crate::ui::dashboard::row_hints(&app).is_empty());
    app.open_row_actions();
    assert!(
        matches!(&app.overlay, Some(Overlay::Maintenance { entries, why: Some(w), .. })
            if entries.is_empty() && w.contains("read-only")),
        "{:?}",
        app.overlay
    );
    app.dismiss_overlays();
    let table = ObjectPath::root()
        .child(tablecli_core::ObjectKind::Schema, "public")
        .child(tablecli_core::ObjectKind::Table, "Odd Name");
    app.open_maintenance_for(0, table);
    assert!(
        matches!(&app.overlay, Some(Overlay::Maintenance { entries, .. }) if entries.is_empty())
    );
    // A sentence with a way out, not an entry to choose.
    let mut m = Mouse::new(80, 24);
    m.draw(&mut app);
    let screen = m.screen();
    assert!(screen.contains("isn't offered in read-only"), "{screen}");
    assert!(!screen.contains("1  Maintenance"), "{screen}");
    assert!(!screen.contains("choose"), "{screen}");
    assert!(screen.contains("<esc> close"), "{screen}");
    assert!(app.areas.menu_rows.is_empty(), "nothing to click");
    settle(&mut app, &mut rx).await;
    assert!(!adapter.log.ran().iter().any(|(_, s)| s.contains("VACUUM")));
}

/// With a transaction open in manual commit, an action that can't run in
/// one says so and runs nothing (when picked, and when its turn comes);
/// one that can runs; with none open, none is opened for it.
#[tokio::test]
async fn an_open_transaction_refuses_what_cannot_run_in_one() {
    let adapter = fake(DashboardSupport::OwnConnection);
    let (mut app, mut rx) = app_on(adapter).await;
    app.open_dashboard();
    settle(&mut app, &mut rx).await;
    app.perform(crate::actions::Action::ShowResult(5));
    settle(&mut app, &mut rx).await;
    // Manual mode, nothing open: no BEGIN before VACUUM.
    app.transactions.entry(0).or_default().manual = true;
    app.dashboard_maintenance(Some(1));
    app.on_overlay_key(crossterm::event::KeyEvent::from(
        crossterm::event::KeyCode::Char('y'),
    ));
    settle(&mut app, &mut rx).await;
    assert_eq!(adapter.log.on(1), ["VACUUM (VERBOSE)"], "no BEGIN");
    // Open: refused when picked.
    app.transactions.entry(0).or_default().open = true;
    let dash_tab = app
        .tab_index(
            app.tabs
                .iter()
                .find(|t| t.dashboard.is_some())
                .map(|t| t.id)
                .unwrap_or(0),
        )
        .unwrap_or(0);
    app.select_tab(dash_tab);
    app.dashboard_maintenance(Some(1));
    assert!(
        matches!(&app.status, Some(Outcome::Error(e)) if e.contains("can't run inside a transaction")),
        "{:?}",
        app.status
    );
    assert!(app.overlay.is_none(), "nothing asked");
    // Refused when its turn comes too (a transaction opened meanwhile).
    let entry = crate::maintenance::Entry {
        action: Maintenance::new("Vacuum", "a", "b", "VACUUM (VERBOSE)").outside_transaction(),
        sql: "VACUUM (VERBOSE)".into(),
        object: None,
    };
    app.run_maintenance(0, &entry);
    settle(&mut app, &mut rx).await;
    let said = app.tabs[app.tab].view.message_text().unwrap_or_default();
    assert!(said.starts_with("Not run"), "{said}");
    assert_eq!(adapter.log.on(1), ["VACUUM (VERBOSE)"], "nothing more ran");
    // One that can run in a transaction does.
    app.select_tab(dash_tab);
    app.dashboard_maintenance(Some(0));
    app.on_overlay_key(crossterm::event::KeyEvent::from(
        crossterm::event::KeyCode::Char('y'),
    ));
    settle(&mut app, &mut rx).await;
    assert_eq!(
        adapter.log.on(1).last().map(String::as_str),
        Some("ANALYZE (VERBOSE)")
    );
}

/// **Maintenance…** in a table's menu, with the mouse: the table's actions
/// with its qualified, quoted name; a materialized view gets its own, the
/// concurrent refresh only with a unique index.
#[tokio::test]
async fn a_tables_menu_offers_its_maintenance_with_the_name_quoted() {
    use crossterm::event::MouseButton::{Left, Right};
    let adapter = fake(DashboardSupport::OwnConnection);
    let (mut app, mut rx) = app_on(adapter).await;
    app.set_focus(crate::app::Focus::Catalog);
    app.catalog.first();
    app.catalog.move_by(2);
    if let Some(r) = app.catalog.expand() {
        app.spawn_load(r);
    }
    settle(&mut app, &mut rx).await;
    let mut m = Mouse::new(100, 30);
    m.draw(&mut app);
    m.click(&mut app, "Odd Name", Right);
    m.click(&mut app, "Maintenance…", Left);
    settle(&mut app, &mut rx).await;
    m.draw(&mut app);
    let Some(Overlay::Maintenance { entries, .. }) = app.overlay.clone() else {
        panic!("{:?}\n{}", app.overlay, m.screen());
    };
    let sql: Vec<&str> = entries.iter().map(|e| e.sql.as_str()).collect();
    assert_eq!(sql, [r#"VACUUM (VERBOSE) "public"."Odd Name""#]);
    m.click(&mut app, "1  Vacuum", Left);
    let Some(Overlay::Confirm { message, .. }) = app.overlay.clone() else {
        panic!("asks first:\n{}", m.screen());
    };
    // The question names the table, as the catalog does.
    assert!(
        message.starts_with("Vacuum “Odd Name” on Fake?"),
        "{message}"
    );
    m.click(&mut app, "y run", Left);
    settle(&mut app, &mut rx).await;
    // The actions were asked of the session (no dashboard open), then it ran.
    assert_eq!(
        adapter.log.on(1),
        ["dashboard()", r#"VACUUM (VERBOSE) "public"."Odd Name""#]
    );

    let view = |name: &str| {
        ObjectPath::root()
            .child(tablecli_core::ObjectKind::Schema, "public")
            .child(tablecli_core::ObjectKind::MaterializedView, name)
    };
    for (name, want) in [("mv_plain", 1), ("mv_unique", 2)] {
        app.dismiss_overlays();
        app.open_maintenance_for(0, view(name));
        settle(&mut app, &mut rx).await;
        let Some(Overlay::Maintenance { entries, .. }) = &app.overlay else {
            panic!("{:?}", app.overlay);
        };
        assert_eq!(entries.len(), want, "{name}: {entries:?}");
        assert_eq!(
            entries[0].sql,
            format!(r#"REFRESH MATERIALIZED VIEW "public"."{name}""#)
        );
    }
}

// ----- on a real Postgres ---------------------------------------------------------

/// The shown row of the grid whose column `column` reads `pred`.
#[cfg(any(feature = "postgres", feature = "clickhouse"))]
fn find_row(app: &App, column: &str, pred: impl Fn(&str) -> bool) -> Option<usize> {
    let r = app.tabs[app.tab].results();
    let col = r.columns().iter().position(|c| c.name == column)?;
    r.shown_rows()
        .iter()
        .position(|row| pred(&row[col].to_string()))
}

/// With a long query running in another tab, the dashboard still answers
/// (its own connection), shows the query on Sessions and cancels it; once
/// its tab is closed the server no longer lists its connection.
#[cfg(feature = "postgres")]
#[tokio::test]
async fn on_postgres_the_dashboard_answers_during_a_long_query_and_cancels_it() {
    let Some(db) = tablecli_testdb::postgres().await else {
        return;
    };
    let adapter = crate::registry::by_id("postgres").expect("postgres");
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let mut app = App::new(
        tx,
        None,
        None,
        Arc::new(tablecli_store::MemoryStore::default()),
    );
    // The container may need a moment after it says it is ready.
    tablecli_testdb::eventually(|| async {
        let parsed = adapter.parse_target(&db.url).expect("url");
        let config =
            ConnectConfig::new(adapter.options(), parsed.values, parsed.secrets).expect("config");
        adapter.connect(config).await
    })
    .await;
    app.init_connections(Some(crate::connections::StartTarget::Adhoc(
        adapter,
        adapter.parse_target(&db.url).expect("url"),
    )));
    settle(&mut app, &mut rx).await;
    app.dismiss_overlays();
    let query_tab = app.tab;
    app.run(vec!["select pg_sleep(60)".into()]);
    app.open_dashboard();
    pump_until(&mut app, &mut rx, "the overview", |a| {
        a.tabs[a.tab]
            .dashboard_shown()
            .and_then(|d| d.current())
            .is_some_and(|p| p.read == crate::dashboard::Read::Done)
    })
    .await;
    assert!(app.tabs[query_tab].running.is_some(), "still running");
    app.perform(crate::actions::Action::ShowResult(1));
    pump_until(&mut app, &mut rx, "the long query on Sessions", |a| {
        a.tabs[a.tab]
            .dashboard_shown()
            .is_some_and(|d| d.grid().is_some())
            && find_row(a, "query", |q| q == "select pg_sleep(60)").is_some()
    })
    .await;
    let own = find_row(&app, "application", |a| a == "tablecli (this dashboard)")
        .expect("its own connection is marked");
    let pid_col = app.tabs[app.tab]
        .results()
        .columns()
        .iter()
        .position(|c| c.name == "pid")
        .expect("pid");
    let own_pid = app.tabs[app.tab].results().shown_rows()[own][pid_col].to_string();
    let i = find_row(&app, "query", |q| q == "select pg_sleep(60)").expect("the row");
    app.tabs[app.tab].results_mut().jump_row(i);
    app.pick_row_action(0);
    assert!(matches!(app.overlay, Some(Overlay::Confirm { .. })));
    app.on_overlay_key(crossterm::event::KeyEvent::from(
        crossterm::event::KeyCode::Char('y'),
    ));
    pump_until(&mut app, &mut rx, "the long query to be cancelled", |a| {
        a.tabs[query_tab].running.is_none()
    })
    .await;
    let said = app.tabs[query_tab].view.message_text().unwrap_or_default();
    assert!(said.contains("cancel"), "{said}");

    // Closed: the server lets its connection go.
    let id = app.tabs[app.tab].id;
    app.close_tab_id(id);
    let check = app.sessions[0].conn.clone().expect("connected");
    let sql = format!("SELECT count(*) FROM pg_stat_activity WHERE pid = {own_pid}");
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    loop {
        let rows = tablecli_core::collect_rows(check.as_ref(), &sql)
            .await
            .expect("count");
        if rows[0][0] == Value::Int(0) {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the server still lists the dashboard's connection"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// On ClickHouse, with a long query running in another tab, the dashboard
/// answers (a connection of its own: one HTTP client more), lists the query
/// on Queries without its own, and kills it after asking.
#[cfg(feature = "clickhouse")]
#[tokio::test]
async fn on_clickhouse_the_dashboard_answers_during_a_long_query_and_kills_it() {
    let Some(db) = tablecli_testdb::clickhouse().await else {
        return;
    };
    let adapter = crate::registry::by_id("clickhouse").expect("clickhouse");
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let mut app = App::new(
        tx,
        None,
        None,
        Arc::new(tablecli_store::MemoryStore::default()),
    );
    tablecli_testdb::eventually(|| async {
        let parsed = adapter.parse_target(&db.url).expect("url");
        let config =
            ConnectConfig::new(adapter.options(), parsed.values, parsed.secrets).expect("config");
        adapter.connect(config).await
    })
    .await;
    app.init_connections(Some(crate::connections::StartTarget::Adhoc(
        adapter,
        adapter.parse_target(&db.url).expect("url"),
    )));
    settle(&mut app, &mut rx).await;
    app.dismiss_overlays();
    let query_tab = app.tab;
    let long = "SELECT sleepEachRow(0.5) FROM numbers(120) SETTINGS max_block_size = 1";
    app.run(vec![long.into()]);
    app.open_dashboard();
    pump_until(&mut app, &mut rx, "the overview", |a| {
        a.tabs[a.tab]
            .dashboard_shown()
            .and_then(|d| d.current())
            .is_some_and(|p| p.read == crate::dashboard::Read::Done)
    })
    .await;
    assert!(app.tabs[query_tab].running.is_some(), "still running");
    assert!(
        app.tabs[app.tab]
            .dashboard_shown()
            .is_some_and(|d| d.has_own_connection())
    );
    assert_eq!(
        app.tabs[app.tab]
            .dashboard_shown()
            .map(|d| d.labels())
            .unwrap_or_default()[..3],
        ["Overview", "Queries", "Merges"]
    );
    app.perform(crate::actions::Action::ShowResult(1));
    pump_until(&mut app, &mut rx, "the long query on Queries", |a| {
        a.tabs[a.tab]
            .dashboard_shown()
            .is_some_and(|d| d.grid().is_some())
            && find_row(a, "full_query", |q| q == long).is_some()
    })
    .await;
    assert!(
        find_row(&app, "full_query", |q| q.contains("system.processes")).is_none(),
        "the dashboard's own query is left out"
    );
    let i = find_row(&app, "full_query", |q| q == long).expect("the row");
    app.tabs[app.tab].results_mut().jump_row(i);
    app.pick_row_action(0);
    let Some(Overlay::Confirm { message, .. }) = &app.overlay else {
        panic!("asks first");
    };
    assert!(
        message.contains("KILL QUERY WHERE query_id = 'tablecli-"),
        "{message}"
    );
    app.on_overlay_key(crossterm::event::KeyEvent::from(
        crossterm::event::KeyCode::Char('y'),
    ));
    pump_until(&mut app, &mut rx, "the long query to be killed", |a| {
        a.tabs[query_tab].running.is_none()
    })
    .await;
    let said = app.tabs[query_tab].view.message_text().unwrap_or_default();
    assert!(said.to_lowercase().contains("cancel"), "{said}");
}

/// On ClickHouse, **Maintenance…** of a partitioned MergeTree table lists
/// its partitions from `system.parts`; dropping one shows the statement,
/// asks, runs it in a Maintenance tab and the partition is gone. Read-only,
/// none is offered and none runs.
#[cfg(feature = "clickhouse")]
#[tokio::test]
async fn on_clickhouse_a_partition_is_dropped_after_asking_and_not_read_only() {
    let Some(db) = tablecli_testdb::clickhouse().await else {
        return;
    };
    let adapter = crate::registry::by_id("clickhouse").expect("clickhouse");
    let admin = tablecli_testdb::eventually(|| async {
        let parsed = adapter.parse_target(&db.url).expect("url");
        let config =
            ConnectConfig::new(adapter.options(), parsed.values, parsed.secrets).expect("config");
        adapter.connect(config).await
    })
    .await;
    let table = format!("maint_app_{}", std::process::id());
    let parts = format!(
        "SELECT count() FROM system.parts WHERE database = 'default' AND table = '{table}' \
         AND active AND partition_id = '1'"
    );
    for sql in [
        format!("DROP TABLE IF EXISTS default.{table}"),
        format!(
            "CREATE TABLE default.{table} (k UInt8, v UInt32) ENGINE = MergeTree PARTITION BY k ORDER BY v"
        ),
        format!("INSERT INTO default.{table} SELECT number % 3, number FROM numbers(30)"),
    ] {
        tablecli_core::collect_rows(admin.as_ref(), &sql)
            .await
            .expect(&sql);
    }
    let path = ObjectPath::root()
        .child(tablecli_core::ObjectKind::Database, "default")
        .child(tablecli_core::ObjectKind::Table, &table);
    for read_only in [true, false] {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            tx,
            None,
            None,
            Arc::new(tablecli_store::MemoryStore::default()),
        );
        app.read_only = read_only;
        app.init_connections(Some(crate::connections::StartTarget::Adhoc(
            adapter,
            adapter.parse_target(&db.url).expect("url"),
        )));
        settle(&mut app, &mut rx).await;
        app.dismiss_overlays();
        app.open_maintenance_for(0, path.clone());
        pump_until(&mut app, &mut rx, "the list", |a| {
            matches!(a.overlay, Some(Overlay::Maintenance { .. }))
        })
        .await;
        let Some(Overlay::Maintenance { entries, why, .. }) = app.overlay.clone() else {
            panic!("{:?}", app.overlay);
        };
        if read_only {
            assert!(entries.is_empty(), "{entries:?}");
            assert!(why.is_some_and(|w| w.contains("read-only")));
            // Picked anyway (a list read before): refused, nothing runs.
            app.overlay = Some(Overlay::Maintenance {
                session: 0,
                on: table.clone(),
                entries: vec![crate::maintenance::Entry {
                    action: Maintenance::new("Drop", "a", "b", "x"),
                    sql: format!("ALTER TABLE default.{table} DROP PARTITION ID '1'"),
                    object: Some(table.clone()),
                }],
                selected: 0,
                why: None,
            });
            app.pick_maintenance(0);
            assert!(
                matches!(&app.status, Some(Outcome::Error(e)) if e.contains("read-only")),
                "{:?}",
                app.status
            );
            settle(&mut app, &mut rx).await;
            let still = tablecli_core::collect_rows(admin.as_ref(), &parts)
                .await
                .expect("parts");
            assert_eq!(still[0][0].to_string(), "1", "nothing ran read-only");
            app.dismiss_overlays();
            continue;
        }
        let names: Vec<&str> = entries.iter().map(|e| e.action.name.as_str()).collect();
        let drop = names
            .iter()
            .position(|n| n.starts_with("Drop partition 1  (10 rows, "))
            .unwrap_or_else(|| panic!("{names:?}"));
        assert_eq!(
            names
                .iter()
                .filter(|n| n.starts_with("Drop partition"))
                .count(),
            3,
            "{names:?}"
        );
        app.pick_maintenance(drop);
        let Some(Overlay::Confirm { message, .. }) = app.overlay.clone() else {
            panic!("asks first: {:?}", app.overlay);
        };
        let statement = format!("ALTER TABLE `default`.`{table}` DROP PARTITION ID '1'");
        assert!(message.contains(&statement), "{message}");
        assert!(
            message.contains("Drop partition 1  (10 rows, "),
            "{message}"
        );
        let tabs = app.tabs.len();
        app.on_overlay_key(crossterm::event::KeyEvent::from(
            crossterm::event::KeyCode::Char('y'),
        ));
        pump_until(&mut app, &mut rx, "the drop to run", |a| {
            a.tabs.len() > tabs && a.tabs[a.tab].running.is_none() && a.tabs[a.tab].maintenance
        })
        .await;
        assert_eq!(app.tabs[app.tab].name, "Maintenance");
    }
    let left = tablecli_core::collect_rows(admin.as_ref(), &parts)
        .await
        .expect("parts");
    assert_eq!(left[0][0].to_string(), "0", "partition 1 dropped");
    tablecli_core::collect_rows(admin.as_ref(), &format!("DROP TABLE default.{table}"))
        .await
        .expect("drop");
}
