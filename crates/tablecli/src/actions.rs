//! Named actions: one registry for what the app can do, its keys and labels.
//!
//! The top bar, the hint bar and the `?` menu all render from [`ACTIONS`], and
//! clicks / menu selections run through [`App::perform`]. Key handling still
//! matches keys in code; the `keys` column here is what users see. This is the
//! groundwork for user-configurable keymaps (which will make the registry the
//! source of truth for dispatch too).

use crate::app::{App, ConfirmAction, Focus, Overlay};

/// Where an action applies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Scope {
    Global,
    Catalog,
    Editor,
    Results,
    /// The results pane showing an ER diagram (`:erd`).
    Diagram,
    /// The results pane showing a message (an outcome, an error).
    Message,
    /// The results pane showing a result set as a chart.
    Chart,
    /// The results pane showing a dashboard (`dashboard.rs`); on a rows
    /// page the grid's keys apply too.
    Dashboard,
    /// The results pane showing a schema diff (`:diff`).
    SchemaDiff,
}

impl Scope {
    pub(crate) fn of(focus: Focus) -> Self {
        match focus {
            Focus::Catalog => Self::Catalog,
            Focus::Editor => Self::Editor,
            Focus::Results => Self::Results,
        }
    }

    pub(crate) fn title(self) -> &'static str {
        match self {
            Self::Global => "Global",
            Self::Catalog => "Catalog",
            Self::Editor => "Editor",
            Self::Results => "Results",
            Self::Diagram => "Diagram",
            Self::Message => "Message",
            Self::Chart => "Chart",
            Self::Dashboard => "Dashboard",
            Self::SchemaDiff => "Schema diff",
        }
    }

    /// A results view other than the grid: the grid's keys don't apply.
    pub(crate) fn replaces_grid(self) -> bool {
        matches!(
            self,
            Self::Diagram | Self::Message | Self::Chart | Self::SchemaDiff
        )
    }
}

/// Everything a button, hint or menu entry can trigger.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action {
    Connections,
    NewConnection,
    History,
    SavedQueries,
    Run,
    RunAll,
    Cancel,
    Keys,
    Quit,
    FocusCatalog,
    FocusEditor,
    FocusResults,
    /// The next pane (catalog → editor → results), `Tab`.
    NextPane,
    /// The previous pane, `Shift+Tab`.
    PrevPane,
    ToggleCatalog,
    ToggleZoom,
    NewTab,
    CloseTab,
    ReopenTab,
    NextTab,
    PrevTab,
    RenameTab,
    /// Switch to tab N (from a tab bar click).
    SelectTab(usize),
    /// Close tab N (its × button or a middle-click).
    CloseTabAt(usize),
    /// A modal's button: acts as if this key was pressed in the top overlay
    /// (`\u{1b}` is Esc, `\r` is Enter).
    OverlayKey(char),
    // Catalog
    Toggle,
    OpenInTab,
    Preview,
    ShowDdl,
    Structure,
    CatalogSearch,
    CatalogMenu,
    /// The diagram of the catalog's selection: around a table, or all the
    /// tables of a connection, database or schema.
    Diagram,
    InsertName,
    Refresh,
    CopyName,
    EditConnection,
    SaveConnection,
    DeleteConnection,
    Disconnect,
    // Editor
    StartTyping,
    Find,
    FindNext,
    FindPrev,
    Command,
    SaveFile,
    OpenFile,
    ExternalEditor,
    ToggleComment,
    FormatSql,
    Explain,
    // Results
    ViewCell,
    CopyCell,
    CopyRow,
    NextResult,
    PrevResult,
    Export,
    CopyAs,
    SelectRange,
    SelectAll,
    SortColumn,
    FilterRows,
    JumpColumn,
    CountRows,
    FollowKey,
    ReferencingRows,
    HideColumn,
    /// The cursor's column sized to its widest value, or back.
    FitColumn,
    ViewRow,
    DuplicateRow,
    Columns,
    EditCell,
    AddRow,
    DeleteRows,
    UndoEdit,
    ReviewEdits,
    /// Show result set N (from a click on its label).
    ShowResult(usize),
    /// The About dialog.
    About,
    /// Opens GitHub Discussions (bottom right of the status bar).
    AskQuestion,
    ToggleTransactionMode,
    Commit,
    Rollback,
    DiagramFind,
    DiagramCopy,
    DiagramOpen,
    /// What a diagram's boxes show (its `Detail` label).
    DiagramDetail,
    /// How far around the centre a diagram goes (its `Around` label).
    DiagramSteps,
    /// The diagram around the outlined table (`◎` on a box).
    DiagramJump,
    /// The diagram as it was before the last jump (`‹ Back`).
    DiagramBack,
    /// Undoes `DiagramBack` (`Forward ›`).
    DiagramForward,
    MessageCopy,
    /// A schema diff's script in a new editor tab.
    SchemaDiffScript,
    /// A schema diff's tables alike on both sides listed, or hidden.
    SchemaDiffUnchanged,
    /// A schema diff's tables filtered by name.
    SchemaDiffFilter,
    /// A schema diff's keys to its list or its details.
    SchemaDiffSide,
    TabList,
    /// The shown result set as a chart, or back to its grid.
    ToggleChart,
    /// The chart of the shown result set (a click on `Chart`, `:chart`).
    ShowChart,
    /// The grid of the shown result set (a click on `Grid`, `:grid`).
    ShowGrid,
    /// What a chart draws across (its `Across` label).
    ChartAcross,
    /// What a chart draws up (its `Up` label).
    ChartUp,
    /// Lines or bars (its `As` label).
    ChartAs,
    /// The grid, on the row under the chart's marker.
    ChartRow,
    /// The dashboard of the connection in use (`dashboard.rs`).
    Dashboard,
    DashboardRefresh,
    DashboardRepeat,
    DashboardRowMenu,
    /// Row action N of the dashboard page shown (from the hint bar).
    DashboardRowPick(usize),
    /// The movements (`h j k l`), listed in the `?` menu with their keys;
    /// run from it, they move as the arrow does.
    MoveLeft,
    MoveDown,
    MoveUp,
    MoveRight,
}

/// Registry entry.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ActionInfo {
    pub(crate) action: Action,
    pub(crate) scope: Scope,
    /// Keys as shown to users.
    pub(crate) keys: &'static str,
    pub(crate) label: &'static str,
    /// Shown in the hint bar when its scope is focused (NORMAL mode).
    pub(crate) hint: bool,
}

const fn a(
    action: Action,
    scope: Scope,
    keys: &'static str,
    label: &'static str,
    hint: bool,
) -> ActionInfo {
    ActionInfo {
        action,
        scope,
        keys,
        label,
        hint,
    }
}

use Action as A;
use Scope as S;

pub(crate) static ACTIONS: &[ActionInfo] = &[
    // Catalog
    a(
        A::OpenInTab,
        S::Catalog,
        "⏎ o",
        "Open table in a new tab (or double-click)",
        true,
    ),
    a(
        A::Toggle,
        S::Catalog,
        "← → (h l)",
        "Collapse / expand",
        true,
    ),
    a(A::Preview, S::Catalog, "p", "Preview rows", true),
    a(A::ShowDdl, S::Catalog, "s", "Show definition (DDL)", true),
    a(
        A::Structure,
        S::Catalog,
        "I",
        "Structure: columns, keys, indexes",
        false,
    ),
    a(
        A::CatalogSearch,
        S::Catalog,
        "/",
        "Find a table by name",
        true,
    ),
    a(
        A::CatalogMenu,
        S::Catalog,
        "m, right-click",
        "Actions: count, copy name, drop…",
        true,
    ),
    // Listed in the hint bar when the selection can be drawn (`ui/mod.rs`).
    a(
        A::Diagram,
        S::Catalog,
        "a",
        "Diagram (ERD): relationships around a table, or of a database",
        false,
    ),
    a(
        A::InsertName,
        S::Catalog,
        "i",
        "Insert name into the editor",
        false,
    ),
    a(A::Refresh, S::Catalog, "r", "Refresh", false),
    a(A::CopyName, S::Catalog, "y", "Copy name", false),
    a(A::EditConnection, S::Catalog, "e", "Edit connection", true),
    a(
        A::SaveConnection,
        S::Catalog,
        "S",
        "Save ad-hoc connection",
        false,
    ),
    a(
        A::DeleteConnection,
        S::Catalog,
        "D",
        "Delete connection",
        false,
    ),
    a(
        A::Disconnect,
        S::Catalog,
        "x",
        "Disconnect (closes an unsaved one)",
        true,
    ),
    // Editor
    a(A::StartTyping, S::Editor, "i", "Type (INSERT mode)", true),
    a(A::Run, S::Editor, "r", "Run statement / selection", true),
    a(A::RunAll, S::Editor, "R", "Run all statements", true),
    a(A::Find, S::Editor, "/", "Find (then n / N; ⌘F)", false),
    a(A::FindNext, S::Editor, "n", "Next match", false),
    a(A::FindPrev, S::Editor, "N", "Previous match", false),
    a(A::SaveFile, S::Editor, "^S, :w", "Save to a file", false),
    a(A::OpenFile, S::Editor, "^O, :e", "Open a file", false),
    a(A::ExternalEditor, S::Editor, "v", "Edit in $EDITOR", false),
    a(
        A::ToggleComment,
        S::Editor,
        "#",
        "Toggle comment (Ctrl+/ in any mode)",
        false,
    ),
    a(
        A::FormatSql,
        S::Editor,
        "F, :fmt",
        "Format SQL (selection or buffer)",
        false,
    ),
    a(
        A::Explain,
        S::Editor,
        "X, :explain",
        "Explain the statement (:explain analyze runs it)",
        false,
    ),
    // Chart. The actions it shares with the grid are listed here first:
    // a key bound to one in `[keys]` takes the last entry's scope, the
    // grid's, which is the focused pane's whichever view is shown.
    a(
        A::ToggleChart,
        S::Chart,
        "p, click Grid",
        "Back to the grid",
        true,
    ),
    a(
        A::ChartAcross,
        S::Chart,
        "a, click Across",
        "Choose what goes across",
        true,
    ),
    a(
        A::ChartUp,
        S::Chart,
        "u, click Up",
        "Choose the columns drawn up (Space ticks)",
        true,
    ),
    a(A::ChartAs, S::Chart, "m, click As", "Lines or bars", true),
    a(
        A::ChartRow,
        S::Chart,
        "⏎, double-click",
        "Go to the marked row in the grid (← → or a click marks one)",
        false,
    ),
    a(
        A::Export,
        S::Chart,
        "E",
        "Export the result to CSV/TSV/JSON/Parquet",
        false,
    ),
    a(
        A::CopyAs,
        S::Chart,
        "C",
        "Copy the grid's selection as TSV/CSV/Markdown/JSON",
        false,
    ),
    a(
        A::FilterRows,
        S::Chart,
        "/",
        "Filter rows (the chart draws the rows the grid shows)",
        false,
    ),
    a(A::NextResult, S::Chart, "K", "Next result set", false),
    a(A::PrevResult, S::Chart, "J", "Previous result set", false),
    // Results
    a(A::ViewCell, S::Results, "⏎", "View cell", true),
    a(
        A::CopyCell,
        S::Results,
        "y",
        "Copy cell (or selection)",
        true,
    ),
    a(
        A::CopyRow,
        S::Results,
        "Y",
        "Copy row (selected rows)",
        false,
    ),
    a(
        A::CopyAs,
        S::Results,
        "C",
        "Copy as TSV/CSV/Markdown/JSON",
        false,
    ),
    a(
        A::SelectRange,
        S::Results,
        "V",
        "Select a range (then move; Shift+arrows, drag)",
        false,
    ),
    a(A::SelectAll, S::Results, "A", "Select all", false),
    a(
        A::SortColumn,
        S::Results,
        "s, click a header",
        "Sort by this column (again: descending, then off)",
        true,
    ),
    a(
        A::EditCell,
        S::Results,
        "e",
        "Edit the cell (a table's rows)",
        false,
    ),
    a(A::AddRow, S::Results, "a", "Add a row", false),
    a(
        A::DuplicateRow,
        S::Results,
        "D",
        "Duplicate the row (without its key)",
        false,
    ),
    a(
        A::DeleteRows,
        S::Results,
        "d",
        "Mark rows for deletion (again: unmark)",
        false,
    ),
    a(A::UndoEdit, S::Results, "u", "Undo the last change", false),
    a(
        A::ReviewEdits,
        S::Results,
        "w",
        "Review and apply changes",
        false,
    ),
    a(
        A::FollowKey,
        S::Results,
        "o",
        "Open the row a foreign key points to (→ in the header)",
        false,
    ),
    a(A::HideColumn, S::Results, "x", "Hide the column", false),
    a(
        A::ViewRow,
        S::Results,
        "r",
        "View the row, one field per line",
        false,
    ),
    a(
        A::Columns,
        S::Results,
        "X",
        "Show, hide and reorder columns",
        false,
    ),
    a(
        A::ReferencingRows,
        S::Results,
        "O",
        "Open the rows that reference this row",
        false,
    ),
    a(
        A::FilterRows,
        S::Results,
        "/",
        "Filter rows: text, col > 5, col ~ text…",
        true,
    ),
    a(
        A::CountRows,
        S::Results,
        "#",
        "Count the rows of a browsed table",
        false,
    ),
    a(
        A::JumpColumn,
        S::Results,
        "f, :col name",
        "Jump to a column by name",
        false,
    ),
    a(
        A::Export,
        S::Results,
        "E",
        "Export to CSV/TSV/JSON/Parquet",
        true,
    ),
    a(
        A::FitColumn,
        S::Results,
        "F",
        "Fit the column to its widest value (again: automatic width)",
        true,
    ),
    a(
        A::ToggleChart,
        S::Results,
        "p, click Chart",
        "Chart of the result (one with a number column)",
        true,
    ),
    a(A::NextResult, S::Results, "K", "Next result set", false),
    a(A::PrevResult, S::Results, "J", "Previous result set", false),
    // Diagram (`:erd`)
    a(A::DiagramFind, S::Diagram, "/", "Find a table", true),
    a(
        A::DiagramOpen,
        S::Diagram,
        "⏎",
        "Open the outlined table (or double-click it)",
        true,
    ),
    a(
        A::DiagramDetail,
        S::Diagram,
        "d, click Detail",
        "Level of detail: columns, keys only, or names only",
        true,
    ),
    a(
        A::DiagramSteps,
        S::Diagram,
        "s, click Around",
        "Steps around the centre: 1, 2, or the whole diagram",
        true,
    ),
    a(
        A::DiagramJump,
        S::Diagram,
        "a, click ◎ on a box",
        "Jump: the diagram around the outlined table",
        true,
    ),
    a(
        A::DiagramBack,
        S::Diagram,
        "b, click ‹ Back",
        "Back to the previous centre, level and place",
        true,
    ),
    a(
        A::DiagramForward,
        S::Diagram,
        "f, click Forward ›",
        "Forward again after going back",
        false,
    ),
    a(
        A::DiagramCopy,
        S::Diagram,
        "y",
        "Copy the Mermaid text",
        true,
    ),
    // Schema diff (`:diff`)
    a(
        A::SchemaDiffScript,
        S::SchemaDiff,
        "s",
        "Schema diff: the script that turns the left side into the right one, in a new tab (not run)",
        true,
    ),
    a(
        A::SchemaDiffUnchanged,
        S::SchemaDiff,
        "u",
        "Show or hide the tables alike on both sides",
        true,
    ),
    a(
        A::SchemaDiffFilter,
        S::SchemaDiff,
        "/",
        "Filter the tables by name (Enter keeps it, Esc clears it)",
        true,
    ),
    a(
        A::SchemaDiffSide,
        S::SchemaDiff,
        "Tab ⏎ h l",
        "Keys to the details (j k scroll them) or back to the list",
        false,
    ),
    // Message (an outcome or an error in the results pane)
    a(A::MessageCopy, S::Message, "y", "Copy the message", true),
    // Dashboard
    a(
        A::DashboardRefresh,
        S::Dashboard,
        "r, click ↻",
        "Read the page again",
        true,
    ),
    a(
        A::DashboardRepeat,
        S::Dashboard,
        "R, click the switch",
        "Repeat the page every 5 s while shown (again: stop)",
        true,
    ),
    a(
        A::DashboardRowMenu,
        S::Dashboard,
        "m, right-click",
        "Actions on the row: cancel its query, end its session…",
        true,
    ),
    // Global
    a(A::Connections, S::Global, "c", "Connections", false),
    a(A::NewConnection, S::Global, "n", "New connection", false),
    a(A::History, S::Global, "H", "History", false),
    a(
        A::SavedQueries,
        S::Global,
        "L, :save name",
        "Saved queries",
        false,
    ),
    a(A::Run, S::Global, "^⏎ ⌥⏎ F5", "Run (any mode)", false),
    a(
        A::Cancel,
        S::Global,
        "Esc ^C",
        "Cancel running query",
        false,
    ),
    a(A::FocusCatalog, S::Global, "1", "Focus catalog", false),
    a(A::FocusEditor, S::Global, "2", "Focus editor", false),
    a(A::FocusResults, S::Global, "3", "Focus results", false),
    a(A::NextPane, S::Global, "Tab", "Next pane", false),
    a(A::PrevPane, S::Global, "⇧Tab", "Previous pane", false),
    a(
        A::ToggleCatalog,
        S::Global,
        "B ⌘B",
        "Show / hide catalog",
        false,
    ),
    a(
        A::ToggleZoom,
        S::Global,
        "z",
        "Zoom the focused pane / back",
        false,
    ),
    a(A::NewTab, S::Global, "t ⌘T", "New tab", false),
    a(A::CloseTab, S::Global, "W ⌘W, ×", "Close tab", false),
    a(
        A::ReopenTab,
        S::Global,
        "U, :reopen",
        "Reopen the last closed tab",
        false,
    ),
    a(
        A::RenameTab,
        S::Global,
        "T, double-click tab",
        "Rename tab",
        false,
    ),
    a(
        A::ToggleTransactionMode,
        S::Global,
        "M",
        "Auto-commit / manual commit",
        false,
    ),
    a(
        A::Commit,
        S::Global,
        ":commit",
        "Commit the transaction",
        false,
    ),
    a(
        A::Rollback,
        S::Global,
        ":rollback",
        "Roll back the transaction",
        false,
    ),
    a(A::NextTab, S::Global, "]", "Next tab", false),
    a(A::PrevTab, S::Global, "[", "Previous tab", false),
    a(
        A::TabList,
        S::Global,
        "', :tabs",
        "List every tab, go to one",
        false,
    ),
    a(
        A::Dashboard,
        S::Global,
        "F10, :dashboard",
        "Dashboard: sessions, locks, activity of the connection",
        false,
    ),
    a(
        A::Command,
        S::Global,
        ":",
        "Command palette: every command and action",
        true,
    ),
    a(A::Keys, S::Global, "?", "Keys", true),
    a(
        A::About,
        S::Global,
        "click tablecli",
        "About: version, links, licence",
        false,
    ),
    a(
        A::AskQuestion,
        S::Global,
        "click Ask a question",
        "Ask a question (GitHub Discussions)",
        false,
    ),
    a(A::Quit, S::Global, "q ^C", "Quit", true),
    // The movements, last in the `?` menu's global keys: `move_left` …
    // in `[keys]` give them other keys (`keymap::Move`), which stand for
    // `h j k l` where they arrive.
    a(A::MoveLeft, S::Global, "← h", "Move left", false),
    a(A::MoveDown, S::Global, "↓ j", "Move down", false),
    a(A::MoveUp, S::Global, "↑ k", "Move up", false),
    a(A::MoveRight, S::Global, "→ l", "Move right", false),
];

/// How the run shortcut is shown: Ctrl+Enter where the terminal tells it
/// apart from Enter, else Alt+Enter (Option+Enter with Option as Meta).
pub(crate) fn run_key() -> &'static str {
    if crate::terminal::keyboard_enhanced() {
        "^⏎"
    } else {
        "⌥⏎"
    }
}

/// [`run_key`] spelled out.
pub(crate) fn run_key_long() -> &'static str {
    if crate::terminal::keyboard_enhanced() {
        "Ctrl+Enter"
    } else {
        "Alt+Enter"
    }
}

/// Buttons in the top bar: action, label, key (shown as `Label (key)`).
pub(crate) static TOP_BAR: &[(Action, &str, &str)] = &[
    (A::Connections, "Connections", "c"),
    (A::History, "History", "H"),
    (A::Dashboard, "Dashboard", "F10"),
    // The key is filled in when drawn ([`run_key`]).
    (A::Run, "▶ Run", "⌥⏎"),
    (A::Keys, "Keys", "?"),
];

/// Short label and key for an action in the hint bar (`Label (key)`).
pub(crate) fn hint_text(info: &ActionInfo) -> (&'static str, &'static str) {
    match info.action {
        A::OpenInTab => ("Open", "⏎"),
        A::Toggle => ("Expand", "←→"),
        A::Preview => ("Preview", "p"),
        A::ShowDdl => ("DDL", "s"),
        A::CatalogMenu => ("Actions", "m"),
        A::EditConnection => ("Edit", "e"),
        A::Disconnect => ("Disconnect", "x"),
        A::StartTyping => ("Type", "i"),
        A::Run => ("Run", "r"),
        A::RunAll => ("Run all", "R"),
        A::ViewCell => ("View", "⏎"),
        A::CopyCell => ("Copy", "y"),
        A::Export => ("Export", "E"),
        A::FitColumn => ("Fit", "F"),
        A::SortColumn => ("Sort", "s"),
        A::FilterRows => ("Filter", "/"),
        A::CatalogSearch => ("Find", "/"),
        A::Keys => ("Keys", "?"),
        A::Command => ("Commands", ":"),
        A::Quit => ("Quit", "q ^C"),
        A::ToggleChart if info.scope == S::Chart => ("Grid", "p"),
        A::ChartAcross => ("Across", "a"),
        A::ChartUp => ("Up", "u"),
        A::ChartAs => ("As", "m"),
        A::ToggleChart => ("Chart", "p"),
        A::DashboardRefresh => ("Refresh", "r"),
        A::DashboardRepeat => ("Repeat", "R"),
        A::DashboardRowMenu => ("Actions", "m"),
        A::DiagramDetail => ("Detail", "d"),
        A::DiagramSteps => ("Around", "s"),
        A::DiagramJump => ("Jump", "a"),
        A::DiagramBack => ("Back", "b"),
        A::SchemaDiffScript => ("Script", "s"),
        A::SchemaDiffUnchanged => ("Alike", "u"),
        A::SchemaDiffFilter => ("Filter", "/"),
        _ => (info.label, info.keys),
    }
}

/// Actions for the `?` menu: the focused pane's, the global ones, then
/// the other panes'.
pub(crate) fn menu_entries(scope: Scope) -> Vec<&'static ActionInfo> {
    let mut order = vec![scope, Scope::Global];
    order.extend(
        [Scope::Catalog, Scope::Editor, Scope::Results]
            .into_iter()
            .filter(|s| *s != scope && !(scope.replaces_grid() && *s == Scope::Results)),
    );
    order
        .into_iter()
        .flat_map(|s| ACTIONS.iter().filter(move |i| i.scope == s))
        .collect()
}

/// Hint-bar entries for the focused pane.
pub(crate) fn hints(scope: Scope) -> impl Iterator<Item = &'static ActionInfo> {
    ACTIONS
        .iter()
        .filter(move |i| i.hint && i.scope == scope)
        .chain(
            ACTIONS
                .iter()
                .filter(|i| i.hint && i.scope == Scope::Global),
        )
}

impl App {
    /// Whose keys apply: the focused pane's, or the diagram's when the
    /// results pane shows one.
    pub(crate) fn scope(&self) -> Scope {
        if self.focus == Focus::Results
            && let Some(scope) = self.tabs[self.tab].pane_scope()
        {
            scope
        } else {
            Scope::of(self.focus)
        }
    }

    /// Runs an action (from a click, the `?` menu, or a key handler).
    pub(crate) fn perform(&mut self, action: Action) {
        match action {
            A::Connections => self.open_connections(),
            A::NewConnection => self.open_new_form(),
            A::History => self.open_history(),
            A::SavedQueries => self.open_saved(),
            A::Run => self.run_selection(),
            A::RunAll => self.run_all(),
            A::Cancel => self.cancel(),
            A::Keys => self.open_keys(),
            A::Quit => {
                self.push_overlay(Overlay::Confirm {
                    message: self.quit_message(),
                    action: ConfirmAction::Quit,
                });
            }
            A::FocusCatalog => self.set_focus(Focus::Catalog),
            A::FocusEditor => self.set_focus(Focus::Editor),
            A::FocusResults => self.set_focus(Focus::Results),
            A::NextPane => self.cycle_focus(),
            A::PrevPane => self.cycle_focus_back(),
            A::ToggleCatalog => self.toggle_catalog(),
            A::ToggleZoom => self.toggle_zoom(),
            A::ReopenTab => self.reopen_tab(),
            A::NewTab => {
                self.new_tab(None);
            }
            A::CloseTab => self.request_close_tab(self.tab),
            A::RenameTab => self.rename_tab(self.tab),
            A::NextTab => self.next_tab(),
            A::PrevTab => self.prev_tab(),
            A::TabList => self.open_tab_list(),
            A::SelectTab(i) => self.select_tab(i),
            A::CloseTabAt(i) => self.request_close_tab(i),
            A::OverlayKey(c) => {
                use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
                let code = match c {
                    '\u{1b}' => KeyCode::Esc,
                    '\r' => KeyCode::Enter,
                    c => KeyCode::Char(c),
                };
                self.on_overlay_key(KeyEvent::new(code, KeyModifiers::NONE));
            }
            A::Toggle => {
                if let Some(request) = self.catalog.toggle() {
                    self.spawn_load(request);
                }
            }
            A::OpenInTab => self.open_selected_in_tab(),
            A::Preview => self.preview_selected(),
            A::ShowDdl => self.show_selected_ddl(),
            A::Structure => self.show_selected_structure(),
            A::CatalogSearch => self.open_catalog_search(),
            A::CatalogMenu => self.open_catalog_menu(),
            A::Diagram => self.open_diagram_of_selection(),
            A::InsertName => self.insert_selected_name(),
            A::Refresh => {
                if let Some(request) = self.catalog.refresh_selected() {
                    self.spawn_load(request);
                }
            }
            A::CopyName => {
                self.run_catalog_action(crate::catalog_menu::MenuAction::CopyName);
            }
            A::EditConnection => self.open_edit_form(),
            A::SaveConnection => self.open_save_form(),
            A::DeleteConnection => self.confirm_delete(),
            A::Disconnect => self.disconnect_selected(),
            A::StartTyping => self.set_focus(Focus::Editor),
            A::Find => self.open_find(),
            A::FindNext => self.find_next(true),
            A::FindPrev => self.find_next(false),
            A::SaveFile => match self.tabs[self.tab].file {
                Some(_) => self.write_file(None, false),
                None => self.open_palette_with("w "),
            },
            A::OpenFile => self.open_palette_with("e "),
            A::Command => self.open_palette(),
            A::ExternalEditor => self.request_external_edit(),
            A::ToggleComment => self.tabs[self.tab].editor.toggle_comment(),
            A::FormatSql => self.format_sql(),
            A::Explain => self.explain(false),
            A::ViewCell => self.view_cell(),
            A::CopyCell => self.copy_cell(),
            A::CopyRow => self.copy_row(),
            A::Export => self.prompt_export(),
            A::CopyAs => self.push_overlay(crate::app::Overlay::CopyAs),
            A::SelectRange => self.tabs[self.tab].results_mut().toggle_selection(),
            A::SelectAll => self.tabs[self.tab].results_mut().select_all(),
            A::SortColumn => self.sort_results(None),
            A::FilterRows => self.open_filter(),
            A::ReferencingRows => self.open_referencing(),
            A::HideColumn => self.hide_column(),
            A::FitColumn => self.fit_column(),
            A::ViewRow => self.view_row(),
            A::DuplicateRow => self.duplicate_row(),
            A::Columns => self.open_columns(),
            A::JumpColumn => self.open_jump_column(),
            A::CountRows => self.browse_count(),
            A::FollowKey => self.follow_foreign_key(),
            A::EditCell => self.edit_cell(),
            A::AddRow => self.add_row(),
            A::DeleteRows => self.delete_rows(),
            A::UndoEdit => self.undo_edit(),
            A::ReviewEdits => self.review_edits(),
            A::DiagramFind
            | A::DiagramCopy
            | A::DiagramOpen
            | A::DiagramDetail
            | A::DiagramSteps
            | A::DiagramJump
            | A::DiagramBack
            | A::DiagramForward
                if self.tabs[self.tab].view.diagram().is_none() =>
            {
                self.status = Some(crate::app::Outcome::Error(
                    "No diagram in this tab: :erd draws one".into(),
                ));
            }
            A::DiagramFind => self.open_diagram_find(),
            A::DiagramCopy => self.copy_diagram(),
            A::DiagramOpen => self.open_diagram_table(),
            A::DiagramDetail => self.open_diagram_choose(crate::erd::Choose::Detail),
            A::DiagramSteps => self.open_diagram_choose(crate::erd::Choose::Steps),
            A::DiagramJump => self.diagram_jump(),
            A::DiagramBack => self.diagram_back(false),
            A::DiagramForward => self.diagram_back(true),
            A::SchemaDiffScript
            | A::SchemaDiffUnchanged
            | A::SchemaDiffFilter
            | A::SchemaDiffSide => self.schema_diff_action(action),
            A::MessageCopy if self.tabs[self.tab].dashboard_shown().is_some() => {
                match self.tabs[self.tab]
                    .dashboard_shown()
                    .and_then(|d| d.message_text())
                {
                    Some(text) => self.copy(&text, "the page"),
                    None => self.copy_cell(),
                }
            }
            A::MessageCopy => match self.tabs[self.tab].message_text() {
                Some(text) => {
                    let text = text.to_owned();
                    self.copy(&text, "the message");
                }
                None => {
                    self.status = Some(crate::app::Outcome::Error(
                        "No message in this tab to copy".into(),
                    ));
                }
            },
            A::NextResult => {
                self.tabs[self.tab].switch_result(1);
                self.dashboard_if_needed();
            }
            A::PrevResult => {
                self.tabs[self.tab].switch_result(-1);
                self.dashboard_if_needed();
            }
            A::Dashboard => self.open_dashboard(),
            A::DashboardRefresh => self.dashboard_refresh(),
            A::DashboardRepeat => self.dashboard_toggle_repeat(),
            A::DashboardRowMenu => self.open_row_actions(),
            A::DashboardRowPick(i) => self.pick_row_action(i),
            A::About => self.push_overlay(crate::app::Overlay::About),
            A::AskQuestion => self.open_link(&crate::ui::about::discussions_url()),
            A::ToggleTransactionMode => self.toggle_transaction_mode(),
            A::Commit => self.end_transaction(true),
            A::Rollback => self.end_transaction(false),
            A::ShowResult(i) => {
                self.tabs[self.tab].show_result(i);
                self.set_focus(Focus::Results);
                self.dashboard_if_needed();
            }
            A::ToggleChart => self.toggle_chart(),
            A::ShowChart => self.show_chart(true),
            A::ShowGrid => {
                self.show_chart(false);
                self.set_focus(Focus::Results);
            }
            A::ChartAcross => self.open_chart_pick(crate::chart::Pick::Across),
            A::ChartUp => self.open_chart_pick(crate::chart::Pick::Up),
            A::ChartAs => self.open_chart_pick(crate::chart::Pick::As),
            A::ChartRow => self.chart_row(),
            A::MoveLeft | A::MoveDown | A::MoveUp | A::MoveRight => {
                use crossterm::event::{KeyEvent, KeyModifiers};
                if let Some(m) = crate::keymap::Move::from_action(action) {
                    self.on_key(KeyEvent::new(m.arrow(), KeyModifiers::NONE));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn top_bar_entries_have_keys() {
        for (_, label, key) in TOP_BAR {
            assert!(!label.is_empty() && !key.is_empty());
        }
    }

    #[test]
    fn menu_lists_pane_actions_first() {
        let entries = menu_entries(Scope::Results);
        assert_eq!(entries[0].scope, Scope::Results);
        assert!(entries.iter().any(|e| e.action == Action::Quit));
    }
}
