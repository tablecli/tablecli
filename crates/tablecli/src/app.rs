//! Application state and update logic (Elm-style).
//!
//! Terminal events and background-task messages ([`Msg`]) are the only inputs.
//! Handlers mutate state and may spawn tasks; tasks report back through the
//! message channel. Rendering lives in `ui` and only reads state.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseEventKind};
use ratatui::layout::Rect;
use tablecli_core::secrecy::SecretString;
use tablecli_core::{
    Adapter, Canceller, CatalogEntry, Connection, Error, ExecSummary, ObjectKind, ObjectPath,
    OptionValues, ResultEvent, RowSink,
};
use tablecli_store::{Profiles, SecretStore};
use tokio::sync::mpsc::UnboundedSender;

use crate::terminal;
use crate::ui::catalog::{Catalog, LoadRequest, SessionId};
use crate::ui::form::{ConnectionForm, FormAction};
use crate::ui::theme::Theme;

/// Which pane receives keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Focus {
    Catalog,
    Editor,
    Results,
}

impl Focus {
    fn next(self, catalog_visible: bool) -> Self {
        match self {
            Self::Catalog => Self::Editor,
            Self::Editor => Self::Results,
            Self::Results if catalog_visible => Self::Catalog,
            Self::Results => Self::Editor,
        }
    }

    /// The pane before this one: [`Focus::next`] backwards.
    fn prev(self, catalog_visible: bool) -> Self {
        match self {
            Self::Results => Self::Editor,
            Self::Editor if catalog_visible => Self::Catalog,
            Self::Editor | Self::Catalog => Self::Results,
        }
    }
}

/// A connection the app knows about: a saved profile or an ad-hoc target,
/// connected or not. Session ids are indices into `App::sessions` and stay
/// stable (deleted sessions are tombstoned).
pub(crate) struct Session {
    pub(crate) adapter: &'static dyn Adapter,
    pub(crate) label: String,
    /// Saved profile backing this session; `None` for ad-hoc targets.
    pub(crate) profile_id: Option<String>,
    pub(crate) values: OptionValues,
    /// Secrets of an ad-hoc target (e.g. a password from a URL). Profile
    /// secrets are read from the secret store when connecting.
    pub(crate) adhoc_secrets: BTreeMap<String, SecretString>,
    pub(crate) conn: Option<Arc<dyn Connection>>,
    pub(crate) connecting: bool,
    pub(crate) removed: bool,
    /// Its saved tabs were restored this run (and are now kept in sync).
    pub(crate) tabs_restored: bool,
    /// Catalog nodes loaded in the background for autocomplete.
    pub(crate) prefetched: usize,
    /// Completion asked for every remaining schema once.
    pub(crate) prefetched_all: bool,
    /// Shell command printing the password (saved connections).
    pub(crate) password_command: Option<String>,
    /// Another database of a saved connection's server: the profile whose
    /// keychain secrets it uses (it isn't that profile itself).
    pub(crate) secrets_of: Option<String>,
}

/// Background catalog loads per session for autocomplete (databases and
/// schemas whose tables we fetch without expanding them).
const PREFETCH_BUDGET: usize = 64;

/// Schemas loaded at most when completion finds no table (see
/// `update_completion`), so a server with thousands of schemas stays fast.
const FULL_PREFETCH: usize = 256;

impl Session {
    /// Read-only by its own setting (a saved connection's checkbox, an
    /// adapter option); `--read-only` is checked by [`App::is_read_only`].
    pub(crate) fn read_only_option(&self) -> bool {
        self.values
            .get(tablecli_core::READ_ONLY_OPTION)
            .is_some_and(|v| v == "true")
    }
}

impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Session")
            .field("adapter", &self.adapter.info().id)
            .field("label", &self.label)
            .finish_non_exhaustive()
    }
}

/// Messages from background tasks.
#[derive(Debug)]
pub(crate) enum Msg {
    Connected {
        session: SessionId,
        result: Result<Arc<dyn Connection>, String>,
        /// How to open another connection like it (the dashboard's).
        again: Option<Arc<crate::tunnel::Again>>,
    },
    /// Result of the connection form's "test" action.
    FormTested(Result<String, String>),
    /// A status line from a background task.
    Status(Outcome),
    Query {
        tab: u64,
        run: u64,
        msg: QueryMsg,
    },
    CatalogLoaded {
        session: SessionId,
        path: ObjectPath,
        result: Result<Vec<CatalogEntry>, String>,
    },
    Ddl {
        title: String,
        /// SQL in this dialect (coloured, tidied); `None`: plain text.
        dialect: Option<tablecli_core::Dialect>,
        result: Result<Option<String>, String>,
    },
    /// A Mermaid diagram of foreign keys (`erd.rs`): text and tables left out.
    Diagram {
        session: SessionId,
        title: String,
        /// Redrawn into this tab (by id); a new tab when `None`.
        tab: Option<u64>,
        result: Result<Box<crate::erd::Loaded>, String>,
    },
    /// A table's structure loaded.
    Structure {
        session: SessionId,
        path: ObjectPath,
        result: Result<Option<tablecli_core::TableInfo>, String>,
        then: crate::structure::StructureThen,
    },
    /// An export finished (rows written, and whether every row was), or
    /// failed.
    Exported {
        path: std::path::PathBuf,
        result: Result<(u64, bool), String>,
    },
    /// Databases found in Docker containers.
    DockerFound(Vec<crate::docker::Found>),
    /// Foreign keys referencing a table, for `O` on one of its rows.
    Referencing {
        tab: u64,
        session: SessionId,
        path: ObjectPath,
        row: Vec<(String, tablecli_core::Value)>,
        result: Result<Vec<tablecli_core::IncomingKey>, String>,
    },
    /// A row count of a browsed table (`#`, or the catalog's estimate).
    Counted {
        tab: u64,
        filter: String,
        exact: bool,
        result: Result<u64, String>,
    },
    /// A query plan is ready (or failed).
    Explained {
        session: SessionId,
        analyze: bool,
        result: Result<String, String>,
    },
    /// An import's first pass finished.
    ImportPlanned(Box<Result<crate::import::Plan, String>>),
    /// An import finished (rows inserted), failed or was stopped.
    Imported {
        session: SessionId,
        table: String,
        result: Result<u64, String>,
    },
    /// A dashboard's task reports (`dashboard.rs`).
    Dashboard {
        tab: u64,
        msg: crate::dashboard::DashMsg,
    },
    /// A step of a `:diff` read, for the status bar (`schema_diff.rs`).
    SchemaDiffProgress {
        job: u64,
        text: String,
    },
    /// A `:diff` read: both sides compared, or why not.
    SchemaDiff {
        job: u64,
        /// The session `:diff` was typed on (the left side's, unless named).
        session: SessionId,
        result: Result<Box<crate::schema_diff::Loaded>, String>,
    },
    /// The maintenance actions for an object, read (`maintenance.rs`).
    Maintenance {
        session: SessionId,
        on: String,
        result: Result<Vec<crate::maintenance::Entry>, String>,
    },
}

#[derive(Debug)]
pub(crate) enum QueryMsg {
    Started {
        index: usize,
    },
    Event(ResultEvent),
    StatementDone {
        index: usize,
        result: Result<ExecSummary, Error>,
        elapsed: Duration,
        /// Whether a transaction is open after it, as the connection said
        /// right then (`Connection::transaction_open`).
        transaction: Option<bool>,
    },
    /// Manual mode: the transaction opened before the first statement.
    TransactionBegun,
    /// A statement failed inside the transaction the run opened, and
    /// `ROLLBACK` ran (with its outcome) before anything else.
    RolledBack(Result<(), String>),
    Finished,
}

/// Modal overlays drawn above the panes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Overlay {
    /// The `?` menu: actions for the focused pane, then global ones.
    Keys { filter: String, selected: usize },
    Cell {
        title: String,
        text: String,
        scroll: u16,
        /// How the text is coloured.
        kind: CellKind,
        /// The same JSON as a foldable tree (shown instead of the text).
        tree: Option<Box<crate::ui::json_tree::JsonTree>>,
    },
    Confirm {
        message: String,
        action: ConfirmAction,
    },
    /// Renaming a tab.
    RenameTab { tab: u64, text: String },
    /// Asking where to export the shown result set.
    /// Where and how to export the shown result (`E`).
    Export {
        path: String,
        format: crate::export::Format,
    },
    /// A message to acknowledge (`OK` / Enter / Esc / a click outside).
    Alert { title: String, message: String },
    /// Choosing a clipboard format for the selected cells.
    CopyAs,
    /// Version, links and licence (a click on "tablecli").
    About,
    /// Actions for the selected catalog entry (`m`, right-click).
    CatalogMenu { selected: usize },
    /// Searching the editor (`/`).
    Find { text: String },
    /// Show or hide result columns (`X`).
    Columns { selected: usize },
    /// Tables whose rows reference the selected row (`O`).
    References {
        items: Vec<crate::references::Reference>,
        selected: usize,
    },
    /// The theme picker (`:theme`); Esc puts `before` back.
    Themes { selected: usize, before: Box<Theme> },
    /// Finding a table in a diagram (`/` on the drawing).
    DiagramFind { query: String, selected: usize },
    /// The list of a diagram's label: its level of detail.
    DiagramChoose {
        choose: crate::erd::Choose,
        selected: usize,
    },
    /// Every tab, to pick one (`'`, `:tabs`).
    TabList { query: String, selected: usize },
    /// A chart's list of what goes across, up, or how it draws.
    ChartPick {
        pick: crate::chart::Pick,
        selected: usize,
    },
    /// Catalog search (`/` in the catalog).
    CatalogSearch {
        query: String,
        hits: Vec<crate::ui::catalog::Found>,
        selected: usize,
    },
    /// The saved queries (`L`).
    Saved {
        items: Vec<tablecli_store::SavedQuery>,
        filter: String,
        selected: usize,
    },
    /// Editing a result cell (`e`); `null` while the value is NULL.
    EditCell {
        column: String,
        null: bool,
        text: String,
    },
    /// Filtering result rows (`/` in results), applied as it is typed;
    /// Esc puts `before` back.
    Filter { text: String, before: String },
    /// Jumping to a result column by name (`f`), as it is typed; Esc goes
    /// back to column `before`.
    JumpColumn { text: String, before: usize },
    /// The `:` prompt: a line number, `w [file]`, `w! file`, `e file`.
    /// The command palette (`commands.rs`): typed text, selected suggestion.
    Command { text: String, selected: usize },
    /// Asking for the password of a connection whose server wants one.
    Password {
        session: SessionId,
        text: PasswordText,
        /// True after a password was already tried and refused.
        retry: bool,
    },
    /// Saved and recent connections.
    Connections {
        /// `Some` while filtering with `/`.
        filter: Option<String>,
        selected: usize,
    },
    History {
        filter: String,
        selected: usize,
        /// Matches for `filter`, newest first (queried when it changes).
        items: Vec<tablecli_store::HistoryEntry>,
    },
    /// Actions on the selected row of a dashboard page (`m`, right-click).
    RowActions { selected: usize },
    /// Maintenance actions (`maintenance.rs`): the database's, from the
    /// dashboard, or a table's, from its catalog menu. Empty: not offered
    /// (read-only, none for it); `why` says so.
    Maintenance {
        session: SessionId,
        /// What they work on, for the title (`public.orders`).
        on: String,
        entries: Vec<crate::maintenance::Entry>,
        selected: usize,
        why: Option<String>,
    },
    /// Why a row isn't changed or deleted in the grid on a database whose
    /// rows change by mutation, with the statement to run instead
    /// (`mutation.rs`).
    Mutation(Box<crate::mutation::Mutation>),
}

impl Overlay {
    /// Whether typing goes into a text box here, so a paste can too.
    /// (Not lists whose letters are commands, nor confirmations.)
    pub(crate) fn takes_text(&self) -> bool {
        matches!(
            self,
            Self::Keys { .. }
                | Self::RenameTab { .. }
                | Self::Export { .. }
                | Self::Find { .. }
                | Self::CatalogSearch { .. }
                | Self::Saved { .. }
                | Self::EditCell { .. }
                | Self::Filter { .. }
                | Self::JumpColumn { .. }
                | Self::Command { .. }
                | Self::Password { .. }
                | Self::History { .. }
        )
    }

    /// What its keys mean, for the movement keys of `[keys]`
    /// ([`crate::keymap::Keymap::translate`]). Every overlay decides here,
    /// with no catch-all arm, so a new one has to.
    pub(crate) fn key_context(&self) -> crate::keymap::KeyContext {
        use crate::keymap::KeyContext::{Commands, Literal};
        match self {
            // One-line text boxes (and the lists filtered by one): every
            // character is text.
            Self::Keys { .. }
            | Self::RenameTab { .. }
            | Self::Export { .. }
            | Self::Find { .. }
            | Self::CatalogSearch { .. }
            | Self::Saved { .. }
            | Self::EditCell { .. }
            | Self::Filter { .. }
            | Self::JumpColumn { .. }
            | Self::Command { .. }
            | Self::Password { .. }
            | Self::History { .. }
            | Self::DiagramFind { .. }
            | Self::TabList { .. }
            | Self::Connections {
                filter: Some(_), ..
            } => Literal,
            // Questions and letter choices with nothing to move: a letter
            // is an answer (`n` must still say no).
            Self::Confirm { .. }
            | Self::Alert { .. }
            | Self::About
            | Self::CopyAs
            | Self::Mutation(_) => Literal,
            // Lists and views that move with `h j k l`.
            Self::Cell { .. }
            | Self::CatalogMenu { .. }
            | Self::Columns { .. }
            | Self::References { .. }
            | Self::Themes { .. }
            | Self::DiagramChoose { .. }
            | Self::ChartPick { .. }
            | Self::RowActions { .. }
            | Self::Maintenance { .. }
            | Self::Connections { filter: None, .. } => Commands,
        }
    }
}

/// Text typed into the password prompt; never printed by `Debug`.
#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct PasswordText(pub(crate) String);

impl std::fmt::Debug for PasswordText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PasswordText(***)")
    }
}

/// What a confirmation dialog confirms.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ConfirmAction {
    DeleteSession(SessionId),
    /// Run a statement the user picked from a menu (`DROP TABLE …`).
    RunSql {
        session: SessionId,
        sql: String,
        /// The confirm button's label (`Drop`, `Vacuum`).
        verb: &'static str,
    },
    /// Delete a saved query.
    DeleteSavedQuery(String),
    /// Load a file into a table (`:import`).
    Import(Box<crate::import::Plan>),
    /// Apply reviewed edits of tab `tab`'s grid to `session`; with
    /// `write_confirmed`, the connection's write prompt was answered too.
    ApplyEdits {
        tab: u64,
        session: SessionId,
        statements: Vec<String>,
        write_confirmed: bool,
    },
    /// Run statements the connection asks to confirm (`protect.rs`).
    RunProtected {
        tab: u64,
        statements: Vec<String>,
    },
    /// Run in a tab whose grid has unapplied edits, dropping them.
    DiscardEditsAndRun {
        tab: u64,
        statements: Vec<String>,
    },
    /// Remove an entry from the recent connections list.
    ForgetRecent(Box<tablecli_store::RecentConnection>),
    /// Trust the project (its `.tablecli/connections.toml` as it is), then
    /// go on with one of its connections.
    TrustProject {
        session: SessionId,
        then: crate::connections::TrustThen,
        /// First line of the review shown (it scrolls).
        scroll: u16,
    },
    /// Run a maintenance action in a tab on `session` (`maintenance.rs`).
    Maintenance {
        session: SessionId,
        entry: Box<crate::maintenance::Entry>,
    },
    /// Run a dashboard row action (`dashboard.rs`) on its connection.
    DashboardRow {
        tab: u64,
        sql: String,
        label: String,
    },
    CloseTab(u64),
    Quit,
}

impl ConfirmAction {
    /// Whether a run of statements waits for this confirmation (reported
    /// to the terminal as `blocked`, `kind=permission`).
    fn runs(&self) -> bool {
        matches!(
            self,
            Self::RunSql { .. }
                | Self::ApplyEdits { .. }
                | Self::RunProtected { .. }
                | Self::DiscardEditsAndRun { .. }
                | Self::Maintenance { .. }
                | Self::DashboardRow { .. }
        )
    }
}

/// A running batch of statements.
#[derive(Debug)]
pub(crate) struct Running {
    /// Recorded in history (not for browse pages).
    history: bool,
    pub(crate) started: Instant,
    pub(crate) canceller: Option<Canceller>,
    pub(crate) total: usize,
    pub(crate) current: usize,
    session: SessionId,
    /// A statement without a result set ran (DDL/DML): refresh the catalog.
    schema_changed: bool,
    /// The statements, for history.
    statements: Vec<String>,
    connection_label: String,
    profile_id: Option<String>,
    adapter_id: &'static str,
    /// Applying grid edits: the tab's results (and pending edits) stay as
    /// they are until the statement at this index (the re-read) starts.
    pub(crate) keep_results_until: Option<usize>,
    /// Why an apply failed, completed when its rollback is reported.
    apply_error: Option<String>,
    /// Still waiting for the connection's turn: what has it (`“Query 2”`).
    /// Nothing has been sent; Esc gives up the wait.
    pub(crate) waiting: Option<String>,
    /// An apply on a connection without transactions: what ran before a
    /// failure stays.
    without_transaction: bool,
}

impl Running {
    /// A run of `total` statements on session 0, as a test feeds its
    /// messages to the app.
    #[cfg(test)]
    pub(crate) fn of(total: usize) -> Self {
        Self {
            history: false,
            started: Instant::now(),
            canceller: None,
            total,
            current: 0,
            session: 0,
            schema_changed: false,
            statements: vec![String::new(); total],
            connection_label: String::new(),
            profile_id: None,
            adapter_id: "sqlite",
            keep_results_until: None,
            apply_error: None,
            waiting: None,
            without_transaction: false,
        }
    }

    /// Still running the statements of an apply, before the re-read.
    fn keeping_results(&self) -> bool {
        self.keep_results_until
            .is_some_and(|until| self.current < until)
    }
}

/// Outcome line shown in the results pane when there is no grid to show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Outcome {
    Info(String),
    Error(String),
}

/// Resizable pane sizes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Layout {
    /// Catalog width in columns.
    pub(crate) catalog_width: u16,
    /// Editor share of the centre column, in percent.
    pub(crate) editor_percent: u16,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            catalog_width: 32,
            editor_percent: 40,
        }
    }
}

impl Layout {
    const CATALOG: (u16, u16) = (16, 120);
    const EDITOR: (u16, u16) = (15, 85);

    fn clamp(self) -> Self {
        Self {
            catalog_width: self.catalog_width.clamp(Self::CATALOG.0, Self::CATALOG.1),
            editor_percent: self.editor_percent.clamp(Self::EDITOR.0, Self::EDITOR.1),
        }
    }
}

/// A draggable border.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Split {
    Catalog,
    Editor,
}

/// Which content a scrollbar scrolls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ScrollTarget {
    ResultsRows,
    ResultsCols,
    /// A results view (`view.rs`) along one axis.
    View(crate::view::Axis),
    Catalog,
    Editor,
}

/// How the cell viewer colours its text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CellKind {
    Text,
    /// Pretty-printed JSON.
    Json,
    /// SQL (a definition), coloured like the editor.
    Sql(tablecli_core::Dialect),
    /// A query plan as a tree, one line a step: a step wider than the
    /// viewer goes on under its own text ([`crate::ui::plan`]).
    Plan,
}

/// Lines (or rows) one wheel notch moves, everywhere.
const WHEEL_STEP: usize = 3;

/// How long after `Ctrl+C` cancelled a statement the same key does not ask
/// to quit: it is pressed several times to cancel, and the presses after
/// the one that worked must not be read as "quit" and then "yes".
const CANCEL_SETTLES: Duration = Duration::from_secs(1);

/// Screen areas from the last render, for mouse hit-testing.
#[derive(Debug, Default, Clone)]
pub(crate) struct Areas {
    pub(crate) catalog: Rect,
    pub(crate) editor: Rect,
    pub(crate) results: Rect,
    /// Text area of the editor (inside its border), for the completion popup.
    pub(crate) editor_inner: Rect,
    /// Buttons and hints drawn this frame.
    pub(crate) clickable: Vec<(Rect, crate::actions::Action)>,
    /// Scrollbars drawn this frame, for clicks on their tracks.
    pub(crate) scrollbars: Vec<(Rect, ScrollTarget, usize)>,
    /// Rows of the `?` menu drawn this frame (index into its entries).
    pub(crate) menu_rows: Vec<(Rect, usize)>,
    /// The top overlay's area, if one is open: a click outside closes it.
    pub(crate) overlay: Option<Rect>,
    /// The cell viewer's JSON tree, when shown: a click selects a row.
    pub(crate) json_tree: Option<Rect>,
    /// The tab bar: the wheel over it moves between tabs.
    pub(crate) tab_bar: Rect,
    /// The results pane's row of pages: the wheel over it moves between
    /// them.
    pub(crate) result_pages: Rect,
    /// The tab bar's `‹ N` / `N ›` markers for hidden tabs, and the tab a
    /// click on each selects.
    pub(crate) tab_arrows: Vec<(Rect, usize)>,
}

#[derive(Debug)]
pub(crate) struct App {
    pub(crate) tx: UnboundedSender<Msg>,
    pub(crate) theme: Theme,
    pub(crate) focus: Focus,
    /// Editor INSERT mode (keys are text) vs NORMAL (keys are commands).
    pub(crate) insert: bool,
    pub(crate) show_catalog: bool,
    /// The focused pane fills the window (`z`).
    pub(crate) zoomed: bool,
    /// The project's `.tablecli/` folder, if tablecli started inside one.
    pub(crate) project: Option<crate::project::Project>,
    /// Suspend to the shell at the next loop turn (`Ctrl+Z`, `:suspend`).
    pub(crate) suspend: bool,
    /// Databases found in running Docker containers (`docker.rs`).
    pub(crate) docker: Vec<crate::docker::Found>,
    /// Catalog nodes loaded once this run, with the cached listing shown
    /// for them, if any (`catalog_cache.rs`).
    pub(crate) catalog_cached: std::collections::HashMap<(SessionId, ObjectPath), Option<String>>,
    /// Catalog nodes listed by the database this run.
    pub(crate) catalog_fresh: std::collections::HashSet<(SessionId, ObjectPath)>,
    /// Vim keys in progress in the editor's NORMAL mode (`vim.rs`).
    pub(crate) vim: crate::vim::Vim,
    /// Closed tabs, newest last, for `U`.
    pub(crate) closed_tabs: Vec<crate::tabs::ClosedTab>,
    /// Spaces per indent level and per Tab (`tab_width` in settings).
    pub(crate) tab_width: u8,
    /// Run once the command-line connection connects, in a new tab with
    /// this name: a data file's view (see `registry::data_file_target`).
    pub(crate) startup: Option<(String, String)>,
    /// The statement of `startup` that creates the data file's view, for
    /// the one run that opens the file: tablecli's, not the user's, so the
    /// read-only check lets it through. Taken by the next run, whatever
    /// becomes of it.
    pub(crate) startup_setup: Option<String>,
    /// Pane sizes (resizable, remembered in `state.db`).
    pub(crate) layout: Layout,
    /// Border being dragged with the mouse.
    dragging: Option<Split>,
    /// A mouse drag in the results grid is selecting cells.
    selecting: bool,
    /// Where a left click in the editor put the cursor; a drag from there
    /// selects text.
    editor_anchor: Option<(usize, usize)>,
    /// The editor search that `n`/`N` repeat, until Esc ends it.
    pub(crate) last_search: Option<String>,
    /// The main loop should run the external editor on the buffer (`v`).
    pub(crate) external_edit: bool,
    pub(crate) overlay: Option<Overlay>,
    /// Overlays underneath the current one (or underneath the form), e.g.
    /// the connections list under its edit form or delete confirmation.
    /// Closing the top one returns to the one below.
    pub(crate) overlay_stack: Vec<Overlay>,
    pub(crate) sessions: Vec<Session>,
    /// Session queries run against.
    pub(crate) active: Option<SessionId>,
    pub(crate) catalog: Catalog,
    /// Saved profiles; `None` when they could not be loaded (saving is then
    /// disabled so a broken file is never overwritten).
    pub(crate) profiles: Option<Profiles>,
    pub(crate) secrets: Arc<dyn SecretStore>,
    pub(crate) form: Option<ConnectionForm>,
    /// Open autocomplete popup (INSERT mode only).
    pub(crate) completion: Option<crate::ui::complete::Completion>,
    /// `state.db`; `None` if it could not be opened (history is then off).
    pub(crate) state: Option<tablecli_store::StateDb>,
    /// Open tabs (never empty) and the active one.
    pub(crate) tabs: Vec<crate::tabs::Tab>,
    pub(crate) tab: usize,
    pub(crate) next_tab_id: u64,
    /// The export being written in the background, if any.
    pub(crate) export: Option<crate::export::Job>,
    /// The format picked in the last export (the next one starts there).
    pub(crate) export_format: crate::export::Format,
    /// A `:diff` being read (`schema_diff.rs`).
    pub(crate) schema_diff_job: Option<crate::schema_diff::DiffJob>,
    /// The last `:diff` read's number.
    pub(crate) schema_diff_next: u64,
    /// A running `:import`.
    pub(crate) import: Option<crate::import::ImportJob>,
    /// Tabs as last written to `state.db`, per connection key.
    pub(crate) saved_tabs: std::collections::HashMap<String, Vec<tablecli_store::SavedTab>>,
    pub(crate) status: Option<Outcome>,
    pub(crate) areas: Areas,
    /// Last mouse click (time, column, row), to detect double-clicks.
    last_click: Option<(Instant, u16, u16)>,
    limit: Option<u64>,
    /// Memory cap per result set (estimated), from `--max-result-mb`.
    pub(crate) max_result_bytes: Option<usize>,
    /// `--read-only`: every connection of this run is read-only.
    pub(crate) read_only: bool,
    /// Statements running longer are cancelled (`--timeout`).
    pub(crate) query_timeout: Option<Duration>,
    /// Extra key bindings from settings.toml.
    pub(crate) keymap: crate::keymap::Keymap,
    /// Transaction mode and state per connection.
    pub(crate) transactions: HashMap<SessionId, crate::transactions::TxState>,
    /// The database a MongoDB `use` switched each connection to, until
    /// it reconnects: where its statements run when they don't name one.
    pub(crate) used_databases: HashMap<SessionId, String>,
    /// Connections already warned about an unencrypted or unverified
    /// transport this run (said once, not at every reconnect).
    pub(crate) transport_warned: std::collections::HashSet<SessionId>,
    /// Table structures loaded this run, per connection and table.
    pub(crate) structures: HashMap<(SessionId, ObjectPath), tablecli_core::TableInfo>,
    /// Resident memory of the process and when it was sampled.
    pub(crate) rss: Option<(Instant, u64)>,
    /// Global counter for query runs (unique across tabs).
    next_run_id: u64,
    /// What has each connection's turn: one run, apply, import, export or
    /// plan at a time per connection (26.3).
    pub(crate) turns: HashMap<SessionId, Holder>,
    /// Runs waiting for their connection's turn, oldest first.
    queued: Vec<Queued>,
    /// How to open another connection like each connected session's (the
    /// dashboard's own, ADR 0020).
    pub(crate) reconnect: HashMap<SessionId, Arc<crate::tunnel::Again>>,
    pub(crate) should_quit: bool,
    /// When `Ctrl+C` last cancelled a statement, or was last held back for
    /// having just done so ([`CANCEL_SETTLES`]).
    cancel_key: Option<Instant>,
    /// What the terminal is told tablecli is doing (`program_status.rs`);
    /// `None` when `status_reports = false`.
    pub(crate) program_status: Option<crate::program_status::Tracker>,
}

impl App {
    pub(crate) fn new(
        tx: UnboundedSender<Msg>,
        limit: Option<u64>,
        profiles: Option<Profiles>,
        secrets: Arc<dyn SecretStore>,
    ) -> Self {
        let theme = Theme::default();
        let mut app = Self {
            tx,
            theme,
            focus: Focus::Editor,
            insert: true,
            show_catalog: true,
            zoomed: false,
            closed_tabs: Vec::new(),
            vim: crate::vim::Vim::default(),
            docker: Vec::new(),
            catalog_cached: std::collections::HashMap::new(),
            catalog_fresh: std::collections::HashSet::new(),
            suspend: false,
            project: None,
            tab_width: 4,
            startup: None,
            startup_setup: None,
            layout: Layout::default(),
            dragging: None,
            selecting: false,
            editor_anchor: None,
            last_search: None,
            external_edit: false,
            overlay: None,
            overlay_stack: Vec::new(),
            sessions: Vec::new(),
            active: None,
            catalog: Catalog::default(),
            profiles,
            secrets,
            form: None,
            completion: None,
            state: None,
            tabs: Vec::new(),
            tab: 0,
            next_tab_id: 0,
            export: None,
            export_format: crate::export::Format::Csv,
            import: None,
            schema_diff_job: None,
            schema_diff_next: 0,
            saved_tabs: std::collections::HashMap::new(),
            status: None,
            areas: Areas::default(),
            last_click: None,
            limit,
            max_result_bytes: Some(256 * 1024 * 1024),
            read_only: false,
            query_timeout: None,
            transactions: HashMap::new(),
            used_databases: HashMap::new(),
            transport_warned: std::collections::HashSet::new(),
            structures: HashMap::new(),
            keymap: crate::keymap::Keymap::default(),
            rss: None,
            next_run_id: 0,
            turns: HashMap::new(),
            queued: Vec::new(),
            reconnect: HashMap::new(),
            should_quit: false,
            cancel_key: None,
            program_status: None,
        };
        app.new_tab(None);
        app
    }

    /// Switches the colour theme (chosen at startup).
    /// Sets the indent width of every editor (`tab_width`, 1–16).
    pub(crate) fn set_tab_width(&mut self, width: u8) {
        self.tab_width = width.clamp(1, 16);
        for tab in &mut self.tabs {
            tab.editor.set_tab_length(self.tab_width);
        }
    }

    pub(crate) fn set_theme(&mut self, theme: Theme) {
        for tab in &mut self.tabs {
            tab.editor.apply_theme(&theme);
        }
        self.theme = theme;
    }

    /// The session queries run against.
    pub(crate) fn session(&self) -> Option<&Session> {
        self.sessions.get(self.active?).filter(|s| !s.removed)
    }

    /// Label of a session currently connecting, for the UI.
    pub(crate) fn connecting(&self) -> Option<&str> {
        self.sessions
            .iter()
            .find(|s| s.connecting && !s.removed)
            .map(|s| s.label.as_str())
    }

    /// Resident memory (RSS) in bytes, sampled at most once a second.
    pub(crate) fn resident_memory(&mut self) -> Option<u64> {
        let stale = self
            .rss
            .is_none_or(|(t, _)| t.elapsed() >= Duration::from_secs(1));
        if stale && let Some(m) = memory_stats::memory_stats() {
            self.rss = Some((Instant::now(), m.physical_mem as u64));
        }
        self.rss.map(|(_, b)| b)
    }

    /// The status report to write to the terminal now, encoded, when the
    /// state or its message changed (`program_status.rs`); `None` when
    /// nothing changed or reports are off.
    pub(crate) fn program_status_report(&mut self, now: Instant) -> Option<String> {
        use crate::program_status::Kind;
        let blocked = match &self.overlay {
            Some(Overlay::Password { .. }) => {
                Some((Kind::Auth, "A connection asks for its password".to_owned()))
            }
            Some(Overlay::Confirm { action, .. }) if action.runs() => Some((
                Kind::Permission,
                format!(
                    "{}: waiting for a confirmation to run",
                    self.tabs[self.tab].name
                ),
            )),
            _ => None,
        };
        let tabs = &self.tabs;
        let t = self.program_status.as_mut()?;
        // A tab closed while it ran never sees its run end.
        t.retain(|id| tabs.iter().any(|tab| tab.id == id && tab.running.is_some()));
        t.report(now, blocked.as_ref().map(|(k, m)| (*k, m.as_str())))
            .map(|r| r.encode())
    }

    /// When to ask for [`App::program_status_report`] again without an
    /// event: a run turns two seconds old.
    pub(crate) fn program_status_due(&self) -> Option<Instant> {
        self.program_status.as_ref()?.due()
    }

    /// The terminal was another program's (the shell, the external
    /// editor): the next report is written even if it did not change.
    pub(crate) fn program_status_resend(&mut self) {
        if let Some(t) = &mut self.program_status {
            t.resend();
        }
    }

    /// Whether a periodic redraw is needed (elapsed-time counter).
    pub(crate) fn is_busy(&self) -> bool {
        self.tabs[self.tab].running.is_some() || self.connecting().is_some()
    }

    // ----- messages -----------------------------------------------------------

    pub(crate) fn on_msg(&mut self, msg: Msg) {
        self.handle_msg(msg);
        // A dashboard in front may need its pages or a reading now.
        self.dashboard_if_needed();
    }

    fn handle_msg(&mut self, msg: Msg) {
        match msg {
            Msg::Connected {
                session,
                result,
                again,
            } => {
                match again {
                    Some(again) if result.is_ok() => {
                        self.reconnect.insert(session, again);
                    }
                    _ => {
                        self.reconnect.remove(&session);
                    }
                }
                self.on_connected(session, result);
            }
            Msg::Dashboard { tab, msg } => self.on_dashboard_msg(tab, msg),
            Msg::Maintenance {
                session,
                on,
                result,
            } => self.on_maintenance_listed(session, on, result),
            Msg::FormTested(result) => {
                if let Some(form) = &mut self.form {
                    form.message = Some(match result {
                        Ok(m) => (true, m),
                        Err(e) => (false, e),
                    });
                }
            }
            Msg::Status(outcome) => self.status = Some(outcome),
            Msg::Query { tab, run, msg } => {
                let finished = matches!(msg, QueryMsg::Finished);
                // Route to the tab that ran it; drop messages from older runs
                // or closed tabs.
                if let Some(ti) = self.tab_index(tab)
                    && self.tabs[ti].run_id == run
                {
                    self.on_query_msg(ti, msg);
                }
                // The run is over (its tab may be closed): the next one on
                // its connection may start.
                if finished {
                    let holder = Holder::Run { tab, run };
                    if let Some(session) = self
                        .turns
                        .iter()
                        .find_map(|(s, h)| (*h == holder).then_some(*s))
                    {
                        self.release_turn(session, holder);
                    }
                }
            }
            Msg::CatalogLoaded {
                session,
                path,
                result,
            } => {
                // Already on screen from the cache: nothing to redraw.
                let unchanged = matches!(&result, Ok(entries)
                    if self.unchanged_since_cache(session, &path, entries))
                    && self.catalog.is_loaded(session, &path);
                if unchanged {
                    // Its cached children still need listing.
                    for request in self.cached_children(session, &path) {
                        self.spawn_load(request);
                    }
                } else {
                    let result = result.map(|e| self.with_app_rows(session, &path, e));
                    for request in self.catalog.loaded(session, &path, result) {
                        self.spawn_load(request);
                    }
                }
                // Know tables for autocomplete without expanding the tree.
                if let Some(s) = self.sessions.get_mut(session) {
                    let budget = PREFETCH_BUDGET.saturating_sub(s.prefetched);
                    let requests = self.catalog.prefetch(session, budget);
                    s.prefetched += requests.len();
                    for request in requests {
                        self.spawn_load(request);
                    }
                }
                if matches!(self.overlay, Some(Overlay::CatalogSearch { .. })) {
                    self.refresh_catalog_search();
                }
                // Columns requested by `table.` completion may just have arrived.
                if self.is_inserting() {
                    self.update_completion();
                }
            }
            Msg::Exported { path, result } => self.on_exported(&path, result),
            Msg::ImportPlanned(result) => self.on_import_planned(*result),
            Msg::Explained {
                session,
                analyze,
                result,
            } => {
                self.release_turn(session, Holder::Explain);
                self.on_explained(session, analyze, result);
            }
            Msg::Counted {
                tab,
                filter,
                exact,
                result,
            } => self.on_counted(tab, filter, exact, result),
            Msg::DockerFound(found) => self.docker = found,
            Msg::Referencing {
                tab,
                session,
                path,
                row,
                result,
            } => self.on_referencing(tab, session, path, row, result),
            Msg::Imported {
                session,
                table,
                result,
            } => self.on_imported(session, &table, result),
            Msg::Structure {
                session,
                path,
                result,
                then,
            } => self.on_structure(session, path, result, then),
            Msg::Diagram {
                session,
                title,
                tab,
                result,
            } => self.on_diagram(session, title, tab, result),
            Msg::SchemaDiffProgress { job, text } => self.on_schema_diff_progress(job, text),
            Msg::SchemaDiff {
                job,
                session,
                result,
            } => self.on_schema_diff(job, session, result),
            Msg::Ddl {
                title,
                dialect,
                result,
            } => match result {
                Ok(Some(text)) => {
                    self.overlay = Some(Overlay::Cell {
                        title,
                        text: match dialect {
                            Some(d) => crate::structure::tidy_ddl(&text, d),
                            None => text,
                        },
                        scroll: 0,
                        kind: dialect.map_or(CellKind::Text, CellKind::Sql),
                        tree: None,
                    });
                }
                Ok(None) => {
                    self.status = Some(Outcome::Error(format!(
                        "No definition available for {title}"
                    )));
                }
                Err(e) => self.status = Some(Outcome::Error(e)),
            },
        }
    }

    fn on_statement_done(
        &mut self,
        ti: usize,
        index: usize,
        result: Result<ExecSummary, Error>,
        elapsed: Duration,
    ) {
        if let Some(r) = self.tabs[ti]
            .running
            .as_mut()
            .filter(|r| r.keeping_results())
        {
            // Applying edits: the grid and its pending edits stay; a failure
            // is reported in the status line (completed by the rollback).
            match result {
                Ok(summary) => {
                    if !summary.has_result_set {
                        r.schema_changed = true;
                    }
                }
                Err(e) => {
                    let why = format!("statement {}/{} failed: {e}", index + 1, r.total);
                    let edits = r.keep_results_until.unwrap_or_default();
                    self.status = Some(Outcome::Error(match r.without_transaction {
                        // The re-read runs next and replaces the grid.
                        true if index > 0 => format!(
                            "Partly applied: {why}. {index} of {edits} changes were made \
                             before it and stay (this connection has no transactions); the \
                             other {} were not: the rows are read again, make those changes \
                             again",
                            edits - index
                        ),
                        true => format!(
                            "Not applied, nothing was changed: {why}. The edits are kept: \
                             correct them and apply again"
                        ),
                        false => format!("Not applied: {why}. The edits are kept"),
                    }));
                    r.apply_error = Some(why);
                }
            }
            return;
        }
        // The server's messages: a page after the statement's rows, or
        // under its outcome.
        let messages = std::mem::take(&mut self.tabs[ti].statement_messages);
        match result {
            Ok(summary) => {
                if !summary.has_result_set
                    && let Some(r) = &mut self.tabs[ti].running
                {
                    r.schema_changed = true;
                }
                let dropped = summary.messages_dropped;
                let count = messages.len() as u64 + dropped;
                let said = (count > 0).then(|| crate::messages::lines(&messages, dropped));
                if summary.has_result_set {
                    let set = self.tabs[ti].streaming();
                    set.summary = Some(summary);
                    set.elapsed = Some(elapsed);
                    if let Some(said) = said {
                        self.tabs[ti].add_note(index, count, said);
                    }
                } else {
                    let total = self.tabs[ti].running.as_ref().map_or(1, |r| r.total);
                    let what = match summary.rows_affected {
                        Some(n) => format!("{n} row{} affected", plural(n)),
                        None => "OK".to_owned(),
                    };
                    let prefix = if total > 1 {
                        format!("Statement {}/{total}: ", index + 1)
                    } else {
                        String::new()
                    };
                    let outcome = format!("{prefix}{what} · {}", fmt_duration(elapsed));
                    let quiet = said.is_none();
                    if let Some(said) = said {
                        self.tabs[ti].add_note(index, count, format!("{outcome}\n{said}"));
                    }
                    if !self.tabs[ti].any_result_set() {
                        // The messages of the run's statements so far stay
                        // on screen, each under its outcome.
                        let mut text = said_before(&self.tabs[ti]);
                        if quiet {
                            if !text.is_empty() {
                                text.push_str("\n\n");
                            }
                            text.push_str(&outcome);
                        }
                        self.tabs[ti].show_message(crate::view::Tone::Success, text);
                    }
                }
            }
            Err(e) => {
                let total = self.tabs[ti].running.as_ref().map_or(1, |r| r.total);
                let prefix = if total > 1 {
                    format!("Statement {}/{total} failed: ", index + 1)
                } else {
                    String::new()
                };
                self.tabs[ti].discard_partial(index);
                let message = format!("{prefix}{e}");
                // What the server said before the error, under it.
                let mut page = message.clone();
                // The browse statement of the tab's table: its filter can
                // still be changed (`/`), and an error in a filter
                // document is pointed at in it.
                let statement = self.tabs[ti]
                    .running
                    .as_ref()
                    .and_then(|r| r.statements.get(index).cloned())
                    .unwrap_or_default();
                if let Some(src) = &self.tabs[ti].source
                    && let Some(b) = &src.browse
                    && statement.trim() == src.sql
                {
                    let native = self.sessions.get(src.session).is_some_and(|s| {
                        s.adapter.info().dialect.browser().native_filter(&b.filter)
                    });
                    let at = native
                        .then(|| crate::browse::point_at_filter(&statement, &b.filter, &message))
                        .flatten();
                    self.tabs[ti].browse_failed = true;
                    if let Some(at) = at {
                        page.push_str("\n\n");
                        page.push_str(&at);
                    }
                }
                if !messages.is_empty() {
                    page.push_str("\n\n");
                    page.push_str(&crate::messages::lines(&messages, 0));
                }
                if self.tabs[ti].any_result_set() {
                    // Earlier statements' results stay, as pages before
                    // the error's.
                    self.tabs[ti].show_error_page(index, page);
                    self.status = Some(Outcome::Error(message));
                } else {
                    let mut text = said_before(&self.tabs[ti]);
                    if !text.is_empty() {
                        text.push_str("\n\n");
                    }
                    text.push_str(&page);
                    self.tabs[ti].show_message(crate::view::Tone::Error, text);
                }
            }
        }
    }

    /// Records a finished statement in `state.db`.
    fn record_history(&mut self, ti: usize, index: usize, ok: bool, elapsed: Duration) {
        let (Some(state), Some(running)) = (self.state.as_ref(), self.tabs[ti].running.as_ref())
        else {
            return;
        };
        if !running.history {
            return;
        }
        let Some(sql) = running.statements.get(index) else {
            return;
        };
        let at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let entry = tablecli_store::HistoryEntry {
            at,
            profile_id: running.profile_id.clone(),
            connection: running.connection_label.clone(),
            adapter: running.adapter_id.to_owned(),
            sql: sql.clone(),
            ok,
            ms: u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX),
            pinned: false,
        };
        if let Err(e) = state.record_query(&entry) {
            self.status = Some(Outcome::Error(format!("Could not record history: {e}")));
        }
    }

    /// Loads catalog children in the background.
    pub(crate) fn spawn_load(&mut self, request: LoadRequest) {
        if self.sessions.get(request.session).is_none() {
            return;
        }
        // The first time this run: show the cached listing at once.
        for follow in self.serve_cached(&request) {
            self.spawn_load(follow);
        }
        let Some(session) = self.sessions.get(request.session) else {
            return;
        };
        let Some(conn) = session.conn.clone() else {
            // Not connected yet: connect first; the root loads afterwards.
            self.ensure_connected(request.session);
            return;
        };
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let result = conn
                .children(&request.path)
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(Msg::CatalogLoaded {
                session: request.session,
                path: request.path,
                result,
            });
        });
    }

    fn on_query_msg(&mut self, ti: usize, msg: QueryMsg) {
        match msg {
            QueryMsg::Started { index } => {
                self.tabs[ti].statement_messages.clear();
                if let Some(r) = &mut self.tabs[ti].running {
                    r.current = index;
                    // The edits are in: the re-read replaces the grid.
                    if r.keep_results_until == Some(index) {
                        self.tabs[ti].clear_results();
                    }
                }
            }
            // An apply's own statements never touch the grid.
            QueryMsg::Event(_)
                if self.tabs[ti]
                    .running
                    .as_ref()
                    .is_some_and(Running::keeping_results) => {}
            QueryMsg::Event(ResultEvent::Columns(cols)) => {
                self.tabs[ti].view = crate::view::View::Grid;
                let (statement, sql, session) =
                    self.tabs[ti]
                        .running
                        .as_ref()
                        .map_or((0, String::new(), None), |r| {
                            (
                                r.current,
                                r.statements.get(r.current).cloned().unwrap_or_default(),
                                Some(r.session),
                            )
                        });
                self.tabs[ti].begin_result_set(statement, cols);
                let set = self.tabs[ti].streaming();
                set.sql = sql;
                set.session = session;
                self.apply_hidden(ti);
            }
            QueryMsg::Event(ResultEvent::ColumnsAdded(cols)) => {
                self.tabs[ti].streaming().add_columns(cols);
                // A column hidden by name is hidden when it comes too.
                self.apply_hidden(ti);
            }
            QueryMsg::Event(ResultEvent::Rows(rows)) => self.tabs[ti].streaming().append(rows),
            // Bounded by the sink (`MAX_MESSAGES`); shown when the
            // statement ends.
            QueryMsg::Event(ResultEvent::Message(m)) => self.tabs[ti].statement_messages.push(m),
            QueryMsg::StatementDone {
                index,
                result,
                elapsed,
                transaction,
            } => {
                if let Some(t) = &mut self.program_status {
                    use crate::program_status::Ended;
                    let tab = self.tabs[ti].id;
                    t.statement_done(
                        tab,
                        match &result {
                            Ok(s) if s.has_result_set => Some(Ended::Rows(s.rows)),
                            Ok(s) => Some(s.rows_affected.map_or(Ended::Ok, Ended::Affected)),
                            // Never the error's text: some servers quote
                            // the statement in it.
                            Err(_) => None,
                        },
                    );
                }
                match &result {
                    Ok(s) => tracing::debug!(
                        statement = index + 1,
                        ms = elapsed.as_millis() as u64,
                        rows = s.rows,
                        rows_affected = s.rows_affected,
                        truncated = s.truncated,
                        memory_capped = s.memory_capped,
                        "statement done"
                    ),
                    Err(e) => tracing::info!(
                        statement = index + 1,
                        ms = elapsed.as_millis() as u64,
                        "statement failed: {e}"
                    ),
                }
                self.record_history(ti, index, result.is_ok(), elapsed);
                let ended = self.tabs[ti]
                    .running
                    .as_ref()
                    .and_then(|r| Some((r.session, r.statements.get(index)?.clone())))
                    .and_then(|(session, sql)| {
                        self.track_database(session, &sql, &result);
                        self.track_transaction(session, &sql, &result, transaction)
                    });
                let before = self.status.take();
                self.on_statement_done(ti, index, result, elapsed);
                // A transaction the server ended is said whatever the
                // statement's own message is (an error, "Not applied"):
                // first, so that it is read on a short status line.
                self.status = match (ended, self.status.take()) {
                    (Some(ended), Some(Outcome::Error(own))) => {
                        Some(Outcome::Error(format!("{ended}. {own}")))
                    }
                    (Some(ended), _) => Some(Outcome::Error(ended)),
                    (None, Some(own)) => Some(own),
                    (None, None) => before,
                };
            }
            QueryMsg::TransactionBegun => {
                if let Some(session) = self.tabs[ti].running.as_ref().map(|r| r.session) {
                    self.transaction_begun(session);
                }
            }
            QueryMsg::RolledBack(result) => {
                let Some(r) = self.tabs[ti].running.as_mut() else {
                    return;
                };
                let why = r.apply_error.take().unwrap_or_default();
                let session = r.session;
                self.status = Some(Outcome::Error(match result {
                    Ok(()) => {
                        self.transactions.entry(session).or_default().open = false;
                        format!(
                            "Not applied, nothing was changed: {why}. The edits are kept: \
                             correct them and apply again"
                        )
                    }
                    Err(e) => format!("Not applied: {why}. ROLLBACK failed too: {e}"),
                }));
            }
            QueryMsg::Finished => {
                if let Some(t) = &mut self.program_status {
                    t.finished(self.tabs[ti].id, Instant::now());
                }
                if let Some(r) = self.tabs[ti].running.take()
                    && r.schema_changed
                {
                    for request in self.catalog.refresh_session(r.session) {
                        self.spawn_load(request);
                    }
                }
                self.after_browse_run(ti);
            }
        }
    }

    // ----- terminal events ----------------------------------------------------

    pub(crate) fn on_event(&mut self, event: Event) {
        // A key or a click: a result reported to the terminal is seen.
        // Not the pointer passing over the pane, nor a resize.
        if let Some(t) = &mut self.program_status
            && match &event {
                Event::Key(k) => k.kind != KeyEventKind::Release,
                Event::Mouse(m) => !matches!(m.kind, MouseEventKind::Moved),
                Event::Paste(_) => true,
                _ => false,
            }
        {
            t.input();
        }
        self.handle_event(event);
        self.dashboard_if_needed();
        // Reaching the end of a browsed table loads more of it.
        if self.focus == Focus::Results && self.form.is_none() {
            self.maybe_load_more();
        }
    }

    fn handle_event(&mut self, event: Event) {
        match event {
            // Windows reports both press and release; act on press only.
            Event::Key(key) if key.kind != KeyEventKind::Release => {
                // Windows reports AltGr as Ctrl+Alt (`keys::altgr`).
                let key = if cfg!(windows) {
                    crate::keys::altgr(key)
                } else {
                    key
                };
                // Which keys the terminal really sends (`--log debug`), to
                // debug shortcuts. Plain characters aren't logged: they may
                // be passwords or data.
                let plain = matches!(key.code, KeyCode::Char(_))
                    && (key.modifiers - KeyModifiers::SHIFT).is_empty();
                if !plain {
                    tracing::debug!(code = ?key.code, modifiers = ?key.modifiers, inserting = self.is_inserting(), "key");
                }
                self.on_key(key);
            }
            Event::Paste(text) if self.form.is_some() => {
                if let Some(form) = &mut self.form {
                    form.paste(&text);
                }
            }
            Event::Paste(text) if self.overlay.as_ref().is_some_and(Overlay::takes_text) => {
                // One-line boxes: line breaks become spaces, and each
                // character goes through the box's own key handling.
                let line: String = text
                    .replace("\r\n", " ")
                    .chars()
                    .map(|c| if c.is_control() { ' ' } else { c })
                    .collect();
                for c in line.chars() {
                    self.on_event(Event::Key(KeyEvent::new(
                        KeyCode::Char(c),
                        KeyModifiers::NONE,
                    )));
                }
            }
            Event::Paste(text) if self.focus == Focus::Editor && self.overlay.is_none() => {
                // Some terminals send bare `\r` line breaks.
                let text = text.replace("\r\n", "\n").replace('\r', "\n");
                self.tabs[self.tab].editor.insert(&text);
            }
            Event::Mouse(mouse) => self.on_mouse(mouse),
            _ => {}
        }
    }

    fn on_mouse(&mut self, mouse: crossterm::event::MouseEvent) {
        let pos = ratatui::layout::Position::new(mouse.column, mouse.row);
        if let Some(form) = &mut self.form {
            if let MouseEventKind::Down(_) = mouse.kind {
                match form.on_click(mouse.column, mouse.row) {
                    FormAction::Save => self.save_form(),
                    FormAction::Test => self.test_form(),
                    FormAction::Cancel => self.close_form(),
                    FormAction::None => {}
                }
            }
            return;
        }
        // The wheel in a popup moves through it, as the arrows would (lists
        // move their selection, the cell viewer scrolls).
        if self.overlay.is_some()
            && let MouseEventKind::ScrollDown | MouseEventKind::ScrollUp = mouse.kind
        {
            let code = if mouse.kind == MouseEventKind::ScrollDown {
                KeyCode::Down
            } else {
                KeyCode::Up
            };
            for _ in 0..WHEEL_STEP {
                self.on_overlay_key(KeyEvent::new(code, KeyModifiers::NONE));
            }
            return;
        }
        // The tab bar: the wheel moves between tabs, and the markers for
        // hidden tabs select the nearest one on their side.
        // The pages of a run: the wheel moves between them.
        if self.overlay.is_none() && self.areas.result_pages.contains(pos) {
            match mouse.kind {
                MouseEventKind::ScrollDown | MouseEventKind::ScrollRight => {
                    self.tabs[self.tab].switch_result(1);
                    return;
                }
                MouseEventKind::ScrollUp | MouseEventKind::ScrollLeft => {
                    self.tabs[self.tab].switch_result(-1);
                    return;
                }
                _ => {}
            }
        }
        if self.overlay.is_none() && self.areas.tab_bar.contains(pos) {
            match mouse.kind {
                MouseEventKind::ScrollDown | MouseEventKind::ScrollRight => {
                    return self.next_tab();
                }
                MouseEventKind::ScrollUp | MouseEventKind::ScrollLeft => {
                    return self.prev_tab();
                }
                MouseEventKind::Down(_) => {
                    if let Some(&(_, i)) =
                        self.areas.tab_arrows.iter().find(|(r, _)| r.contains(pos))
                    {
                        return self.select_tab(i);
                    }
                }
                _ => {}
            }
        }
        // Resizing: drag the editor's left border (catalog width) or the
        // editor/results border (split).
        match mouse.kind {
            MouseEventKind::Down(_) if self.overlay.is_none() && self.form.is_none() => {
                let center_x = self.areas.editor.x;
                let on_vertical = self.show_catalog
                    && mouse.column == center_x
                    && mouse.row >= self.areas.editor.y
                    && mouse.row < self.areas.results.bottom();
                let on_horizontal = (mouse.row + 1 == self.areas.editor.bottom()
                    || mouse.row == self.areas.results.y)
                    && mouse.column > center_x
                    && mouse.column < self.areas.editor.right().saturating_sub(1);
                if on_vertical {
                    self.dragging = Some(Split::Catalog);
                    return;
                }
                if on_horizontal && mouse.row + 1 == self.areas.editor.bottom() {
                    self.dragging = Some(Split::Editor);
                    return;
                }
            }
            MouseEventKind::Drag(_) if self.dragging.is_some() => {
                match self.dragging {
                    Some(Split::Catalog) => {
                        self.layout.catalog_width =
                            mouse.column.saturating_sub(self.areas.catalog.x);
                    }
                    Some(Split::Editor) => {
                        let top = self.areas.editor.y;
                        let total = self.areas.results.bottom().saturating_sub(top).max(1);
                        let rows = mouse.row.saturating_sub(top) + 1;
                        self.layout.editor_percent =
                            (u32::from(rows) * 100 / u32::from(total)) as u16;
                    }
                    None => {}
                }
                self.layout = self.layout.clamp();
                return;
            }
            MouseEventKind::Drag(crossterm::event::MouseButton::Left)
                if self.editor_anchor.is_some() =>
            {
                let inner = self.areas.editor_inner;
                // Dragging past the top or bottom edge still selects.
                let y = mouse
                    .row
                    .clamp(inner.y, inner.bottom().saturating_sub(1).max(inner.y));
                let editor = &mut self.tabs[self.tab].editor;
                if let (Some((ar, ac)), Some((r, c))) = (
                    self.editor_anchor,
                    editor.position_at(inner, mouse.column, y),
                ) {
                    if !editor.has_selection() && (r, c) != (ar, ac) {
                        editor.jump_to(ar, ac);
                        editor.start_selection();
                    }
                    editor.jump_to(r, c);
                }
                return;
            }
            MouseEventKind::Up(_) if self.editor_anchor.is_some() => {
                self.editor_anchor = None;
                return;
            }
            MouseEventKind::Drag(crossterm::event::MouseButton::Left) if self.selecting => {
                self.tabs[self.tab]
                    .results_mut()
                    .drag_to(mouse.column, mouse.row);
                return;
            }
            MouseEventKind::Up(_) if self.selecting => {
                self.selecting = false;
                return;
            }
            MouseEventKind::Up(_) if self.dragging.is_some() => {
                self.dragging = None;
                self.save_layout();
                return;
            }
            _ => {}
        }
        if let MouseEventKind::Down(_) = mouse.kind {
            // A click outside the top overlay closes it as Esc would; with
            // nothing left open, the click then reaches what's underneath.
            if self.overlay.is_some()
                && let Some(rect) = self.areas.overlay
                && !rect.contains(pos)
            {
                self.close_overlay_by_click();
                if self.overlay.is_some() {
                    return;
                }
                self.areas.overlay = None;
            }
            // `?` menu rows, then buttons/hints (only without an overlay).
            if let Some(Overlay::Keys { filter, .. }) = &self.overlay {
                let filter = filter.clone();
                if let Some(&(_, i)) = self.areas.menu_rows.iter().find(|(r, _)| r.contains(pos)) {
                    let pick = self.keys_entries(&filter).get(i).map(|e| e.action);
                    self.dismiss_overlays();
                    if let Some(action) = pick {
                        self.perform(action);
                    }
                } else {
                    self.close_overlay();
                }
                return;
            }
            if self.overlay.is_none()
                && self.form.is_none()
                && let Some(&(rect, target, total)) =
                    self.areas.scrollbars.iter().find(|(r, ..)| r.contains(pos))
            {
                self.scroll_to(rect, target, total, mouse.column, mouse.row);
                return;
            }
            // Other overlays: their rows and buttons; clicks elsewhere are
            // ignored rather than reaching the panes underneath.
            if let (Some(rect), Some(Overlay::Cell { tree: Some(_), .. })) =
                (self.areas.json_tree, &self.overlay)
                && rect.contains(pos)
            {
                // A click selects a row of the JSON tree; a double-click
                // folds or unfolds it.
                let double = self.is_double_click(mouse.column, mouse.row);
                if let Some(Overlay::Cell { tree: Some(t), .. }) = &mut self.overlay {
                    t.click(rect, mouse.row);
                    if double {
                        t.on_key(KeyCode::Enter);
                    }
                }
                return;
            }
            if self.overlay.is_some() {
                let row = self.areas.menu_rows.iter().find(|(r, _)| r.contains(pos));
                if let (Some(&(_, i)), Some(Overlay::RowActions { .. })) = (row, &self.overlay) {
                    self.close_overlay();
                    self.pick_row_action(i);
                } else if let (Some(&(_, i)), Some(Overlay::Maintenance { .. })) =
                    (row, &self.overlay)
                {
                    self.pick_maintenance(i);
                } else if let (Some(&(_, i)), Some(Overlay::CatalogMenu { .. })) =
                    (row, &self.overlay)
                {
                    let pick = self.catalog_menu_actions().get(i).copied();
                    self.close_overlay();
                    if let Some(action) = pick {
                        self.run_catalog_action(action);
                    }
                } else if let (Some(&(_, i)), Some(Overlay::Command { .. })) = (row, &self.overlay)
                {
                    self.click_palette(i);
                } else if let (Some(&(_, i)), Some(Overlay::DiagramFind { .. })) =
                    (row, &self.overlay)
                {
                    self.click_diagram_find(i);
                } else if let (Some(&(_, i)), Some(Overlay::DiagramChoose { .. })) =
                    (row, &self.overlay)
                {
                    self.click_diagram_choose(i);
                } else if let (Some(&(_, i)), Some(Overlay::TabList { .. })) = (row, &self.overlay)
                {
                    self.click_tab_list(i);
                } else if let (Some(&(_, i)), Some(Overlay::ChartPick { .. })) =
                    (row, &self.overlay)
                {
                    self.click_chart_pick(i);
                } else if let (Some(&(_, i)), Some(Overlay::Export { path, format })) =
                    (row, &mut self.overlay)
                {
                    // A format: picked, and the extension follows.
                    if let Some(f) = crate::export::Format::ALL.get(i) {
                        *format = *f;
                        *path = crate::export::with_format_ext(path, *f);
                    }
                } else if let (Some(&(_, i)), Some(Overlay::Connections { selected, .. })) =
                    (row, &mut self.overlay)
                {
                    // Click selects (so Edit/Delete apply to it); double-click opens.
                    *selected = i;
                    if self.is_double_click(mouse.column, mouse.row) {
                        self.open_connection_row(Some(i));
                    }
                } else if let Some(&(_, action)) =
                    self.areas.clickable.iter().find(|(r, _)| r.contains(pos))
                {
                    self.perform(action);
                }
                return;
            }
            if let MouseEventKind::Down(crossterm::event::MouseButton::Middle) = mouse.kind
                && self.overlay.is_none()
                && let Some(&(_, crate::actions::Action::SelectTab(i))) =
                    self.areas.clickable.iter().find(|(r, _)| r.contains(pos))
            {
                // Middle-click closes a tab, as in browsers.
                self.request_close_tab(i);
                return;
            }
            if self.overlay.is_none()
                && self.form.is_none()
                && let Some(&(_, action)) =
                    self.areas.clickable.iter().find(|(r, _)| r.contains(pos))
            {
                if let crate::actions::Action::SelectTab(i) = action
                    && self.is_double_click(mouse.column, mouse.row)
                {
                    self.select_tab(i);
                    self.rename_tab(i);
                    return;
                }
                self.perform(action);
                return;
            }
        }
        let hit = if self.areas.editor.contains(pos) {
            Some(Focus::Editor)
        } else if self.areas.results.contains(pos) {
            Some(Focus::Results)
        } else if self.show_catalog && self.areas.catalog.contains(pos) {
            Some(Focus::Catalog)
        } else {
            None
        };
        match mouse.kind {
            MouseEventKind::Down(_) => {
                if let Some(f) = hit {
                    self.set_focus(f);
                }
                // A results view (a message…) takes its clicks.
                if hit == Some(Focus::Results) && self.tabs[self.tab].pane().is_some() {
                    let double = self.is_double_click(mouse.column, mouse.row);
                    let area = self.areas.results;
                    let handled = self.tabs[self.tab]
                        .pane()
                        .map(|v| v.on_click(area, mouse.column, mouse.row, double));
                    match handled {
                        Some(crate::view::Handled::Do(action)) => return self.perform(action),
                        Some(crate::view::Handled::Yes) => return,
                        _ => {}
                    }
                }
                // A left click in the editor moves the cursor there (and a
                // drag from it selects).
                if hit == Some(Focus::Editor)
                    && matches!(
                        mouse.kind,
                        MouseEventKind::Down(crossterm::event::MouseButton::Left)
                    )
                {
                    let editor = &mut self.tabs[self.tab].editor;
                    if let Some((r, c)) =
                        editor.position_at(self.areas.editor_inner, mouse.column, mouse.row)
                    {
                        editor.cancel_selection();
                        editor.jump_to(r, c);
                        self.completion = None;
                        self.editor_anchor = Some((r, c));
                    }
                }
                self.selecting = hit == Some(Focus::Results)
                    && matches!(
                        mouse.kind,
                        MouseEventKind::Down(crossterm::event::MouseButton::Left)
                    );
                if hit == Some(Focus::Results)
                    && let Some(target) = self.tabs[self.tab]
                        .results_mut()
                        .click(mouse.column, mouse.row)
                {
                    match target {
                        // A click on a column's name sorts by it.
                        crate::ui::results::Hit::Header(col) => {
                            self.sort_results(Some(col));
                        }
                        crate::ui::results::Hit::Cell(..)
                            if self.is_double_click(mouse.column, mouse.row) =>
                        {
                            self.view_cell();
                        }
                        crate::ui::results::Hit::Cell(..) => {}
                    }
                }
                // A right-click on a dashboard's row: its actions, as in the catalog.
                if hit == Some(Focus::Results)
                    && matches!(
                        mouse.kind,
                        MouseEventKind::Down(crossterm::event::MouseButton::Right)
                    )
                    && self.tabs[self.tab]
                        .dashboard
                        .as_deref()
                        .is_some_and(|d| d.grid().is_some())
                {
                    self.selecting = false;
                    self.open_row_actions();
                    return;
                }
                let clicked = if hit == Some(Focus::Catalog) {
                    self.catalog.click(mouse.column, mouse.row)
                } else {
                    None
                };
                if let Some(clicked) = clicked {
                    if let Some(sel) = self.catalog.selection() {
                        self.active = Some(sel.session);
                    }
                    if let MouseEventKind::Down(crossterm::event::MouseButton::Right) = mouse.kind {
                        self.open_catalog_menu();
                        return;
                    }
                    // A click on the arrow toggles any node, tables (their
                    // columns) included.
                    if clicked == crate::ui::catalog::CatalogClick::Arrow {
                        if let Some(request) = self.catalog.toggle() {
                            self.spawn_load(request);
                        }
                        return;
                    }
                    // Double-click: open relations in a tab, toggle others.
                    if self.is_double_click(mouse.column, mouse.row) {
                        if self.open_other_database() || self.open_app_row() {
                            return;
                        }
                        let relation = self
                            .catalog
                            .selection()
                            .and_then(|s| s.kind)
                            .is_some_and(ObjectKind::is_relation);
                        if relation {
                            self.open_selected_in_tab();
                        } else if let Some(request) = self.catalog.toggle() {
                            self.spawn_load(request);
                        }
                    }
                }
            }
            // A results view (a message, a diagram…) scrolls itself, both
            // ways (Shift or a sideways wheel: across).
            MouseEventKind::ScrollDown
            | MouseEventKind::ScrollUp
            | MouseEventKind::ScrollLeft
            | MouseEventKind::ScrollRight
                if hit == Some(Focus::Results) && self.tabs[self.tab].pane().is_some() =>
            {
                let shift = mouse.modifiers.contains(KeyModifiers::SHIFT);
                let step = WHEEL_STEP as isize;
                let (dx, dy) = match mouse.kind {
                    MouseEventKind::ScrollDown if shift => (step * 2, 0),
                    MouseEventKind::ScrollUp if shift => (-step * 2, 0),
                    MouseEventKind::ScrollDown => (0, step),
                    MouseEventKind::ScrollUp => (0, -step),
                    MouseEventKind::ScrollRight => (step * 2, 0),
                    _ => (-step * 2, 0),
                };
                if let Some(view) = self.tabs[self.tab].pane() {
                    view.scroll_by(dx, dy);
                }
            }
            MouseEventKind::ScrollDown
                if hit == Some(Focus::Results) && mouse.modifiers.contains(KeyModifiers::SHIFT) =>
            {
                self.tabs[self.tab].results_mut().move_by(0, 1);
            }
            MouseEventKind::ScrollUp
                if hit == Some(Focus::Results) && mouse.modifiers.contains(KeyModifiers::SHIFT) =>
            {
                self.tabs[self.tab].results_mut().move_by(0, -1);
            }
            MouseEventKind::ScrollRight if hit == Some(Focus::Results) => {
                self.tabs[self.tab].results_mut().move_by(0, 1);
            }
            MouseEventKind::ScrollLeft if hit == Some(Focus::Results) => {
                self.tabs[self.tab].results_mut().move_by(0, -1);
            }
            MouseEventKind::ScrollDown if hit == Some(Focus::Catalog) => {
                self.catalog.move_by(WHEEL_STEP as isize);
            }
            MouseEventKind::ScrollUp if hit == Some(Focus::Catalog) => {
                self.catalog.move_by(-(WHEEL_STEP as isize));
            }
            MouseEventKind::ScrollDown if hit == Some(Focus::Results) => self.tabs[self.tab]
                .results_mut()
                .move_by(WHEEL_STEP as isize, 0),
            MouseEventKind::ScrollUp if hit == Some(Focus::Results) => self.tabs[self.tab]
                .results_mut()
                .move_by(-(WHEEL_STEP as isize), 0),
            // The editor's view scrolls (the cursor follows when it must).
            MouseEventKind::ScrollDown if hit == Some(Focus::Editor) => {
                self.tabs[self.tab].editor.scroll(WHEEL_STEP as i16);
            }
            MouseEventKind::ScrollUp if hit == Some(Focus::Editor) => {
                self.tabs[self.tab].editor.scroll(-(WHEEL_STEP as i16));
            }
            _ => {}
        }
    }

    /// What keys mean where they arrive now, for the movement keys of
    /// `[keys]`: the open form or overlay decides, else the editor typing,
    /// else a pane in NORMAL mode.
    pub(crate) fn key_context(&self) -> crate::keymap::KeyContext {
        use crate::keymap::KeyContext;
        if let Some(form) = &self.form {
            // The fields take text; an open dropdown is a list.
            return if form.choosing() {
                KeyContext::Commands
            } else {
                KeyContext::Literal
            };
        }
        if let Some(overlay) = &self.overlay {
            return overlay.key_context();
        }
        if self.is_inserting() {
            KeyContext::Typing
        } else {
            KeyContext::Commands
        }
    }

    /// Every key event enters here (from the terminal, and from tests).
    /// A key the user bound to a movement first becomes the built-in key
    /// it stands for, so all the code below sees `j` (or `↓` while typing)
    /// and counts, operators and lists work with it unchanged.
    pub(crate) fn on_key(&mut self, key: KeyEvent) {
        let context = self.key_context();
        // The user's action keys act only with no form or overlay open.
        let actions_in = (self.form.is_none() && self.overlay.is_none()).then_some(self.focus);
        match self.keymap.translate(&key, context, actions_in) {
            Some(moved) => self.on_key_as(moved, true),
            None => self.on_key_as(key, false),
        }
    }

    /// [`App::on_key`] after the translation; `moved`: `key` stands for a
    /// key the user bound to a movement, which skips their action keys.
    fn on_key_as(&mut self, key: KeyEvent, moved: bool) {
        let ctrl = crate::keys::cmd(&key);
        let alt = key.modifiers.contains(KeyModifiers::ALT);

        // The connection form and overlays capture everything.
        if let Some(form) = &mut self.form {
            match form.on_key(key) {
                FormAction::Save => self.save_form(),
                FormAction::Test => self.test_form(),
                FormAction::Cancel => self.close_form(),
                FormAction::None => {}
            }
            return;
        }
        if self.overlay.is_some() {
            self.on_overlay_key(key);
            return;
        }
        // Esc stops a `:diff` being read, wherever the keys are.
        if key.code == KeyCode::Esc && self.cancel_schema_diff() {
            return;
        }

        // Ctrl+C cancels a running query whatever it is bound to.
        if key.code == KeyCode::Char('c')
            && key.modifiers.contains(KeyModifiers::CONTROL)
            && self.tabs[self.tab].running.is_some()
        {
            self.cancel_key = Some(Instant::now());
            return self.cancel();
        }
        // Otherwise it copies where there is something to copy, or asks
        // to quit.
        if is_ctrl_c(&key) {
            return self.on_ctrl_c(&key);
        }

        // Enter on a browsed table restored at start loads its rows.
        if self.focus == Focus::Results
            && !self.is_inserting()
            && key.code == KeyCode::Enter
            && key.modifiers.is_empty()
            && matches!(
                self.tabs[self.tab].pending_view,
                Some(crate::view::SavedView::Browse { .. })
            )
        {
            return self.reload_browse();
        }

        // A dashboard's chart: its refresh and repeat before the chart's keys.
        if self.focus == Focus::Results
            && !self.is_inserting()
            && self.tabs[self.tab].chart_shown()
            && self.dashboard_grid_key(&key)
        {
            return;
        }
        // A results view (a message, a diagram…) takes its keys first.
        if self.focus == Focus::Results
            && !self.is_inserting()
            && let Some(view) = self.tabs[self.tab].pane()
        {
            match view.on_key(&key) {
                crate::view::Handled::Yes => return,
                crate::view::Handled::Do(action) => return self.perform(action),
                // `J`/`K` move between pages from the error page too.
                crate::view::Handled::No
                    if key.modifiers.difference(KeyModifiers::SHIFT).is_empty()
                        && matches!(key.code, KeyCode::Char('J' | 'K')) =>
                {
                    let delta = if key.code == KeyCode::Char('K') {
                        1
                    } else {
                        -1
                    };
                    self.tabs[self.tab].switch_result(delta);
                    return;
                }
                crate::view::Handled::No => {}
            }
        }

        // The user's own bindings come first, then the preset's. A key
        // that stands for a movement is the built-in key, not a binding.
        if !moved && let Some(action) = self.keymap.lookup(&key, self.focus, self.is_inserting()) {
            self.perform(action);
            return;
        }

        // Keys that work in every mode.
        match key.code {
            KeyCode::Char('q') if ctrl => {
                self.should_quit = true;
                return;
            }
            // Ctrl+Z suspends to the shell (`fg` comes back) when not typing;
            // while typing it undoes.
            KeyCode::Char('z') if ctrl && !self.is_inserting() && cfg!(unix) => {
                self.suspend = true;
                return;
            }
            // Shell editing keys (Ctrl+W/U/A/E/K/B/F/T/J…) are never taken
            // over: they edit text as in the shell. App shortcuts use ⌘
            // where the terminal passes it through, and keys a shell
            // doesn't use for editing (Ctrl+S, Ctrl+O) everywhere; every
            // action also has a NORMAL-mode key. Ctrl+Enter is only told
            // apart from Enter in kitty-protocol terminals; Alt+Enter
            // (Option as Meta on macOS) and F5 work in the rest.
            KeyCode::Enter if ctrl || alt => return self.run_selection(),
            KeyCode::Char('b') if crate::keys::super_key(&key) => return self.toggle_catalog(),
            KeyCode::Char('t') if crate::keys::super_key(&key) => {
                self.new_tab(None);
                return;
            }
            KeyCode::Char('w') if crate::keys::super_key(&key) => {
                return self.request_close_tab(self.tab);
            }
            KeyCode::Char(c @ '1'..='9') if key.modifiers.contains(KeyModifiers::SUPER) => {
                return self.select_tab(c as usize - '1' as usize);
            }
            KeyCode::BackTab
                if self.is_inserting() && self.tabs[self.tab].editor.has_selection() =>
            {
                return self.tabs[self.tab].editor.indent_lines(true);
            }
            // Shift+Tab goes back a pane in every mode (Tab, while typing,
            // indents).
            KeyCode::BackTab => return self.cycle_focus_back(),
            // The command palette, from any pane when not typing.
            KeyCode::Char(':') if !self.is_inserting() && key.modifiers.is_empty() => {
                return self.open_palette();
            }
            KeyCode::Char('/' | '_' | '7')
                if ctrl && self.focus == Focus::Editor && self.overlay.is_none() =>
            {
                // Ctrl+/ arrives as Ctrl+/, Ctrl+_ or Ctrl+7 depending on
                // the terminal.
                return self.tabs[self.tab].editor.toggle_comment();
            }
            KeyCode::Char('f') if crate::keys::super_key(&key) && self.focus == Focus::Editor => {
                return self.open_find();
            }
            KeyCode::Char('s') if ctrl => {
                return self.perform(crate::actions::Action::SaveFile);
            }
            KeyCode::Char('o') if ctrl => {
                return self.perform(crate::actions::Action::OpenFile);
            }
            // Function keys stay as aliases; nothing requires them.
            KeyCode::F(1) => return self.open_keys(),
            KeyCode::F(2) => return self.set_focus(Focus::Catalog),
            KeyCode::F(3) => return self.set_focus(Focus::Editor),
            KeyCode::F(4) => return self.set_focus(Focus::Results),
            KeyCode::F(5) => return self.run_selection(),
            KeyCode::F(6) => return self.run_all(),
            KeyCode::F(8) => return self.open_history(),
            KeyCode::F(10) => return self.open_dashboard(),
            KeyCode::Char(c @ '1'..='3') if alt => return self.focus_number(c),
            _ => {}
        }

        // INSERT mode: the editor gets the keys; Esc returns to NORMAL.
        if self.is_inserting() {
            if self.completion.is_some() && self.keymap.accepts_completion(&key) {
                return self.accept_completion();
            }
            if let Some(c) = &mut self.completion {
                match key.code {
                    KeyCode::Esc => {
                        self.completion = None;
                        return;
                    }
                    KeyCode::Up => return c.move_by(-1),
                    KeyCode::Down => return c.move_by(1),
                    KeyCode::Char('p') if ctrl => return c.move_by(-1),
                    KeyCode::Char('n') if ctrl => return c.move_by(1),
                    _ => {}
                }
            }
            if self.keymap.modeless() && self.modeless_edit(&key) {
                self.completion = None;
            } else if key.code == KeyCode::Esc {
                self.insert = false;
            } else if key.code == KeyCode::Tab && self.tabs[self.tab].editor.has_selection() {
                self.tabs[self.tab].editor.indent_lines(false);
            } else {
                // A tab belongs to the connection it was first written for.
                if self.tabs[self.tab].session.is_none() {
                    self.tabs[self.tab].session = self.active;
                }
                let editor = &mut self.tabs[self.tab].editor;
                if !editor.edit_if(|t| {
                    crate::keys::mac_edit(t, &key) || crate::keys::readline_edit(t, &key)
                }) {
                    editor.input(key);
                }
                let typed = matches!(key.code, KeyCode::Char(_) | KeyCode::Backspace) && !ctrl;
                if typed {
                    self.update_completion();
                } else {
                    self.completion = None;
                }
            }
            return;
        }

        // A single-letter command is the letter alone (Shift is part of an
        // upper-case letter): with Ctrl, Alt or ⌘ held, only the chords a
        // pane names act, and a chord nothing binds does nothing.
        if key_is_chord(&key) && !self.pane_takes_chord(&key) {
            return;
        }

        // NORMAL mode: pane keys first, then global single-key commands
        // so a pane can reuse a letter for something local.
        let handled = match self.focus {
            Focus::Editor => self.on_editor_normal_key(key),
            Focus::Results => self.on_results_key(key),
            Focus::Catalog => self.on_catalog_key(key),
        };
        if handled {
            return;
        }
        match key.code {
            KeyCode::Char(c @ '1'..='3') => self.focus_number(c),
            KeyCode::Tab => self.cycle_focus(),
            KeyCode::Char('?') => self.open_keys(),
            KeyCode::Char('q') => {
                self.push_overlay(Overlay::Confirm {
                    message: self.quit_message(),
                    action: ConfirmAction::Quit,
                });
            }
            KeyCode::Char('H') => self.open_history(),
            KeyCode::Char('L') => self.open_saved(),
            KeyCode::Char('M') => self.toggle_transaction_mode(),
            KeyCode::Char('B') => self.toggle_catalog(),
            KeyCode::Char('z') => self.toggle_zoom(),
            KeyCode::Char('<') => self.resize(-2, 0),
            KeyCode::Char('>') => self.resize(2, 0),
            KeyCode::Char('+' | '=') => self.resize(0, 5),
            KeyCode::Char('-' | '_') => self.resize(0, -5),
            KeyCode::Char('t') => {
                self.new_tab(None);
            }
            // `W`, not `w`: the editor's NORMAL mode uses `w` for "next word".
            KeyCode::Char('W') => self.request_close_tab(self.tab),
            KeyCode::Char('U') => self.reopen_tab(),
            KeyCode::Char('T') => self.rename_tab(self.tab),
            KeyCode::Char(']') => self.next_tab(),
            KeyCode::Char('\'') => self.open_tab_list(),
            KeyCode::Char('[') => self.prev_tab(),
            KeyCode::Char('c') => self.open_connections(),
            KeyCode::Char('n') => self.open_new_form(),
            KeyCode::Esc if self.tabs[self.tab].running.is_some() => self.cancel(),
            // Nothing else to dismiss: Esc leaves the zoom.
            KeyCode::Esc if self.zoomed => self.zoomed = false,
            _ => {}
        }
    }

    /// `Ctrl+C` with nothing running: what the user bound it to; else the
    /// preset's copy key when there is something to copy; else the text
    /// selected in the editor is copied; else the quit question `q` asks,
    /// which a second `Ctrl+C` answers yes. Asked rather than done: the
    /// same key cancels a statement, and one that ends a moment before the
    /// key arrives must not take the program with it.
    fn on_ctrl_c(&mut self, key: &KeyEvent) {
        match self
            .keymap
            .lookup_bound(key, self.focus, self.is_inserting())
        {
            Some((action, false)) => return self.perform(action),
            Some((action, true)) if self.has_something_for(action) => {
                return self.perform(action);
            }
            _ => {}
        }
        if self.focus == Focus::Editor && self.tabs[self.tab].editor.has_selection() {
            let t = self.tabs[self.tab].editor.textarea_mut();
            t.copy();
            let text = t.yank_text();
            self.copy(&text, "selection");
            return;
        }
        // Pressed again just after it cancelled a statement, it is still
        // the cancelling: nothing is asked until the key has rested.
        if self
            .cancel_key
            .is_some_and(|at| at.elapsed() < CANCEL_SETTLES)
        {
            self.cancel_key = Some(Instant::now());
            return;
        }
        self.completion = None;
        self.push_overlay(Overlay::Confirm {
            message: self.quit_message(),
            action: ConfirmAction::Quit,
        });
    }

    /// Whether a copy action has something to copy where it is pressed.
    fn has_something_for(&mut self, action: crate::actions::Action) -> bool {
        use crate::actions::Action;
        match action {
            Action::CopyCell => {
                self.focus == Focus::Results && self.tabs[self.tab].pane().is_none() && {
                    let r = self.tabs[self.tab].results();
                    r.selection().is_some() || r.selected_value().is_some()
                }
            }
            Action::CopyName => {
                self.focus == Focus::Catalog
                    && self
                        .catalog
                        .selection()
                        .is_some_and(|s| self.sessions.get(s.session).is_some())
            }
            _ => true,
        }
    }

    /// The chords the focused pane reads in NORMAL mode: `Ctrl+D` / `Ctrl+U`
    /// (or with ⌘) page in the catalog and the results.
    fn pane_takes_chord(&self, key: &KeyEvent) -> bool {
        matches!(self.focus, Focus::Catalog | Focus::Results)
            && crate::keys::cmd(key)
            && !key.modifiers.contains(KeyModifiers::ALT)
            && matches!(key.code, KeyCode::Char('d' | 'u'))
    }

    /// Jumps to the position of a click on a scrollbar track.
    fn scroll_to(&mut self, rect: Rect, target: ScrollTarget, total: usize, x: u16, y: u16) {
        let fraction = match target {
            ScrollTarget::ResultsCols | ScrollTarget::View(crate::view::Axis::Cols) => {
                f64::from(x - rect.x) / f64::from(rect.width.saturating_sub(1).max(1))
            }
            _ => f64::from(y - rect.y) / f64::from(rect.height.saturating_sub(1).max(1)),
        };
        let index = ((total.saturating_sub(1)) as f64 * fraction).round() as usize;
        match target {
            ScrollTarget::ResultsRows => self.tabs[self.tab].results_mut().jump_row(index),
            ScrollTarget::ResultsCols => self.tabs[self.tab].results_mut().jump_position(index),
            ScrollTarget::Catalog => self.catalog.jump(index),
            ScrollTarget::View(axis) => {
                if let Some(view) = self.tabs[self.tab].pane() {
                    view.jump(axis, index);
                }
            }
            ScrollTarget::Editor => {
                self.tabs[self.tab].editor.jump_to(index, 0);
            }
        }
    }

    /// Changes pane sizes by a delta and remembers them.
    fn resize(&mut self, catalog: i16, editor: i16) {
        self.layout.catalog_width = self.layout.catalog_width.saturating_add_signed(catalog);
        self.layout.editor_percent = self.layout.editor_percent.saturating_add_signed(editor);
        self.layout = self.layout.clamp();
        self.save_layout();
    }

    /// Restores pane sizes from `state.db`.
    pub(crate) fn load_layout(&mut self) {
        let Some(db) = &self.state else {
            return;
        };
        let get = |k: &str| db.setting(k).ok().flatten().and_then(|v| v.parse().ok());
        let mut layout = self.layout;
        if let Some(w) = get("layout.catalog_width") {
            layout.catalog_width = w;
        }
        if let Some(p) = get("layout.editor_percent") {
            layout.editor_percent = p;
        }
        self.layout = layout.clamp();
    }

    fn save_layout(&mut self) {
        if let Some(db) = &self.state {
            let res = db
                .set_setting(
                    "layout.catalog_width",
                    &self.layout.catalog_width.to_string(),
                )
                .and_then(|()| {
                    db.set_setting(
                        "layout.editor_percent",
                        &self.layout.editor_percent.to_string(),
                    )
                });
            if let Err(e) = res {
                self.status = Some(Outcome::Error(format!("Could not save layout: {e}")));
            }
        }
    }

    /// Records a click and reports whether it completes a double-click
    /// (same cell within 400 ms). crossterm has no double-click event.
    fn is_double_click(&mut self, x: u16, y: u16) -> bool {
        let now = Instant::now();
        let double = self.last_click.is_some_and(|(t, lx, ly)| {
            now.duration_since(t) < Duration::from_millis(400) && (lx, ly) == (x, y)
        });
        self.last_click = if double { None } else { Some((now, x, y)) };
        double
    }

    /// Opens the rename box for tab `index`.
    pub(crate) fn rename_tab(&mut self, index: usize) {
        if let Some(t) = self.tabs.get(index) {
            self.overlay = Some(Overlay::RenameTab {
                tab: t.id,
                text: t.name.clone(),
            });
        }
    }

    /// Recomputes autocomplete suggestions for the cursor position.
    fn update_completion(&mut self) {
        self.completion = None;
        let tab = &self.tabs[self.tab];
        let session = tab.session.or(self.active);
        let dialect = session
            .and_then(|s| self.sessions.get(s))
            .map_or(tablecli_core::Dialect::Ansi, |s| s.adapter.info().dialect);
        let text = tab.editor.text();
        let offset = tab.editor.cursor_offset();
        // A dialect with words of its own (MongoDB) says what goes here.
        if let Some(completer) = dialect.completer() {
            self.complete_by_dialect(completer, session, &text[..offset]);
            return;
        }
        let Some(ctx) = crate::ui::complete::context(&text, offset, dialect) else {
            return;
        };
        // Without a qualifier, wait for two characters to avoid noise.
        if ctx.qualifier.is_none() && ctx.prefix.chars().count() < 2 {
            return;
        }
        let derived = crate::ui::complete::derived_tables(&text, dialect);
        let mut names = session.map(|s| self.catalog.names(s)).unwrap_or_default();
        crate::ui::complete::add_derived(&mut names, &derived);
        let refs = crate::ui::complete::tables_in(&text, dialect, |n| {
            names
                .iter()
                .any(|(k, name, _)| k.is_relation() && name.eq_ignore_ascii_case(n))
        });
        // Load columns of the tables in the statement (and of `x.` targets).
        let mut wanted: Vec<String> = refs.iter().map(|r| r.table.clone()).collect();
        if let Some(q) = &ctx.qualifier {
            wanted.push(
                refs.iter()
                    .find(|r| {
                        r.alias
                            .as_deref()
                            .is_some_and(|a| a.eq_ignore_ascii_case(q))
                    })
                    .map_or_else(|| q.clone(), |r| r.table.clone()),
            );
        }
        let mut items = crate::ui::complete::suggest(&ctx, &names, dialect, &refs);
        crate::ui::complete::mark_derived(&mut items, &derived);
        drop(names);
        // A `SELECT *` CTE needs its source table's columns.
        wanted.extend(derived.iter().filter_map(|d| d.star_from.clone()));
        let requests: Vec<_> = match session {
            Some(s) => wanted
                .iter()
                .filter_map(|t| self.catalog.ensure_children(s, t))
                .collect(),
            None => Vec::new(),
        };
        for request in requests {
            self.spawn_load(request);
        }
        // A table name is expected and none matches: maybe it's in a schema
        // the background prefetch didn't reach (it stops at
        // PREFETCH_BUDGET). Load the rest once, capped; the popup updates
        // when they arrive.
        if ctx.wants_relation
            && !items.iter().any(|c| matches!(c.label, "t" | "v" | "cte"))
            && let Some(s) = session
            && let Some(sess) = self.sessions.get_mut(s)
            && !sess.prefetched_all
        {
            sess.prefetched_all = true;
            for request in self.catalog.prefetch(s, FULL_PREFETCH) {
                self.spawn_load(request);
            }
        }
        if !items.is_empty() {
            self.completion = Some(crate::ui::complete::Completion {
                items,
                selected: 0,
                prefix_chars: ctx.prefix.chars().count(),
            });
        }
    }

    /// Completion where the dialect has a [`tablecli_core::Completer`]: it
    /// reads the text `before` the cursor, the catalog gives the names it
    /// asks for (loading those not loaded yet; the popup updates when they
    /// arrive).
    fn complete_by_dialect(
        &mut self,
        completer: &dyn tablecli_core::Completer,
        session: Option<SessionId>,
        before: &str,
    ) {
        let Some(place) = completer.place(before) else {
            return;
        };
        let (known, requests) = match (session, &place.wanted) {
            (Some(s), Some(wanted)) => self.known_names(s, wanted),
            _ => (Vec::new(), Vec::new()),
        };
        for request in requests {
            self.spawn_load(request);
        }
        let items: Vec<_> = place
            .suggestions(&known)
            .into_iter()
            .map(|s| crate::ui::complete::Candidate {
                text: s.text,
                label: s.label,
            })
            .collect();
        if !items.is_empty() {
            self.completion = Some(crate::ui::complete::Completion {
                items,
                selected: 0,
                prefix_chars: place.prefix.chars().count(),
            });
        }
    }

    /// The catalog's names for `wanted` on session `s`, and the loads
    /// that bring those not loaded yet. A database not named is the one
    /// the session's statements run in.
    fn known_names(
        &mut self,
        s: SessionId,
        wanted: &tablecli_core::Wanted,
    ) -> (Vec<tablecli_core::Known>, Vec<LoadRequest>) {
        use tablecli_core::{Known, ObjectKind, ObjectPath, Wanted};
        let database = |d: &Option<String>| d.clone().or_else(|| self.statement_database(s));
        let known = |list: Vec<(ObjectKind, String)>, kinds: &[ObjectKind]| -> Vec<Known> {
            list.into_iter()
                .filter(|(k, _)| kinds.contains(k))
                .map(|(kind, name)| Known { name, kind })
                .collect()
        };
        let relations = [ObjectKind::Collection, ObjectKind::View];
        match wanted {
            Wanted::Databases => {
                let (list, request) = self.catalog.children_named(s, &ObjectPath::root());
                (
                    known(list, &[ObjectKind::Database]),
                    request.into_iter().collect(),
                )
            }
            Wanted::Collections { database: d } => {
                let Some(db) = database(d) else {
                    return (Vec::new(), Vec::new());
                };
                let path = ObjectPath::root().child(ObjectKind::Database, db);
                let (list, request) = self.catalog.children_named(s, &path);
                (known(list, &relations), request.into_iter().collect())
            }
            Wanted::Fields {
                database: d,
                collection,
            } => {
                let Some(db) = database(d) else {
                    return (Vec::new(), Vec::new());
                };
                let db_path = ObjectPath::root().child(ObjectKind::Database, db);
                let (list, request) = self.catalog.children_named(s, &db_path);
                let Some((kind, _)) = list
                    .into_iter()
                    .find(|(k, n)| relations.contains(k) && n == collection)
                else {
                    return (Vec::new(), request.into_iter().collect());
                };
                let (names, requests) = self
                    .catalog
                    .field_paths(s, &db_path.child(kind, collection.clone()));
                let fields = names
                    .into_iter()
                    .map(|name| Known {
                        name,
                        kind: ObjectKind::Column,
                    })
                    .collect();
                (fields, requests)
            }
        }
    }

    /// Replaces the typed prefix with the selected suggestion.
    fn accept_completion(&mut self) {
        let Some(c) = self.completion.take() else {
            return;
        };
        let Some(candidate) = c.selected().cloned() else {
            return;
        };
        let t = self.tabs[self.tab].editor.textarea_mut();
        for _ in 0..c.prefix_chars {
            t.delete_char();
        }
        t.insert_str(&candidate.text);
    }

    /// Whether keys currently go to the editor as text. In the modeless
    /// preset the editor always types.
    pub(crate) fn is_inserting(&self) -> bool {
        (self.insert || self.keymap.modeless())
            && self.focus == Focus::Editor
            && self.overlay.is_none()
            && self.form.is_none()
    }

    /// Editing keys of the modeless preset (GUI-editor style). Returns
    /// whether the key was handled. Cut also reaches the system clipboard;
    /// `Ctrl+C` (copy) is read before, in [`App::on_ctrl_c`].
    fn modeless_edit(&mut self, key: &KeyEvent) -> bool {
        use ratatui_textarea::CursorMove;
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        // Esc only dismisses (completion is handled before): it cancels a
        // running query, else clears the selection.
        if key.code == KeyCode::Esc && self.tabs[self.tab].running.is_some() {
            self.cancel();
            return true;
        }
        let e = &mut self.tabs[self.tab].editor;
        let mut clip = None;
        match key.code {
            KeyCode::Esc => e.cancel_selection(),
            KeyCode::Char('z') if ctrl && !shift => {
                e.textarea_mut().undo();
            }
            KeyCode::Char('y' | 'Z') if ctrl => {
                e.textarea_mut().redo();
            }
            KeyCode::Char('z') if ctrl => {
                e.textarea_mut().redo();
            }
            KeyCode::Char('a') if ctrl => e.textarea_mut().select_all(),
            KeyCode::Char('x') if ctrl => {
                e.textarea_mut().cut();
                clip = Some("selection");
            }
            // The system clipboard when it can be read (macOS), else what
            // the editor last copied.
            KeyCode::Char('v') if ctrl => match crate::terminal::read_clipboard() {
                Some(text) if !text.is_empty() => {
                    e.textarea_mut().insert_str(text.replace("\r\n", "\n"));
                }
                _ => {
                    e.textarea_mut().paste();
                }
            },
            KeyCode::Insert if shift => {
                e.textarea_mut().paste();
            }
            KeyCode::Delete if shift => {
                // Cut the whole line.
                let t = e.textarea_mut();
                t.cancel_selection();
                t.move_cursor(CursorMove::Head);
                t.start_selection();
                let row = t.cursor().0;
                if row + 1 < t.lines().len() {
                    t.move_cursor(CursorMove::Down);
                    t.move_cursor(CursorMove::Head);
                } else {
                    t.move_cursor(CursorMove::End);
                }
                t.cut();
                clip = Some("line");
            }
            KeyCode::Left | KeyCode::Right | KeyCode::Home | KeyCode::End if ctrl => {
                if shift {
                    if e.textarea().selection_range().is_none() {
                        e.start_selection();
                    }
                } else {
                    e.cancel_selection();
                }
                e.move_cursor(match key.code {
                    KeyCode::Left => CursorMove::WordBack,
                    KeyCode::Right => CursorMove::WordForward,
                    KeyCode::Home => CursorMove::Top,
                    _ => CursorMove::Bottom,
                });
            }
            KeyCode::Up if ctrl => e.scroll(-1),
            KeyCode::Down if ctrl => e.scroll(1),
            _ => return false,
        }
        if let Some(what) = clip {
            let text = e.textarea().yank_text();
            if !text.is_empty() {
                self.copy(&text, what);
            }
        }
        true
    }

    fn focus_number(&mut self, c: char) {
        match c {
            '1' => self.set_focus(Focus::Catalog),
            '2' => self.set_focus(Focus::Editor),
            _ => self.set_focus(Focus::Results),
        }
    }

    pub(crate) fn cycle_focus(&mut self) {
        let next = self.focus.next(self.show_catalog);
        self.set_focus(next);
    }

    pub(crate) fn cycle_focus_back(&mut self) {
        let prev = self.focus.prev(self.show_catalog);
        self.set_focus(prev);
    }

    /// `z`: the focused pane fills the window, or the layout comes back.
    /// Switching panes while zoomed shows the new one zoomed.
    pub(crate) fn toggle_zoom(&mut self) {
        self.zoomed = !self.zoomed;
    }

    /// `f` in results: jump to a column as its name is typed.
    pub(crate) fn open_jump_column(&mut self) {
        let r = self.tabs[self.tab].results();
        if !r.has_result_set() {
            return;
        }
        let before = r.cursor_col();
        self.push_overlay(Overlay::JumpColumn {
            text: String::new(),
            before,
        });
    }

    /// Moves the results cursor to the column best matching `name`; returns
    /// whether one matched.
    pub(crate) fn jump_to_column(&mut self, name: &str) -> bool {
        let r = self.tabs[self.tab].results_mut();
        let best = crate::fuzzy::rank(name, r.columns().iter().map(|c| c.name.as_str()))
            .first()
            .copied();
        match best {
            Some(col) => {
                r.jump_col(col);
                true
            }
            None => {
                self.status = Some(Outcome::Error(format!("No column matches “{name}”")));
                false
            }
        }
    }

    pub(crate) fn toggle_catalog(&mut self) {
        self.show_catalog = !self.show_catalog;
        if !self.show_catalog && self.focus == Focus::Catalog {
            self.set_focus(Focus::Editor);
        }
    }

    pub(crate) fn open_keys(&mut self) {
        self.overlay = Some(Overlay::Keys {
            filter: String::new(),
            selected: 0,
        });
    }

    /// Entries of the `?` menu matching its filter.
    pub(crate) fn keys_entries(&self, filter: &str) -> Vec<&'static crate::actions::ActionInfo> {
        let needle = filter.to_lowercase();
        crate::actions::menu_entries(self.scope())
            .into_iter()
            .filter(|e| {
                needle.is_empty()
                    || e.label.to_lowercase().contains(&needle)
                    || e.keys.to_lowercase().contains(&needle)
            })
            .collect()
    }

    fn on_keys_menu_key(&mut self, key: KeyEvent) {
        let Some(Overlay::Keys { filter, selected }) = &mut self.overlay else {
            return;
        };
        match key.code {
            KeyCode::Esc | KeyCode::Char('?') if filter.is_empty() || key.code == KeyCode::Esc => {
                self.close_overlay();
            }
            KeyCode::Down => {
                let f = filter.clone();
                let last = self.keys_entries(&f).len().saturating_sub(1);
                if let Some(Overlay::Keys { selected, .. }) = &mut self.overlay {
                    *selected = (*selected + 1).min(last);
                }
            }
            KeyCode::Up => *selected = selected.saturating_sub(1),
            KeyCode::Enter => {
                let (f, i) = (filter.clone(), *selected);
                let entries = self.keys_entries(&f);
                let pick = entries
                    .get(i.min(entries.len().saturating_sub(1)))
                    .map(|e| e.action);
                self.dismiss_overlays();
                if let Some(action) = pick {
                    self.perform(action);
                }
            }
            _ => {
                if crate::keys::edit_line(filter, &key) {
                    *selected = 0;
                }
            }
        }
    }

    pub(crate) fn view_cell(&mut self) {
        let r = self.tabs[self.tab].results();
        if let (Some(v), Some(c)) = (r.selected_value(), r.selected_column()) {
            // JSON (typed, or stored as text) is shown indented.
            let raw = if v.is_absent() {
                format!(
                    "This row has no field {}: absent, which is not null.",
                    c.name
                )
            } else {
                v.to_string()
            };
            let pretty = match v.plain() {
                tablecli_core::Value::Json(_) | tablecli_core::Value::Text(_) => {
                    crate::ui::json::pretty(&raw)
                }
                _ => None,
            };
            // Bytes holding readable text (a BLOB of JSON or UTF-8) as text.
            let (raw, title) = match v.plain() {
                tablecli_core::Value::Bytes(b)
                    if std::str::from_utf8(b).is_ok_and(|t| {
                        !t.chars().any(|c| c.is_control() && !c.is_whitespace())
                    }) =>
                {
                    (
                        String::from_utf8_lossy(b).into_owned(),
                        format!("{} (bytes as text)", c.name),
                    )
                }
                _ => (raw, c.name.clone()),
            };
            let json = pretty.is_some();
            // A MongoDB value's Extended JSON (`{"$oid": …}`) reads in the
            // shell's syntax in the tree.
            let mongo = self.tabs[self.tab]
                .session
                .and_then(|id| self.sessions.get(id))
                .is_some_and(|s| s.adapter.info().dialect == tablecli_core::Dialect::MongoDb);
            let tree = json
                .then(|| crate::ui::json_tree::parse(&raw))
                .flatten()
                .map(|root| {
                    if mongo {
                        crate::ui::json_tree::read_extended(root)
                    } else {
                        root
                    }
                })
                .map(|root| Box::new(crate::ui::json_tree::JsonTree::new(root)));
            self.overlay = Some(Overlay::Cell {
                title,
                text: pretty.unwrap_or(raw),
                scroll: 0,
                kind: if json { CellKind::Json } else { CellKind::Text },
                tree,
            });
        }
    }

    /// `r`: the cursor's row, one field per line (long values wrap in the
    /// viewer; `c` copies it).
    pub(crate) fn view_row(&mut self) {
        let r = self.tabs[self.tab].results();
        let Some(row) = r.selected_rows().into_iter().next() else {
            return;
        };
        let width = r
            .columns()
            .iter()
            .map(|c| unicode_width::UnicodeWidthStr::width(c.name.as_str()))
            .max()
            .unwrap_or(0)
            .min(40);
        let text = r
            .columns()
            .iter()
            .zip(row.iter())
            // A field the document doesn't have isn't listed.
            .filter(|(_, v)| !v.is_absent())
            .map(|(c, v)| {
                let pad =
                    width.saturating_sub(unicode_width::UnicodeWidthStr::width(c.name.as_str()));
                format!("{}{}  {v}", c.name, " ".repeat(pad))
            })
            .collect::<Vec<_>>()
            .join("\n");
        let title = format!("Row {}", r.cursor_row() + 1);
        self.overlay = Some(Overlay::Cell {
            title,
            text,
            scroll: 0,
            kind: crate::app::CellKind::Text,
            tree: None,
        });
    }

    /// Opens the editor search, prefilled with the last one.
    pub(crate) fn open_find(&mut self) {
        let text = self.last_search.clone().unwrap_or_default();
        self.push_overlay(Overlay::Find { text });
    }

    /// Selects the next (or previous) match of the last search.
    pub(crate) fn find_next(&mut self, forward: bool) {
        let Some(query) = self.last_search.clone() else {
            return;
        };
        // Keep the mode: from NORMAL, `n`/`N` must keep working.
        self.focus = Focus::Editor;
        match self.tabs[self.tab].editor.find(&query, forward) {
            Ok(true) => {}
            Ok(false) => self.status = Some(Outcome::Error(format!("No match for “{query}”"))),
            Err(e) => self.status = Some(Outcome::Error(e)),
        }
    }

    /// Opens `url` in the browser. Over SSH (the browser would open on the
    /// server) or when no opener works, copies it instead.
    pub(crate) fn open_link(&mut self, url: &str) {
        let remote =
            std::env::var_os("SSH_CONNECTION").is_some() || std::env::var_os("SSH_TTY").is_some();
        if !remote && crate::terminal::open_in_browser(url).is_ok() {
            self.status = Some(Outcome::Info(format!("Opened {url}")));
        } else {
            self.copy(url, "link");
        }
    }

    /// `y`: the selected cells as tab-separated values, or the cursor cell.
    pub(crate) fn copy_cell(&mut self) {
        let r = self.tabs[self.tab].results();
        if r.selection().is_some() {
            self.copy_selection(crate::export::CopyFormat::Values);
        } else if let Some(v) = r.selected_value() {
            let text = v.to_string();
            self.copy(&text, "cell");
        }
    }

    /// Sorts by `col` (or the cursor's column); a cut-off result says the
    /// sort only sees the loaded rows.
    pub(crate) fn sort_results(&mut self, col: Option<usize>) {
        if self.browsing().is_some() {
            let col = col.unwrap_or_else(|| self.tabs[self.tab].results().cursor_col());
            self.browse_sort(col);
            return;
        }
        let r = self.tabs[self.tab].results_mut();
        match col {
            Some(c) => r.sort_column(c),
            None => r.cycle_sort(),
        }
        if r.summary
            .as_ref()
            .is_some_and(|s| s.truncated || s.memory_capped)
        {
            self.status = Some(Outcome::Info(
                "Sorted the loaded rows only; add ORDER BY to sort them all".into(),
            ));
        }
    }

    /// `/` in results: filter the loaded rows.
    pub(crate) fn open_filter(&mut self) {
        let r = self.tabs[self.tab].results();
        // A browsed table whose filter failed shows no rows, and still
        // takes another filter.
        if !r.has_result_set() && self.browsing().is_none() {
            return;
        }
        let before = match self.browsing() {
            Some(b) => b.filter.clone(),
            None => r.filter_text().to_owned(),
        };
        self.push_overlay(Overlay::Filter {
            text: before.clone(),
            before,
        });
    }

    /// `Y`: the selected rows (every column), or the cursor row, as edited.
    pub(crate) fn copy_row(&mut self) {
        let r = self.tabs[self.tab].results();
        let rows = r.selected_rows();
        if rows.is_empty() {
            return;
        }
        let text = crate::export::to_text(crate::export::CopyFormat::Values, r.columns(), &rows);
        let n = rows.len();
        self.copy(&text, &format!("{n} row{}", if n == 1 { "" } else { "s" }));
    }

    /// Copies the selected block (or the cursor cell) in `format`.
    pub(crate) fn copy_selection(&mut self, format: crate::export::CopyFormat) {
        let (columns, rows) = self.tabs[self.tab].results().selected_block();
        if columns.is_empty() {
            return;
        }
        let text = crate::export::to_text(format, &columns, &rows);
        let what = format!(
            "{}×{} cells as {}",
            rows.len(),
            columns.len(),
            format.name()
        );
        self.copy(&text, &what);
    }

    pub(crate) fn open_history(&mut self) {
        self.overlay = Some(Overlay::History {
            items: self.history_matches(""),
            filter: String::new(),
            selected: 0,
        });
    }

    /// Editor keys in NORMAL mode: enter INSERT, run, move the cursor.
    fn on_editor_normal_key(&mut self, key: KeyEvent) -> bool {
        use ratatui_textarea::CursorMove;
        // Vim keys first while one is in progress, and for keys tablecli
        // doesn't use itself.
        let vim_first = self.vim_busy()
            || matches!(
                key.code,
                KeyCode::Char(
                    '4'..='9'
                        | 'd'
                        | 'y'
                        | 'x'
                        | 'D'
                        | 'C'
                        | 'A'
                        | 'I'
                        | 'O'
                        | 'p'
                        | 'P'
                        | 'V'
                        | 'e'
                )
            );
        if vim_first && self.vim_key(key) {
            return true;
        }
        let e = &mut self.tabs[self.tab].editor;
        match key.code {
            KeyCode::Char('i') | KeyCode::Enter => self.insert = true,
            KeyCode::Char('a') => {
                e.move_cursor(CursorMove::Forward);
                self.insert = true;
            }
            KeyCode::Char('o') => {
                let t = e.textarea_mut();
                t.move_cursor(CursorMove::End);
                t.insert_newline();
                self.insert = true;
            }
            KeyCode::Char('r') => self.run_selection(),
            KeyCode::Char('R') => self.run_all(),
            KeyCode::Char('/') => self.open_find(),
            KeyCode::Char('n') if self.last_search.is_some() => self.find_next(true),
            KeyCode::Char('N') if self.last_search.is_some() => self.find_next(false),
            KeyCode::Esc if self.last_search.is_some() => {
                self.last_search = None;
                self.tabs[self.tab].editor.cancel_selection();
            }
            KeyCode::Char(':') => self.open_palette(),
            KeyCode::Char('v') => self.request_external_edit(),
            KeyCode::Char('#') => self.tabs[self.tab].editor.toggle_comment(),
            KeyCode::Char('F') => self.format_sql(),
            KeyCode::Char('X') => self.explain(false),
            KeyCode::Char('u') => {
                e.textarea_mut().undo();
            }
            KeyCode::Left | KeyCode::Char('h') => e.move_cursor(CursorMove::Back),
            KeyCode::Right | KeyCode::Char('l') => e.move_cursor(CursorMove::Forward),
            KeyCode::Up | KeyCode::Char('k') => e.move_cursor(CursorMove::Up),
            KeyCode::Down | KeyCode::Char('j') => e.move_cursor(CursorMove::Down),
            KeyCode::Char('w') => e.move_cursor(CursorMove::WordForward),
            KeyCode::Char('b') => e.move_cursor(CursorMove::WordBack),
            KeyCode::Home | KeyCode::Char('0') => e.move_cursor(CursorMove::Head),
            KeyCode::End | KeyCode::Char('$') => e.move_cursor(CursorMove::End),
            KeyCode::Char('g') => e.move_cursor(CursorMove::Top),
            KeyCode::Char('G') => e.move_cursor(CursorMove::Bottom),
            _ => return false,
        }
        true
    }

    /// Moves the focus. Entering the editor starts typing (INSERT), like
    /// focusing a text box; other panes are always NORMAL.
    pub(crate) fn set_focus(&mut self, focus: Focus) {
        if focus == Focus::Catalog {
            self.show_catalog = true;
        }
        self.insert = focus == Focus::Editor;
        self.focus = focus;
        self.completion = None;
    }

    /// History entries matching `filter`, newest first.
    fn history_matches(&mut self, filter: &str) -> Vec<tablecli_store::HistoryEntry> {
        let Some(state) = &self.state else {
            return Vec::new();
        };
        match state.history(filter, 500) {
            Ok(items) => items,
            Err(e) => {
                self.status = Some(Outcome::Error(format!("History unavailable: {e}")));
                Vec::new()
            }
        }
    }

    fn on_history_key(&mut self, key: KeyEvent) {
        let Some(Overlay::History {
            filter,
            selected,
            items,
        }) = &mut self.overlay
        else {
            return;
        };
        let mut refilter = false;
        match key.code {
            KeyCode::Esc | KeyCode::F(8) => {
                self.close_overlay();
                return;
            }
            KeyCode::Down => *selected = (*selected + 1).min(items.len().saturating_sub(1)),
            KeyCode::Up => *selected = selected.saturating_sub(1),
            // Ctrl+P: pin the statement to the top (or unpin it).
            KeyCode::Char('p') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                let Some(sql) = items.get(*selected).map(|e| e.sql.clone()) else {
                    return;
                };
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs());
                if let Some(state) = &self.state {
                    match state.toggle_pin(&sql, now) {
                        Ok(pinned) => {
                            self.status = Some(Outcome::Info(
                                if pinned {
                                    "Pinned to the top"
                                } else {
                                    "Unpinned"
                                }
                                .into(),
                            ));
                        }
                        Err(e) => self.status = Some(Outcome::Error(format!("Pin: {e}"))),
                    }
                }
                refilter = true;
            }
            KeyCode::Enter => {
                let sql = items.get(*selected).map(|e| e.sql.clone());
                self.dismiss_overlays();
                if let Some(sql) = sql {
                    // Insert rather than replace: the buffer may hold work.
                    let at_line_start = self.tabs[self.tab].editor.textarea().cursor().1 == 0;
                    let empty = self.tabs[self.tab].editor.textarea().is_empty();
                    let prefix = if empty || at_line_start { "" } else { "\n" };
                    self.tabs[self.tab]
                        .editor
                        .insert(&format!("{prefix}{sql};\n"));
                    self.focus = Focus::Editor;
                }
                return;
            }
            _ => refilter = crate::keys::edit_line(filter, &key),
        }
        if refilter {
            let Some(Overlay::History {
                filter,
                items,
                selected,
                ..
            }) = &self.overlay
            else {
                return;
            };
            let f = filter.clone();
            // Keep the cursor on the same statement (pinning moves it).
            let keep = items.get(*selected).map(|e| e.sql.clone());
            let new_items = self.history_matches(&f);
            if let Some(Overlay::History {
                items, selected, ..
            }) = &mut self.overlay
            {
                *selected = keep
                    .and_then(|k| new_items.iter().position(|e| e.sql == k))
                    .unwrap_or(0);
                *items = new_items;
            }
        }
    }

    /// Shows what went wrong while starting (the settings file, `[keys]`,
    /// a theme, the log, the saved connections), all of it in one message
    /// to acknowledge. The status line holds one message and "Connected
    /// to …" replaces it at once, so there a mistake in the settings went
    /// by unseen.
    pub(crate) fn show_startup_notices(&mut self, notices: &[String]) {
        if notices.is_empty() {
            return;
        }
        let many = notices.len() > 1;
        let mut lines = Vec::new();
        for notice in notices {
            for (i, line) in crate::ui::dashboard::wrap(notice, 74)
                .into_iter()
                .enumerate()
            {
                lines.push(match (many, i) {
                    (false, _) => line,
                    (true, 0) => format!("• {line}"),
                    (true, _) => format!("  {line}"),
                });
            }
        }
        self.push_overlay(Overlay::Alert {
            title: "While starting".into(),
            message: lines.join("\n"),
        });
    }

    /// Opens `overlay` on top of the current one, which comes back when it
    /// closes.
    pub(crate) fn push_overlay(&mut self, overlay: Overlay) {
        if let Some(below) = self.overlay.take() {
            self.overlay_stack.push(below);
        }
        self.overlay = Some(overlay);
    }

    /// Closes the top overlay, returning to the one underneath (if any).
    /// Closes the top overlay as Esc would (so a filter is undone, a
    /// confirmation declined…), pressing it again where the first Esc only
    /// clears a filter.
    fn close_overlay_by_click(&mut self) {
        let esc = KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
        let depth = self.overlay_stack.len();
        let kind = self.overlay.as_ref().map(std::mem::discriminant);
        for _ in 0..3 {
            self.on_overlay_key(esc);
            if self.overlay.as_ref().map(std::mem::discriminant) != kind
                || self.overlay_stack.len() != depth
            {
                return;
            }
        }
        self.close_overlay();
    }

    pub(crate) fn close_overlay(&mut self) {
        self.overlay = self.overlay_stack.pop();
    }

    /// Closes every overlay (e.g. after picking something that leaves them).
    pub(crate) fn dismiss_overlays(&mut self) {
        self.overlay = None;
        self.overlay_stack.clear();
    }

    /// Shows the connection form above the current overlay.
    pub(crate) fn show_form(&mut self, form: crate::ui::form::ConnectionForm) {
        if let Some(below) = self.overlay.take() {
            self.overlay_stack.push(below);
        }
        self.form = Some(form);
    }

    /// Closes the connection form, returning to the overlay it was opened from.
    pub(crate) fn close_form(&mut self) {
        self.form = None;
        if self.overlay.is_none() {
            self.overlay = self.overlay_stack.pop();
        }
    }

    pub(crate) fn on_overlay_key(&mut self, key: KeyEvent) {
        if matches!(self.overlay, Some(Overlay::RowActions { .. })) {
            self.on_row_actions_key(key);
            return;
        }
        if matches!(self.overlay, Some(Overlay::Maintenance { .. })) {
            self.on_maintenance_key(key);
            return;
        }
        if matches!(self.overlay, Some(Overlay::Mutation(_))) {
            self.on_mutation_key(key);
            return;
        }
        if matches!(self.overlay, Some(Overlay::History { .. })) {
            self.on_history_key(key);
            return;
        }
        if matches!(self.overlay, Some(Overlay::Keys { .. })) {
            self.on_keys_menu_key(key);
            return;
        }
        if matches!(self.overlay, Some(Overlay::CatalogMenu { .. })) {
            self.on_catalog_menu_key(key);
            return;
        }
        if matches!(self.overlay, Some(Overlay::Connections { .. })) {
            self.on_connections_key(key);
            return;
        }
        if matches!(self.overlay, Some(Overlay::Saved { .. })) {
            self.on_saved_key(key);
            return;
        }
        if matches!(self.overlay, Some(Overlay::CatalogSearch { .. })) {
            self.on_catalog_search_key(key);
            return;
        }
        if matches!(self.overlay, Some(Overlay::DiagramFind { .. })) {
            self.on_diagram_find_key(key);
            return;
        }
        if matches!(self.overlay, Some(Overlay::DiagramChoose { .. })) {
            self.on_diagram_choose_key(key);
            return;
        }
        if matches!(self.overlay, Some(Overlay::TabList { .. })) {
            self.on_tab_list_key(key);
            return;
        }
        if matches!(self.overlay, Some(Overlay::ChartPick { .. })) {
            self.on_chart_pick_key(key);
            return;
        }
        if matches!(self.overlay, Some(Overlay::Themes { .. })) {
            self.on_themes_key(key);
            return;
        }
        if matches!(self.overlay, Some(Overlay::References { .. })) {
            self.on_references_key(key);
            return;
        }
        if matches!(self.overlay, Some(Overlay::Columns { .. })) {
            self.on_columns_key(key);
            return;
        }
        if matches!(self.overlay, Some(Overlay::EditCell { .. })) {
            self.on_edit_cell_key(key);
            return;
        }
        if let Some(Overlay::JumpColumn { text, before }) = &mut self.overlay {
            match key.code {
                KeyCode::Esc => {
                    let before = *before;
                    self.close_overlay();
                    self.tabs[self.tab].results_mut().jump_col(before);
                }
                KeyCode::Enter => self.close_overlay(),
                _ => {
                    if crate::keys::edit_line(text, &key) && !text.is_empty() {
                        let text = text.clone();
                        self.status = None;
                        self.jump_to_column(&text);
                    }
                }
            }
            return;
        }
        let server = self.browsing().is_some();
        if let Some(Overlay::Filter { text, before }) = &mut self.overlay {
            match key.code {
                // A browsed table filters on the server, on Enter.
                KeyCode::Esc if server => self.close_overlay(),
                KeyCode::Enter if server => {
                    let text = std::mem::take(text);
                    self.close_overlay();
                    self.browse_filter(&text);
                }
                KeyCode::Esc => {
                    let before = std::mem::take(before);
                    self.close_overlay();
                    self.tabs[self.tab].results_mut().set_filter(&before);
                }
                KeyCode::Enter => self.close_overlay(),
                _ if server => {
                    crate::keys::edit_line(text, &key);
                }
                _ => {
                    if crate::keys::edit_line(text, &key) {
                        let text = text.clone();
                        self.tabs[self.tab].results_mut().set_filter(&text);
                    }
                }
            }
            return;
        }
        if matches!(self.overlay, Some(Overlay::Command { .. })) {
            return self.on_palette_key(key);
        }
        let find = matches!(self.overlay, Some(Overlay::Find { .. }));
        if let Some(Overlay::Find { text }) = &mut self.overlay {
            match key.code {
                KeyCode::Esc => self.close_overlay(),
                KeyCode::Enter => {
                    let text = std::mem::take(text);
                    self.close_overlay();
                    if find {
                        self.last_search = (!text.is_empty()).then_some(text);
                        self.find_next(true);
                    } else {
                        self.run_command(&text);
                    }
                }
                _ => {
                    crate::keys::edit_line(text, &key);
                }
            }
            return;
        }
        if matches!(self.overlay, Some(Overlay::About)) {
            match key.code {
                KeyCode::Char('s') => self.open_link(crate::ui::about::SOURCE_URL),
                KeyCode::Char('i') => self.open_link(&crate::ui::about::issues_url()),
                KeyCode::Char('a') => self.open_link(&crate::ui::about::discussions_url()),
                KeyCode::Char('c') => self.copy(&crate::ui::about::details(), "version details"),
                KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q') => self.close_overlay(),
                _ => {}
            }
            return;
        }
        if matches!(self.overlay, Some(Overlay::CopyAs)) {
            use crate::export::CopyFormat;
            if key.code == KeyCode::Char('i') && self.tab_dialect().browser().edits_rows() {
                self.close_overlay();
                self.copy_inserts();
                return;
            }
            let format = match key.code {
                KeyCode::Char('t') => Some(CopyFormat::Tsv),
                KeyCode::Char('c') => Some(CopyFormat::Csv),
                KeyCode::Char('m') => Some(CopyFormat::Markdown),
                KeyCode::Char('j') => Some(CopyFormat::Json),
                KeyCode::Esc | KeyCode::Char('q') => None,
                _ => return,
            };
            self.close_overlay();
            if let Some(format) = format {
                self.copy_selection(format);
            }
            return;
        }
        if let Some(Overlay::Alert { .. }) = &self.overlay {
            if matches!(
                key.code,
                KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q' | ' ')
            ) {
                self.close_overlay();
            }
            return;
        }
        if let Some(Overlay::Export { path, format }) = &mut self.overlay {
            use crate::export::{Format, with_format_ext};
            let step = |f: Format, d: isize| {
                let i = Format::ALL.iter().position(|x| *x == f).unwrap_or(0) as isize;
                let n = Format::ALL.len() as isize;
                Format::ALL[(i + d).rem_euclid(n) as usize]
            };
            match key.code {
                KeyCode::Esc => self.close_overlay(),
                KeyCode::Enter => {
                    let (path, format) = (path.trim().to_owned(), *format);
                    self.export_format = format;
                    self.close_overlay();
                    self.start_export(&path, format);
                }
                // The format; the extension follows.
                KeyCode::Left | KeyCode::BackTab | KeyCode::Right | KeyCode::Tab => {
                    let d = if matches!(key.code, KeyCode::Left | KeyCode::BackTab) {
                        -1
                    } else {
                        1
                    };
                    *format = step(*format, d);
                    *path = with_format_ext(path, *format);
                }
                _ => {
                    // A typed extension picks the format.
                    if crate::keys::edit_line(path, &key)
                        && let Some(f) = Format::from_path(std::path::Path::new(path.as_str()))
                    {
                        *format = f;
                    }
                }
            }
            return;
        }
        if let Some(Overlay::RenameTab { tab, text }) = &mut self.overlay {
            match key.code {
                KeyCode::Esc => self.close_overlay(),
                KeyCode::Enter => {
                    let (id, name) = (*tab, text.trim().to_owned());
                    self.close_overlay();
                    if let (Some(i), false) = (self.tab_index(id), name.is_empty()) {
                        self.tabs[i].name = name;
                    }
                }
                _ => {
                    crate::keys::edit_line(text, &key);
                }
            }
            return;
        }
        if let Some(Overlay::Password { session, text, .. }) = &mut self.overlay {
            match key.code {
                KeyCode::Esc => self.close_overlay(),
                KeyCode::Enter => {
                    let (id, password) = (*session, std::mem::take(&mut text.0));
                    self.close_overlay();
                    self.retry_with_password(id, password);
                }
                _ => {
                    crate::keys::edit_line(&mut text.0, &key);
                }
            }
            return;
        }
        if self.scroll_trust_review(&key) {
            return;
        }
        if let Some(Overlay::Confirm { action, .. }) = &self.overlay {
            let action = action.clone();
            // Back to whatever was underneath (e.g. the connections list).
            self.close_overlay();
            // Quitting also accepts Enter, a second `q` and a second
            // `Ctrl+C`; destructive actions require an explicit `y`.
            let yes = matches!(key.code, KeyCode::Char('y' | 'Y'))
                || (action == ConfirmAction::Quit
                    && (matches!(key.code, KeyCode::Enter | KeyCode::Char('q'))
                        || is_ctrl_c(&key)));
            // A declined run leaves its tab as it was (`tabs::NextRun`).
            if !yes
                && let ConfirmAction::RunProtected { tab, .. }
                | ConfirmAction::DiscardEditsAndRun { tab, .. } = &action
                && let Some(ti) = self.tab_index(*tab)
            {
                self.tabs[ti].next = None;
            }
            if yes {
                match action {
                    ConfirmAction::DeleteSession(id) => self.delete_session(id),
                    ConfirmAction::ForgetRecent(r) => self.forget_recent(&r),
                    ConfirmAction::TrustProject { session, then, .. } => {
                        self.trust_project(session, then);
                    }
                    ConfirmAction::Quit => self.should_quit = true,
                    ConfirmAction::DashboardRow { tab, sql, label } => {
                        self.run_row_action(tab, sql, label);
                    }
                    ConfirmAction::Maintenance { session, entry } => {
                        self.run_maintenance(session, &entry);
                    }
                    ConfirmAction::CloseTab(id) => self.close_tab_id(id),
                    ConfirmAction::Import(plan) => self.run_import(*plan),
                    ConfirmAction::DeleteSavedQuery(name) => self.delete_saved_query(&name),
                    ConfirmAction::ApplyEdits {
                        tab,
                        session,
                        statements,
                        write_confirmed,
                    } => {
                        if self.tabs[self.tab].id == tab {
                            self.apply_edits(session, statements, write_confirmed);
                        }
                    }
                    ConfirmAction::RunSql { session, sql, .. } => {
                        // Already confirmed in its own dialog.
                        self.active = Some(session);
                        self.run_confirmed(vec![sql]);
                    }
                    ConfirmAction::RunProtected { tab, statements } => {
                        if self.tabs[self.tab].id == tab {
                            self.run_confirmed(statements);
                        }
                    }
                    ConfirmAction::DiscardEditsAndRun { tab, statements } => {
                        if self.tabs[self.tab].id == tab {
                            self.run_now(statements);
                        }
                    }
                }
            }
            return;
        }
        // The JSON tree: `t` switches to the text and back; its own keys
        // move, fold and copy.
        if let Some(Overlay::Cell {
            tree: Some(tree), ..
        }) = &mut self.overlay
        {
            if key.code == KeyCode::Char('t') {
                tree.show_text = !tree.show_text;
                return;
            }
            if !tree.show_text && !matches!(key.code, KeyCode::Esc | KeyCode::Char('q' | 'c')) {
                if let crate::ui::json_tree::TreeAction::Copy(text, what) = tree.on_key(key.code) {
                    self.copy(&text, what);
                }
                return;
            }
        }
        match (&mut self.overlay, key.code) {
            (_, KeyCode::Esc | KeyCode::Char('q') | KeyCode::F(1) | KeyCode::Enter) => {
                self.close_overlay();
            }
            (Some(Overlay::Cell { scroll, .. }), KeyCode::Down | KeyCode::Char('j')) => {
                // Clamped when drawn (the wrapped height depends on the width).
                *scroll = scroll.saturating_add(1);
            }
            (Some(Overlay::Cell { scroll, .. }), KeyCode::Up | KeyCode::Char('k')) => {
                *scroll = scroll.saturating_sub(1);
            }
            (Some(Overlay::Cell { scroll, .. }), KeyCode::PageDown | KeyCode::Char(' ')) => {
                *scroll = scroll.saturating_add(10);
            }
            (Some(Overlay::Cell { scroll, .. }), KeyCode::PageUp) => {
                *scroll = scroll.saturating_sub(10);
            }
            (Some(Overlay::Cell { scroll, .. }), KeyCode::Home | KeyCode::Char('g')) => *scroll = 0,
            (Some(Overlay::Cell { text, .. }), KeyCode::Char('c' | 'y')) => {
                let text = text.clone();
                self.copy(&text, "value");
            }
            _ => {}
        }
    }

    fn on_results_key(&mut self, key: KeyEvent) -> bool {
        if self.dashboard_grid_key(&key) {
            return true;
        }
        let ctrl = crate::keys::cmd(&key);
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        let r = self.tabs[self.tab].results_mut();
        match key.code {
            KeyCode::Down if shift => r.extend_by(1, 0),
            KeyCode::Up if shift => r.extend_by(-1, 0),
            KeyCode::Right if shift => r.extend_by(0, 1),
            KeyCode::Left if shift => r.extend_by(0, -1),
            KeyCode::Down | KeyCode::Char('j') => r.move_by(1, 0),
            KeyCode::Up | KeyCode::Char('k') => r.move_by(-1, 0),
            KeyCode::Right | KeyCode::Char('l') => r.move_by(0, 1),
            KeyCode::Left | KeyCode::Char('h') => r.move_by(0, -1),
            KeyCode::PageDown => r.page_down(),
            KeyCode::Char('d') if ctrl => r.page_down(),
            KeyCode::PageUp => r.page_up(),
            KeyCode::Char('u') if ctrl => r.page_up(),
            KeyCode::Home | KeyCode::Char('g') => r.first_row(),
            KeyCode::End | KeyCode::Char('G') => r.last_row(),
            KeyCode::Char('0' | '^') => r.first_col(),
            KeyCode::Char('$') => r.last_col(),
            KeyCode::Enter | KeyCode::Char('v') => self.view_cell(),
            KeyCode::Char('y') => self.copy_cell(),
            KeyCode::Char('Y') => self.copy_row(),
            KeyCode::Char('E') => self.prompt_export(),
            KeyCode::Char('C') => self.push_overlay(Overlay::CopyAs),
            KeyCode::Char('V') => r.toggle_selection(),
            KeyCode::Char('s') => self.sort_results(None),
            KeyCode::Char('o') => self.follow_foreign_key(),
            KeyCode::Char('e') => self.edit_cell(),
            KeyCode::Char('a') => self.add_row(),
            KeyCode::Char('d') if !ctrl => self.delete_rows(),
            KeyCode::Char('u') if !ctrl => self.undo_edit(),
            KeyCode::Char('w') => self.review_edits(),
            KeyCode::Char('/') => self.open_filter(),
            KeyCode::Char('f') => self.open_jump_column(),
            KeyCode::Char('#') => self.browse_count(),
            KeyCode::Char('O') => self.open_referencing(),
            KeyCode::Char('x') => self.hide_column(),
            KeyCode::Char('r') => self.view_row(),
            KeyCode::Char('D') => self.duplicate_row(),
            KeyCode::Char('{') => self.tabs[self.tab].results_mut().resize_column(-4),
            KeyCode::Char('}') => self.tabs[self.tab].results_mut().resize_column(4),
            KeyCode::Char('F') => self.fit_column(),
            KeyCode::Char('X') => self.open_columns(),
            KeyCode::Char('A') => r.select_all(),
            KeyCode::Char('p') if !ctrl => self.toggle_chart(),
            KeyCode::Esc if r.clear_selection() => {}
            KeyCode::Char('K') => {
                self.tabs[self.tab].switch_result(1);
            }
            KeyCode::Char('J') => {
                self.tabs[self.tab].switch_result(-1);
            }
            _ => return false,
        }
        true
    }

    fn on_catalog_key(&mut self, key: KeyEvent) -> bool {
        let ctrl = crate::keys::cmd(&key);
        // One of the server's other databases: open it as a connection.
        if matches!(
            key.code,
            KeyCode::Enter | KeyCode::Char('o' | 'l') | KeyCode::Right
        ) && (self.open_other_database() || self.open_app_row())
        {
            return true;
        }
        let c = &mut self.catalog;
        let request = match key.code {
            KeyCode::Down | KeyCode::Char('j') => {
                c.move_by(1);
                None
            }
            KeyCode::Up | KeyCode::Char('k') => {
                c.move_by(-1);
                None
            }
            KeyCode::PageDown => {
                c.page_down();
                None
            }
            KeyCode::Char('d') if ctrl => {
                c.page_down();
                None
            }
            KeyCode::PageUp => {
                c.page_up();
                None
            }
            KeyCode::Char('u') if ctrl => {
                c.page_up();
                None
            }
            KeyCode::Home | KeyCode::Char('g') => {
                c.first();
                None
            }
            KeyCode::End | KeyCode::Char('G') => {
                c.last();
                None
            }
            KeyCode::Right | KeyCode::Char('l') => c.expand(),
            KeyCode::Left | KeyCode::Char('h') => {
                c.collapse();
                None
            }
            // Enter / o open a table or view in a new tab; other nodes toggle.
            KeyCode::Enter | KeyCode::Char('o')
                if c.selection()
                    .and_then(|s| s.kind)
                    .is_some_and(ObjectKind::is_relation) =>
            {
                self.open_selected_in_tab();
                None
            }
            // Enter toggles databases/schemas/folders (relations open above).
            KeyCode::Enter => c.toggle(),
            KeyCode::Char('r') => c.refresh_selected(),
            KeyCode::Char('p') => {
                self.preview_selected();
                None
            }
            KeyCode::Char('i') => {
                self.insert_selected_name();
                None
            }
            KeyCode::Char('s') => {
                self.show_selected_ddl();
                None
            }
            KeyCode::Char('I') => {
                self.show_selected_structure();
                None
            }
            KeyCode::Char('/') => {
                self.open_catalog_search();
                None
            }
            KeyCode::Char('n') => {
                self.open_new_form();
                None
            }
            KeyCode::Char('e') => {
                self.open_edit_form();
                None
            }
            KeyCode::Char('S') => {
                self.open_save_form();
                None
            }
            KeyCode::Char('D') => {
                self.confirm_delete();
                None
            }
            KeyCode::Char('x') => {
                self.disconnect_selected();
                None
            }
            KeyCode::Char('m') => {
                self.open_catalog_menu();
                None
            }
            KeyCode::Char('a') => {
                if let Some(sel) = self.catalog.selection() {
                    self.active = Some(sel.session);
                }
                self.open_diagram_of_selection();
                return true;
            }
            _ => return false,
        };
        if let Some(request) = request {
            self.spawn_load(request);
        }
        // Queries run against the session the user is browsing.
        if let Some(sel) = self.catalog.selection() {
            self.active = Some(sel.session);
        }
        if let Some(e) = self.catalog.selected_error() {
            self.status = Some(Outcome::Error(e.to_owned()));
        }
        true
    }

    /// Opens the selected table/view in a new tab named after it, with its
    /// preview query, and runs it.
    pub(crate) fn open_selected_in_tab(&mut self) {
        if self.open_app_row() {
            return;
        }
        let Some(sel) = self.catalog.selection() else {
            return;
        };
        let (session, path, name) = (sel.session, sel.path.clone(), sel.name.clone());
        self.open_path_in_tab(session, path, name);
    }

    /// Opens a relation's rows in a new tab named `name`.
    /// Rows a table opened from the catalog loads first: `--limit`, at
    /// most a page.
    pub(crate) fn browse_limit(&self) -> u64 {
        self.limit
            .unwrap_or(crate::browse::PAGE)
            .min(crate::browse::PAGE)
    }

    pub(crate) fn open_path_in_tab(&mut self, session: SessionId, path: ObjectPath, name: String) {
        let Some(s) = self.sessions.get(session) else {
            return;
        };
        let limit = self.browse_limit();
        let Some(sql) = s.adapter.preview_sql(&path, limit) else {
            return;
        };
        // Tables and collections browse on the server, in the statements
        // of their dialect (`browse.rs`); adapters with their own preview
        // (DynamoDB) don't.
        let dialect = s.adapter.info().dialect;
        let browse = (dialect.preview_sql(&path, limit).as_deref() == Some(sql.as_str()))
            .then(|| crate::browse::Browse::new(limit));
        let database = self.statement_database(session);
        let sql = browse
            .as_ref()
            .and_then(|b| {
                crate::browse::Target {
                    dialect,
                    path: &path,
                    database: database.as_deref(),
                    columns: &[],
                    results: None,
                }
                .select(b)
            })
            .unwrap_or(sql);
        self.active = Some(session);
        self.new_tab(Some(name));
        self.tabs[self.tab].editor.set_text(&format!("{sql};"));
        self.set_source(session, path, &sql);
        if let Some(src) = &mut self.tabs[self.tab].source {
            src.browse = browse;
        }
        self.run(vec![sql]);
        self.browse_estimate();
        self.set_focus(Focus::Results);
    }

    /// Runs `SELECT * … LIMIT` for the selected relation.
    pub(crate) fn preview_selected(&mut self) {
        let Some(sel) = self.catalog.selection() else {
            return;
        };
        let Some(session) = self.sessions.get(sel.session) else {
            return;
        };
        let limit = self.limit.unwrap_or(1000).min(1000);
        match session.adapter.preview_sql(&sel.path, limit) {
            Some(sql) => {
                self.active = Some(sel.session);
                // Into the tab when the run starts: the question about
                // unapplied edits may be declined.
                let source = self.source_for(sel.session, sel.path.clone(), &sql);
                self.tabs[self.tab].next = Some(crate::tabs::NextRun {
                    source,
                    editor_text: None,
                    restore_cursor: None,
                    quiet: false,
                });
                self.run(vec![sql]);
            }
            None => self.status = Some(Outcome::Error("Select a table or view to preview".into())),
        }
    }

    /// Inserts the selected object's name at the editor cursor: qualified and
    /// quoted for relations, the bare (quoted if needed) name otherwise.
    pub(crate) fn insert_selected_name(&mut self) {
        let Some(sel) = self.catalog.selection() else {
            return;
        };
        let Some(session) = self.sessions.get(sel.session) else {
            return;
        };
        let dialect = session.adapter.info().dialect;
        let text = match sel.kind {
            Some(k) if k.is_relation() => dialect
                .qualified_name(&sel.path)
                .unwrap_or_else(|| dialect.quote_ident(&sel.name)),
            Some(ObjectKind::Folder) | None => return,
            Some(_) if tablecli_core::is_bare_identifier(&sel.name) => sel.name.clone(),
            Some(_) => dialect.quote_ident(&sel.name),
        };
        self.tabs[self.tab].editor.insert(&text);
        self.set_focus(Focus::Editor);
    }

    /// Fetches and shows the selected object's definition.
    pub(crate) fn show_selected_ddl(&mut self) {
        let Some(sel) = self.catalog.selection() else {
            return;
        };
        let Some(session) = self.sessions.get(sel.session) else {
            return;
        };
        if !session.adapter.info().capabilities.ddl {
            self.status = Some(Outcome::Error(format!(
                "{} does not provide definitions",
                session.adapter.info().name
            )));
            return;
        }
        let Some(conn) = session.conn.clone() else {
            return;
        };
        let tx = self.tx.clone();
        let title = sel.name.clone();
        let dialect = Some(session.adapter.info().dialect);
        tokio::spawn(async move {
            let result = conn.ddl(&sel.path).await.map_err(|e| e.to_string());
            let _ = tx.send(Msg::Ddl {
                title,
                dialect,
                result,
            });
        });
    }

    pub(crate) fn copy_text(&mut self, text: &str, what: &str) {
        self.copy(text, what);
    }

    pub(crate) fn copy(&mut self, text: &str, what: &str) {
        self.status = Some(match terminal::copy_to_clipboard(text) {
            Ok(()) => Outcome::Info(format!("Copied {what} to clipboard")),
            Err(e) => Outcome::Error(format!("Copy failed: {e}")),
        });
    }

    // ----- running queries ----------------------------------------------------

    /// `F` / `:fmt`: formats the selection or the buffer in the dialect of
    /// the tab's connection.
    pub(crate) fn format_sql(&mut self) {
        let dialect = self.tab_dialect();
        if !dialect.formats() {
            self.status = Some(Outcome::Info(format!(
                "Formatting is for SQL: {} are left as written",
                dialect.statements_noun()
            )));
            return;
        }
        if !self.tabs[self.tab].editor.format(dialect) {
            self.status = Some(Outcome::Info("Already formatted".into()));
        }
    }

    /// The dialect of the current tab's connection (else the active
    /// one's; ANSI SQL without any).
    pub(crate) fn tab_dialect(&self) -> tablecli_core::Dialect {
        self.tabs[self.tab]
            .session
            .or(self.active)
            .and_then(|s| self.sessions.get(s))
            .map_or(tablecli_core::Dialect::Ansi, |s| s.adapter.info().dialect)
    }

    /// Whether the active connection is read-only.
    pub(crate) fn is_read_only(&self) -> bool {
        self.session()
            .is_some_and(|s| self.read_only || s.read_only_option())
    }

    pub(crate) fn run_selection(&mut self) {
        if self.run_text_diagram() {
            return;
        }
        let Some(dialect) = self.session().map(|s| s.adapter.info().dialect) else {
            self.status = Some(Outcome::Error("Not connected".into()));
            return;
        };
        let statements = self.tabs[self.tab].editor.statements_to_run(dialect);
        self.run(statements);
    }

    pub(crate) fn run_all(&mut self) {
        if self.run_text_diagram() {
            return;
        }
        let Some(dialect) = self.session().map(|s| s.adapter.info().dialect) else {
            self.status = Some(Outcome::Error("Not connected".into()));
            return;
        };
        let statements = self.tabs[self.tab].editor.all_statements(dialect);
        self.run(statements);
    }

    /// Runs `statements` in order on the active session, stopping at the first
    /// error. The results pane shows the last result set.
    /// Runs `statements` in the current tab, first asking when the
    /// connection wants writes confirmed (`protect.rs`) or the run would
    /// drop grid edits not yet applied.
    pub(crate) fn run(&mut self, statements: Vec<String>) {
        // What this version doesn't run at all is refused before any
        // confirmation (a confirmed statement that is then refused would
        // mislead).
        if let Some(s) = self.session() {
            let dialect = s.adapter.info().dialect;
            if let Some(why) = statements
                .iter()
                .find_map(|q| tablecli_core::unsupported(q, dialect))
            {
                self.status = Some(Outcome::Error(format!("Not run: {why}")));
                return;
            }
        }
        if self.tabs[self.tab].running.is_none()
            && let Some(s) = self.session()
            && let Some(why) =
                crate::protect::needs_confirmation(&s.values, s.adapter.info().dialect, &statements)
        {
            let name = self
                .active
                .map(|id| self.connection_name(id))
                .unwrap_or_default();
            self.push_overlay(Overlay::Confirm {
                message: format!("Run on {name}?\n\n{why}"),
                action: ConfirmAction::RunProtected {
                    tab: self.tabs[self.tab].id,
                    statements,
                },
            });
            return;
        }
        self.run_confirmed(statements);
    }

    /// [`App::run`] after the write confirmation: still asks before
    /// dropping unapplied grid edits.
    pub(crate) fn run_confirmed(&mut self, statements: Vec<String>) {
        let unapplied = self.tabs[self.tab].unapplied();
        if unapplied > 0 && self.tabs[self.tab].running.is_none() && !statements.is_empty() {
            self.push_overlay(Overlay::Confirm {
                message: format!(
                    "{} in the grid not applied will be lost.\n\
                     Run anyway? (Esc, then w, reviews and applies them)",
                    crate::tabs::changes(unapplied)
                ),
                action: ConfirmAction::DiscardEditsAndRun {
                    tab: self.tabs[self.tab].id,
                    statements,
                },
            });
            return;
        }
        self.run_now(statements);
    }

    /// Runs `statements` in the current tab, replacing its results.
    pub(crate) fn run_now(&mut self, statements: Vec<String>) {
        self.run_work(Work::Statements(statements));
    }

    /// Runs `work` in the current tab on the active connection: at once if
    /// the connection is free, else when its turn comes (one run at a time
    /// on a connection, 26.3). The tab changes only when the run starts.
    pub(crate) fn run_work(&mut self, work: Work) {
        // What a browse step or preview makes of the tab, if this is its
        // run and it starts; dropped if it doesn't.
        let next = self.tabs[self.tab].next.take();
        // Only ever this run's, and only for its first statement.
        let setup = self.startup_setup.take();
        if let Some(r) = &self.tabs[self.tab].running {
            self.status = Some(Outcome::Error(if r.waiting.is_some() {
                "This tab's run is waiting for its turn (Esc gives up)".into()
            } else {
                "A query is already running (Esc cancels)".into()
            }));
            return;
        }
        let (Some(session_id), Some(session)) = (self.active, self.session()) else {
            self.status = Some(Outcome::Error(
                "Not connected — select a connection in the catalog".into(),
            ));
            return;
        };
        if session.conn.is_none() {
            self.status = Some(Outcome::Error(format!(
                "{} is not connected — expand it in the catalog (F2)",
                session.label
            )));
            return;
        }
        let statements = work.statements();
        if statements.is_empty() {
            self.status = Some(Outcome::Error("Nothing to run".into()));
            return;
        }
        let dialect = session.adapter.info().dialect;
        if let Some(why) = statements
            .iter()
            .find_map(|q| tablecli_core::unsupported(q, dialect))
        {
            self.status = Some(Outcome::Error(format!("Not run: {why}")));
            return;
        }
        if self.read_only || session.read_only_option() {
            // The view tablecli creates to open a data file isn't checked.
            let skip = usize::from(setup.is_some() && statements.first() == setup.as_ref());
            if let Some(why) = statements
                .iter()
                .skip(skip)
                .find_map(|s| tablecli_core::read_only_violation(s, dialect))
            {
                // Nothing runs, not even the statements before it.
                self.status = Some(Outcome::Error(format!("Not run: {why}")));
                return;
            }
        }
        let label = session.label.clone();
        self.next_run_id += 1;
        let run = self.next_run_id;
        let tab = self.tabs[self.tab].id;
        self.tabs[self.tab].run_id = run;
        self.tabs[self.tab].session = Some(session_id);
        let queued = Queued {
            tab,
            run,
            session: session_id,
            work,
            next,
        };
        let Some(holder) = self.turns.get(&session_id).copied() else {
            self.start_run(queued);
            return;
        };
        let what = self.holder_name(holder);
        self.tabs[self.tab].running = Some(Running {
            history: false,
            started: Instant::now(),
            canceller: None,
            total: 1,
            current: 0,
            session: session_id,
            schema_changed: false,
            statements: Vec::new(),
            connection_label: label.clone(),
            profile_id: None,
            adapter_id: "",
            keep_results_until: None,
            apply_error: None,
            waiting: Some(what.clone()),
            without_transaction: false,
        });
        self.status = Some(Outcome::Info(format!(
            "Waiting for {what} to finish on {label} (Esc gives up)"
        )));
        self.queued.push(queued);
    }

    /// Starts a run whose connection is free: decides now whether it opens
    /// a transaction (the state may have changed while it waited), takes
    /// the connection's turn and sends the statements.
    fn start_run(&mut self, queued: Queued) {
        let Queued {
            tab,
            run,
            session: session_id,
            work,
            next,
        } = queued;
        // Its tab was closed, or it gave up waiting.
        let Some(ti) = self
            .tab_index(tab)
            .filter(|&ti| self.tabs[ti].run_id == run)
        else {
            return;
        };
        let Some(session) = self.sessions.get(session_id).filter(|s| !s.removed) else {
            self.tabs[ti].running = None;
            self.tabs[ti].show_message(
                crate::view::Tone::Error,
                "Not run: the connection was closed while the run waited",
            );
            return;
        };
        let Some(conn) = session.conn.clone() else {
            let message = format!(
                "Not run: {} was disconnected while the run waited",
                session.label
            );
            self.tabs[ti].running = None;
            self.tabs[ti].show_message(crate::view::Tone::Error, message);
            return;
        };
        let connection_label = session.label.clone();
        let profile_id = session.profile_id.clone();
        let adapter_id = session.adapter.info().id;
        // Checked when its turn comes: a transaction may have opened since.
        if let Work::Outside(statements) = &work
            && self.tx_state(session_id).open
        {
            let first = statements.first().cloned().unwrap_or_default();
            self.tabs[ti].running = None;
            self.tabs[ti].show_message(
                crate::view::Tone::Error,
                format!(
                    "Not run: this can't run inside a transaction, and one is open on this \
                     connection. Commit or roll back first (:commit, :rollback).\n\n  {first}"
                ),
            );
            return;
        }
        let outside = matches!(work, Work::Outside(_));
        let (statements, keep_results_until, rollback_on_error, one_row_each, alone) = match work {
            Work::Statements(statements) | Work::Outside(statements) => {
                (statements, None, false, None, false)
            }
            Work::Apply { edits, reread } => {
                let a = self.apply_run(session_id, edits, reread);
                (
                    a.statements,
                    Some(a.reread_at),
                    a.rollback_on_error,
                    Some(a.one_row_each),
                    a.without_transaction,
                )
            }
        };
        self.tabs[ti].next = next;
        self.tabs[ti].start_next(&statements);
        if keep_results_until.is_none() {
            self.tabs[ti].clear_results();
        }
        if ti == self.tab {
            self.status = None;
        }
        // A browse page: not in history, and its SQL has its own LIMIT.
        let history = !std::mem::take(&mut self.tabs[ti].quiet);
        self.tabs[ti].running = Some(Running {
            history,
            started: Instant::now(),
            canceller: conn.canceller(),
            total: statements.len(),
            current: 0,
            session: session_id,
            schema_changed: false,
            statements: statements.clone(),
            connection_label,
            profile_id,
            adapter_id,
            keep_results_until,
            apply_error: None,
            waiting: None,
            without_transaction: alone,
        });
        let spec = RunSpec {
            begin: !outside && self.needs_begin(session_id, &statements),
            rollback_on_error,
            reread_after_partial: keep_results_until.filter(|_| alone),
            one_row_each,
            statements,
            limit: if history { self.limit } else { None },
            max_bytes: self.max_result_bytes,
            timeout: self.query_timeout,
        };
        self.turns.insert(session_id, Holder::Run { tab, run });
        if let Some(t) = &mut self.program_status {
            t.started(tab, &self.tabs[ti].name, Instant::now());
        }
        tokio::spawn(run_statements(conn, spec, self.tx.clone(), (tab, run)));
    }

    /// What has a connection's turn, as the waiting tab names it.
    fn holder_name(&self, holder: Holder) -> String {
        match holder {
            Holder::Run { tab, .. } => self.tab_index(tab).map_or_else(
                || "a closed tab's run".to_owned(),
                |ti| format!("“{}”", self.tabs[ti].name),
            ),
            Holder::Import => "an import".into(),
            Holder::Export => "an export".into(),
            Holder::Explain => "a query plan".into(),
            Holder::Dashboard { .. } => "the dashboard".into(),
        }
    }

    /// Why `session` can't be given to something else now (an import, an
    /// export, a plan), or `None` when it is free.
    pub(crate) fn busy_with(&self, session: SessionId) -> Option<String> {
        self.turns
            .get(&session)
            .map(|h| format!("{} is running on this connection", self.holder_name(*h)))
    }

    /// Gives `session`'s turn to `holder` (an import, an export, a plan),
    /// which must give it back with [`App::release_turn`].
    pub(crate) fn take_turn(&mut self, session: SessionId, holder: Holder) {
        self.turns.insert(session, holder);
    }

    /// `holder` is done with `session`: the oldest run waiting for it starts.
    pub(crate) fn release_turn(&mut self, session: SessionId, holder: Holder) {
        if self.turns.get(&session) != Some(&holder) {
            return;
        }
        self.turns.remove(&session);
        while !self.turns.contains_key(&session)
            && let Some(i) = self.queued.iter().position(|q| q.session == session)
        {
            let queued = self.queued.remove(i);
            self.start_run(queued);
        }
    }

    /// Esc on a tab whose run waits for its turn: it gives up, nothing ran,
    /// and the run that has the connection goes on.
    fn give_up_waiting(&mut self, ti: usize) {
        let tab = self.tabs[ti].id;
        self.queued.retain(|q| q.tab != tab);
        self.tabs[ti].running = None;
        self.status = Some(Outcome::Info("Gave up waiting: nothing ran".into()));
    }

    /// A tab is closed: its run, if it waits, never starts.
    pub(crate) fn forget_queued(&mut self, tab: u64) {
        self.queued.retain(|q| q.tab != tab);
    }

    pub(crate) fn cancel(&mut self) {
        if self.tabs[self.tab]
            .running
            .as_ref()
            .is_some_and(|r| r.waiting.is_some())
        {
            self.give_up_waiting(self.tab);
            return;
        }
        if self.tabs[self.tab].running.is_none() && self.cancel_schema_diff() {
            return;
        }
        if self.tabs[self.tab].running.is_none() && self.cancel_import() {
            return;
        }
        if self.tabs[self.tab].running.is_none() && self.export.is_some() {
            self.cancel_export();
            return;
        }
        let Some(running) = &self.tabs[self.tab].running else {
            return;
        };
        match running.canceller.clone() {
            Some(canceller) => {
                if let Some(t) = &mut self.program_status {
                    t.cancelled(self.tabs[self.tab].id);
                }
                self.status = Some(Outcome::Info("Cancelling…".into()));
                tokio::spawn(async move {
                    let _ = canceller.cancel().await;
                });
            }
            None => {
                self.status = Some(Outcome::Error(
                    "This adapter cannot cancel running queries".into(),
                ));
            }
        }
    }
}

/// The statements of an apply as its run starts (see [`App::apply_run`]).
pub(crate) struct ApplyRun {
    pub(crate) statements: Vec<String>,
    /// The re-read of the rows: the grid and its edits stay until it starts.
    pub(crate) reread_at: usize,
    /// The apply opened its transaction: a failure rolls it back at once.
    pub(crate) rollback_on_error: bool,
    pub(crate) one_row_each: OneRowEach,
    /// The connection has no transactions: what ran before a failure stays.
    pub(crate) without_transaction: bool,
}

/// What a tab runs.
#[derive(Debug)]
pub(crate) enum Work {
    /// Statements, as given.
    Statements(Vec<String>),
    /// Reviewed grid edits, then `reread` (the rows read again). Whether
    /// they get a transaction of their own is decided when the run starts
    /// (see [`App::apply_run`]).
    Apply { edits: Vec<String>, reread: String },
    /// Statements that can't run inside a transaction (`VACUUM`, a
    /// maintenance action): none is opened for them in manual mode, and
    /// with one open when their turn comes, nothing runs.
    Outside(Vec<String>),
}

impl Work {
    /// The statements as reviewed (an apply's edits).
    fn statements(&self) -> &[String] {
        match self {
            Self::Statements(s) | Self::Outside(s) => s,
            Self::Apply { edits, .. } => edits,
        }
    }
}

/// What has a connection's turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Holder {
    /// Run `run` of tab `tab` (ids), until its `Finished` message, even if
    /// the tab is closed meanwhile.
    Run {
        tab: u64,
        run: u64,
    },
    Import,
    Export,
    Explain,
    /// A dashboard page without a connection of its own, of tab `tab`.
    Dashboard {
        tab: u64,
    },
}

/// A run waiting for its connection's turn.
#[derive(Debug)]
struct Queued {
    tab: u64,
    run: u64,
    session: SessionId,
    work: Work,
    /// What the tab becomes once the run starts (see [`crate::tabs::NextRun`]).
    next: Option<crate::tabs::NextRun>,
}

/// What a run executes, and its limits.
struct RunSpec {
    statements: Vec<String>,
    limit: Option<u64>,
    max_bytes: Option<usize>,
    /// Per statement (`--timeout`).
    timeout: Option<Duration>,
    /// Open a transaction first (Manual mode).
    begin: bool,
    /// The statements open their own transaction: `ROLLBACK` after a failure.
    rollback_on_error: bool,
    /// An apply without a transaction: after a failure past the first
    /// statement (which then stays done), statement `at`, the re-read of
    /// the rows, runs anyway.
    reread_after_partial: Option<usize>,
    /// Statements that fail unless each changes exactly one row.
    one_row_each: Option<OneRowEach>,
}

/// Statements of a run that must each change exactly one row: the
/// `UPDATE`s, `DELETE`s and `INSERT`s an apply of grid edits generated,
/// each for one row by its whole primary key. Fewer (the row was deleted
/// or its key changed since it was read) or more is a failure, so the
/// transaction the apply opened is rolled back before its `COMMIT`.
#[derive(Debug, Clone)]
pub(crate) struct OneRowEach {
    pub(crate) statements: std::ops::Range<usize>,
    /// The connection reports no count for no row changed (the SQL
    /// adapters report counts above zero only; see
    /// [`ExecSummary::rows_affected`]). Without it, a missing count is
    /// taken as unknown, and the statement as applied.
    pub(crate) missing_count_is_zero: bool,
}

impl OneRowEach {
    /// Why statement `index` (`sql`), done with `summary`, fails the check.
    pub(crate) fn violation(
        &self,
        index: usize,
        sql: &str,
        summary: &ExecSummary,
    ) -> Option<String> {
        if !self.statements.contains(&index) {
            return None;
        }
        let changed = match summary.rows_affected {
            Some(1) => return None,
            Some(n) => n,
            None if self.missing_count_is_zero => 0,
            None => return None,
        };
        let one_line = sql.split_whitespace().collect::<Vec<_>>().join(" ");
        let mut short: String = one_line.chars().take(100).collect();
        if one_line.chars().count() > 100 {
            short.push('…');
        }
        Some(match changed {
            0 => format!("{short} changed no row: it was deleted or its key changed"),
            n => format!("{short} changed {n} rows, not one"),
        })
    }
}

/// Background task: executes statements one by one, forwarding result events.
async fn run_statements(
    conn: Arc<dyn Connection>,
    spec: RunSpec,
    tx: UnboundedSender<Msg>,
    (tab, run): (u64, u64),
) {
    let RunSpec {
        statements,
        limit,
        max_bytes,
        timeout,
        begin,
        rollback_on_error,
        reread_after_partial,
        one_row_each,
    } = spec;
    let send = |msg: QueryMsg| tx.send(Msg::Query { tab, run, msg }).is_ok();
    if begin {
        let (sink, _rx) = RowSink::channel(Some(0));
        match conn.execute("BEGIN", sink).await {
            Ok(_) => {
                send(QueryMsg::TransactionBegun);
            }
            Err(e) => {
                send(QueryMsg::StatementDone {
                    index: 0,
                    result: Err(tablecli_core::Error::query(format!(
                        "couldn't open a transaction: {e}"
                    ))),
                    elapsed: Duration::ZERO,
                    transaction: conn.transaction_open(),
                });
                send(QueryMsg::Finished);
                return;
            }
        }
    }
    let mut next = 0;
    while let Some(sql) = statements.get(next) {
        let index = next;
        next += 1;
        if !send(QueryMsg::Started { index }) {
            return;
        }
        let started = Instant::now();
        let (sink, mut rx) = RowSink::channel(limit);
        let sink = sink.with_max_bytes(max_bytes);
        let exec = conn.execute(sql, sink);
        tokio::pin!(exec);
        // Far away when there is no timeout, so one loop serves both.
        let deadline = tokio::time::sleep(timeout.unwrap_or(Duration::from_secs(86_400 * 365)));
        tokio::pin!(deadline);
        let mut timed_out = false;
        let result = loop {
            tokio::select! {
                biased;
                Some(event) = rx.recv() => { send(QueryMsg::Event(event)); }
                result = &mut exec => break result,
                () = &mut deadline => {
                    // Cancel server-side once; the statement then returns.
                    // Without a canceller, or if it doesn't return within
                    // 5 s, stop waiting for it.
                    let canceller = conn.canceller().filter(|_| !timed_out);
                    timed_out = true;
                    let Some(c) = canceller else {
                        break Err(tablecli_core::Error::query(""));
                    };
                    let _ = c.cancel().await;
                    deadline
                        .as_mut()
                        .reset(tokio::time::Instant::now() + Duration::from_secs(5));
                }
            }
        };
        let result = match result {
            Err(_) if timed_out => Err(tablecli_core::Error::query(format!(
                "cancelled after {} (query timeout)",
                fmt_duration(timeout.unwrap_or_default())
            ))),
            Ok(summary) => match one_row_each
                .as_ref()
                .and_then(|check| check.violation(index, sql, &summary))
            {
                Some(why) => Err(tablecli_core::Error::query(why)),
                None => Ok(summary),
            },
            other => other,
        };
        // The sink is gone now; drain what it sent last.
        while let Some(event) = rx.recv().await {
            send(QueryMsg::Event(event));
        }
        let failed = result.is_err();
        send(QueryMsg::StatementDone {
            index,
            result,
            elapsed: started.elapsed(),
            // Now, before anything else runs on the connection.
            transaction: conn.transaction_open(),
        });
        if failed {
            // Before anything else can run on the connection, so the
            // session isn't left inside a failed transaction.
            if rollback_on_error {
                let (sink, _rx) = RowSink::channel(Some(0));
                let result = conn
                    .execute("ROLLBACK", sink)
                    .await
                    .map(|_| ())
                    .map_err(|e| e.to_string());
                send(QueryMsg::RolledBack(result));
            }
            match reread_after_partial {
                Some(at) if index > 0 && index < at => next = at,
                _ => break,
            }
        }
    }
    send(QueryMsg::Finished);
}

/// The messages of a run's statements so far, each under its outcome,
/// for a run that has no rows to show them beside.
fn said_before(tab: &crate::tabs::Tab) -> String {
    tab.notes()
        .iter()
        .map(|n| n.view.text.as_str())
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// `Ctrl+C` (not ⌘C, which terminals keep for copying).
fn is_ctrl_c(key: &KeyEvent) -> bool {
    key.code == KeyCode::Char('c')
        && key.modifiers.difference(KeyModifiers::SHIFT) == KeyModifiers::CONTROL
}

/// A character typed with Ctrl, Alt or ⌘ held.
fn key_is_chord(key: &KeyEvent) -> bool {
    matches!(key.code, KeyCode::Char(_))
        && key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER)
}

fn plural(n: u64) -> &'static str {
    if n == 1 { "" } else { "s" }
}

/// `850 ms`, `1.23 s`, `2m 05s`.
pub(crate) fn fmt_duration(d: Duration) -> String {
    let ms = d.as_millis();
    if ms < 1000 {
        format!("{ms} ms")
    } else if ms < 60_000 {
        format!("{:.2} s", d.as_secs_f64())
    } else {
        format!("{}m {:02}s", ms / 60_000, (ms / 1000) % 60)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tablecli_core::Value;

    #[test]
    fn durations_format_compactly() {
        assert_eq!(fmt_duration(Duration::from_millis(5)), "5 ms");
        assert_eq!(fmt_duration(Duration::from_millis(1234)), "1.23 s");
        assert_eq!(fmt_duration(Duration::from_secs(125)), "2m 05s");
    }

    fn app() -> App {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        App::new(
            tx,
            None,
            None,
            Arc::new(tablecli_store::MemoryStore::default()),
        )
    }

    fn press(app: &mut App, code: KeyCode) {
        app.on_key(KeyEvent::new(code, KeyModifiers::NONE));
    }

    #[test]
    fn insert_mode_types_and_esc_switches_to_normal() {
        let mut a = app();
        assert!(a.is_inserting(), "starts typing in the editor");
        press(&mut a, KeyCode::Char('q'));
        assert_eq!(a.tabs[a.tab].editor.text(), "q", "q is text in INSERT");
        press(&mut a, KeyCode::Esc);
        assert!(!a.is_inserting());
        press(&mut a, KeyCode::Char('q'));
        assert!(matches!(
            a.overlay,
            Some(Overlay::Confirm {
                action: ConfirmAction::Quit,
                ..
            })
        ));
        press(&mut a, KeyCode::Char('q'));
        assert!(a.should_quit, "second q confirms");
    }

    fn chord(app: &mut App, c: char, modifiers: KeyModifiers) {
        app.on_key(KeyEvent::new(KeyCode::Char(c), modifiers));
    }

    /// In NORMAL mode, from `focus`, with nothing open.
    fn normal_in(focus: Focus) -> App {
        let mut a = app();
        a.set_focus(focus);
        a.insert = false;
        a
    }

    #[test]
    fn a_letter_with_ctrl_or_alt_held_is_not_its_command() {
        let chords = [
            ('t', KeyModifiers::CONTROL),
            ('n', KeyModifiers::CONTROL),
            ('c', KeyModifiers::ALT),
            ('t', KeyModifiers::ALT),
            ('r', KeyModifiers::CONTROL),
            ('x', KeyModifiers::CONTROL),
            ('y', KeyModifiers::CONTROL),
            ('B', KeyModifiers::ALT | KeyModifiers::SHIFT),
        ];
        for focus in [Focus::Catalog, Focus::Editor, Focus::Results] {
            for (c, m) in chords {
                let mut a = normal_in(focus);
                a.tabs[a.tab].editor.set_text("select 1");
                chord(&mut a, c, m);
                assert_eq!(a.tabs.len(), 1, "{c:?} {m:?} in {focus:?}: no new tab");
                assert!(a.form.is_none(), "{c:?} {m:?} in {focus:?}: no form");
                assert!(
                    a.overlay.is_none(),
                    "{c:?} {m:?} in {focus:?}: nothing opens"
                );
                assert!(
                    a.status.is_none(),
                    "{c:?} {m:?} in {focus:?}: {:?}",
                    a.status
                );
                assert!(a.show_catalog, "{c:?} {m:?} in {focus:?}: catalog stays");
                assert_eq!(a.tabs[a.tab].editor.text(), "select 1");
                assert_eq!(a.focus, focus);
            }
        }
        // The letter alone still works, Shift included.
        let mut a = normal_in(Focus::Results);
        chord(&mut a, 't', KeyModifiers::NONE);
        assert_eq!(a.tabs.len(), 2);
        let mut a = normal_in(Focus::Results);
        chord(&mut a, 'B', KeyModifiers::SHIFT);
        assert!(!a.show_catalog);
    }

    fn ctrl_c(app: &mut App) {
        chord(app, 'c', KeyModifiers::CONTROL);
    }

    fn asks_to_quit(app: &App) -> bool {
        matches!(
            app.overlay,
            Some(Overlay::Confirm {
                action: ConfirmAction::Quit,
                ..
            })
        )
    }

    /// Each pane in NORMAL mode, and the editor typing (the first screen).
    fn every_pane_and_mode() -> Vec<(&'static str, App)> {
        vec![
            ("catalog", normal_in(Focus::Catalog)),
            ("editor NORMAL", normal_in(Focus::Editor)),
            ("results", normal_in(Focus::Results)),
            ("editor INSERT", app()),
        ]
    }

    #[test]
    fn ctrl_c_asks_to_quit_and_a_second_one_quits() {
        for (name, mut a) in every_pane_and_mode() {
            ctrl_c(&mut a);
            assert!(asks_to_quit(&a), "{name}: {:?}", a.overlay);
            assert!(!a.should_quit, "{name}: asks first");
            let expected = a.quit_message();
            assert!(
                matches!(&a.overlay, Some(Overlay::Confirm { message, .. }) if *message == expected),
                "{name}: the question `q` asks"
            );
            ctrl_c(&mut a);
            assert!(a.should_quit, "{name}: a second Ctrl+C quits");
        }
    }

    #[test]
    fn any_other_key_takes_the_quit_question_away() {
        for key in [KeyCode::Char('x'), KeyCode::Char('n'), KeyCode::Esc] {
            for (name, mut a) in every_pane_and_mode() {
                ctrl_c(&mut a);
                assert!(asks_to_quit(&a), "{name}: {:?}", a.overlay);
                press(&mut a, key);
                assert!(a.overlay.is_none(), "{name} {key:?}");
                assert!(!a.should_quit, "{name} {key:?}");
            }
        }
        // Ctrl+C is a yes to quitting only: other questions it declines.
        let mut a = normal_in(Focus::Editor);
        a.tabs[0].editor.set_text("select 1");
        press(&mut a, KeyCode::Char('W'));
        assert!(matches!(
            a.overlay,
            Some(Overlay::Confirm {
                action: ConfirmAction::CloseTab(_),
                ..
            })
        ));
        ctrl_c(&mut a);
        assert!(a.overlay.is_none());
        assert_eq!(a.tabs[0].editor.text(), "select 1", "the tab stays");
    }

    fn running() -> Running {
        Running {
            history: true,
            started: Instant::now(),
            canceller: None,
            total: 1,
            current: 0,
            session: 0,
            schema_changed: false,
            statements: vec![String::new()],
            connection_label: String::new(),
            profile_id: None,
            adapter_id: "sqlite",
            keep_results_until: None,
            apply_error: None,
            waiting: None,
            without_transaction: false,
        }
    }

    #[test]
    fn ctrl_c_cancels_a_running_statement_and_asks_nothing() {
        for (name, mut a) in every_pane_and_mode() {
            a.tabs[a.tab].running = Some(running());
            ctrl_c(&mut a);
            assert!(a.overlay.is_none(), "{name}: {:?}", a.overlay);
            assert!(
                matches!(&a.status, Some(Outcome::Error(e)) if e.contains("cannot cancel")),
                "{name}: went to cancelling: {:?}",
                a.status
            );
        }
    }

    /// `Ctrl+C` is pressed several times to cancel: the presses after the
    /// one that worked ask nothing, and once the key has rested it asks.
    #[test]
    fn ctrl_c_right_after_it_cancelled_does_not_ask_to_quit() {
        for (name, mut a) in every_pane_and_mode() {
            a.tabs[a.tab].running = Some(running());
            ctrl_c(&mut a);
            // The statement has ended; the key is still being pressed.
            a.tabs[a.tab].running = None;
            ctrl_c(&mut a);
            ctrl_c(&mut a);
            assert!(a.overlay.is_none(), "{name}: {:?}", a.overlay);
            assert!(!a.should_quit, "{name}");
            // Later it is a key of its own again.
            a.cancel_key = Instant::now().checked_sub(CANCEL_SETTLES * 2);
            ctrl_c(&mut a);
            assert!(asks_to_quit(&a), "{name}: {:?}", a.overlay);
            ctrl_c(&mut a);
            assert!(a.should_quit, "{name}");
        }
    }

    #[test]
    fn ctrl_c_copies_text_selected_in_the_editor() {
        for insert in [true, false] {
            let mut a = app();
            a.insert = insert;
            a.tabs[0].editor.set_text("select 1");
            a.tabs[0].editor.textarea_mut().select_all();
            ctrl_c(&mut a);
            assert!(a.overlay.is_none(), "insert {insert}: {:?}", a.overlay);
            assert!(
                matches!(&a.status, Some(Outcome::Info(m)) if m == "Copied selection to clipboard"),
                "insert {insert}: {:?}",
                a.status
            );
            assert_eq!(a.tabs[0].editor.textarea().yank_text(), "select 1");
            assert_eq!(a.tabs[0].editor.text(), "select 1");
        }
    }

    #[test]
    fn a_users_own_ctrl_c_wins() {
        let mut keys = std::collections::BTreeMap::new();
        keys.insert(
            "history".to_owned(),
            tablecli_store::KeyList::One("ctrl+c".into()),
        );
        let keymap = || {
            let (map, errors) =
                crate::keymap::Keymap::from_settings(&keys, tablecli_store::KeyPreset::Default);
            assert!(errors.is_empty(), "{errors:?}");
            map
        };
        for (name, mut a) in every_pane_and_mode() {
            a.keymap = keymap();
            // Even with text selected in the editor.
            a.tabs[0].editor.set_text("select 1");
            a.tabs[0].editor.textarea_mut().select_all();
            ctrl_c(&mut a);
            assert!(
                matches!(a.overlay, Some(Overlay::History { .. })),
                "{name}: {:?}",
                a.overlay
            );
        }
        // A running statement is still cancelled, whatever the key is bound to.
        let mut a = app();
        a.keymap = keymap();
        a.tabs[0].running = Some(running());
        ctrl_c(&mut a);
        assert!(a.overlay.is_none());
    }

    #[test]
    fn ctrl_c_closes_the_connections_list_and_asks_nothing() {
        let mut a = normal_in(Focus::Results);
        press(&mut a, KeyCode::Char('c'));
        assert!(matches!(a.overlay, Some(Overlay::Connections { .. })));
        ctrl_c(&mut a);
        assert!(a.overlay.is_none(), "{:?}", a.overlay);
        assert!(!a.should_quit);
    }

    #[test]
    fn quit_confirmation_can_be_cancelled() {
        let mut a = app();
        press(&mut a, KeyCode::Esc);
        press(&mut a, KeyCode::Char('q'));
        press(&mut a, KeyCode::Char('n'));
        assert!(!a.should_quit);
        assert!(a.overlay.is_none());
    }

    #[test]
    fn number_keys_move_focus_and_editor_enters_insert() {
        let mut a = app();
        press(&mut a, KeyCode::Esc);
        press(&mut a, KeyCode::Char('3'));
        assert_eq!(a.focus, Focus::Results);
        press(&mut a, KeyCode::Char('?'));
        assert!(matches!(a.overlay, Some(Overlay::Keys { .. })));
        press(&mut a, KeyCode::Esc);
        press(&mut a, KeyCode::Char('2'));
        assert_eq!(a.focus, Focus::Editor);
        assert!(a.is_inserting(), "focusing the editor starts typing");
    }

    #[test]
    fn cmd_enter_runs_like_ctrl_enter() {
        let mut a = app();
        a.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::SUPER));
        // No connection: the run path reports it instead of inserting a newline.
        assert!(matches!(&a.status, Some(Outcome::Error(e)) if e.contains("Not connected")));
        assert_eq!(a.tabs[a.tab].editor.text(), "");
    }

    #[test]
    fn tabs_open_switch_and_close() {
        let mut a = app();
        assert_eq!(a.tabs.len(), 1);
        press(&mut a, KeyCode::Char('x'));
        press(&mut a, KeyCode::Esc);
        press(&mut a, KeyCode::Char('t'));
        assert_eq!((a.tabs.len(), a.tab), (2, 1));
        assert_eq!(a.tabs[1].editor.text(), "", "new tab starts empty");
        assert!(a.is_inserting(), "new tab starts typing");
        press(&mut a, KeyCode::Esc);
        press(&mut a, KeyCode::Char('['));
        assert_eq!(a.tab, 0);
        press(&mut a, KeyCode::Char('T'));
        for _ in 0..10 {
            press(&mut a, KeyCode::Backspace);
        }
        for c in "orders".chars() {
            press(&mut a, KeyCode::Char(c));
        }
        press(&mut a, KeyCode::Enter);
        assert_eq!(a.tabs[0].name, "orders");
        assert_eq!(a.tabs[0].editor.text(), "x");
        // Closing a tab with text asks first.
        press(&mut a, KeyCode::Char('W'));
        assert!(matches!(
            a.overlay,
            Some(Overlay::Confirm {
                action: ConfirmAction::CloseTab(_),
                ..
            })
        ));
        press(&mut a, KeyCode::Char('y'));
        assert_eq!(a.tabs.len(), 1);
        // Closing the last (empty) tab leaves a fresh one.
        press(&mut a, KeyCode::Char('W'));
        assert_eq!(a.tabs.len(), 1);
    }

    #[test]
    fn query_messages_go_to_their_own_tab() {
        let mut a = app();
        let first = a.tabs[0].id;
        a.tabs[0].run_id = 7;
        a.new_tab(None);
        a.on_msg(Msg::Query {
            tab: first,
            run: 7,
            msg: QueryMsg::Event(ResultEvent::Columns(vec![tablecli_core::Column::new(
                "n", "",
            )])),
        });
        assert!(
            a.tabs[0].results().has_result_set(),
            "background tab got its results"
        );
        assert!(!a.tabs[1].results().has_result_set());
        // Stale run ids are ignored.
        a.on_msg(Msg::Query {
            tab: a.tabs[1].id,
            run: 99,
            msg: QueryMsg::Event(ResultEvent::Columns(vec![])),
        });
        assert!(!a.tabs[1].results().has_result_set());
    }

    #[test]
    fn each_statement_with_rows_gets_its_own_result_set() {
        use tablecli_core::{Column, Value};
        let mut a = app();
        let tab = a.tabs[0].id;
        a.tabs[0].run_id = 3;
        a.tabs[0].running = Some(Running {
            history: true,
            started: Instant::now(),
            canceller: None,
            total: 4,
            current: 0,
            session: 0,
            schema_changed: false,
            statements: vec![String::new(); 4],
            connection_label: String::new(),
            profile_id: None,
            adapter_id: "sqlite",
            keep_results_until: None,
            apply_error: None,
            waiting: None,
            without_transaction: false,
        });
        let send = |a: &mut App, msg: QueryMsg| a.on_msg(Msg::Query { tab, run: 3, msg });
        let ok = |rows: u64, has_result_set: bool| QueryMsg::StatementDone {
            index: 0,
            result: Ok(ExecSummary {
                has_result_set,
                rows,
                truncated: false,
                rows_affected: None,
                memory_capped: false,
                messages_dropped: 0,
            }),
            elapsed: Duration::from_millis(1),
            transaction: None,
        };
        // 1: two rows.
        send(&mut a, QueryMsg::Started { index: 0 });
        send(
            &mut a,
            QueryMsg::Event(ResultEvent::Columns(vec![Column::new("a", "")])),
        );
        send(
            &mut a,
            QueryMsg::Event(ResultEvent::Rows(vec![
                vec![Value::Int(1)].into(),
                vec![Value::Int(2)].into(),
            ])),
        );
        send(&mut a, ok(2, true));
        // 2: an UPDATE, no result set.
        send(&mut a, QueryMsg::Started { index: 1 });
        send(&mut a, ok(0, false));
        // 3: one row.
        send(&mut a, QueryMsg::Started { index: 2 });
        send(
            &mut a,
            QueryMsg::Event(ResultEvent::Columns(vec![Column::new("b", "")])),
        );
        send(
            &mut a,
            QueryMsg::Event(ResultEvent::Rows(vec![vec![Value::Int(3)].into()])),
        );
        send(&mut a, ok(1, true));
        let (sets, active) = a.tabs[0].result_sets();
        assert_eq!(sets.len(), 2);
        assert_eq!(active, 1, "the newest is shown");
        assert_eq!((sets[0].statement, sets[0].row_count()), (0, 2));
        assert_eq!((sets[1].statement, sets[1].row_count()), (2, 1));
        // 4: fails after starting a result set; earlier results stay as
        // pages, and the error is the last page, shown.
        send(&mut a, QueryMsg::Started { index: 3 });
        send(
            &mut a,
            QueryMsg::Event(ResultEvent::Columns(vec![Column::new("c", "")])),
        );
        send(
            &mut a,
            QueryMsg::StatementDone {
                index: 3,
                result: Err(Error::Query("boom".into())),
                elapsed: Duration::from_millis(1),
                transaction: None,
            },
        );
        assert_eq!(a.tabs[0].result_sets().0.len(), 2);
        assert!(matches!(&a.status, Some(Outcome::Error(e)) if e.contains("boom")));
        assert_eq!(a.tabs[0].error_page(), Some(3));
        assert_eq!((a.tabs[0].page_count(), a.tabs[0].page()), (3, 2));
        let message = a.tabs[0].view.message().map(|m| m.text.clone());
        assert!(
            message.is_some_and(|m| m.contains("Statement 4/")),
            "numbered"
        );
        a.focus = Focus::Results;
        assert_eq!(a.scope(), crate::actions::Scope::Message);
        // Switching: J and K walk the pages, the error page included.
        press(&mut a, KeyCode::Char('J'));
        assert_eq!(a.tabs[0].page(), 1);
        assert_eq!(a.scope(), crate::actions::Scope::Results, "a grid page");
        assert!(a.tabs[0].pane().is_none());
        press(&mut a, KeyCode::Char('J'));
        assert_eq!(a.tabs[0].result_sets().1, 0);
        press(&mut a, KeyCode::Char('J'));
        assert_eq!(a.tabs[0].result_sets().1, 0, "stops at the first");
        press(&mut a, KeyCode::Char('K'));
        assert_eq!(a.tabs[0].result_sets().1, 1);
        press(&mut a, KeyCode::Char('K'));
        assert_eq!(a.tabs[0].page(), 2, "back to the error page");
        assert!(a.tabs[0].pane().is_some());
        press(&mut a, KeyCode::Char('K'));
        assert_eq!(a.tabs[0].page(), 2, "stops at the last");
        // `y` on the error page copies it, as any message.
        assert_eq!(a.scope(), crate::actions::Scope::Message);
        // A new run starts from one empty set, without the error page.
        a.tabs[0].clear_results();
        assert_eq!(a.tabs[0].result_sets().0.len(), 1);
        assert!(!a.tabs[0].any_result_set());
        assert_eq!((a.tabs[0].page_count(), a.tabs[0].error_page()), (1, None));
    }

    /// A single statement that fails after some of its rows arrived: they
    /// stay as a page, and its error is the next, shown.
    #[test]
    fn rows_received_before_an_error_stay() {
        use tablecli_core::{Column, Value};
        let mut a = app();
        let tab = a.tabs[0].id;
        a.tabs[0].run_id = 3;
        a.tabs[0].running = Some(Running {
            history: true,
            started: Instant::now(),
            canceller: None,
            total: 1,
            current: 0,
            session: 0,
            schema_changed: false,
            statements: vec![String::new()],
            connection_label: String::new(),
            profile_id: None,
            adapter_id: "clickhouse",
            keep_results_until: None,
            apply_error: None,
            waiting: None,
            without_transaction: false,
        });
        let send = |a: &mut App, msg: QueryMsg| a.on_msg(Msg::Query { tab, run: 3, msg });
        send(&mut a, QueryMsg::Started { index: 0 });
        send(
            &mut a,
            QueryMsg::Event(ResultEvent::Columns(vec![Column::new("n", "")])),
        );
        send(
            &mut a,
            QueryMsg::Event(ResultEvent::Rows(vec![
                vec![Value::Int(1)].into(),
                vec![Value::Int(2)].into(),
            ])),
        );
        send(
            &mut a,
            QueryMsg::StatementDone {
                index: 0,
                result: Err(Error::Query("Code: 395. boom".into())),
                elapsed: Duration::from_millis(1),
                transaction: None,
            },
        );
        assert_eq!(a.tabs[0].result_sets().0[0].row_count(), 2, "rows kept");
        assert_eq!(a.tabs[0].error_page(), Some(0));
        assert_eq!((a.tabs[0].page_count(), a.tabs[0].page()), (2, 1));
        assert!(matches!(&a.status, Some(Outcome::Error(e)) if e.contains("boom")));
    }

    #[test]
    fn enter_on_a_restored_browse_tab_waits_for_a_connection() {
        use tablecli_core::{ObjectKind, ObjectPath};
        let mut a = app();
        let path = ObjectPath::root().child(ObjectKind::Table, "t");
        let saved = crate::view::SavedView::browse(&path, &crate::browse::Browse::new(10), &[]);
        a.tabs[0].apply_saved(&tablecli_store::SavedTab {
            name: "t".into(),
            sql: "SELECT * FROM t;".into(),
            cursor: (0, 0),
            active: true,
            view: Some(saved.to_json()),
        });
        assert!(a.tabs[0].view.message().is_some(), "the placeholder");
        a.focus = Focus::Results;
        press(&mut a, KeyCode::Enter);
        assert!(matches!(&a.status, Some(Outcome::Error(e)) if e.contains("Not connected")));
        assert_eq!(a.tabs[0].pending_view, Some(saved), "kept for later");
        assert!(a.tabs[0].running.is_none());
        // Diagrams rebuild on their own; a browse tab doesn't.
        a.rebuild_view_if_needed();
        assert!(a.tabs[0].pending_view.is_some());
    }

    #[test]
    fn an_error_with_no_rows_before_it_is_a_plain_message() {
        let mut a = app();
        a.tabs[0].running = Some(Running {
            history: false,
            started: Instant::now(),
            canceller: None,
            total: 2,
            current: 0,
            session: 0,
            schema_changed: false,
            statements: vec![String::new(); 2],
            connection_label: String::new(),
            profile_id: None,
            adapter_id: "sqlite",
            keep_results_until: None,
            apply_error: None,
            waiting: None,
            without_transaction: false,
        });
        a.on_statement_done(0, 0, Err(Error::Query("boom".into())), Duration::ZERO);
        assert_eq!(a.tabs[0].error_page(), None, "nothing to page through");
        assert_eq!(a.tabs[0].page_count(), 1);
        assert!(a.tabs[0].pane().is_some(), "the message is shown");
    }

    #[test]
    fn the_error_page_goes_when_another_view_replaces_it() {
        use tablecli_core::Column;
        let mut a = app();
        let tab = &mut a.tabs[0];
        tab.begin_result_set(0, vec![Column::new("a", "")]);
        tab.show_error_page(1, "boom".into());
        assert_eq!(tab.page_count(), 2);
        tab.show_result(0);
        assert_eq!(tab.page(), 0);
        tab.show_result(7);
        assert_eq!(tab.page(), 0, "no such page");
        tab.show_result(1);
        assert_eq!(tab.page(), 1);
        // Another message, or a diagram, isn't a page of the run.
        tab.show_message(crate::view::Tone::Success, "done");
        assert_eq!((tab.page_count(), tab.error_page()), (1, None));
        tab.show_error_page(1, "boom".into());
        tab.view = crate::view::View::Diagram(Box::new(crate::ui::diagram::tests::view(1)));
        assert_eq!(tab.error_page(), None);
        assert!(tab.pane().is_some(), "the diagram is drawn");
    }

    #[test]
    fn result_sets_are_capped() {
        use crate::tabs::MAX_RESULT_SETS;
        let mut a = app();
        for i in 0..MAX_RESULT_SETS + 5 {
            a.tabs[0].begin_result_set(i, vec![tablecli_core::Column::new("n", "")]);
        }
        let (sets, active) = a.tabs[0].result_sets();
        assert_eq!(sets.len(), MAX_RESULT_SETS);
        assert_eq!(sets[0].statement, 5, "oldest dropped");
        assert_eq!(active, MAX_RESULT_SETS - 1);
    }

    #[cfg(feature = "sqlite")]
    #[test]
    fn tabs_persist_and_restore_per_connection() {
        let dir = std::env::temp_dir().join(format!(
            "tablecli-tabs-{}-{}",
            std::process::id(),
            tablecli_store::new_profile_id()
        ));
        let session = || {
            let mut values = OptionValues::new();
            values.insert("path".into(), "/tmp/x.db".into());
            Session {
                adapter: crate::registry::by_id("sqlite").expect("sqlite adapter"),
                label: "x.db".into(),
                profile_id: None,
                values,
                adhoc_secrets: BTreeMap::new(),
                conn: None,
                connecting: false,
                removed: false,
                tabs_restored: false,
                prefetched: 0,
                prefetched_all: false,
                password_command: None,
                secrets_of: None,
            }
        };
        {
            let mut a = app();
            a.state = Some(tablecli_store::StateDb::open(&dir).expect("db"));
            a.sessions.push(session());
            a.active = Some(0);
            a.restore_tabs(0); // nothing saved: the placeholder tab adopts the session
            a.tabs[0].editor.set_text("select 1;");
            a.new_tab(Some("second".into()));
            a.tabs[1].editor.set_text("select 2;");
            // Mermaid text with no view saved: drawn from the text.
            a.new_tab(Some("er".into()));
            a.tabs[2]
                .editor
                .set_text("erDiagram\n  a {\n    int id PK\n  }\n  a ||--o{ b : a_id");
            a.select_tab(1);
            a.persist_tabs();
        }
        let mut a = app();
        a.state = Some(tablecli_store::StateDb::open(&dir).expect("db"));
        a.sessions.push(session());
        a.restore_tabs(0);
        let names: Vec<_> = a
            .tabs
            .iter()
            .map(|t| (t.name.clone(), t.editor.text()))
            .collect();
        assert_eq!(names.len(), 3, "placeholder replaced by the saved tabs");
        assert_eq!(names[1], ("second".to_owned(), "select 2;".to_owned()));
        assert_eq!(a.tab, 1, "the active tab is restored");
        let er = a.tabs[2].view.diagram().map(|v| (v.tables, v.links));
        assert_eq!(er, Some((2, 1)), "drawn from its text on restore");
        assert!(a.tabs[0].view.diagram().is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn autocomplete_suggests_and_accepts_keywords() {
        let mut a = app();
        for c in "sel".chars() {
            press(&mut a, KeyCode::Char(c));
        }
        let first = a.completion.as_ref().and_then(|c| c.selected().cloned());
        assert_eq!(first.map(|c| c.text).as_deref(), Some("select"));
        press(&mut a, KeyCode::Tab);
        assert_eq!(a.tabs[0].editor.text(), "select");
        assert!(a.completion.is_none());
        // Esc closes the popup but stays in INSERT.
        for c in " fr".chars() {
            press(&mut a, KeyCode::Char(c));
        }
        assert!(a.completion.is_some());
        press(&mut a, KeyCode::Esc);
        assert!(a.completion.is_none());
        assert!(a.is_inserting());
    }

    #[test]
    fn ctrl_w_and_ctrl_u_edit_text_instead_of_closing_tabs() {
        let mut a = app();
        a.new_tab(None);
        for c in "select some words".chars() {
            press(&mut a, KeyCode::Char(c));
        }
        a.on_key(KeyEvent::new(KeyCode::Char('w'), KeyModifiers::CONTROL));
        assert_eq!(a.tabs.len(), 2, "Ctrl+W must not close the tab");
        assert_eq!(a.tabs[a.tab].editor.text(), "select some ");
        a.on_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        assert_eq!(a.tabs[a.tab].editor.text(), "");
        a.on_key(KeyEvent::new(KeyCode::Char('t'), KeyModifiers::CONTROL));
        assert_eq!(a.tabs.len(), 2, "Ctrl+T must not open a tab");
        a.on_key(KeyEvent::new(KeyCode::Char('w'), KeyModifiers::SUPER));
        assert_eq!(a.tabs.len(), 1, "⌘W closes the (empty) tab");
    }

    /// Shell editing keys keep editing while typing; Ctrl+S and Ctrl+O,
    /// which a line editor doesn't use, save and open everywhere.
    #[test]
    fn shell_keys_edit_and_ctrl_s_saves() {
        let ctrl =
            |a: &mut App, c| a.on_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL));
        let mut a = app();
        assert!(a.is_inserting());
        let shown = a.show_catalog;
        for c in ['b', 'f', 't', 'j'] {
            ctrl(&mut a, c);
        }
        assert_eq!(a.tabs.len(), 1, "Ctrl+T doesn't open a tab");
        assert_eq!(a.show_catalog, shown, "Ctrl+B doesn't toggle the catalog");
        assert!(a.overlay.is_none(), "Ctrl+F doesn't open find");
        assert!(a.tabs[a.tab].running.is_none(), "Ctrl+J doesn't run");
        a.tabs[a.tab].editor.set_text("select 1");
        ctrl(&mut a, 's');
        assert!(
            matches!(a.overlay, Some(Overlay::Command { .. })),
            "Ctrl+S asks where to save: {:?}",
            a.overlay
        );
    }

    #[test]
    fn double_click_opens_the_clicked_cell() {
        use crossterm::event::{MouseButton, MouseEvent};
        use ratatui::buffer::Buffer;
        let mut a = app();
        let r = a.tabs[0].results_mut();
        r.set_columns(vec![tablecli_core::Column::new("n", "")]);
        r.append(
            (0..20)
                .map(|i| vec![Value::Int(i)].into_boxed_slice())
                .collect(),
        );
        let pane = Rect::new(32, 5, 68, 17);
        let inner = Rect::new(33, 6, 66, 15);
        let mut buf = Buffer::empty(Rect::new(0, 0, 100, 22));
        r.render(inner, &mut buf, &Theme::default());
        a.areas.results = pane;
        let click = MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 34,
            row: 13,
            modifiers: KeyModifiers::NONE,
        };
        a.on_event(Event::Mouse(click));
        a.on_event(Event::Mouse(click));
        match &a.overlay {
            Some(Overlay::Cell { text, .. }) => assert_eq!(text, "5"),
            other => panic!("expected the cell viewer, got {other:?}"),
        }
    }

    #[test]
    fn plain_identifiers() {
        use tablecli_core::is_bare_identifier;
        assert!(is_bare_identifier("user_id2"));
        assert!(!is_bare_identifier("UserId"));
        assert!(!is_bare_identifier("2fa"));
        assert!(!is_bare_identifier("order by"));
        assert!(!is_bare_identifier("order"), "reserved");
        assert!(!is_bare_identifier("user"), "reserved");
    }

    #[test]
    fn focus_cycles_skipping_hidden_catalog() {
        assert_eq!(Focus::Results.next(true), Focus::Catalog);
        assert_eq!(Focus::Results.next(false), Focus::Editor);
    }

    /// An app with two saved connections and one recent file in the list.
    fn app_with_connections() -> App {
        let mut a = app();
        a.state = Some(tablecli_store::StateDb::in_memory().expect("db"));
        for name in ["one", "two"] {
            let mut values = OptionValues::new();
            values.insert("path".into(), format!("/tmp/{name}.db"));
            a.sessions.push(Session {
                adapter: crate::registry::by_id("sqlite").expect("sqlite adapter"),
                label: name.into(),
                profile_id: Some(format!("id-{name}")),
                values,
                adhoc_secrets: BTreeMap::new(),
                conn: None,
                connecting: false,
                removed: false,
                tabs_restored: false,
                prefetched: 0,
                prefetched_all: false,
                password_command: None,
                secrets_of: None,
            });
        }
        let mut options = OptionValues::new();
        options.insert("path".into(), "/tmp/recent.db".into());
        a.state
            .as_ref()
            .expect("state")
            .record_opened(&tablecli_store::RecentConnection {
                profile_id: None,
                adapter: "sqlite".into(),
                label: "recent.db".into(),
                options,
                opened_at: 1,
            })
            .expect("recent");
        press(&mut a, KeyCode::Esc); // NORMAL mode
        a.open_connections();
        a
    }

    fn selected(a: &App) -> usize {
        match a.overlay {
            Some(Overlay::Connections { selected, .. }) => selected,
            _ => panic!("connections list not open: {:?}", a.overlay.is_some()),
        }
    }

    #[test]
    fn connections_selection_stops_at_the_ends() {
        let mut a = app_with_connections();
        for _ in 0..10 {
            press(&mut a, KeyCode::Down);
        }
        assert_eq!(selected(&a), 2, "three rows: stops on the last");
        press(&mut a, KeyCode::Up);
        assert_eq!(selected(&a), 1, "one press moves back up");
    }

    #[test]
    fn edit_and_delete_open_above_the_list() {
        let mut a = app_with_connections();
        press(&mut a, KeyCode::Char('e'));
        assert!(a.form.is_some(), "edit form opens");
        press(&mut a, KeyCode::Esc);
        assert!(a.form.is_none());
        assert_eq!(selected(&a), 0, "back to the list");

        press(&mut a, KeyCode::Char('d'));
        assert!(matches!(
            a.overlay,
            Some(Overlay::Confirm {
                action: ConfirmAction::DeleteSession(_),
                ..
            })
        ));
        press(&mut a, KeyCode::Esc);
        assert_eq!(selected(&a), 0, "cancel returns to the list");
        assert_eq!(a.connection_rows(None).len(), 3, "nothing deleted");

        // Recent entries: `d` removes them from the list after confirming.
        press(&mut a, KeyCode::Char('G'));
        press(&mut a, KeyCode::Char('d'));
        press(&mut a, KeyCode::Char('y'));
        assert_eq!(a.connection_rows(None).len(), 2, "recent entry removed");
        assert_eq!(selected(&a), 1, "selection stays on a row");
    }

    #[test]
    fn modal_buttons_act_like_their_keys() {
        let mut a = app_with_connections();
        a.perform(crate::actions::Action::OverlayKey('e'));
        assert!(a.form.is_some());
        a.close_form();
        a.perform(crate::actions::Action::OverlayKey('\u{1b}'));
        assert!(a.overlay.is_none(), "Esc button closes the list");
    }

    #[test]
    fn disconnect_closes_unsaved_and_keeps_saved() {
        let mut a = app_with_connections();
        let mut values = OptionValues::new();
        values.insert("path".into(), "/tmp/adhoc.db".into());
        a.sessions.push(Session {
            adapter: crate::registry::by_id("sqlite").expect("sqlite adapter"),
            label: "adhoc.db".into(),
            profile_id: None,
            values,
            adhoc_secrets: BTreeMap::new(),
            conn: None,
            connecting: false,
            removed: false,
            tabs_restored: false,
            prefetched: 0,
            prefetched_all: false,
            password_command: None,
            secrets_of: None,
        });
        a.active = Some(2);
        a.disconnect(2);
        assert!(a.sessions[2].removed, "an unsaved connection is closed");
        assert_eq!(a.active, None);
        a.disconnect(0);
        assert!(!a.sessions[0].removed, "a saved connection stays listed");
    }
}

#[cfg(all(test, feature = "sqlite"))]
mod read_only_tests {
    use super::*;
    use tablecli_core::{ConnectConfig, OptionValues};

    /// `--read-only` reaches the adapter (SQLite opens the file read-only)
    /// and the app refuses writes before sending them.
    #[tokio::test]
    async fn read_only_is_enforced_twice() {
        let dir = std::env::temp_dir().join(format!(
            "tablecli-ro-{}-{}",
            std::process::id(),
            tablecli_store::new_profile_id()
        ));
        std::fs::create_dir_all(&dir).expect("dir");
        let adapter = crate::registry::by_id("sqlite").expect("sqlite");
        let mut values = OptionValues::new();
        values.insert("path".into(), dir.join("t.db").display().to_string());
        values.insert("create".into(), "true".into());
        {
            let config = ConnectConfig::new(adapter.options(), values.clone(), Default::default())
                .expect("config");
            let conn = adapter.connect(config).await.expect("connect");
            let (sink, _rx) = RowSink::channel(None);
            conn.execute("create table t(n integer)", sink)
                .await
                .expect("setup");
            conn.close().await.expect("close");
        }
        values.remove("create");

        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            tx,
            None,
            None,
            Arc::new(tablecli_store::MemoryStore::default()),
        );
        app.read_only = true;
        app.sessions.push(Session {
            adapter,
            label: "t".into(),
            profile_id: None,
            values,
            adhoc_secrets: BTreeMap::new(),
            conn: None,
            connecting: false,
            removed: false,
            tabs_restored: false,
            prefetched: 0,
            prefetched_all: false,
            password_command: None,
            secrets_of: None,
        });
        app.ensure_connected(0);
        let msg = tokio::time::timeout(Duration::from_secs(10), rx.recv())
            .await
            .expect("connected in time")
            .expect("message");
        app.on_msg(msg);
        app.active = Some(0);
        let conn = app.sessions[0].conn.clone().expect("connected");

        // The app refuses before sending anything.
        app.run(vec!["select 1".into(), "insert into t values (1)".into()]);
        assert!(app.tabs[0].running.is_none());
        assert!(
            matches!(&app.status, Some(Outcome::Error(m)) if m.contains("INSERT")),
            "{:?}",
            app.status
        );
        assert!(app.is_read_only());

        // And the database itself would refuse it.
        let (sink, _rx) = RowSink::channel(None);
        let err = conn
            .execute("insert into t values (1)", sink)
            .await
            .expect_err("read-only file");
        assert!(err.to_string().contains("readonly"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(all(test, feature = "sqlite"))]
mod timeout_tests {
    use super::*;
    use tablecli_core::{ConnectConfig, OptionValues};

    #[tokio::test]
    async fn long_statements_are_cancelled_after_the_timeout() {
        let adapter = crate::registry::by_id("sqlite").expect("sqlite");
        let mut values = OptionValues::new();
        values.insert("path".into(), ":memory:".into());
        let config =
            ConnectConfig::new(adapter.options(), values, Default::default()).expect("config");
        let conn = adapter.connect(config).await.expect("connect");
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let endless = "with recursive c(n) as (select 1 union all select n + 1 from c) \
                       select count(*) from c";
        let started = Instant::now();
        let spec = RunSpec {
            statements: vec![endless.into(), "select 1".into()],
            limit: None,
            max_bytes: None,
            timeout: Some(Duration::from_millis(200)),
            begin: false,
            rollback_on_error: false,
            reread_after_partial: None,
            one_row_each: None,
        };
        tokio::spawn(run_statements(conn, spec, tx, (1, 1)));
        let mut error = None;
        let mut ran_second = false;
        while let Some(Msg::Query { msg, .. }) = rx.recv().await {
            match msg {
                QueryMsg::StatementDone { result: Err(e), .. } => error = Some(e.to_string()),
                QueryMsg::Started { index: 1 } => ran_second = true,
                QueryMsg::Finished => break,
                _ => {}
            }
        }
        let error = error.expect("timed out");
        assert!(error.contains("query timeout"), "{error}");
        assert!(!ran_second, "a run stops at the timed-out statement");
        assert!(started.elapsed() < Duration::from_secs(5));
    }
}

#[cfg(all(test, feature = "postgres"))]
mod pg_timeout_tests {
    use super::*;

    /// Runs only with a test Postgres (`crate::testdb`): the timeout cancels on the
    /// server, and the connection stays usable.
    #[tokio::test]
    async fn postgres_statement_is_cancelled_server_side() {
        let Some((_db, conn)) = crate::testdb::postgres().await else {
            return;
        };
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let spec = RunSpec {
            statements: vec!["select pg_sleep(30)".into()],
            limit: None,
            max_bytes: None,
            timeout: Some(Duration::from_millis(300)),
            begin: false,
            rollback_on_error: false,
            reread_after_partial: None,
            one_row_each: None,
        };
        tokio::spawn(run_statements(conn.clone(), spec, tx, (1, 1)));
        let mut error = None;
        while let Some(Msg::Query { msg, .. }) = rx.recv().await {
            match msg {
                QueryMsg::StatementDone { result: Err(e), .. } => error = Some(e.to_string()),
                QueryMsg::Finished => break,
                _ => {}
            }
        }
        assert!(error.expect("timed out").contains("query timeout"));
        let (sink, _rx) = RowSink::channel(None);
        conn.execute("select 1", sink).await.expect("still usable");
    }
}
