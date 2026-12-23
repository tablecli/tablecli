//! Tabs: each tab owns an editor, its results and its running query.
//!
//! Query messages carry the tab id, so a query keeps streaming into its own
//! tab while the user looks at another one. A tab binds to the connection it
//! last ran against; switching to it re-selects that connection.

use tablecli_store::{SavedTab, connection_key};

use crate::app::{App, ConfirmAction, Outcome, Overlay, Running};
use crate::ui::catalog::SessionId;
use crate::ui::editor::Editor;
use crate::ui::results::Results;

/// Result sets kept per tab and run. Each is bounded by the row limit and
/// the memory cap, so this bounds a tab's total.
pub(crate) const MAX_RESULT_SETS: usize = 20;

/// One tab.
/// Closed tabs kept for reopening, per session (oldest dropped first).
const MAX_CLOSED_TABS: usize = 20;

/// What reopening a closed tab brings back.
#[derive(Debug, Clone)]
pub(crate) struct ClosedTab {
    name: String,
    text: String,
    session: Option<SessionId>,
    file: Option<std::path::PathBuf>,
}

#[derive(Debug)]
pub(crate) struct Tab {
    /// Stable id (survives reordering); routes query messages.
    pub(crate) id: u64,
    pub(crate) name: String,
    /// Connection the tab runs against.
    pub(crate) session: Option<SessionId>,
    pub(crate) editor: Editor,
    /// Result sets of the latest run, one per statement that returned rows
    /// (at least one, possibly empty). See [`MAX_RESULT_SETS`].
    sets: Vec<Results>,
    /// Index into `sets` of the one shown.
    active: usize,
    /// What the results pane shows: the grid, or a message (ADR 0015).
    pub(crate) view: crate::view::View,
    /// The statement whose error ended the run after earlier statements
    /// returned rows: its message (in `view`) is the last page, after the
    /// result sets.
    error_page: Option<usize>,
    /// That error page is the one shown (else the result set `active`).
    on_error_page: bool,
    /// The server's messages of the statement running, until it ends.
    pub(crate) statement_messages: Vec<tablecli_core::Message>,
    /// Statements of the latest run that had messages (see [`Tab::pages`]),
    /// at most [`MAX_RESULT_SETS`].
    notes: Vec<Note>,
    /// The note shown, while notes are pages (before the result set
    /// `active`, after the error page).
    on_note: Option<usize>,
    pub(crate) running: Option<Running>,
    /// Id of the tab's latest query run; older messages are ignored.
    pub(crate) run_id: u64,
    /// The `.sql` file this tab was opened from or saved to.
    pub(crate) file: Option<std::path::PathBuf>,
    /// The table its results come from, for keys (see `structure.rs`).
    pub(crate) source: Option<crate::structure::Source>,
    /// The latest run was `source`'s browse statement, and it failed (a
    /// filter document with an error): `/` still changes its filter.
    pub(crate) browse_failed: bool,
    /// Where to put the cursor once the running query's rows are in.
    pub(crate) restore_cursor: Option<CursorAt>,
    /// The next run isn't recorded in history (a browse page).
    pub(crate) quiet: bool,
    /// What the tab becomes once its next run starts, for a run that may
    /// still be declined or refused (see [`NextRun`]).
    pub(crate) next: Option<NextRun>,
    /// A view to rebuild once shown and connected (saved with the tab, see
    /// [`crate::view::SavedView`]); taken when tried.
    pub(crate) pending_view: Option<crate::view::SavedView>,
    /// A saved view this build doesn't understand (from a newer tablecli),
    /// written back unchanged.
    pub(crate) unknown_view: Option<String>,
    /// The charts of the last run's result sets, by position, with their
    /// columns: the next run's sets take them over (`chart.rs`).
    kept_charts: Vec<Option<(Vec<tablecli_core::Column>, crate::chart::Chart)>>,
    /// The connection's dashboard, when this is its tab (`dashboard.rs`):
    /// while shown, its pages are the pane's pages.
    pub(crate) dashboard: Option<Box<crate::dashboard::Dashboard>>,
    /// A tab maintenance actions run in (`maintenance.rs`), reused while idle.
    pub(crate) maintenance: bool,
}

/// A statement's messages, as a page of the results pane.
#[derive(Debug)]
pub(crate) struct Note {
    pub(crate) statement: usize,
    /// Messages, those not kept included.
    pub(crate) count: u64,
    pub(crate) view: crate::view::TextView,
}

/// A page of the results pane's strip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Page {
    /// A result set, by index.
    Set(usize),
    /// A statement's messages, by index into the notes.
    Note(usize),
    /// The error that ended the run.
    Error,
    /// A page of the dashboard, by index.
    Dash(usize),
}

/// A run on a table's rows (a browse step, a preview) changes the tab
/// only when it starts: until then a question (unapplied edits, a write
/// prompt) can still be declined, or the run refused (one is running), and
/// the tab must stay as it was, its edits applicable.
#[derive(Debug)]
pub(crate) struct NextRun {
    /// The table the rows come from, for the run of `source.sql` only.
    pub(crate) source: crate::structure::Source,
    /// The editor's new text, if it changes.
    pub(crate) editor_text: Option<String>,
    /// Where to put the cursor once the rows are in.
    pub(crate) restore_cursor: Option<CursorAt>,
    /// Not recorded in history.
    pub(crate) quiet: bool,
}

/// Where the cursor goes once a browsed table's rows are in again: its
/// row, and its column by name (the columns may have changed), else by
/// position.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CursorAt {
    pub(crate) row: usize,
    pub(crate) col: usize,
    pub(crate) column: Option<String>,
}

impl Tab {
    /// Takes [`Tab::next`] into the tab if it is for `statements`, as their
    /// run starts; drops it in any case.
    pub(crate) fn start_next(&mut self, statements: &[String]) {
        self.browse_failed = false;
        let Some(next) = self.next.take() else {
            return;
        };
        if !matches!(statements, [only] if only.trim() == next.source.sql) {
            return;
        }
        if let Some(text) = next.editor_text {
            self.editor.set_text(&text);
        }
        self.restore_cursor = next.restore_cursor;
        self.quiet = next.quiet;
        self.source = Some(next.source);
    }

    pub(crate) fn new(
        id: u64,
        name: String,
        session: Option<SessionId>,
        theme: &crate::ui::theme::Theme,
    ) -> Self {
        Self {
            id,
            name,
            session,
            editor: Editor::new(theme),
            sets: vec![Results::default()],
            active: 0,
            view: crate::view::View::Grid,
            error_page: None,
            on_error_page: false,
            statement_messages: Vec::new(),
            notes: Vec::new(),
            on_note: None,
            running: None,
            run_id: 0,
            file: None,
            source: None,
            browse_failed: false,
            restore_cursor: None,
            quiet: false,
            next: None,
            pending_view: None,
            unknown_view: None,
            kept_charts: Vec::new(),
            dashboard: None,
            maintenance: false,
        }
    }

    /// The result set shown in the grid.
    pub(crate) fn results(&self) -> &Results {
        // A dashboard's rows page is the grid.
        if let Some(r) = self
            .dashboard
            .as_deref()
            .and_then(crate::dashboard::Dashboard::grid)
        {
            return r;
        }
        // `sets` is never empty (invariant kept by every method below).
        &self.sets[self.active]
    }

    /// Grid edits not yet applied, across the result sets.
    pub(crate) fn unapplied(&self) -> usize {
        self.sets.iter().map(|r| r.pending().count()).sum()
    }

    pub(crate) fn results_mut(&mut self) -> &mut Results {
        if let Some(r) = self
            .dashboard
            .as_deref_mut()
            .and_then(crate::dashboard::Dashboard::grid_mut)
        {
            return r;
        }
        &mut self.sets[self.active]
    }

    /// All result sets of the latest run, and the index of the shown one.
    pub(crate) fn result_sets(&self) -> (&[Results], usize) {
        (&self.sets, self.active)
    }

    /// Forgets every result set (a new run starts).
    pub(crate) fn clear_results(&mut self) {
        // A statement run in a dashboard's tab: its result is shown, the
        // dashboard waits behind its button.
        if let Some(d) = &mut self.dashboard {
            d.hide();
        }
        self.view = crate::view::View::Grid;
        self.error_page = None;
        self.on_error_page = false;
        self.statement_messages.clear();
        self.notes.clear();
        self.on_note = None;
        // Running something in the tab replaces what was to be rebuilt.
        self.pending_view = None;
        self.unknown_view = None;
        self.kept_charts = self.sets.iter().map(Results::chart_for_rerun).collect();
        let page = self.sets[self.active].page_size();
        self.sets = vec![Results::default()];
        self.sets[0].reset_keeping_page(page);
        self.active = 0;
    }

    /// Starts a new result set for statement `statement` and shows it. The
    /// first one reuses the empty set; past [`MAX_RESULT_SETS`] the oldest is
    /// dropped so a long script can't grow memory without bound.
    pub(crate) fn begin_result_set(
        &mut self,
        statement: usize,
        columns: Vec<tablecli_core::Column>,
    ) {
        let last = self.sets.len() - 1;
        if self.sets[last].has_result_set() {
            let page = self.sets[last].page_size();
            if self.sets.len() >= MAX_RESULT_SETS {
                self.sets.remove(0);
            }
            let mut fresh = Results::default();
            fresh.reset_keeping_page(page);
            self.sets.push(fresh);
        }
        self.active = self.sets.len() - 1;
        self.on_note = None;
        let set = &mut self.sets[self.active];
        set.set_columns(columns);
        set.statement = statement;
        if let Some((columns, chart)) = self.kept_charts.get_mut(self.active).and_then(Option::take)
        {
            set.restore_chart(&columns, &chart);
        }
    }

    /// Statement `statement`'s messages (`count` of them, those not kept
    /// included) as a page: after its rows, or, for a statement without
    /// rows, in statement order among the result sets. Not shown by itself.
    pub(crate) fn add_note(&mut self, statement: usize, count: u64, text: String) {
        if self.notes.len() >= MAX_RESULT_SETS {
            self.notes.remove(0);
            self.on_note = self.on_note.and_then(|k| k.checked_sub(1));
        }
        self.notes.push(Note {
            statement,
            count,
            view: crate::view::TextView::new(crate::view::Tone::Success, text),
        });
    }

    /// The notes of the latest run, in statement order.
    pub(crate) fn notes(&self) -> &[Note] {
        &self.notes
    }

    /// Notes are pages once the run has rows to show (before that, a
    /// statement's messages are under its outcome), while the pane shows
    /// the run: its grid, or its error page.
    fn notes_shown(&self) -> bool {
        !self.notes.is_empty()
            && self.any_result_set()
            && (matches!(self.view, crate::view::View::Grid) || self.error_page().is_some())
    }

    /// The pages of the latest run: each result set followed by the
    /// messages of its statement, the messages of a statement without
    /// rows where it ran, then the error page.
    pub(crate) fn pages(&self) -> Vec<Page> {
        if let Some(d) = self.dashboard_shown() {
            return (0..d.page_count()).map(Page::Dash).collect();
        }
        let mut pages = Vec::with_capacity(self.sets.len() + self.notes.len() + 1);
        if self.notes_shown() {
            let mut notes = self.notes.iter().enumerate().peekable();
            for (i, set) in self.sets.iter().enumerate() {
                while let Some((k, _)) = notes.next_if(|(_, n)| n.statement < set.statement) {
                    pages.push(Page::Note(k));
                }
                pages.push(Page::Set(i));
                while let Some((k, _)) = notes.next_if(|(_, n)| n.statement == set.statement) {
                    pages.push(Page::Note(k));
                }
            }
            pages.extend(notes.map(|(k, _)| Page::Note(k)));
        } else {
            pages.extend((0..self.sets.len()).map(Page::Set));
        }
        if self.error_page().is_some() {
            pages.push(Page::Error);
        }
        pages
    }

    /// The page shown.
    fn current(&self) -> Page {
        if let Some(d) = self.dashboard_shown() {
            return Page::Dash(d.page);
        }
        if self.on_error_page && self.error_page().is_some() {
            Page::Error
        } else if let Some(k) = self.on_note.filter(|_| self.notes_shown()) {
            Page::Note(k)
        } else {
            Page::Set(self.active)
        }
    }

    /// The text of the message shown: a note's, or the pane's message.
    /// The dashboard, while it is what the pane shows.
    pub(crate) fn dashboard_shown(&self) -> Option<&crate::dashboard::Dashboard> {
        self.dashboard.as_deref().filter(|d| d.shown)
    }

    pub(crate) fn message_text(&self) -> Option<&str> {
        match self.current() {
            Page::Note(k) => Some(&self.notes[k].view.text),
            _ => self.view.message_text(),
        }
    }

    /// The set rows are streaming into: always the newest.
    pub(crate) fn streaming(&mut self) -> &mut Results {
        let last = self.sets.len() - 1;
        &mut self.sets[last]
    }

    /// Drops the newest set if it belongs to `statement` (it failed midway)
    /// and no row of it arrived, keeping earlier statements' results. The
    /// rows that arrived before the error stay, as a page before the
    /// error's (as the headless output prints them before it).
    pub(crate) fn discard_partial(&mut self, statement: usize) {
        let last = self.sets.len() - 1;
        if self.sets[last].has_result_set()
            && self.sets[last].statement == statement
            && self.sets[last].row_count() == 0
        {
            if self.sets.len() > 1 {
                self.sets.pop();
            } else {
                self.sets[0].reset();
            }
        }
        self.active = self.active.min(self.sets.len() - 1);
    }

    /// Whether any set of the latest run returned rows.
    pub(crate) fn any_result_set(&self) -> bool {
        self.sets.iter().any(Results::has_result_set)
    }

    /// The statement of the error page, when the run has one (see
    /// [`Tab::show_error_page`]).
    pub(crate) fn error_page(&self) -> Option<usize> {
        self.error_page
            .filter(|_| matches!(self.view, crate::view::View::Text(_)))
    }

    /// Pages of the latest run (see [`Tab::pages`]).
    pub(crate) fn page_count(&self) -> usize {
        self.pages().len()
    }

    /// The index of the page shown in [`Tab::pages`].
    pub(crate) fn page(&self) -> usize {
        let current = self.current();
        self.pages().iter().position(|p| *p == current).unwrap_or(0)
    }

    /// Statement `statement` failed after earlier ones returned rows: its
    /// error becomes the last page, and is shown.
    pub(crate) fn show_error_page(&mut self, statement: usize, message: String) {
        self.show_message(crate::view::Tone::Error, message);
        self.error_page = Some(statement);
        self.on_error_page = true;
    }

    /// The view drawn in the pane, unless it's the grid: the message or
    /// diagram, or the error page while it's the page shown.
    pub(crate) fn pane(&mut self) -> Option<&mut dyn crate::view::PaneView> {
        if self
            .dashboard
            .as_deref()
            .is_some_and(crate::dashboard::Dashboard::is_pane)
        {
            return self
                .dashboard
                .as_deref_mut()
                .map(|d| d as &mut dyn crate::view::PaneView);
        }
        if self.dashboard_shown().is_some() {
            // Its rows page: the grid, or the grid's chart.
            let r = self
                .dashboard
                .as_deref_mut()
                .and_then(crate::dashboard::Dashboard::grid_mut)?;
            r.sync_chart();
            return r
                .chart
                .is_drawn()
                .then_some(&mut r.chart as &mut dyn crate::view::PaneView);
        }
        if let Page::Note(k) = self.current() {
            return Some(&mut self.notes[k].view);
        }
        if self.on_result_page() {
            let active = self.active;
            self.sets[active].sync_chart();
            if self.sets[active].chart.is_drawn() {
                return Some(&mut self.sets[active].chart);
            }
        }
        if self.error_page().is_some() && !self.on_error_page {
            return None;
        }
        self.view.pane()
    }

    /// The scope of [`Tab::pane`], if any.
    pub(crate) fn pane_scope(&self) -> Option<crate::actions::Scope> {
        if self.dashboard_shown().is_some() {
            return Some(if self.chart_shown() {
                crate::actions::Scope::Chart
            } else {
                crate::actions::Scope::Dashboard
            });
        }
        if let Page::Note(_) = self.current() {
            return Some(crate::actions::Scope::Message);
        }
        if self.chart_shown() {
            return Some(crate::actions::Scope::Chart);
        }
        if self.error_page().is_some() && !self.on_error_page {
            return None;
        }
        self.view.scope()
    }

    /// The page shown is a result set's (the grid, or its chart), not a
    /// message, the error page or a diagram.
    pub(crate) fn on_result_page(&self) -> bool {
        // A dashboard's rows page is a result set too.
        if let Some(d) = self.dashboard_shown() {
            return d.grid().is_some();
        }
        // A page of messages belongs to a result set but isn't one.
        if !matches!(self.current(), Page::Set(_)) {
            return false;
        }
        match self.view {
            crate::view::View::Grid => true,
            _ => self.error_page().is_some() && !self.on_error_page,
        }
    }

    /// The shown result set is drawn as a chart (as of its last sync).
    pub(crate) fn chart_shown(&self) -> bool {
        self.on_result_page() && self.results().chart.is_drawn()
    }

    /// The shown result set has a number column: the switch is drawn.
    pub(crate) fn chart_offered(&mut self) -> bool {
        if !self.on_result_page() || !self.results().has_result_set() {
            return false;
        }
        let set = self.results_mut();
        set.sync_chart();
        set.chart.offered()
    }

    /// Shows the next (`delta` 1) or previous (-1) page; returns false
    /// when there is nowhere to go.
    pub(crate) fn switch_result(&mut self, delta: isize) -> bool {
        let n = self.page_count() as isize;
        let next = self.page() as isize + delta;
        if n < 2 || !(0..n).contains(&next) {
            return false;
        }
        self.show_result(next as usize);
        true
    }

    /// Shows page `index` of [`Tab::pages`], if it exists.
    pub(crate) fn show_result(&mut self, index: usize) {
        match self.pages().get(index) {
            Some(&Page::Set(i)) => {
                self.active = i;
                self.on_note = None;
                self.on_error_page = false;
            }
            Some(&Page::Note(k)) => {
                self.on_note = Some(k);
                self.on_error_page = false;
            }
            Some(Page::Error) => {
                self.on_note = None;
                self.on_error_page = true;
            }
            Some(&Page::Dash(k)) => {
                if let Some(d) = &mut self.dashboard {
                    d.select(k);
                }
            }
            None => {}
        }
    }

    /// Puts a saved tab's text and view state into this (new) tab. A
    /// browsed table says how to load it: no query runs on its own.
    pub(crate) fn apply_saved(&mut self, st: &SavedTab) {
        let (text, pending, unknown) = restored_view(st);
        self.editor.set_text(&text);
        self.pending_view = pending;
        self.unknown_view = unknown;
        // A dashboard asks nothing until asked to load (`dashboard.rs`).
        if let (Some(session), Some(crate::view::SavedView::Dashboard { page })) =
            (self.session, &self.pending_view)
        {
            self.dashboard = Some(Box::new(crate::dashboard::Dashboard::restored(
                session,
                page.clone(),
            )));
            self.pending_view = None;
        }
        if let Some(state) = self
            .pending_view
            .as_ref()
            .and_then(crate::view::SavedView::as_browse)
        {
            self.show_message(
                crate::view::Tone::Success,
                crate::browse::placeholder(&state),
            );
        }
    }

    /// The browsed table shown, as saved: its filter and sort.
    fn saved_browse(&self) -> Option<crate::view::SavedView> {
        let src = self.source.as_ref()?;
        let browse = src.browse.as_ref()?;
        let shown = self.results();
        src.shows(shown)
            .then(|| crate::view::SavedView::browse(&src.path, browse, shown.columns()))
    }

    pub(crate) fn snapshot(&self, active: bool) -> SavedTab {
        let cursor = self.editor.textarea().cursor();
        // Not rebuilt yet: as it was saved; else the view's own; else what
        // a newer build saved, untouched.
        let view = self
            .dashboard
            .as_ref()
            .map(|d| crate::view::SavedView::dashboard(d.page_name()).to_json())
            .or_else(|| {
                self.pending_view
                    .as_ref()
                    .map(crate::view::SavedView::to_json)
            })
            .or_else(|| self.view.saved().map(|v| v.to_json()))
            .or_else(|| self.saved_browse().map(|v| v.to_json()))
            .or_else(|| self.unknown_view.clone());
        SavedTab {
            name: self.name.clone(),
            sql: self.editor.text(),
            cursor: (cursor.0, cursor.1),
            active,
            view,
        }
    }
}

impl App {
    /// `state.db` key of a session.
    pub(crate) fn session_key(&self, id: SessionId) -> Option<String> {
        let s = self.sessions.get(id)?;
        Some(connection_key(
            s.profile_id.as_deref(),
            s.adapter.info().id,
            &s.values,
        ))
    }

    /// Restores the tabs saved for a session that just connected (once per
    /// run). Without saved tabs, unbound tabs adopt the session.
    pub(crate) fn restore_tabs(&mut self, id: SessionId) {
        let Some(key) = self.session_key(id) else {
            return;
        };
        let Some(s) = self.sessions.get_mut(id) else {
            return;
        };
        if s.tabs_restored {
            return;
        }
        s.tabs_restored = true;
        let saved = self
            .state
            .as_ref()
            .and_then(|db| db.load_tabs(&key).ok())
            .unwrap_or_default();
        if saved.is_empty() {
            for t in self.tabs.iter_mut().filter(|t| t.session.is_none()) {
                t.session = Some(id);
            }
            return;
        }
        // Replace a pristine placeholder tab rather than keeping it around.
        let placeholder = self.tabs.len() == 1
            && self.tabs[0].running.is_none()
            && self.tabs[0].editor.text().is_empty()
            && self.tabs[0].session.is_none_or(|s| s == id);
        if placeholder {
            self.tabs.clear();
        }
        let start = self.tabs.len();
        let mut active = start;
        for (i, st) in saved.iter().enumerate() {
            self.next_tab_id += 1;
            let mut tab = Tab::new(self.next_tab_id, st.name.clone(), Some(id), &self.theme);
            tab.editor.set_tab_length(self.tab_width);
            tab.apply_saved(st);
            if let Some(d) = tab.dashboard.as_deref_mut() {
                d.connection = self
                    .sessions
                    .get(id)
                    .map(|s| s.label.clone())
                    .unwrap_or_default();
            }
            tab.editor.jump_to(st.cursor.0, st.cursor.1);
            if st.active {
                active = start + i;
            }
            let drawn_from_text = tab.pending_view.is_none() && tab.unknown_view.is_none();
            self.tabs.push(tab);
            if drawn_from_text {
                self.draw_text_diagram(self.tabs.len() - 1);
            }
        }
        self.saved_tabs.insert(key, saved);
        self.select_tab(active);
        self.status = Some(Outcome::Info(format!(
            "Restored {} tab{}",
            self.tabs.len() - start,
            if self.tabs.len() - start == 1 {
                ""
            } else {
                "s"
            }
        )));
    }

    /// Writes the tabs of every session restored this run, for the
    /// connections whose tabs changed since the last write.
    pub(crate) fn persist_tabs(&mut self) {
        let Some(db) = &self.state else {
            return;
        };
        let ids: Vec<SessionId> = self
            .sessions
            .iter()
            .enumerate()
            .filter(|(_, s)| s.tabs_restored && !s.removed)
            .map(|(i, _)| i)
            .collect();
        for id in ids {
            let Some(key) = self.session_key(id) else {
                continue;
            };
            let tabs: Vec<SavedTab> = self
                .tabs
                .iter()
                .enumerate()
                .filter(|(_, t)| t.session == Some(id))
                .map(|(i, t)| t.snapshot(i == self.tab))
                .collect();
            if self.saved_tabs.get(&key) == Some(&tabs) {
                continue;
            }
            match db.save_tabs(&key, &tabs) {
                Ok(()) => {
                    self.saved_tabs.insert(key, tabs);
                }
                Err(e) => self.status = Some(Outcome::Error(format!("Could not save tabs: {e}"))),
            }
        }
    }

    /// Creates a tab bound to the active connection and switches to it.
    pub(crate) fn new_tab(&mut self, name: Option<String>) -> usize {
        self.next_tab_id += 1;
        let id = self.next_tab_id;
        let name = name.unwrap_or_else(|| format!("Query {id}"));
        let mut tab = Tab::new(id, name, self.active, &self.theme);
        tab.editor.set_tab_length(self.tab_width);
        self.tabs.push(tab);
        self.select_tab(self.tabs.len() - 1);
        // A new tab is for writing a query: start typing in it.
        if self.tabs.len() > 1 {
            self.set_focus(crate::app::Focus::Editor);
        }
        self.tabs.len() - 1
    }

    /// `U` / `:reopen`: brings back the last closed tab (its text, name,
    /// connection and file; not its results).
    pub(crate) fn reopen_tab(&mut self) {
        let Some(closed) = self.closed_tabs.pop() else {
            self.status = Some(crate::app::Outcome::Info("No closed tab to reopen".into()));
            return;
        };
        // An empty tab in the way (the one left after closing the last) is
        // replaced.
        let blank = self.tabs.len() == 1
            && self.tabs[0].editor.text().trim().is_empty()
            && !self.tabs[0].results().has_result_set();
        if blank {
            self.tabs.clear();
        }
        let i = self.new_tab(Some(closed.name.clone()));
        let tab = &mut self.tabs[i];
        tab.editor.set_text(&closed.text);
        tab.file = closed.file;
        if closed
            .session
            .is_some_and(|s| self.sessions.get(s).is_some_and(|s| !s.removed))
        {
            tab.session = closed.session;
            self.select_tab(i);
        }
        self.status = Some(crate::app::Outcome::Info(format!(
            "Reopened “{}” ({} more closed)",
            closed.name,
            self.closed_tabs.len()
        )));
    }

    /// Switches to tab `index` (clamped) and its connection.
    pub(crate) fn select_tab(&mut self, index: usize) {
        if self.tabs.is_empty() {
            return;
        }
        self.tab = index.min(self.tabs.len() - 1);
        // A dashboard behind no longer repeats.
        self.dashboard_left_front();
        if let Some(session) = self.tabs[self.tab].session
            && self.sessions.get(session).is_some_and(|s| !s.removed)
        {
            self.active = Some(session);
            self.catalog.select_session(session);
        }
    }

    pub(crate) fn next_tab(&mut self) {
        let n = self.tabs.len();
        self.select_tab((self.tab + 1) % n);
    }

    pub(crate) fn prev_tab(&mut self) {
        let n = self.tabs.len();
        self.select_tab((self.tab + n - 1) % n);
    }

    /// Asks before closing a tab that holds text; closes empty ones at once.
    pub(crate) fn request_close_tab(&mut self, index: usize) {
        let Some(tab) = self.tabs.get(index) else {
            return;
        };
        let unapplied = tab.unapplied();
        if tab.editor.text().trim().is_empty() && unapplied == 0 {
            self.close_tab(index);
        } else {
            let lost = match unapplied {
                0 => "Its query text is discarded.".to_owned(),
                n => format!("{} not applied will be lost.", changes(n)),
            };
            self.push_overlay(Overlay::Confirm {
                message: format!("Close \"{}\"? {lost}", tab.name),
                action: ConfirmAction::CloseTab(tab.id),
            });
        }
    }

    /// Closes the tab with `id`. There is always at least one tab.
    pub(crate) fn close_tab_id(&mut self, id: u64) {
        if let Some(i) = self.tabs.iter().position(|t| t.id == id) {
            self.close_tab(i);
        }
    }

    fn close_tab(&mut self, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        let tab = self.tabs.remove(index);
        // Kept for `U` (reopen); empty tabs aren't worth reopening.
        let text = tab.editor.text();
        if !text.trim().is_empty() {
            self.closed_tabs.push(ClosedTab {
                name: tab.name.clone(),
                text,
                session: tab.session,
                file: tab.file.clone(),
            });
            if self.closed_tabs.len() > MAX_CLOSED_TABS {
                self.closed_tabs.remove(0);
            }
        }
        // A run waiting for its turn never starts.
        self.forget_queued(tab.id);
        // A dashboard's own connection is closed with its tab.
        let (id, dashboard) = (tab.id, tab.dashboard);
        self.dashboard_closed(id, dashboard);
        // Stop a query that would otherwise stream into nowhere (a waiting
        // one has no canceller: the run that has the turn is left alone).
        if let Some(c) = tab.running.and_then(|r| r.canceller) {
            tokio::spawn(async move {
                let _ = c.cancel().await;
            });
        }
        if self.tabs.is_empty() {
            self.new_tab(None);
        } else {
            let next = if index <= self.tab {
                self.tab.saturating_sub(1)
            } else {
                self.tab
            };
            self.select_tab(next);
        }
    }

    /// Index of the tab with `id`.
    pub(crate) fn tab_index(&self, id: u64) -> Option<usize> {
        self.tabs.iter().position(|t| t.id == id)
    }
}

/// A saved tab's text and view: the view it saved (or, saved by a newer
/// build, its JSON kept as is); for a diagram tab from before views were
/// saved, the view its text's header line described, that line removed.
fn restored_view(st: &SavedTab) -> (String, Option<crate::view::SavedView>, Option<String>) {
    match st.view.as_deref() {
        Some(json) => match crate::view::SavedView::from_json(json) {
            Some(view) => (st.sql.clone(), Some(view), None),
            None => (st.sql.clone(), None, Some(json.to_owned())),
        },
        None => match crate::erd::upgrade_saved_text(&st.sql) {
            Some((text, view)) => (text, Some(view), None),
            None => (st.sql.clone(), None, None),
        },
    }
}

/// "1 change" / "3 changes".
pub(crate) fn changes(n: usize) -> String {
    if n == 1 {
        "1 change".into()
    } else {
        format!("{n} changes")
    }
}

impl Tab {
    /// Shows a message in the results pane (from its top).
    pub(crate) fn show_message(&mut self, tone: crate::view::Tone, text: impl Into<String>) {
        self.view = crate::view::View::Text(crate::view::TextView::new(tone, text));
        self.error_page = None;
        self.on_error_page = false;
        self.on_note = None;
    }
}

impl App {
    /// `'` or `:tabs`: every tab in a list, filtered as you type.
    pub(crate) fn open_tab_list(&mut self) {
        self.push_overlay(Overlay::TabList {
            query: String::new(),
            selected: self.tab,
        });
    }

    /// Tabs matching `query` (fuzzy, on `number:name`), best first; all,
    /// in order, when it's empty. Each is (index, label).
    pub(crate) fn tab_list(&self, query: &str) -> Vec<(usize, String)> {
        let mut hits: Vec<(i64, usize, String)> = self
            .tabs
            .iter()
            .enumerate()
            .filter_map(|(i, t)| {
                let label = format!("{}:{}", i + 1, t.name);
                let score = if query.is_empty() {
                    Some(0)
                } else {
                    crate::fuzzy::score(query, &label)
                };
                score.map(|s| (s, i, label))
            })
            .collect();
        if !query.is_empty() {
            hits.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        }
        hits.into_iter().map(|(_, i, l)| (i, l)).collect()
    }

    pub(crate) fn on_tab_list_key(&mut self, key: crossterm::event::KeyEvent) {
        use crossterm::event::{KeyCode, KeyModifiers};
        let hits = match &self.overlay {
            Some(Overlay::TabList { query, .. }) => self.tab_list(query),
            _ => return,
        };
        let Some(Overlay::TabList { query, selected }) = &mut self.overlay else {
            return;
        };
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let last = hits.len().saturating_sub(1);
        match key.code {
            KeyCode::Esc => self.close_overlay(),
            KeyCode::Down => *selected = (*selected + 1).min(last),
            KeyCode::Char('n') if ctrl => *selected = (*selected + 1).min(last),
            KeyCode::Up => *selected = selected.saturating_sub(1),
            KeyCode::Char('p') if ctrl => *selected = selected.saturating_sub(1),
            KeyCode::PageDown => *selected = (*selected + 10).min(last),
            KeyCode::PageUp => *selected = selected.saturating_sub(10),
            KeyCode::Enter => {
                let pick = hits.get(*selected).map(|h| h.0);
                self.close_overlay();
                if let Some(i) = pick {
                    self.select_tab(i);
                }
            }
            _ => {
                if crate::keys::edit_line(query, &key) {
                    *selected = 0;
                }
            }
        }
    }

    pub(crate) fn click_tab_list(&mut self, i: usize) {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        if let Some(Overlay::TabList { selected, .. }) = &mut self.overlay {
            *selected = i;
        }
        self.on_tab_list_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    }
}

#[cfg(test)]
mod view_state_tests {
    use super::*;
    use crate::view::SavedView;
    use tablecli_core::erd::Pick;
    use tablecli_core::{ObjectKind, ObjectPath};

    fn saved(sql: &str, view: Option<&str>) -> SavedTab {
        SavedTab {
            name: "t".into(),
            sql: sql.into(),
            cursor: (0, 0),
            active: true,
            view: view.map(str::to_owned),
        }
    }

    fn diagram() -> SavedView {
        SavedView::diagram(
            &ObjectPath::root().child(ObjectKind::Schema, "public"),
            &Pick::parse("orders+"),
        )
    }

    #[test]
    fn saved_views_have_a_stable_json_form() {
        let json = diagram().to_json();
        assert_eq!(
            json,
            r#"{"kind":"diagram","parent":[{"kind":"schema","name":"public"}],"tables":[{"name":"orders","neighbours":true}]}"#
        );
        assert_eq!(SavedView::from_json(&json), Some(diagram()));
        // Fields added later default; unknown kinds and junk aren't ours.
        assert!(SavedView::from_json(r#"{"kind":"diagram","parent":[]}"#).is_some());
        assert_eq!(SavedView::from_json(r#"{"kind":"redis_keys"}"#), None);
        assert_eq!(SavedView::from_json("not json"), None);
        // A path kind this build doesn't know: not rebuilt.
        let odd = r#"{"kind":"diagram","parent":[{"kind":"galaxy","name":"x"}]}"#;
        assert_eq!(SavedView::from_json(odd).and_then(|v| v.as_diagram()), None);
    }

    /// Two steps are written as a number beside `neighbours`, which 0.1.0
    /// reads (as one step); one step is written as 0.1.0 wrote it.
    #[test]
    fn steps_are_saved_beside_what_0_1_0_reads() {
        let parent = ObjectPath::root();
        let two = SavedView::diagram(&parent, &Pick::parse("orders++ items"));
        assert_eq!(
            two.to_json(),
            r#"{"kind":"diagram","parent":[],"tables":[{"name":"orders","neighbours":true,"steps":2},{"name":"items","neighbours":false}]}"#
        );
        let back = SavedView::from_json(&two.to_json()).and_then(|v| v.as_diagram());
        assert_eq!(back, Some((parent.clone(), Pick::parse("orders++ items"))));
        // As 0.1.0 wrote it.
        let old = r#"{"kind":"diagram","parent":[],"tables":[{"name":"orders","neighbours":true},{"name":"x"}]}"#;
        let back = SavedView::from_json(old).and_then(|v| v.as_diagram());
        assert_eq!(back, Some((parent, Pick::parse("orders+ x"))));
    }

    /// A diagram tab as 0.1.0 saved it, without the fields added since
    /// (the level of detail, the steps), restores: at the level the
    /// diagram opens at, one step around its table.
    #[test]
    fn a_diagram_saved_by_0_1_0_still_loads() {
        let old = r#"{"kind":"diagram","parent":[{"kind":"schema","name":"public"}],"tables":[{"name":"orders","neighbours":true}]}"#;
        let (text, pending, unknown) = restored_view(&saved("erDiagram", Some(old)));
        assert_eq!(text, "erDiagram");
        assert_eq!(unknown, None);
        let pending = pending.expect("read");
        assert_eq!(pending.diagram_detail(), None);
        assert_eq!(
            pending.as_diagram(),
            Some((
                ObjectPath::root().child(ObjectKind::Schema, "public"),
                Pick::parse("orders+")
            ))
        );
        // A level saved since reads back; one this build doesn't know is
        // the level the diagram opens at.
        let names =
            SavedView::diagram_at(&ObjectPath::root(), &[], Some(crate::erd::Detail::Names));
        assert_eq!(
            names.to_json(),
            r#"{"kind":"diagram","parent":[],"tables":[],"detail":"names"}"#
        );
        let back = SavedView::from_json(&names.to_json()).expect("read");
        assert_eq!(back.diagram_detail(), Some(crate::erd::Detail::Names));
        let later = r#"{"kind":"diagram","parent":[],"detail":"pictures"}"#;
        let back = SavedView::from_json(later).expect("read");
        assert_eq!(back.diagram_detail(), None);
        assert!(back.as_diagram().is_some());
    }

    #[test]
    fn restoring_reads_the_view_upgrades_old_tabs_and_keeps_unknown_ones() {
        // Saved with a view.
        let (text, pending, unknown) =
            restored_view(&saved("erDiagram", Some(&diagram().to_json())));
        assert_eq!(
            (text.as_str(), pending, unknown),
            ("erDiagram", Some(diagram()), None)
        );
        // A plain query tab.
        assert_eq!(
            restored_view(&saved("select 1", None)),
            ("select 1".into(), None, None)
        );
        // From before views were saved: the header line becomes the view.
        let old = "erDiagram\n    %% tablecli :erd @schema:public orders+\n    orders {\n    }";
        let (text, pending, _) = restored_view(&saved(old, None));
        assert_eq!(text, "erDiagram\n    orders {\n    }");
        assert_eq!(pending, Some(diagram()));
        // From a newer build: kept as is, written back unchanged.
        let future = r#"{"kind":"redis_keys","pattern":"user:*"}"#;
        let (_, pending, unknown) = restored_view(&saved("KEYS user:*", Some(future)));
        assert_eq!((pending, unknown.as_deref()), (None, Some(future)));
    }

    #[test]
    fn snapshots_save_pending_shown_and_unknown_views() {
        let theme = crate::ui::theme::Theme::default();
        let mut tab = Tab::new(1, "t".into(), None, &theme);
        assert_eq!(tab.snapshot(true).view, None, "a plain tab");
        tab.pending_view = Some(diagram());
        assert_eq!(
            tab.snapshot(true).view,
            Some(diagram().to_json()),
            "not rebuilt yet"
        );
        tab.pending_view = None;
        let mut view = crate::ui::diagram::tests::view(2);
        let (parent, picks) = diagram().as_diagram().expect("a diagram");
        view.parent = Some(parent);
        view.picks = picks;
        tab.view = crate::view::View::Diagram(Box::new(view));
        assert_eq!(tab.snapshot(true).view, Some(diagram().to_json()), "drawn");
        tab.view = crate::view::View::Grid;
        tab.unknown_view = Some("{\"kind\":\"later\"}".into());
        assert_eq!(
            tab.snapshot(true).view.as_deref(),
            Some("{\"kind\":\"later\"}")
        );
        // Running a query in the tab drops what was to be rebuilt.
        tab.pending_view = Some(diagram());
        tab.clear_results();
        assert_eq!(tab.snapshot(true).view, None);
    }
}

/// One run at a time on a connection (26.3), against connections that
/// record what they run and hold a statement still until told.
#[cfg(test)]
mod turns {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use tablecli_core::{
        Canceller, CatalogEntry, Connection, ExecSummary, ObjectPath, Result, RowSink,
    };
    use tokio::sync::{Semaphore, mpsc::UnboundedReceiver};

    use crate::app::{App, Msg, Outcome, Session};
    use crate::test_support::{pump_for, pump_until};

    /// What a [`Gate`] connection did, shared with the test.
    #[derive(Clone)]
    struct Log {
        ran: Arc<Mutex<Vec<String>>>,
        cancels: Arc<AtomicUsize>,
        /// A statement containing `hold` takes a permit before it returns.
        release: Arc<Semaphore>,
    }

    impl Default for Log {
        fn default() -> Self {
            Self {
                ran: Arc::default(),
                cancels: Arc::default(),
                release: Arc::new(Semaphore::new(0)),
            }
        }
    }

    impl Log {
        fn ran(&self) -> Vec<String> {
            // Never poisoned: nothing panics while holding it.
            self.ran.lock().expect("log").clone()
        }

        fn cancels(&self) -> usize {
            self.cancels.load(Ordering::SeqCst)
        }

        fn release(&self) {
            self.release.add_permits(1);
        }
    }

    struct Gate(Log);

    #[tablecli_core::async_trait]
    impl Connection for Gate {
        async fn execute(&self, sql: &str, sink: RowSink) -> Result<ExecSummary> {
            self.0.ran.lock().expect("log").push(sql.to_owned());
            if sql.contains("hold") {
                // The semaphore is never closed.
                self.0.release.acquire().await.expect("open").forget();
            }
            Ok(sink.finish(Some(1)).await)
        }

        async fn children(&self, _parent: &ObjectPath) -> Result<Vec<CatalogEntry>> {
            Ok(Vec::new())
        }

        fn canceller(&self) -> Option<Canceller> {
            Some(Canceller::new(Cancels(self.0.clone())))
        }
    }

    /// Cancelling ends the held statement.
    struct Cancels(Log);

    #[tablecli_core::async_trait]
    impl tablecli_core::Cancel for Cancels {
        async fn cancel(&self) -> Result<()> {
            self.0.cancels.fetch_add(1, Ordering::SeqCst);
            self.0.release();
            Ok(())
        }
    }

    /// An app with `n` connections (SQLite's, as far as the app can tell),
    /// the first one active.
    fn app_with(n: usize) -> (App, UnboundedReceiver<Msg>, Vec<Log>) {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            tx,
            None,
            None,
            Arc::new(tablecli_store::MemoryStore::default()),
        );
        let mut logs = Vec::new();
        for i in 0..n {
            let log = Log::default();
            app.sessions.push(Session {
                adapter: crate::registry::by_id("sqlite").expect("sqlite"),
                label: format!("db{i}"),
                profile_id: None,
                values: tablecli_core::OptionValues::new(),
                adhoc_secrets: std::collections::BTreeMap::new(),
                conn: Some(Arc::new(Gate(log.clone()))),
                connecting: false,
                removed: false,
                tabs_restored: true,
                prefetched: 0,
                prefetched_all: false,
                password_command: None,
                secrets_of: None,
            });
            logs.push(log);
        }
        app.active = Some(0);
        app.tabs[0].session = Some(0);
        (app, rx, logs)
    }

    fn waiting(app: &App, ti: usize) -> bool {
        app.tabs[ti]
            .running
            .as_ref()
            .is_some_and(|r| r.waiting.is_some())
    }

    fn running(app: &App, ti: usize) -> bool {
        app.tabs[ti]
            .running
            .as_ref()
            .is_some_and(|r| r.waiting.is_none())
    }

    fn idle(app: &App) -> bool {
        app.tabs.iter().all(|t| t.running.is_none())
    }

    #[tokio::test]
    async fn a_waiting_run_starts_when_the_first_ends() {
        let (mut app, mut rx, logs) = app_with(1);
        app.run(vec!["hold one".into()]);
        let first = app.tab;
        let second = app.new_tab(None);
        app.tabs[second].editor.set_text("kept until it starts");
        app.run(vec!["two".into()]);
        // The first statement is held on purpose: work goes on, so this
        // waits for it to reach the connection, not for the end.
        pump_until(&mut app, &mut rx, "the first statement to be sent", |_| {
            !logs[0].ran().is_empty()
        })
        .await;
        assert!(running(&app, first));
        assert!(waiting(&app, second), "{:?}", app.status);
        assert!(
            matches!(&app.status, Some(Outcome::Info(m))
                if m.contains("Waiting for “Query 1”") && m.contains("Esc gives up")),
            "{:?}",
            app.status
        );
        assert_eq!(logs[0].ran(), ["hold one"], "nothing of it was sent");
        logs[0].release();
        pump_until(&mut app, &mut rx, "every run to end", idle).await;
        assert_eq!(logs[0].ran(), ["hold one", "two"]);
        assert!(app.turns.is_empty(), "the connection is free again");
    }

    #[tokio::test]
    async fn esc_on_a_waiting_run_leaves_the_running_one_alone() {
        let (mut app, mut rx, logs) = app_with(1);
        app.run(vec!["hold".into()]);
        let first = app.tab;
        let second = app.new_tab(None);
        app.run(vec!["never".into()]);
        assert!(waiting(&app, second));
        app.cancel();
        assert!(app.tabs[second].running.is_none());
        assert_eq!(
            app.status,
            Some(Outcome::Info("Gave up waiting: nothing ran".into()))
        );
        // The held statement must not be cancelled; a cancel would be a
        // task that sends the app nothing, so only time can show it didn't
        // come.
        pump_for(&mut app, &mut rx, Duration::from_millis(100)).await;
        assert!(running(&app, first), "the other tab still runs");
        assert_eq!(logs[0].cancels(), 0, "its statement wasn't cancelled");
        logs[0].release();
        pump_until(&mut app, &mut rx, "every run to end", idle).await;
        assert_eq!(logs[0].ran(), ["hold"]);
        // The tab can run again.
        app.select_tab(second);
        app.run(vec!["now".into()]);
        pump_until(&mut app, &mut rx, "every run to end", idle).await;
        assert_eq!(logs[0].ran(), ["hold", "now"]);
    }

    #[tokio::test]
    async fn a_run_on_another_connection_does_not_wait() {
        let (mut app, mut rx, logs) = app_with(2);
        app.run(vec!["hold".into()]);
        let first = app.tab;
        app.active = Some(1);
        let second = app.new_tab(None);
        app.run(vec!["elsewhere".into()]);
        assert!(!waiting(&app, second));
        pump_until(&mut app, &mut rx, "the second tab's run to end", |a| {
            a.tabs[second].running.is_none()
        })
        .await;
        assert_eq!(logs[1].ran(), ["elsewhere"]);
        assert!(running(&app, first));
        logs[0].release();
        pump_until(&mut app, &mut rx, "every run to end", idle).await;
    }

    /// Closing a waiting tab runs nothing and cancels nothing; closing the
    /// running one cancels its statement, and the next waiting run starts
    /// once that run has ended.
    #[tokio::test]
    async fn closing_the_waiting_tab_or_the_running_one() {
        let (mut app, mut rx, logs) = app_with(1);
        app.run(vec!["hold".into()]);
        let first_id = app.tabs[app.tab].id;
        app.new_tab(None);
        let second_id = app.tabs[app.tab].id;
        app.run(vec!["closed before its turn".into()]);
        app.new_tab(None);
        let third_id = app.tabs[app.tab].id;
        app.run(vec!["third".into()]);
        app.close_tab_id(second_id);
        pump_until(&mut app, &mut rx, "the first statement to be sent", |_| {
            !logs[0].ran().is_empty()
        })
        .await;
        // Closing the waiting tab must cancel nothing; a cancel would be a
        // task that sends the app nothing, so only time can show it didn't
        // come.
        pump_for(&mut app, &mut rx, Duration::from_millis(100)).await;
        assert_eq!(logs[0].cancels(), 0);
        assert_eq!(logs[0].ran(), ["hold"]);
        app.close_tab_id(first_id);
        pump_until(&mut app, &mut rx, "every run to end", idle).await;
        assert_eq!(logs[0].cancels(), 1, "the closed tab's statement");
        assert_eq!(logs[0].ran(), ["hold", "third"]);
        assert!(app.tab_index(third_id).is_some());
    }

    /// A run waiting on a connection that is closed meanwhile doesn't start:
    /// its tab says why.
    #[tokio::test]
    async fn a_run_waiting_on_a_closed_connection_says_so() {
        let (mut app, mut rx, logs) = app_with(1);
        app.run(vec!["hold".into()]);
        let second = app.new_tab(None);
        app.run(vec!["after".into()]);
        app.disconnect(0);
        logs[0].release();
        pump_until(&mut app, &mut rx, "every run to end", idle).await;
        assert_eq!(logs[0].ran(), ["hold"]);
        let text = app.tabs[second].view.message_text().unwrap_or_default();
        assert!(text.starts_with("Not run"), "{text}");
    }

    /// In Manual mode, a run queued before the first one's transaction was
    /// known to be open runs inside it: whether to open one is decided when
    /// a run starts, not when it is asked for. An open transaction doesn't
    /// hold the connection between runs.
    #[tokio::test]
    async fn manual_mode_opens_one_transaction_for_two_tabs() {
        let (mut app, mut rx, logs) = app_with(1);
        app.transactions.entry(0).or_default().manual = true;
        app.run(vec!["hold".into()]);
        let second = app.new_tab(None);
        app.run(vec!["two".into()]);
        assert!(waiting(&app, second));
        logs[0].release();
        pump_until(&mut app, &mut rx, "every run to end", idle).await;
        assert_eq!(logs[0].ran(), ["BEGIN", "hold", "two"]);
        assert!(app.tx_state(0).open);
        // Nothing runs, the transaction is open: a run doesn't wait.
        app.run(vec!["three".into()]);
        assert!(running(&app, second));
        pump_until(&mut app, &mut rx, "every run to end", idle).await;
        assert_eq!(logs[0].ran(), ["BEGIN", "hold", "two", "three"]);
    }

    /// `:commit` in another tab while a run is inside its transaction waits
    /// for the run to end: it doesn't commit half of it.
    #[tokio::test]
    async fn a_commit_from_another_tab_waits_for_the_run() {
        let (mut app, mut rx, logs) = app_with(1);
        app.run(vec!["BEGIN".into(), "hold".into(), "last".into()]);
        pump_until(&mut app, &mut rx, "the transaction to open", |a| {
            a.tx_state(0).open
        })
        .await;
        let second = app.new_tab(None);
        app.end_transaction(true);
        assert!(waiting(&app, second), "{:?}", app.status);
        logs[0].release();
        pump_until(&mut app, &mut rx, "every run to end", idle).await;
        assert_eq!(logs[0].ran(), ["BEGIN", "hold", "last", "COMMIT"]);
        assert!(!app.tx_state(0).open);
    }

    /// The query timeout counts from when a statement starts: the wait
    /// isn't part of it.
    #[tokio::test]
    async fn the_wait_is_not_part_of_the_query_timeout() {
        let (mut app, mut rx, logs) = app_with(1);
        app.run(vec!["hold".into()]);
        app.query_timeout = Some(Duration::from_millis(200));
        let second = app.new_tab(None);
        app.run(vec!["quick".into()]);
        // Time is the subject: longer than the 200 ms timeout, while the
        // first statement is held.
        pump_for(&mut app, &mut rx, Duration::from_millis(500)).await;
        assert!(waiting(&app, second));
        logs[0].release();
        pump_until(&mut app, &mut rx, "every run to end", idle).await;
        assert_eq!(logs[0].ran(), ["hold", "quick"]);
        assert_eq!(logs[0].cancels(), 0);
        let text = app.tabs[second].view.message_text().unwrap_or_default();
        assert!(text.contains("1 row affected"), "{text}");
    }

    /// An import and a plan don't start in the middle of a run: they say
    /// what runs.
    #[tokio::test]
    async fn an_import_or_a_plan_is_refused_while_a_run_has_the_turn() {
        let (mut app, mut rx, logs) = app_with(1);
        app.run(vec!["hold".into()]);
        app.new_tab(None);
        app.start_import("data.csv", None);
        assert!(
            matches!(&app.status, Some(Outcome::Error(m))
                if m.starts_with("Not imported: “Query 1” is running")),
            "{:?}",
            app.status
        );
        app.tabs[app.tab].editor.set_text("select 1");
        app.explain(false);
        assert!(
            matches!(&app.status, Some(Outcome::Error(m))
                if m.starts_with("Not explained: “Query 1” is running")),
            "{:?}",
            app.status
        );
        logs[0].release();
        pump_until(&mut app, &mut rx, "every run to end", idle).await;
        assert_eq!(logs[0].ran(), ["hold"]);
    }
}
