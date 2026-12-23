//! What a tab's results pane shows, behind one interface (ADR 0015): each
//! view draws itself, scrolls, takes keys and clicks, names its scope for
//! the `?` menu and says how to rebuild itself after a restart. Views
//! never see the [`App`](crate::app::App): their handlers return
//! [`Handled`], and the app performs any action they ask for.
//!
//! [`Scroll`] is the shared part of every view larger than the pane: an
//! offset and a viewport, kept inside the content, with the same keys,
//! wheel and scrollbars everywhere.

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::Span;
use ratatui::widgets::{Paragraph, Wrap};

use crate::actions::{Action, Scope};
use crate::ui::theme::Theme;

/// What a view did with a key or a click.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Handled {
    /// Not for this view: the app goes on with its own handling.
    No,
    /// Done.
    Yes,
    /// The app should perform this action.
    Do(Action),
}

/// A scroll direction: rows (vertical) or columns (horizontal).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Axis {
    Rows,
    Cols,
}

/// One scrollbar's state: (positions in total, first shown, shown).
pub(crate) type Bar = (usize, usize, usize);

/// What a tab's results pane shows. Exactly one at a time.
#[derive(Debug, Default)]
pub(crate) enum View {
    /// The tab's result sets (or, before any, a hint); the grid's code
    /// lives in `ui/results.rs` and `tabs.rs`.
    #[default]
    Grid,
    /// A message: a statement's outcome, an error. Scrolls when long.
    Text(TextView),
    /// An ER diagram (`:erd`, `erd.rs`; drawn by `ui/diagram.rs`).
    Diagram(Box<crate::erd::DiagramView>),
    /// Two schemas compared (`:diff`, `schema_diff.rs`).
    SchemaDiff(Box<crate::schema_diff::DiffView>),
}

impl View {
    /// The view behind [`PaneView`]; `None` for the grid, which has its
    /// own code paths until it moves in (17.10).
    pub(crate) fn pane(&mut self) -> Option<&mut dyn PaneView> {
        match self {
            Self::Grid => None,
            Self::Text(t) => Some(t),
            Self::Diagram(d) => Some(d.as_mut()),
            Self::SchemaDiff(d) => Some(d.as_mut()),
        }
    }

    /// The diagram shown, if this is one.
    pub(crate) fn diagram(&self) -> Option<&crate::erd::DiagramView> {
        match self {
            Self::Diagram(d) => Some(d),
            _ => None,
        }
    }

    pub(crate) fn diagram_mut(&mut self) -> Option<&mut crate::erd::DiagramView> {
        match self {
            Self::Diagram(d) => Some(d),
            _ => None,
        }
    }

    /// The view's scope for the `?` menu; `None` for the grid.
    pub(crate) fn scope(&self) -> Option<Scope> {
        match self {
            Self::Grid => None,
            Self::Text(t) => Some(t.scope()),
            Self::Diagram(d) => Some(d.scope()),
            Self::SchemaDiff(d) => Some(d.scope()),
        }
    }

    /// How to rebuild this view after a restart, if it's saved.
    pub(crate) fn saved(&self) -> Option<SavedView> {
        match self {
            Self::Grid => None,
            Self::Text(t) => t.saved(),
            Self::Diagram(d) => d.saved(),
            Self::SchemaDiff(d) => d.saved(),
        }
    }

    /// The message's text, if this is one.
    pub(crate) fn message_text(&self) -> Option<&str> {
        match self {
            Self::Text(t) => Some(&t.text),
            Self::Grid | Self::Diagram(_) | Self::SchemaDiff(_) => None,
        }
    }

    /// The message shown, if this is one.
    #[cfg(test)]
    pub(crate) fn message(&self) -> Option<&TextView> {
        match self {
            Self::Text(t) => Some(t),
            Self::Grid | Self::Diagram(_) | Self::SchemaDiff(_) => None,
        }
    }
}

/// How a message reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tone {
    Error,
    Success,
}

/// A message in the results pane, wrapped to the pane's width; scrolls
/// when longer than the pane.
#[derive(Debug, Clone)]
pub(crate) struct TextView {
    pub(crate) text: String,
    pub(crate) tone: Tone,
    pub(crate) scroll: Scroll,
    /// At the width last drawn: the wrapped rows before each line of the
    /// text, and the total last (so a frame draws only what's visible).
    wrapped: (u16, Vec<usize>),
    /// Where each line starts in `text`, in bytes.
    line_starts: Vec<usize>,
}

impl TextView {
    pub(crate) fn new(tone: Tone, text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            tone,
            scroll: Scroll::default(),
            wrapped: (0, vec![0]),
            line_starts: Vec::new(),
        }
    }

    fn style(&self, theme: &Theme) -> Style {
        match self.tone {
            Tone::Error => theme.error,
            Tone::Success => theme.success,
        }
    }

    fn paragraph<'a>(
        &self,
        text: impl Into<ratatui::text::Text<'a>>,
        theme: &Theme,
    ) -> Paragraph<'a> {
        Paragraph::new(text)
            .style(self.style(theme))
            .wrap(Wrap { trim: false })
    }

    /// Content size: the pane's width, the wrapped lines.
    fn content(&self) -> (usize, usize) {
        let rows = self.wrapped.1.last().copied().unwrap_or(0);
        (self.scroll.viewport.0, rows)
    }
}

impl PaneView for TextView {
    fn title(&self, _theme: &Theme) -> Vec<Span<'static>> {
        vec![Span::raw(" [3] Results ")]
    }

    fn scope(&self) -> Scope {
        Scope::Message
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme) {
        use ratatui::widgets::Widget;
        if self.wrapped.0 != area.width || self.wrapped.1.len() == 1 {
            // Wrapping is the costly part: each line once per width.
            let mut starts = Vec::with_capacity(self.text.len() / 40 + 2);
            let mut bytes = Vec::with_capacity(starts.capacity());
            let mut rows = 0;
            starts.push(0);
            for line in self.text.lines() {
                // `lines` hands out slices of `text`: their offset is the start.
                bytes.push(line.as_ptr() as usize - self.text.as_ptr() as usize);
                rows += self.paragraph(line, theme).line_count(area.width).max(1);
                starts.push(rows);
            }
            self.wrapped = (area.width, starts);
            self.line_starts = bytes;
        }
        self.scroll.viewport = (usize::from(area.width), usize::from(area.height));
        self.scroll.clamp(self.content());
        // Only the lines from the one holding the top row, as many as fill
        // the pane (each takes at least a row).
        let top = self.scroll.offset.1;
        let starts = &self.wrapped.1;
        let first = starts.partition_point(|&s| s <= top).saturating_sub(1);
        let skip = u16::try_from(top - starts[first]).unwrap_or(u16::MAX);
        let from = self
            .line_starts
            .get(first)
            .copied()
            .unwrap_or(self.text.len());
        let shown: Vec<ratatui::text::Line<'_>> = self.text[from..]
            .lines()
            .take(usize::from(area.height) + 1)
            .map(ratatui::text::Line::raw)
            .collect();
        self.paragraph(shown, theme)
            .scroll((skip, 0))
            .render(area, buf);
    }

    fn bars(&self) -> [Option<Bar>; 2] {
        self.scroll.bars(self.content())
    }

    fn scroll_by(&mut self, _dx: isize, dy: isize) {
        let content = self.content();
        self.scroll.by(0, dy, content);
    }

    fn jump(&mut self, axis: Axis, index: usize) {
        let content = self.content();
        self.scroll.jump(axis, index, content);
    }

    fn on_key(&mut self, key: &KeyEvent) -> Handled {
        if key.code == KeyCode::Char('y') && key.modifiers.is_empty() {
            return Handled::Do(Action::MessageCopy);
        }
        let content = self.content();
        if self.scroll.key(key, content) {
            Handled::Yes
        } else {
            Handled::No
        }
    }
}

/// How to rebuild a tab's view after a restart, saved with the tab as
/// JSON (`state.db` keeps it opaque). Messages and grids aren't saved:
/// results aren't kept, and an error only means something next to its run.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum SavedView {
    /// `:erd`: the database or schema drawn, the tables asked for (a
    /// table and its steps, for a diagram drawn around one), and the level
    /// of detail when it isn't the one the diagram opens at. Each field
    /// added after 0.1.0 is optional, so tabs saved by 0.1.0 restore.
    Diagram {
        parent: Vec<SavedSegment>,
        #[serde(default)]
        tables: Vec<SavedPick>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
    /// A table opened from the catalog (`browse.rs`): its filter and sort,
    /// and with a filter the columns it needs to become a `WHERE`.
    Browse {
        table: Vec<SavedSegment>,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        filter: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sort: Option<SavedSort>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        columns: Vec<SavedColumn>,
    },
    /// The connection's dashboard (`dashboard.rs`), on the page shown. It
    /// asks nothing of the server until it is shown again.
    Dashboard {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        page: Option<String>,
    },
}

/// A browsed table's sort.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct SavedSort {
    pub(crate) column: String,
    #[serde(default)]
    pub(crate) descending: bool,
}

/// A column of a browsed table, for its filter.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct SavedColumn {
    pub(crate) name: String,
    #[serde(default, rename = "type")]
    pub(crate) type_name: String,
}

/// What a saved browse tab shows: the table, filter, sort and columns.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct BrowseState {
    pub(crate) path: tablecli_core::ObjectPath,
    pub(crate) filter: String,
    pub(crate) sort: Option<(String, bool)>,
    pub(crate) columns: Vec<tablecli_core::Column>,
}

/// A step of a saved path: its kind (`ObjectKind::name`) and name.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct SavedSegment {
    /// `database`, `schema`, `table`, … (see `ObjectKind::name`).
    pub(crate) kind: String,
    pub(crate) name: String,
}

/// A table named in `:erd name …` (`neighbours`: `name+`; `steps`: how
/// many `+`, written only past one, so that a tab saved with one step
/// reads as it did in 0.1.0, and 0.1.0 reads a tab saved with two as one
/// step around the same table).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct SavedPick {
    pub(crate) name: String,
    #[serde(default)]
    pub(crate) neighbours: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) steps: Option<usize>,
}

impl SavedView {
    /// A dashboard tab, showing `page`.
    pub(crate) fn dashboard(page: Option<String>) -> Self {
        Self::Dashboard { page }
    }

    pub(crate) fn diagram(
        parent: &tablecli_core::ObjectPath,
        picks: &[tablecli_core::erd::Pick],
    ) -> Self {
        Self::diagram_at(parent, picks, None)
    }

    /// A diagram saved at `detail` (`None`: at the level it opens at).
    pub(crate) fn diagram_at(
        parent: &tablecli_core::ObjectPath,
        picks: &[tablecli_core::erd::Pick],
        detail: Option<crate::erd::Detail>,
    ) -> Self {
        use tablecli_core::ObjectKind;
        Self::Diagram {
            parent: parent
                .segments()
                .iter()
                .map(|s| SavedSegment {
                    kind: match s.kind {
                        ObjectKind::Schema => "schema",
                        _ => "database",
                    }
                    .to_owned(),
                    name: s.name.clone(),
                })
                .collect(),
            tables: picks
                .iter()
                .map(|p| SavedPick {
                    name: p.name.clone(),
                    neighbours: p.steps > 0,
                    steps: (p.steps > 1).then_some(p.steps),
                })
                .collect(),
            detail: detail.map(|d| d.name().to_owned()),
        }
    }

    /// The level a diagram was saved at; `None` for the one it opens at
    /// (or a level this build doesn't know).
    pub(crate) fn diagram_detail(&self) -> Option<crate::erd::Detail> {
        match self {
            Self::Diagram {
                detail: Some(d), ..
            } => crate::erd::Detail::from_name(d),
            _ => None,
        }
    }

    /// A diagram's database or schema and tables; `None` for a path with
    /// a kind this build doesn't know.
    pub(crate) fn as_diagram(
        &self,
    ) -> Option<(tablecli_core::ObjectPath, Vec<tablecli_core::erd::Pick>)> {
        use tablecli_core::{ObjectKind, ObjectPath};
        let Self::Diagram { parent, tables, .. } = self else {
            return None;
        };
        let mut path = ObjectPath::root();
        for s in parent {
            let kind = match s.kind.as_str() {
                "schema" => ObjectKind::Schema,
                "database" => ObjectKind::Database,
                _ => return None,
            };
            path = path.child(kind, &s.name);
        }
        let picks = tables
            .iter()
            .map(|p| {
                let steps = p.steps.unwrap_or(usize::from(p.neighbours));
                tablecli_core::erd::Pick::new(&p.name, steps)
            })
            .collect();
        Some((path, picks))
    }

    /// A browsed table as saved: columns only with a filter (it needs
    /// them; else the run brings them).
    pub(crate) fn browse(
        path: &tablecli_core::ObjectPath,
        browse: &crate::browse::Browse,
        columns: &[tablecli_core::Column],
    ) -> Self {
        let filtered = !browse.filter.trim().is_empty();
        Self::Browse {
            table: path
                .segments()
                .iter()
                .map(|s| SavedSegment {
                    kind: s.kind.name().to_owned(),
                    name: s.name.clone(),
                })
                .collect(),
            filter: browse.filter.clone(),
            sort: browse.sort.as_ref().map(|(column, descending)| SavedSort {
                column: column.clone(),
                descending: *descending,
            }),
            columns: if filtered {
                columns
                    .iter()
                    .map(|c| SavedColumn {
                        name: c.name.clone(),
                        type_name: c.type_name.clone(),
                    })
                    .collect()
            } else {
                Vec::new()
            },
        }
    }

    /// A browsed table's state; `None` for another view or a path with a
    /// kind this build doesn't know.
    pub(crate) fn as_browse(&self) -> Option<BrowseState> {
        let Self::Browse {
            table,
            filter,
            sort,
            columns,
        } = self
        else {
            return None;
        };
        let mut path = tablecli_core::ObjectPath::root();
        for s in table {
            path = path.child(tablecli_core::ObjectKind::from_name(&s.kind)?, &s.name);
        }
        path.last()?;
        Some(BrowseState {
            path,
            filter: filter.clone(),
            sort: sort.as_ref().map(|s| (s.column.clone(), s.descending)),
            columns: columns
                .iter()
                .map(|c| tablecli_core::Column::new(&c.name, &c.type_name))
                .collect(),
        })
    }

    pub(crate) fn to_json(&self) -> String {
        // A plain enum of strings and bools: serialising can't fail.
        serde_json::to_string(self).unwrap_or_default()
    }

    /// `None` for JSON this build doesn't understand (a newer kind): the
    /// caller keeps the text as it is.
    pub(crate) fn from_json(text: &str) -> Option<Self> {
        serde_json::from_str(text).ok()
    }
}

/// What every view offers the results pane.
pub(crate) trait PaneView {
    /// The pane title after ` [3] `.
    fn title(&self, theme: &Theme) -> Vec<Span<'static>>;
    /// Whose actions the `?` menu and the hint bar list.
    fn scope(&self) -> Scope;
    /// Draws the visible part into `area` (inside the pane's border),
    /// remembering its size and keeping the scroll inside the content.
    fn render(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme);
    /// The scrollbars: rows, then columns; `None` where nothing is hidden.
    fn bars(&self) -> [Option<Bar>; 2];
    /// The wheel: columns and rows.
    fn scroll_by(&mut self, dx: isize, dy: isize);
    /// A click on a scrollbar: show from `index` on that axis.
    fn jump(&mut self, axis: Axis, index: usize);
    /// A key while the pane has the focus (NORMAL mode).
    fn on_key(&mut self, _key: &KeyEvent) -> Handled {
        Handled::No
    }
    /// A click at screen cell (`x`, `y`) inside the pane's `area`.
    fn on_click(&mut self, _area: Rect, _x: u16, _y: u16, _double: bool) -> Handled {
        Handled::No
    }
    /// How to rebuild this view after a restart; `None`: it isn't saved.
    fn saved(&self) -> Option<SavedView> {
        None
    }
}

/// Offset and viewport of content larger than the pane, as (columns,
/// rows). The content size is passed in, as views know it best.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Scroll {
    /// The first column and row shown.
    pub(crate) offset: (usize, usize),
    /// Columns and rows shown, at the last frame.
    pub(crate) viewport: (usize, usize),
}

/// Columns moved by `h` / `l` and the arrows.
const COLUMN_STEP: isize = 4;

impl Scroll {
    fn max(&self, content: (usize, usize)) -> (usize, usize) {
        (
            content.0.saturating_sub(self.viewport.0),
            content.1.saturating_sub(self.viewport.1),
        )
    }

    /// Keeps the offset inside `content` (after a resize too).
    pub(crate) fn clamp(&mut self, content: (usize, usize)) {
        let (mx, my) = self.max(content);
        self.offset = (self.offset.0.min(mx), self.offset.1.min(my));
    }

    /// Moves by `dx` columns and `dy` rows, staying inside.
    pub(crate) fn by(&mut self, dx: isize, dy: isize, content: (usize, usize)) {
        self.offset = (
            self.offset.0.saturating_add_signed(dx),
            self.offset.1.saturating_add_signed(dy),
        );
        self.clamp(content);
    }

    /// Shows from `index` on `axis`.
    pub(crate) fn jump(&mut self, axis: Axis, index: usize, content: (usize, usize)) {
        match axis {
            Axis::Rows => self.offset.1 = index,
            Axis::Cols => self.offset.0 = index,
        }
        self.clamp(content);
    }

    /// Scrollbars for `content`: rows, then columns; `None` where it fits.
    pub(crate) fn bars(&self, content: (usize, usize)) -> [Option<Bar>; 2] {
        let bar = |total: usize, at: usize, shown: usize| {
            (total > shown && shown > 0).then_some((total, at, shown))
        };
        [
            bar(content.1, self.offset.1, self.viewport.1),
            bar(content.0, self.offset.0, self.viewport.0),
        ]
    }

    /// The scrolling keys: `j k` and arrows by a row, `h l` by a few
    /// columns, `H L` half a screen across, PgUp/PgDn/Space and
    /// Ctrl+D/U by a page, `g G` Home/End top and bottom, `0 ^ $` the
    /// left and right edges. Returns whether the key was one of them.
    pub(crate) fn key(&mut self, key: &KeyEvent, content: (usize, usize)) -> bool {
        let ctrl = crate::keys::cmd(key);
        let page = self.viewport.1.max(2) as isize - 1;
        let half = (self.viewport.0 / 2).max(1) as isize;
        match key.code {
            KeyCode::Char('d') if ctrl => self.by(0, page, content),
            KeyCode::Char('u') if ctrl => self.by(0, -page, content),
            _ if ctrl => return false,
            KeyCode::Down | KeyCode::Char('j') => self.by(0, 1, content),
            KeyCode::Up | KeyCode::Char('k') => self.by(0, -1, content),
            KeyCode::Right | KeyCode::Char('l') => self.by(COLUMN_STEP, 0, content),
            KeyCode::Left | KeyCode::Char('h') => self.by(-COLUMN_STEP, 0, content),
            KeyCode::Char('L') => self.by(half, 0, content),
            KeyCode::Char('H') => self.by(-half, 0, content),
            KeyCode::PageDown | KeyCode::Char(' ') => self.by(0, page, content),
            KeyCode::PageUp => self.by(0, -page, content),
            KeyCode::Home | KeyCode::Char('g') => self.offset = (0, 0),
            KeyCode::End | KeyCode::Char('G') => self.jump(Axis::Rows, usize::MAX, content),
            KeyCode::Char('0' | '^') => self.offset.0 = 0,
            KeyCode::Char('$') => self.jump(Axis::Cols, usize::MAX, content),
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_browsed_file_comes_back_by_its_location() {
        use tablecli_core::{Column, Dialect, ObjectKind, ObjectPath};
        let path = ObjectPath::root()
            .child(ObjectKind::Folder, "sales")
            .child(ObjectKind::File, "s3://bucket/sales/jan.parquet");
        let mut b = crate::browse::Browse::new(100);
        b.filter = "amount > 10".into();
        let columns = vec![Column::new("amount", "bigint")];
        let saved = SavedView::browse(&path, &b, &columns);
        let back = SavedView::from_json(&saved.to_json()).expect("reads back");
        let state = back.as_browse().expect("a browse");
        assert_eq!(state.path, path);
        let sql = crate::browse::browse_sql(Dialect::DuckDb, &state.path, &b, &state.columns)
            .expect("sql");
        assert_eq!(
            sql,
            "SELECT * FROM 's3://bucket/sales/jan.parquet' WHERE \"amount\" > 10 LIMIT 101"
        );
    }

    #[test]
    fn a_browsed_table_saves_its_filter_sort_and_columns() {
        use tablecli_core::{Column, ObjectKind, ObjectPath};
        let path = ObjectPath::root()
            .child(ObjectKind::Schema, "public")
            .child(ObjectKind::Folder, "Tables")
            .child(ObjectKind::MaterializedView, "daily");
        let mut b = crate::browse::Browse::new(1000);
        let columns = vec![Column::new("day", "date"), Column::new("n", "int")];
        // No filter: the columns aren't needed, so not saved.
        let plain = SavedView::browse(&path, &b, &columns);
        assert_eq!(
            plain.to_json(),
            r#"{"kind":"browse","table":[{"kind":"schema","name":"public"},{"kind":"folder","name":"Tables"},{"kind":"materialized_view","name":"daily"}]}"#
        );
        b.filter = "n > 3".into();
        b.sort = Some(("day".into(), true));
        let full = SavedView::browse(&path, &b, &columns);
        let back = SavedView::from_json(&full.to_json()).expect("reads back");
        assert_eq!(back, full);
        let state = back.as_browse().expect("a browse");
        assert_eq!(state.path, path);
        assert_eq!(state.filter, "n > 3");
        assert_eq!(state.sort, Some(("day".to_owned(), true)));
        assert_eq!(state.columns, columns);
        assert_eq!(full.as_diagram(), None, "not a diagram");
        // A kind this build doesn't know, or no table: not loaded.
        let odd = r#"{"kind":"browse","table":[{"kind":"galaxy","name":"x"}]}"#;
        assert_eq!(SavedView::from_json(odd).and_then(|v| v.as_browse()), None);
        let empty = r#"{"kind":"browse","table":[]}"#;
        assert_eq!(
            SavedView::from_json(empty).and_then(|v| v.as_browse()),
            None
        );
        // What it says until loaded.
        assert_eq!(
            crate::browse::placeholder(&state),
            "Rows of daily, filtered by n > 3, sorted by day descending: Enter loads them"
        );
        let state = plain.as_browse().expect("a browse");
        assert_eq!(
            crate::browse::placeholder(&state),
            "Rows of daily: Enter loads them"
        );
    }

    use super::*;
    use crossterm::event::KeyModifiers;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn ctrl(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
    }

    /// 100 columns × 50 rows of content in a 20 × 10 viewport.
    const CONTENT: (usize, usize) = (100, 50);

    fn scroll() -> Scroll {
        Scroll {
            offset: (0, 0),
            viewport: (20, 10),
        }
    }

    #[test]
    fn clamp_keeps_the_offset_inside() {
        let mut s = scroll();
        s.offset = (500, 500);
        s.clamp(CONTENT);
        assert_eq!(s.offset, (80, 40));
        // Content smaller than the viewport: nothing to scroll.
        s.clamp((5, 5));
        assert_eq!(s.offset, (0, 0));
        // A zero viewport (not drawn yet) allows the whole content.
        let mut z = Scroll {
            offset: (7, 7),
            viewport: (0, 0),
        };
        z.clamp(CONTENT);
        assert_eq!(z.offset, (7, 7));
    }

    #[test]
    fn by_moves_and_stops_at_the_edges() {
        let mut s = scroll();
        s.by(3, 4, CONTENT);
        assert_eq!(s.offset, (3, 4));
        s.by(-10, -10, CONTENT);
        assert_eq!(s.offset, (0, 0));
        s.by(isize::MAX, isize::MAX, CONTENT);
        assert_eq!(s.offset, (80, 40));
        s.by(isize::MIN, isize::MIN, CONTENT);
        assert_eq!(s.offset, (0, 0));
    }

    #[test]
    fn jump_sets_one_axis() {
        let mut s = scroll();
        s.jump(Axis::Rows, 12, CONTENT);
        assert_eq!(s.offset, (0, 12));
        s.jump(Axis::Cols, 1000, CONTENT);
        assert_eq!(s.offset, (80, 12));
    }

    #[test]
    fn bars_only_where_content_is_hidden() {
        let mut s = scroll();
        s.offset = (5, 6);
        assert_eq!(s.bars(CONTENT), [Some((50, 6, 10)), Some((100, 5, 20))]);
        assert_eq!(s.bars((20, 10)), [None, None], "exactly fits");
        assert_eq!(s.bars((10, 60)), [Some((60, 6, 10)), None]);
        assert_eq!(
            Scroll::default().bars(CONTENT),
            [None, None],
            "not drawn yet"
        );
    }

    #[test]
    fn every_scrolling_key() {
        let cases: &[(KeyEvent, (usize, usize))] = &[
            (key(KeyCode::Char('j')), (10, 21)),
            (key(KeyCode::Down), (10, 21)),
            (key(KeyCode::Char('k')), (10, 19)),
            (key(KeyCode::Up), (10, 19)),
            (key(KeyCode::Char('l')), (14, 20)),
            (key(KeyCode::Right), (14, 20)),
            (key(KeyCode::Char('h')), (6, 20)),
            (key(KeyCode::Left), (6, 20)),
            (key(KeyCode::Char('L')), (20, 20)),
            (key(KeyCode::Char('H')), (0, 20)),
            (key(KeyCode::PageDown), (10, 29)),
            (key(KeyCode::Char(' ')), (10, 29)),
            (ctrl('d'), (10, 29)),
            (key(KeyCode::PageUp), (10, 11)),
            (ctrl('u'), (10, 11)),
            (key(KeyCode::Char('g')), (0, 0)),
            (key(KeyCode::Home), (0, 0)),
            (key(KeyCode::Char('G')), (10, 40)),
            (key(KeyCode::End), (10, 40)),
            (key(KeyCode::Char('0')), (0, 20)),
            (key(KeyCode::Char('^')), (0, 20)),
            (key(KeyCode::Char('$')), (80, 20)),
        ];
        for (k, want) in cases {
            let mut s = scroll();
            s.offset = (10, 20);
            assert!(s.key(k, CONTENT), "{k:?} is a scrolling key");
            assert_eq!(s.offset, *want, "{k:?}");
        }
    }

    #[test]
    fn other_keys_are_left_alone() {
        for k in [
            key(KeyCode::Char('x')),
            key(KeyCode::Char('/')),
            key(KeyCode::Enter),
            key(KeyCode::Esc),
            key(KeyCode::Tab),
            ctrl('j'),
            ctrl('w'),
        ] {
            let mut s = scroll();
            s.offset = (10, 20);
            assert!(!s.key(&k, CONTENT), "{k:?}");
            assert_eq!(s.offset, (10, 20));
        }
    }

    fn draw(t: &mut TextView, w: u16, h: u16) -> Vec<String> {
        let area = Rect::new(0, 0, w, h);
        let mut buf = Buffer::empty(area);
        t.render(area, &mut buf, &Theme::default());
        (0..h)
            .map(|y| {
                (0..w)
                    .map(|x| buf[(x, y)].symbol())
                    .collect::<String>()
                    .trim_end()
                    .to_owned()
            })
            .collect()
    }

    fn lines(n: usize) -> String {
        (1..=n)
            .map(|i| format!("line {i}"))
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn text_wraps_scrolls_and_shows_a_bar_only_when_long() {
        let mut t = TextView::new(Tone::Error, lines(30));
        let shown = draw(&mut t, 20, 10);
        assert_eq!(shown[0], "line 1");
        assert_eq!(t.bars(), [Some((30, 0, 10)), None]);
        assert_eq!(t.on_key(&key(KeyCode::Char('G'))), Handled::Yes);
        assert_eq!(draw(&mut t, 20, 10)[9], "line 30");
        t.scroll_by(0, -5);
        assert_eq!(draw(&mut t, 20, 10)[0], "line 16");
        t.jump(Axis::Rows, 0);
        assert_eq!(draw(&mut t, 20, 10)[0], "line 1");
        // Short: no bar, nothing moves.
        let mut short = TextView::new(Tone::Success, "OK · 3 ms");
        draw(&mut short, 20, 10);
        assert_eq!(short.bars(), [None, None]);
        short.on_key(&key(KeyCode::Char('j')));
        assert_eq!(short.scroll.offset, (0, 0));
        // Keys that aren't for scrolling go back to the app; `y` copies.
        assert_eq!(t.on_key(&key(KeyCode::Char('?'))), Handled::No);
        assert_eq!(
            t.on_key(&key(KeyCode::Char('y'))),
            Handled::Do(Action::MessageCopy)
        );
        assert_eq!(t.scope(), Scope::Message);
    }

    #[test]
    fn long_lines_wrap_and_count_as_several() {
        let mut t = TextView::new(Tone::Error, "word ".repeat(40));
        draw(&mut t, 20, 3);
        let [rows, cols] = t.bars();
        assert_eq!(rows.map(|b| b.0), Some(10), "200 columns of words in 20");
        assert_eq!(cols, None, "wrapped, never wider than the pane");
        // A narrower pane wraps to more lines; a resize keeps the scroll inside.
        t.on_key(&key(KeyCode::Char('G')));
        draw(&mut t, 40, 3);
        assert_eq!(t.bars()[0].map(|b| b.0), Some(5));
        assert!(t.scroll.offset.1 <= 2);
    }

    #[test]
    fn drawing_only_the_visible_lines_matches_drawing_them_all() {
        let text = "short\n\n".to_owned()
            + &"a long line that wraps over several rows ".repeat(4)
            + "\nmiddle\n"
            + &"x".repeat(75)
            + "\nend";
        let theme = Theme::default();
        let (w, h) = (20u16, 4u16);
        let mut t = TextView::new(Tone::Error, text.as_str());
        draw(&mut t, w, h);
        let rows = t.content().1;
        assert!(rows > 12, "{rows}");
        for top in 0..rows {
            t.jump(Axis::Rows, top);
            let ours = draw(&mut t, w, h);
            let area = Rect::new(0, 0, w, h);
            let mut buf = Buffer::empty(area);
            let at = u16::try_from(t.scroll.offset.1).expect("small");
            use ratatui::widgets::Widget;
            t.paragraph(text.as_str(), &theme)
                .scroll((at, 0))
                .render(area, &mut buf);
            let all: Vec<String> = (0..h)
                .map(|y| {
                    let row: String = (0..w).map(|x| buf[(x, y)].symbol()).collect();
                    row.trim_end().to_owned()
                })
                .collect();
            assert_eq!(ours, all, "scrolled to row {top}");
        }
    }

    #[test]
    fn a_huge_message_draws_fast() {
        let mut t = TextView::new(Tone::Error, lines(100_000));
        let started = std::time::Instant::now();
        draw(&mut t, 120, 40);
        let first = started.elapsed();
        // Wrapped once per width, then each frame draws only its 40 lines,
        // wherever it is scrolled.
        let started = std::time::Instant::now();
        for i in 0..50 {
            t.jump(Axis::Rows, i * 2_000);
            draw(&mut t, 120, 40);
        }
        let frames = started.elapsed();
        assert!(first < std::time::Duration::from_secs(2), "first {first:?}");
        // A frame that looked at every line would take seconds for 50 of
        // them; the bound is loose so a busy machine doesn't fail the test
        // (2 ms a frame is typical in a debug build).
        assert!(
            frames < std::time::Duration::from_secs(1),
            "50 frames {frames:?}"
        );
        assert_eq!(t.bars()[0].map(|b| b.0), Some(100_000));
    }

    #[test]
    fn a_tiny_viewport_still_pages_by_one() {
        let mut s = Scroll {
            offset: (0, 0),
            viewport: (1, 1),
        };
        s.key(&key(KeyCode::PageDown), CONTENT);
        assert_eq!(s.offset.1, 1);
        s.key(&key(KeyCode::Char('L')), CONTENT);
        assert_eq!(s.offset.0, 1);
    }
}

/// What the pane shows through a run's transitions, on a real database.
#[cfg(all(test, feature = "sqlite"))]
mod run_tests {
    use super::{Tone, View};
    use crate::app::{App, Msg, Outcome};
    use crate::test_support::settle;

    async fn app() -> (App, tokio::sync::mpsc::UnboundedReceiver<Msg>) {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            tx,
            None,
            None,
            std::sync::Arc::new(tablecli_store::MemoryStore::default()),
        );
        let adapter = crate::registry::by_id("sqlite").expect("sqlite");
        let parsed = adapter.parse_target("sqlite::memory:").expect("target");
        app.init_connections(Some(crate::connections::StartTarget::Adhoc(
            adapter, parsed,
        )));
        settle(&mut app, &mut rx).await;
        app.dismiss_overlays();
        (app, rx)
    }

    fn message(app: &App) -> Option<(Tone, String)> {
        app.tabs[app.tab]
            .view
            .message()
            .map(|m| (m.tone, m.text.clone()))
    }

    #[tokio::test]
    async fn each_transition_shows_the_right_view() {
        let (mut app, mut rx) = app().await;
        assert!(matches!(app.tabs[app.tab].view, View::Grid), "a new tab");

        // A statement without rows: its outcome, as a success.
        app.run(vec!["create table t(n integer)".into()]);
        assert!(
            matches!(app.tabs[app.tab].view, View::Grid),
            "a run starts clean"
        );
        settle(&mut app, &mut rx).await;
        let (tone, text) = message(&app).expect("an outcome");
        assert_eq!(tone, Tone::Success);
        assert!(text.starts_with("OK ·"), "{text}");

        // Several without rows: the last one's, numbered.
        app.run(vec![
            "insert into t values (1)".into(),
            "insert into t values (2), (3)".into(),
        ]);
        settle(&mut app, &mut rx).await;
        let (_, text) = message(&app).expect("an outcome");
        assert!(text.starts_with("Statement 2/2: 2 rows affected"), "{text}");

        // Rows: the grid.
        app.run(vec!["select n from t".into()]);
        settle(&mut app, &mut rx).await;
        assert!(matches!(app.tabs[app.tab].view, View::Grid));
        assert_eq!(app.tabs[app.tab].results().row_count(), 3);

        // An error: shown in the pane, not hidden.
        app.run(vec!["select nope from t".into()]);
        settle(&mut app, &mut rx).await;
        let (tone, text) = message(&app).expect("the error");
        assert_eq!(tone, Tone::Error);
        assert!(text.contains("nope"), "{text}");

        // An error after rows: the rows stay as the first page, the error
        // is the last, shown (and in the status bar).
        app.run(vec!["select n from t".into(), "select nope from t".into()]);
        settle(&mut app, &mut rx).await;
        let tab = &app.tabs[app.tab];
        assert_eq!(
            (tab.page_count(), tab.page(), tab.error_page()),
            (2, 1, Some(1))
        );
        let (tone, text) = message(&app).expect("the error page");
        assert_eq!(tone, Tone::Error);
        assert!(text.contains("Statement 2/2 failed"), "{text}");
        assert_eq!(app.tabs[app.tab].results().row_count(), 3, "rows kept");
        assert!(
            matches!(&app.status, Some(Outcome::Error(e)) if e.contains("Statement 2/2 failed")),
            "{:?}",
            app.status
        );

        // The next run starts clean again.
        app.run(vec!["select 1".into()]);
        settle(&mut app, &mut rx).await;
        assert!(matches!(app.tabs[app.tab].view, View::Grid));
        assert_eq!(app.tabs[app.tab].page_count(), 1);
    }
}
