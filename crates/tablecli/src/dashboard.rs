//! The dashboard (milestone 28, ADR 0020): a tab per connection whose
//! results pane shows the pages its adapter returns
//! ([`tablecli_core::Connection::dashboard`]) as labels in its strip.
//!
//! - A page asks the server when it is first shown, on Refresh, and,
//!   with the repeat switched on, every few seconds while it is the page
//!   shown in the tab in front. A figures page with counters reads twice,
//!   a second apart, for its rates. Nothing else asks: a tab in the
//!   background, or restored at start and not shown yet, sends nothing.
//! - The timers are deadlines the event loop waits for
//!   ([`App::dashboard_due`], [`App::dashboard_timer`]), not tasks: no
//!   task holds the message sender while nothing runs, so tests can tell
//!   that work is done (`test_support::settle`), and no reading is left
//!   in flight for a tab that went to the background.
//! - A rows page is the grid: its rows are a [`Results`], which the tab
//!   hands out as its shown result set ([`crate::tabs::Tab::results`]),
//!   so sort, filter, copy and export work on it unchanged.
//! - On a server the pages run on a connection of their own, opened with
//!   the session's settings as they were used ([`crate::tunnel::Again`]),
//!   and closed with the tab. Without one (it couldn't be opened, or the
//!   adapter asks for the tab's), a page takes the connection's turn like
//!   a plan does.
//! - Pages are not runs: they don't show in the history, and a statement
//!   run from the editor gives an ordinary result in the tab, after which
//!   the Dashboard button brings the pages back.

use std::sync::Arc;
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::Span;
use tablecli_core::dashboard::{Content, Page as Spec, RowAction};
use tablecli_core::{Column, Connection, DashboardSupport, ResultEvent, Row, RowSink, Value};

use crate::actions::{Action, Scope};
use crate::app::{App, ConfirmAction, Focus, Holder, Msg, Outcome, Overlay};
use crate::ui::catalog::SessionId;
use crate::ui::results::Results;
use crate::ui::theme::Theme;
use crate::view::{Axis, Bar, Handled, PaneView, Scroll};

/// How often the repeat reads the page shown.
pub(crate) const REPEAT_EVERY: Duration = Duration::from_secs(5);

/// The second reading of a page with counters, after the first.
pub(crate) const SECOND_READING: Duration = Duration::from_secs(1);

/// Rows a rows page loads at most.
pub(crate) const MAX_ROWS: u64 = 1000;

/// `m` on a page with row actions but no row (nothing running, say).
const NO_ROW: &str = "No row to act on";

/// How far back a figures page keeps its readings, for its lines.
pub(crate) const HISTORY: Duration = Duration::from_secs(600);

/// Readings further apart than this are a gap in a line: the repeat was
/// off for a while, or the page wasn't shown.
pub(crate) const GAP: Duration = Duration::from_secs(3 * REPEAT_EVERY.as_secs());

/// One reading of a figures page, as its lines draw it: per figure, the
/// value drawn (a counter's rate since the reading before, a value with
/// a maximum as it is; `None`: nothing to draw, or not a number).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Point {
    pub(crate) at: Instant,
    pub(crate) values: Vec<Option<f64>>,
    /// A gap before it: the line doesn't join it to the one before.
    pub(crate) gap_before: bool,
}

/// What a dashboard's tasks report.
#[derive(Debug)]
pub(crate) enum DashMsg {
    /// The connection of its own, opened or not.
    Opened(Result<Arc<dyn Connection>, String>),
    /// The pages, as the adapter wrote them for the server.
    Pages(Result<Option<tablecli_core::dashboard::Dashboard>, String>),
    /// A reading of page `page`, for reading `generation` (older ones are
    /// dropped).
    Read {
        page: usize,
        generation: u64,
        result: Result<Reading, String>,
    },
    /// A row action ran.
    Acted {
        label: String,
        result: Result<String, String>,
    },
}

/// One reading of a page's query.
#[derive(Debug)]
pub(crate) struct Reading {
    pub(crate) columns: Vec<Column>,
    pub(crate) rows: Vec<Row>,
    /// More rows than [`MAX_ROWS`] were there.
    pub(crate) more: bool,
    pub(crate) at: Instant,
    pub(crate) elapsed: Duration,
}

/// How far the dashboard has come.
#[derive(Debug)]
enum Stage {
    /// Nothing asked yet: not shown since it was made or restored, or its
    /// connection was closed.
    Waiting,
    /// Opening its own connection.
    Opening,
    /// Asking for the pages.
    Asking,
    /// The pages are known.
    Ready,
    /// The pages couldn't be had (Refresh asks again).
    Failed(String),
}

/// The connection pages run on.
#[derive(Default)]
enum Link {
    #[default]
    None,
    /// Its own: closed with the tab.
    Own(Arc<dyn Connection>),
    /// The tab's, taking its turn.
    Shared,
}

impl std::fmt::Debug for Link {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::None => "None",
            Self::Own(_) => "Own",
            Self::Shared => "Shared",
        })
    }
}

/// What a page shows of its last reading.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Read {
    NotRun,
    Loading,
    Failed(String),
    Done,
}

/// A figures page's reading: its time, columns and row.
#[derive(Debug, Clone)]
pub(crate) struct Sample {
    pub(crate) at: Instant,
    pub(crate) columns: Vec<Column>,
    pub(crate) row: Row,
}

impl Sample {
    /// The value of `column`.
    pub(crate) fn get(&self, column: &str) -> Option<&Value> {
        let i = self.columns.iter().position(|c| c.name == column)?;
        self.row.get(i)
    }
}

/// One page and what was read of it.
#[derive(Debug)]
pub(crate) struct PageState {
    pub(crate) spec: Spec,
    pub(crate) read: Read,
    /// A rows page's rows: the grid's.
    pub(crate) results: Results,
    /// A figures page's last two readings (the earlier first).
    pub(crate) samples: Vec<Sample>,
    /// How long the last reading took.
    pub(crate) elapsed: Option<Duration>,
    /// A figures page's readings while it was shown, the last
    /// [`HISTORY`] at most (in memory only, for its lines).
    pub(crate) history: std::collections::VecDeque<Point>,
    /// The page stopped being shown since its last reading: the next is
    /// after a gap.
    pub(crate) break_next: bool,
}

impl PageState {
    pub(crate) fn new(spec: Spec) -> Self {
        Self {
            spec,
            read: Read::NotRun,
            results: Results::default(),
            samples: Vec::new(),
            elapsed: None,
            history: std::collections::VecDeque::new(),
            break_next: false,
        }
    }

    /// Records the reading just taken (the last sample) for the lines:
    /// a counter's rate since the sample before (none across a gap), a
    /// figure with a maximum as it is; older than [`HISTORY`] is dropped.
    pub(crate) fn record(&mut self) {
        let Content::Figures(f) = &self.spec.content else {
            return;
        };
        let Some(cur) = self.samples.last() else {
            return;
        };
        let prev = (self.samples.len() >= 2).then(|| &self.samples[self.samples.len() - 2]);
        let gap = self.break_next
            || self
                .history
                .back()
                .is_none_or(|p| cur.at.saturating_duration_since(p.at) > GAP);
        let number = |s: &Sample, c: &str| s.get(c).and_then(crate::ui::dashboard::number);
        let values = f
            .figures
            .iter()
            .map(|fig| {
                if fig.counter {
                    let prev = prev.filter(|_| !gap)?;
                    let (a, b) = (number(prev, &fig.column)?, number(cur, &fig.column)?);
                    let dt = cur.at.saturating_duration_since(prev.at).as_secs_f64();
                    (b >= a && dt > 0.0).then_some((b - a) / dt)
                } else if fig.max.is_some() {
                    number(cur, &fig.column)
                } else {
                    None
                }
            })
            .collect();
        let at = cur.at;
        self.history.push_back(Point {
            at,
            values,
            gap_before: gap,
        });
        self.break_next = false;
        while self
            .history
            .front()
            .is_some_and(|p| at.saturating_duration_since(p.at) > HISTORY)
        {
            self.history.pop_front();
        }
    }

    /// A counter on this page needs a second reading for its rate.
    fn wants_second_reading(&self) -> bool {
        matches!(&self.spec.content, Content::Figures(f) if f.figures.iter().any(|f| f.counter))
            && self.samples.len() < 2
    }
}

/// The dashboard of a connection, held by its tab.
#[derive(Debug)]
pub(crate) struct Dashboard {
    pub(crate) session: SessionId,
    /// Shown in the pane; else the tab's own results (a statement run from
    /// its editor) until the Dashboard button brings it back.
    pub(crate) shown: bool,
    stage: Stage,
    link: Link,
    /// Why it has no connection of its own, said on its pages.
    pub(crate) shared_why: Option<String>,
    pub(crate) pages: Vec<PageState>,
    /// The page shown.
    pub(crate) page: usize,
    /// The page to show once the pages are known (a restored tab's).
    want: Option<String>,
    /// The repeat is on.
    pub(crate) repeat: bool,
    /// When the page shown is read next, if it is.
    due: Option<Instant>,
    /// Counts readings; a reading for an older one is dropped.
    generation: u64,
    /// The page whose reading is on its way.
    in_flight: Option<usize>,
    pub(crate) scroll: Scroll,
    /// Rows of the page as last drawn (for scrolling).
    pub(crate) drawn_rows: usize,
    /// The page whose SQL was put in the editor last.
    in_editor: Option<usize>,
    /// Restored at start and not asked to load yet: nothing runs.
    parked: bool,
    /// The connection's name, for what a restored dashboard says.
    pub(crate) connection: String,
    /// Its connection is read-only: no maintenance is offered.
    pub(crate) read_only: bool,
    /// Where the page was drawn last, and the lines of an actions page's
    /// entries there (first, past the last, entry), for clicks.
    pub(crate) drawn_area: Rect,
    pub(crate) drawn_entries: Vec<(usize, usize, usize)>,
}

impl Dashboard {
    /// A dashboard of `session`, not asked anything yet; shows `page`
    /// first once its pages are known (a restored tab's).
    pub(crate) fn new(session: SessionId, page: Option<String>) -> Self {
        Self {
            session,
            shown: true,
            stage: Stage::Waiting,
            link: Link::None,
            shared_why: None,
            pages: Vec::new(),
            page: 0,
            want: page,
            repeat: false,
            due: None,
            generation: 0,
            in_flight: None,
            scroll: Scroll::default(),
            drawn_rows: 0,
            in_editor: None,
            parked: false,
            connection: String::new(),
            read_only: false,
            drawn_area: Rect::default(),
            drawn_entries: Vec::new(),
        }
    }

    /// A dashboard restored at start, on `page`: it says what it is and
    /// waits to be asked (`Enter`, `r`, `↻`, its page label) before it
    /// opens a connection or sends anything.
    pub(crate) fn restored(session: SessionId, page: Option<String>) -> Self {
        Self {
            parked: true,
            ..Self::new(session, page)
        }
    }

    /// Restored and not asked to load yet.
    #[cfg(test)]
    pub(crate) fn parked(&self) -> bool {
        self.parked
    }

    /// The user asked: a restored dashboard may load now.
    pub(crate) fn unpark(&mut self) {
        self.parked = false;
    }

    /// The labels of the strip: its pages, or, restored and not loaded,
    /// the page it was on.
    pub(crate) fn labels(&self) -> Vec<String> {
        if self.parked {
            return vec![self.want.clone().unwrap_or_else(|| "Dashboard".into())];
        }
        self.pages
            .iter()
            .take(self.page_count())
            .map(|p| p.spec.name.clone())
            .collect()
    }

    /// Every maintenance action of its pages, once they are known.
    pub(crate) fn actions(&self) -> Option<Vec<tablecli_core::dashboard::Maintenance>> {
        matches!(self.stage, Stage::Ready).then(|| {
            self.pages
                .iter()
                .filter_map(|p| match &p.spec.content {
                    Content::Actions(a) => Some(a.clone()),
                    _ => None,
                })
                .flatten()
                .collect()
        })
    }

    /// The page shown is an actions page.
    pub(crate) fn on_actions(&self) -> bool {
        self.current()
            .is_some_and(|p| matches!(p.spec.content, Content::Actions(_)))
    }

    /// The page shown, once the pages are known.
    pub(crate) fn current(&self) -> Option<&PageState> {
        matches!(self.stage, Stage::Ready)
            .then(|| self.pages.get(self.page))
            .flatten()
    }

    fn current_mut(&mut self) -> Option<&mut PageState> {
        if matches!(self.stage, Stage::Ready) {
            self.pages.get_mut(self.page)
        } else {
            None
        }
    }

    /// The name of the page shown (saved with the tab).
    pub(crate) fn page_name(&self) -> Option<String> {
        self.current()
            .map(|p| p.spec.name.clone())
            .or_else(|| self.want.clone())
    }

    /// The grid of the page shown, when it is a rows page with rows read.
    pub(crate) fn grid(&self) -> Option<&Results> {
        let p = self.current().filter(|_| self.shown)?;
        (matches!(p.spec.content, Content::Rows(_))
            && p.results.has_result_set()
            && !matches!(p.read, Read::Failed(_)))
        .then_some(&p.results)
    }

    pub(crate) fn grid_mut(&mut self) -> Option<&mut Results> {
        self.grid()?;
        self.current_mut().map(|p| &mut p.results)
    }

    /// The pane shows this dashboard's own view (not the grid).
    pub(crate) fn is_pane(&self) -> bool {
        self.shown && self.grid().is_none()
    }

    /// Pages in the strip.
    pub(crate) fn page_count(&self) -> usize {
        if self.parked {
            1
        } else if matches!(self.stage, Stage::Ready) {
            self.pages.len()
        } else {
            0
        }
    }

    /// Shows page `i` (it is read, if it never was, by
    /// [`App::dashboard_if_needed`]).
    pub(crate) fn select(&mut self, i: usize) {
        if self.parked {
            // A click on its label loads it.
            self.parked = false;
            return;
        }
        if i < self.page_count() && i != self.page {
            if let Some(left) = self.pages.get_mut(self.page) {
                left.break_next = true;
            }
            self.page = i;
            self.scroll = Scroll::default();
            // The repeat follows the page shown, from now.
            if self.repeat {
                self.due = Some(Instant::now() + REPEAT_EVERY);
            }
        }
    }

    /// A reading is on its way.
    pub(crate) fn reading(&self) -> bool {
        self.in_flight.is_some() || matches!(self.stage, Stage::Opening | Stage::Asking)
    }

    /// Stops the repeat.
    pub(crate) fn stop_repeat(&mut self) {
        self.repeat = false;
        self.due = None;
    }

    /// A statement runs from the tab's editor: its result is shown, and
    /// the dashboard stays behind its button.
    pub(crate) fn hide(&mut self) {
        self.shown = false;
        self.in_editor = None;
        self.stop_repeat();
    }

    /// The SQL behind the page shown, for the editor: its query, or its
    /// maintenance statements, or its note as a comment.
    pub(crate) fn editor_text(&self) -> Option<String> {
        let p = self.current()?;
        Some(match &p.spec.content {
            Content::Figures(f) => f.sql.clone(),
            Content::Rows(r) => r.sql.clone(),
            Content::Actions(list) => list
                .iter()
                .filter(|a| a.scope == tablecli_core::dashboard::ActionScope::Database)
                .map(|a| format!("-- {}: {}\n{};", a.name, a.about, a.statement))
                .collect::<Vec<_>>()
                .join("\n\n"),
            Content::Note(note) => note
                .lines()
                .map(|l| format!("-- {l}"))
                .collect::<Vec<_>>()
                .join("\n"),
        })
    }

    /// The text shown, for `y` (copy) on a page that isn't the grid.
    pub(crate) fn message_text(&self) -> Option<String> {
        crate::ui::dashboard::page_text(self)
    }

    /// Closes its own connection, in the background (with the tab, or
    /// when its session's connection closes): the server then no longer
    /// lists it.
    pub(crate) fn close(&mut self) {
        if let Link::Own(conn) = std::mem::take(&mut self.link) {
            tokio::spawn(async move {
                let _ = conn.close().await;
            });
        }
    }

    /// Its own connection, taken to be closed at exit.
    pub(crate) fn take_own_connection(&mut self) -> Option<Arc<dyn Connection>> {
        match std::mem::take(&mut self.link) {
            Link::Own(conn) => Some(conn),
            other => {
                self.link = other;
                None
            }
        }
    }

    /// Back to asking nothing (its session's connection closed).
    fn reset(&mut self) {
        self.close();
        self.want = self.page_name();
        self.stage = Stage::Waiting;
        self.pages.clear();
        self.page = 0;
        self.stop_repeat();
        self.in_flight = None;
        self.generation += 1;
        self.in_editor = None;
    }

    /// A dashboard of `session` whose pages are known (for drawing tests).
    #[cfg(test)]
    pub(crate) fn with_pages(
        session: SessionId,
        pages: tablecli_core::dashboard::Dashboard,
    ) -> Self {
        let mut d = Self::new(session, None);
        d.pages = pages.pages.into_iter().map(PageState::new).collect();
        d.stage = Stage::Ready;
        d
    }

    /// Whether it has a connection of its own.
    #[cfg(test)]
    pub(crate) fn has_own_connection(&self) -> bool {
        matches!(self.link, Link::Own(_))
    }

    /// What the pane says before the pages are known.
    pub(crate) fn stage_text(&self) -> Option<(bool, String)> {
        match &self.stage {
            Stage::Waiting if self.parked => {
                let of = if self.connection.is_empty() {
                    "this connection".to_owned()
                } else {
                    format!("“{}”", self.connection)
                };
                let page = self.want.as_deref().unwrap_or("its first page");
                Some((
                    false,
                    format!(
                        "The dashboard of {of}, on {page}: nothing is read until you ask.\n\n\
                         Enter, r, ↻ or a click on the page's label loads it."
                    ),
                ))
            }
            Stage::Waiting => Some((false, "Shown once connected…".into())),
            Stage::Opening => Some((false, "Opening a connection for the dashboard…".into())),
            Stage::Asking => Some((false, "Asking the server what it has…".into())),
            Stage::Failed(e) => Some((
                true,
                format!(
                    "The dashboard couldn't be read: {}\n\nRefresh (r) asks again.",
                    crate::messages::harmless(e)
                ),
            )),
            Stage::Ready if self.pages.is_empty() => {
                Some((false, "This connection has no dashboard.".into()))
            }
            Stage::Ready => None,
        }
    }
}

impl PaneView for Dashboard {
    fn title(&self, theme: &Theme) -> Vec<Span<'static>> {
        crate::ui::dashboard::title(self, theme)
    }

    fn scope(&self) -> Scope {
        Scope::Dashboard
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme) {
        crate::ui::dashboard::render(self, area, buf, theme);
    }

    fn bars(&self) -> [Option<Bar>; 2] {
        let content = (self.scroll.viewport.0, self.drawn_rows);
        self.scroll.bars(content)
    }

    fn scroll_by(&mut self, _dx: isize, dy: isize) {
        let content = (self.scroll.viewport.0, self.drawn_rows);
        self.scroll.by(0, dy, content);
    }

    fn jump(&mut self, axis: Axis, index: usize) {
        let content = (self.scroll.viewport.0, self.drawn_rows);
        self.scroll.jump(axis, index, content);
    }

    fn on_click(&mut self, _area: Rect, x: u16, y: u16, _double: bool) -> Handled {
        let a = self.drawn_area;
        if !self.on_actions() || !a.contains(ratatui::layout::Position::new(x, y)) {
            return Handled::No;
        }
        let line = self.scroll.offset.1 + usize::from(y - a.y);
        match self
            .drawn_entries
            .iter()
            .find(|(first, end, _)| (*first..*end).contains(&line))
        {
            Some(&(_, _, i)) => Handled::Do(Action::DashboardRowPick(i)),
            None => Handled::Yes,
        }
    }

    fn on_key(&mut self, key: &KeyEvent) -> Handled {
        if self.parked && key.code == KeyCode::Enter && key.modifiers.is_empty() {
            return Handled::Do(Action::DashboardRefresh);
        }
        // An actions page: Enter lists them to pick one.
        if self.on_actions() && key.code == KeyCode::Enter && key.modifiers.is_empty() {
            return Handled::Do(Action::DashboardRowMenu);
        }
        if let Some(action) = key_action(key) {
            return Handled::Do(action);
        }
        if key.code == KeyCode::Char('y') && key.modifiers.is_empty() {
            return Handled::Do(Action::MessageCopy);
        }
        let content = (self.scroll.viewport.0, self.drawn_rows);
        if self.scroll.key(key, content) {
            Handled::Yes
        } else {
            Handled::No
        }
    }
}

/// The dashboard's own keys, on every page: `r` reads it again, `R`
/// switches the repeat, `m` opens the row's actions.
fn key_action(key: &KeyEvent) -> Option<Action> {
    if !key
        .modifiers
        .difference(crossterm::event::KeyModifiers::SHIFT)
        .is_empty()
    {
        return None;
    }
    match key.code {
        KeyCode::Char('r') => Some(Action::DashboardRefresh),
        KeyCode::Char('R') => Some(Action::DashboardRepeat),
        KeyCode::Char('m') => Some(Action::DashboardRowMenu),
        _ => None,
    }
}

/// Reads `sql` on `conn`: at most [`MAX_ROWS`] rows, within `max_bytes`,
/// cancelled at `timeout` (then waited for, so the connection is left
/// clean).
async fn read(
    conn: Arc<dyn Connection>,
    sql: String,
    max_bytes: Option<usize>,
    timeout: Option<Duration>,
) -> Result<Reading, String> {
    let started = Instant::now();
    let (sink, mut rx) = RowSink::channel(Some(MAX_ROWS));
    let sink = sink.with_max_bytes(max_bytes);
    let collect = async move {
        let mut columns = Vec::new();
        let mut rows = Vec::new();
        while let Some(ev) = rx.recv().await {
            match ev {
                ResultEvent::Columns(c) => columns = c,
                ResultEvent::ColumnsAdded(c) => columns.extend(c),
                ResultEvent::Rows(batch) => rows.extend(batch),
                ResultEvent::Message(_) => {}
            }
        }
        crate::ui::results::widen(&mut rows, columns.len());
        (columns, rows)
    };
    let work = async { tokio::join!(conn.execute(&sql, sink), collect) };
    let mut work = std::pin::pin!(work);
    let (summary, (columns, rows)) = match timeout {
        None => work.await,
        Some(limit) => {
            tokio::select! {
                done = &mut work => done,
                () = tokio::time::sleep(limit) => {
                    if let Some(c) = conn.canceller() {
                        let _ = c.cancel().await;
                    }
                    let _ = work.await;
                    return Err(format!(
                        "Stopped after {} (the query timeout)",
                        crate::app::fmt_duration(limit)
                    ));
                }
            }
        }
    };
    let summary = summary.map_err(|e| e.to_string())?;
    Ok(Reading {
        columns,
        rows,
        more: summary.truncated,
        at: Instant::now(),
        elapsed: started.elapsed(),
    })
}

impl App {
    /// The tab holding `session`'s dashboard.
    fn dashboard_tab(&self, session: SessionId) -> Option<usize> {
        self.tabs
            .iter()
            .position(|t| t.dashboard.as_ref().is_some_and(|d| d.session == session))
    }

    /// The tab with id `tab`, if it has a dashboard.
    fn dashboard_index(&self, tab: u64) -> Option<usize> {
        self.tab_index(tab)
            .filter(|&ti| self.tabs[ti].dashboard.is_some())
    }

    /// The Dashboard button, `F10`, `:dashboard`: the dashboard of the
    /// connection in use.
    pub(crate) fn open_dashboard(&mut self) {
        let session = self.tabs[self.tab].session.or(self.active);
        match session {
            Some(id) => self.open_dashboard_for(id),
            None => {
                self.status = Some(Outcome::Error(
                    "No connection: select one in the catalog for its dashboard".into(),
                ));
            }
        }
    }

    /// Shows `session`'s dashboard: the tab that has it, or a new one
    /// named after the connection. Connects first if needed.
    pub(crate) fn open_dashboard_for(&mut self, session: SessionId) {
        let Some(s) = self.sessions.get(session).filter(|s| !s.removed) else {
            return;
        };
        if !s.adapter.info().capabilities.dashboard.exists() {
            self.status = Some(Outcome::Error(format!(
                "{} connections have no dashboard yet",
                s.adapter.info().name
            )));
            return;
        }
        let label = s.label.clone();
        let ti = match self.dashboard_tab(session) {
            Some(ti) => ti,
            None => {
                let ti = self.new_tab(Some(label));
                self.tabs[ti].session = Some(session);
                self.tabs[ti].dashboard = Some(Box::new(Dashboard::new(session, None)));
                ti
            }
        };
        self.select_tab(ti);
        if let Some(d) = &mut self.tabs[ti].dashboard {
            d.shown = true;
            d.unpark();
        }
        self.dashboard_to_editor(ti);
        self.set_focus(Focus::Results);
        self.ensure_connected(session);
        self.dashboard_if_needed();
    }

    /// Puts the SQL of the page shown in tab `ti`'s editor.
    /// Once per page shown: what the user then types there is theirs.
    fn dashboard_to_editor(&mut self, ti: usize) {
        let Some(d) = self.tabs[ti].dashboard.as_deref_mut().filter(|d| d.shown) else {
            return;
        };
        if d.in_editor == Some(d.page) {
            return;
        }
        let Some(text) = d.editor_text() else {
            return;
        };
        d.in_editor = Some(d.page);
        self.tabs[ti].editor.set_text(&text);
        self.tabs[ti].editor.jump_to(0, 0);
    }

    /// Does what the dashboard of the tab in front needs: asks for its
    /// pages once connected, and reads the page shown if it never was.
    /// Called after every message, event and action; asks nothing for a
    /// tab in the background.
    pub(crate) fn dashboard_if_needed(&mut self) {
        let ti = self.tab;
        let Some(d) = self.tabs.get(ti).and_then(|t| t.dashboard.as_deref()) else {
            return;
        };
        if !d.shown {
            return;
        }
        let read_only = self.maintenance_refused(d.session).is_some();
        if let Some(d) = self.tabs[ti].dashboard.as_deref_mut() {
            d.read_only = read_only;
        }
        let Some(d) = self.tabs[ti].dashboard.as_deref() else {
            return;
        };
        match d.stage {
            Stage::Waiting if d.parked => {}
            Stage::Waiting => self.start_dashboard(ti),
            Stage::Ready if d.in_flight.is_none() => {
                if d.current().is_some_and(|p| p.read == Read::NotRun) {
                    let page = d.page;
                    self.read_page(ti, page);
                }
                self.dashboard_to_editor(ti);
            }
            _ => {}
        }
    }

    /// Opens the dashboard's own connection, or asks for its pages on the
    /// tab's, once its session is connected.
    fn start_dashboard(&mut self, ti: usize) {
        let Some(d) = self.tabs[ti].dashboard.as_deref() else {
            return;
        };
        let session = d.session;
        let tab = self.tabs[ti].id;
        let Some(s) = self.sessions.get(session).filter(|s| !s.removed) else {
            return;
        };
        let Some(conn) = s.conn.clone() else {
            return; // asked again once connected
        };
        let support = s.adapter.info().capabilities.dashboard;
        let again = self.reconnect.get(&session).cloned();
        let tx = self.tx.clone();
        let Some(d) = self.tabs[ti].dashboard.as_deref_mut() else {
            return;
        };
        match (support, again) {
            (DashboardSupport::OwnConnection, Some(again)) => {
                d.stage = Stage::Opening;
                tokio::spawn(async move {
                    let result = again.connect().await;
                    let _ = tx.send(Msg::Dashboard {
                        tab,
                        msg: DashMsg::Opened(result),
                    });
                });
            }
            (DashboardSupport::OwnConnection, None) => {
                d.shared_why = Some("it has no connection of its own".into());
                d.link = Link::Shared;
                self.ask_pages(ti, conn);
            }
            _ => {
                d.link = Link::Shared;
                self.ask_pages(ti, conn);
            }
        }
    }

    /// Asks `conn` for the dashboard's pages.
    fn ask_pages(&mut self, ti: usize, conn: Arc<dyn Connection>) {
        let tab = self.tabs[ti].id;
        if let Some(d) = self.tabs[ti].dashboard.as_deref_mut() {
            d.stage = Stage::Asking;
        }
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let result = conn.dashboard().await.map_err(|e| e.to_string());
            let _ = tx.send(Msg::Dashboard {
                tab,
                msg: DashMsg::Pages(result),
            });
        });
    }

    /// The connection tab `ti`'s dashboard runs on, and whether it is the
    /// tab's (shared: it takes the turn).
    fn dashboard_conn(&self, ti: usize) -> Option<(Arc<dyn Connection>, bool)> {
        let d = self.tabs[ti].dashboard.as_deref()?;
        match &d.link {
            Link::Own(conn) => Some((conn.clone(), false)),
            Link::Shared => self
                .sessions
                .get(d.session)
                .and_then(|s| s.conn.clone())
                .map(|c| (c, true)),
            Link::None => None,
        }
    }

    /// Reads page `page` of tab `ti`'s dashboard.
    fn read_page(&mut self, ti: usize, page: usize) {
        let tab = self.tabs[ti].id;
        let Some((conn, shared)) = self.dashboard_conn(ti) else {
            return;
        };
        let Some(d) = self.tabs[ti].dashboard.as_deref() else {
            return;
        };
        let session = d.session;
        let Some(sql) = d
            .pages
            .get(page)
            .and_then(|p| p.spec.sql())
            .map(str::to_owned)
        else {
            return;
        };
        let read_only = self.read_only
            || self
                .sessions
                .get(session)
                .is_some_and(|s| s.read_only_option());
        let dialect = self
            .sessions
            .get(session)
            .map_or(tablecli_core::Dialect::Ansi, |s| s.adapter.info().dialect);
        let refused = if read_only {
            tablecli_core::read_only_violation(&sql, dialect)
        } else {
            None
        };
        let busy = if shared {
            self.turns
                .get(&session)
                .filter(|h| **h != Holder::Dashboard { tab })
                .map(|_| self.busy_with(session).unwrap_or_default())
        } else {
            None
        };
        let Some(d) = self.tabs[ti].dashboard.as_deref_mut() else {
            return;
        };
        d.due = None;
        let Some(p) = d.pages.get_mut(page) else {
            return;
        };
        if let Some(why) = refused {
            p.read = Read::Failed(format!("Not read: {why}"));
            d.stop_repeat();
            return;
        }
        if let Some(busy) = busy {
            p.read = Read::Failed(format!(
                "Waiting: {busy}, and the dashboard has no connection of its own. \
                 Refresh (r) once it has ended."
            ));
            d.stop_repeat();
            return;
        }
        if p.read != Read::Done {
            p.read = Read::Loading;
        }
        d.generation += 1;
        d.in_flight = Some(page);
        let generation = d.generation;
        if shared {
            self.take_turn(session, Holder::Dashboard { tab });
        }
        let tx = self.tx.clone();
        let max_bytes = self.max_result_bytes;
        let timeout = self.query_timeout;
        tokio::spawn(async move {
            let result = read(conn, sql, max_bytes, timeout).await;
            let _ = tx.send(Msg::Dashboard {
                tab,
                msg: DashMsg::Read {
                    page,
                    generation,
                    result,
                },
            });
        });
    }

    /// A dashboard task's report.
    pub(crate) fn on_dashboard_msg(&mut self, tab: u64, msg: DashMsg) {
        let Some(ti) = self.dashboard_index(tab) else {
            // Its tab was closed: a connection opened for it is closed too.
            if let DashMsg::Opened(Ok(conn)) = msg {
                tokio::spawn(async move {
                    let _ = conn.close().await;
                });
            }
            return;
        };
        match msg {
            DashMsg::Opened(result) => self.on_dashboard_opened(ti, result),
            DashMsg::Pages(result) => self.on_dashboard_pages(ti, result),
            DashMsg::Read {
                page,
                generation,
                result,
            } => self.on_dashboard_read(ti, page, generation, result),
            DashMsg::Acted { label, result } => {
                self.status = Some(match result {
                    Ok(said) => Outcome::Info(format!("{label}: {said}")),
                    Err(e) => Outcome::Error(format!("{label}: {e}")),
                });
                if ti == self.tab {
                    self.dashboard_refresh();
                }
            }
        }
    }

    fn on_dashboard_opened(&mut self, ti: usize, result: Result<Arc<dyn Connection>, String>) {
        let Some(d) = self.tabs[ti].dashboard.as_deref_mut() else {
            return;
        };
        if !matches!(d.stage, Stage::Opening) {
            // Reset meanwhile (its session disconnected).
            if let Ok(conn) = result {
                tokio::spawn(async move {
                    let _ = conn.close().await;
                });
            }
            return;
        }
        let session = d.session;
        match result {
            Ok(conn) => {
                d.link = Link::Own(conn.clone());
                self.ask_pages(ti, conn);
            }
            Err(e) => {
                d.shared_why = Some(format!(
                    "a connection of its own couldn't be opened ({})",
                    crate::messages::harmless(&e)
                ));
                d.link = Link::Shared;
                match self.sessions.get(session).and_then(|s| s.conn.clone()) {
                    Some(conn) => self.ask_pages(ti, conn),
                    None => d.stage = Stage::Waiting,
                }
            }
        }
    }

    fn on_dashboard_pages(
        &mut self,
        ti: usize,
        result: Result<Option<tablecli_core::dashboard::Dashboard>, String>,
    ) {
        let Some(d) = self.tabs[ti].dashboard.as_deref_mut() else {
            return;
        };
        match result {
            Ok(pages) => {
                d.pages = pages
                    .map(|p| p.pages)
                    .unwrap_or_default()
                    .into_iter()
                    .map(PageState::new)
                    .collect();
                d.page = d
                    .want
                    .take()
                    .and_then(|w| d.pages.iter().position(|p| p.spec.name == w))
                    .unwrap_or(0);
                d.stage = Stage::Ready;
            }
            Err(e) => d.stage = Stage::Failed(e),
        }
        if ti == self.tab {
            self.dashboard_if_needed();
        }
    }

    fn on_dashboard_read(
        &mut self,
        ti: usize,
        page: usize,
        generation: u64,
        result: Result<Reading, String>,
    ) {
        let tab = self.tabs[ti].id;
        let in_front = ti == self.tab;
        let Some(d) = self.tabs[ti].dashboard.as_deref_mut() else {
            return;
        };
        let session = d.session;
        if generation != d.generation {
            return;
        }
        d.in_flight = None;
        let Some(p) = d.pages.get_mut(page) else {
            return;
        };
        let mut second = false;
        match result {
            Ok(reading) => {
                p.elapsed = Some(reading.elapsed);
                p.read = Read::Done;
                match &p.spec.content {
                    Content::Rows(r) => {
                        let sql = r.sql.clone();
                        p.results.refresh_rows(reading.columns, reading.rows);
                        p.results.sql = sql;
                        p.results.session = Some(session);
                        p.results.elapsed = Some(reading.elapsed);
                        p.results.summary = Some(tablecli_core::ExecSummary {
                            has_result_set: true,
                            rows: p.results.loaded_rows() as u64,
                            truncated: reading.more,
                            rows_affected: None,
                            memory_capped: false,
                            messages_dropped: 0,
                        });
                    }
                    Content::Figures(_) => {
                        let row = reading.rows.into_iter().next().unwrap_or_default();
                        p.samples.push(Sample {
                            at: reading.at,
                            columns: reading.columns,
                            row,
                        });
                        if p.samples.len() > 2 {
                            p.samples.remove(0);
                        }
                        p.record();
                        second = p.wants_second_reading();
                    }
                    Content::Actions(_) | Content::Note(_) => {}
                }
            }
            Err(e) => {
                p.read = Read::Failed(e);
                p.samples.clear();
                d.stop_repeat();
            }
        }
        // The next reading of the page shown, for the tab in front.
        if in_front && page == d.page {
            if second {
                d.due = Some(Instant::now() + SECOND_READING);
            } else if d.repeat {
                d.due = Some(Instant::now() + REPEAT_EVERY);
            }
        }
        self.release_turn(session, Holder::Dashboard { tab });
        if in_front {
            self.dashboard_if_needed();
        }
    }

    /// When the dashboard of the tab in front reads its page next (the
    /// event loop waits for it); `None`: it doesn't.
    pub(crate) fn dashboard_due(&self) -> Option<Instant> {
        let d = self.tabs.get(self.tab)?.dashboard.as_deref()?;
        if !d.shown || d.reading() {
            return None;
        }
        d.due
    }

    /// [`App::dashboard_due`] has come: the page shown is read.
    pub(crate) fn dashboard_timer(&mut self) {
        if self.dashboard_due().is_none() {
            return;
        }
        let ti = self.tab;
        if let Some(d) = self.tabs[ti].dashboard.as_deref_mut() {
            d.due = None;
            let page = d.page;
            self.read_page(ti, page);
        }
    }

    /// Refresh (`r`, `↻`): reads the page shown again (or asks for the
    /// pages again after they failed).
    pub(crate) fn dashboard_refresh(&mut self) {
        let ti = self.tab;
        let Some(d) = self.tabs[ti].dashboard.as_deref_mut() else {
            self.status = Some(Outcome::Error("No dashboard in this tab".into()));
            return;
        };
        if !d.shown {
            let session = d.session;
            return self.open_dashboard_for(session);
        }
        match d.stage {
            Stage::Waiting if d.parked => {
                d.unpark();
                self.dashboard_if_needed();
            }
            Stage::Failed(_) => {
                d.stage = Stage::Waiting;
                self.dashboard_if_needed();
            }
            Stage::Ready if d.in_flight.is_none() => {
                let page = d.page;
                // A refresh starts the rates afresh only if the last
                // reading is too old to compare with.
                self.read_page(ti, page);
            }
            _ => {}
        }
    }

    /// The repeat switch (`R`, the switch at the end of the strip).
    pub(crate) fn dashboard_toggle_repeat(&mut self) {
        let ti = self.tab;
        let Some(d) = self.tabs[ti].dashboard.as_deref_mut() else {
            self.status = Some(Outcome::Error("No dashboard in this tab".into()));
            return;
        };
        d.unpark();
        if d.repeat {
            d.stop_repeat();
            self.status = Some(Outcome::Info("The dashboard no longer repeats".into()));
            return;
        }
        d.repeat = true;
        let failed = d
            .current()
            .is_some_and(|p| matches!(p.read, Read::Failed(_)));
        self.status = Some(Outcome::Info(format!(
            "The page shown is read every {} s while this tab is in front",
            REPEAT_EVERY.as_secs()
        )));
        if failed || d.current().is_some_and(|p| p.read == Read::Done) {
            // Now, then every few seconds.
            self.dashboard_refresh();
        }
        if let Some(d) = self.tabs[ti].dashboard.as_deref_mut()
            && d.in_flight.is_none()
            && d.due.is_none()
        {
            d.due = Some(Instant::now() + REPEAT_EVERY);
        }
    }

    /// Another tab came in front: the repeat of every dashboard behind
    /// stops (called by `select_tab`).
    pub(crate) fn dashboard_left_front(&mut self) {
        let front = self.tab;
        for (i, t) in self.tabs.iter_mut().enumerate() {
            if i != front
                && let Some(d) = t.dashboard.as_deref_mut()
            {
                d.stop_repeat();
                // Not shown: the next reading is after a gap.
                for p in &mut d.pages {
                    p.break_next = true;
                }
            }
        }
    }

    /// `session`'s connection was closed: its dashboards close theirs and
    /// stop; they ask again once it is connected and they are shown.
    pub(crate) fn dashboard_disconnected(&mut self, session: SessionId) {
        self.reconnect.remove(&session);
        for t in &mut self.tabs {
            if let Some(d) = t.dashboard.as_deref_mut()
                && d.session == session
            {
                d.reset();
            }
        }
    }

    /// Tab `tab` (with `dashboard`) was closed: its connection is closed
    /// and a turn it held is given back.
    pub(crate) fn dashboard_closed(&mut self, tab: u64, dashboard: Option<Box<Dashboard>>) {
        if let Some(mut d) = dashboard {
            d.close();
            self.release_turn(d.session, Holder::Dashboard { tab });
        }
    }

    /// The row actions offered on the page shown: none without a row to
    /// act on (an empty page), none on a read-only connection for those
    /// that write.
    pub(crate) fn dashboard_row_actions(&self) -> Vec<RowAction> {
        if self.tabs[self.tab]
            .dashboard
            .as_deref()
            .and_then(Dashboard::grid)
            .is_none_or(|g| g.selected_row().is_none())
        {
            return Vec::new();
        }
        self.dashboard_page_actions()
    }

    /// The row actions of the page shown, whether or not it has rows:
    /// none on a read-only connection for those that write.
    fn dashboard_page_actions(&self) -> Vec<RowAction> {
        let Some(d) = self.tabs[self.tab].dashboard.as_deref() else {
            return Vec::new();
        };
        if d.grid().is_none() {
            return Vec::new();
        }
        let read_only = self.dashboard_read_only(d);
        match d.current().map(|p| &p.spec.content) {
            Some(Content::Rows(r)) => r
                .actions
                .iter()
                .filter(|a| !(read_only && a.writes))
                .cloned()
                .collect(),
            _ => Vec::new(),
        }
    }

    /// The dashboard's connection takes no writes (`--read-only` or its
    /// option).
    fn dashboard_read_only(&self, d: &Dashboard) -> bool {
        self.read_only
            || self
                .sessions
                .get(d.session)
                .is_some_and(|s| s.read_only_option())
    }

    /// The page shown has row actions (any, whatever the mode) but no row
    /// to act on.
    fn dashboard_no_row(&self) -> bool {
        let Some(d) = self.tabs[self.tab].dashboard.as_deref() else {
            return false;
        };
        let has_actions = matches!(
            d.current().map(|p| &p.spec.content),
            Some(Content::Rows(r)) if !r.actions.is_empty()
        );
        has_actions && d.grid().is_some_and(|g| g.selected_row().is_none())
    }

    /// `m`, a right-click on a row: the row's actions (on an actions
    /// page, the list of them).
    pub(crate) fn open_row_actions(&mut self) {
        let Some(d) = self.tabs[self.tab].dashboard.as_deref() else {
            return;
        };
        if d.shown && d.on_actions() {
            return self.dashboard_maintenance(None);
        }
        if d.grid().is_none() {
            self.status = Some(Outcome::Error(
                "Actions are on the rows of a page like Sessions".into(),
            ));
            return;
        }
        if self.dashboard_no_row() {
            self.status = Some(Outcome::Info(NO_ROW.into()));
            return;
        }
        if self.dashboard_row_actions().is_empty() {
            let read_only = self.dashboard_read_only(d);
            self.status = Some(Outcome::Info(if read_only {
                "No action on this row in read-only mode".into()
            } else {
                "No action on the rows of this page".into()
            }));
            return;
        }
        self.push_overlay(Overlay::RowActions { selected: 0 });
    }

    pub(crate) fn on_row_actions_key(&mut self, key: KeyEvent) {
        let n = self.dashboard_row_actions().len();
        let Some(Overlay::RowActions { selected }) = &mut self.overlay else {
            return;
        };
        if n == 0 {
            // The row went with a reading while the menu was open.
            self.close_overlay();
            self.status = Some(Outcome::Info(NO_ROW.into()));
            return;
        }
        match key.code {
            KeyCode::Esc | KeyCode::Char('q' | 'm') => self.close_overlay(),
            KeyCode::Down | KeyCode::Char('j') => {
                *selected = (*selected + 1).min(n.saturating_sub(1))
            }
            KeyCode::Up | KeyCode::Char('k') => *selected = selected.saturating_sub(1),
            KeyCode::Enter => {
                let i = *selected;
                self.close_overlay();
                self.pick_row_action(i);
            }
            KeyCode::Char(c @ '1'..='9') => {
                let i = c as usize - '1' as usize;
                if i < n {
                    self.close_overlay();
                    self.pick_row_action(i);
                }
            }
            _ => {}
        }
    }

    /// A click on row action `i` of the menu, or one in the hint bar.
    pub(crate) fn pick_row_action(&mut self, i: usize) {
        if self.tabs[self.tab]
            .dashboard_shown()
            .is_some_and(Dashboard::on_actions)
        {
            return self.dashboard_maintenance(Some(i));
        }
        let Some(action) = self.dashboard_row_actions().into_iter().nth(i) else {
            return;
        };
        let ti = self.tab;
        let tab = self.tabs[ti].id;
        let Some(d) = self.tabs[ti].dashboard.as_deref() else {
            return;
        };
        let session = d.session;
        let Some(s) = self.sessions.get(session) else {
            return;
        };
        let dialect = s.adapter.info().dialect;
        let r = self.tabs[ti].results();
        let Some(row) = r.selected_row() else {
            self.status = Some(Outcome::Info(NO_ROW.into()));
            return;
        };
        let sql = match action.statement_for(dialect, r.columns(), row) {
            Ok(sql) => sql,
            Err(e) => {
                self.status = Some(Outcome::Error(format!("{}: {e}", action.label)));
                return;
            }
        };
        let mut message = format!(
            "{} on {}?\n{}\n\n  {}",
            action.label,
            s.label,
            action.about,
            crate::messages::harmless(&sql)
        );
        if let Some(why) =
            crate::protect::needs_confirmation(&s.values, dialect, std::slice::from_ref(&sql))
        {
            message.push_str(&format!("\n\nThis connection asks before writes:\n{why}"));
        }
        self.push_overlay(Overlay::Confirm {
            message,
            action: ConfirmAction::DashboardRow {
                tab,
                sql,
                label: action.label.clone(),
            },
        });
    }

    /// Runs a confirmed row action on the dashboard's connection.
    pub(crate) fn run_row_action(&mut self, tab: u64, sql: String, label: String) {
        let Some(ti) = self.dashboard_index(tab) else {
            return;
        };
        let Some((conn, _)) = self.dashboard_conn(ti) else {
            self.status = Some(Outcome::Error(format!("{label}: not connected")));
            return;
        };
        let tx = self.tx.clone();
        self.status = Some(Outcome::Info(format!("{label}…")));
        tokio::spawn(async move {
            let result = tablecli_core::collect_rows(conn.as_ref(), &sql)
                .await
                .map(|rows| {
                    let said = rows
                        .first()
                        .and_then(|r| r.first())
                        .map(ToString::to_string)
                        .unwrap_or_else(|| "done".into());
                    // `pg_cancel_backend` and friends answer whether it worked.
                    match said.as_str() {
                        "true" => "done".to_owned(),
                        "false" => "the server didn't (the session may have ended)".to_owned(),
                        other => crate::messages::harmless(other),
                    }
                })
                .map_err(|e| e.to_string());
            let _ = tx.send(Msg::Dashboard {
                tab,
                msg: DashMsg::Acted { label, result },
            });
        });
    }

    /// The dashboard's keys on a rows page (the grid): `r`, `R`, `m`.
    /// Returns whether the key was one of them.
    pub(crate) fn dashboard_grid_key(&mut self, key: &KeyEvent) -> bool {
        if !self.tabs[self.tab]
            .dashboard
            .as_deref()
            .is_some_and(|d| d.grid().is_some())
        {
            return false;
        }
        match key_action(key) {
            // On a chart `m` is the chart's (lines or bars).
            Some(Action::DashboardRowMenu) if self.tabs[self.tab].chart_shown() => false,
            Some(action) => {
                self.perform(action);
                true
            }
            None => false,
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;
