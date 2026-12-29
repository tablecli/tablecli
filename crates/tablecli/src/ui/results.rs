//! Results pane: a virtualised grid.
//!
//! Only the visible window of rows and columns is rendered, so the per-frame
//! cost does not depend on the result size. Column widths are computed from the
//! header and a sample of the first rows, capped, as rows arrive; when the
//! columns take less than the pane, the room left goes to those whose values
//! are cut (see [`Results::shown_widths`]).

use std::fmt::Write as _;
use std::time::Duration;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use tablecli_core::{Column, ExecSummary, Row, Value};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use super::rowview::{self, Filter};
use super::theme::Theme;

/// Rows sampled to size columns.
const WIDTH_SAMPLE_ROWS: usize = 1000;
/// Widest a column is sized automatically.
const MAX_COL_WIDTH: u16 = 40;
/// Narrowest column.
const MIN_COL_WIDTH: u16 = 3;
/// Space between columns.
const COL_GAP: u16 = 2;
/// Header lines: name, type.
const HEADER_HEIGHT: u16 = 2;
/// Drawn, dimmed, for a field the row's document doesn't have
/// ([`Value::Absent`]), told apart from a `NULL` and from empty text.
pub(crate) const ABSENT_MARK: &str = "·";

/// What the results pane currently shows.
#[derive(Debug, Default)]
pub(crate) struct Results {
    columns: Vec<Column>,
    rows: Vec<Row>,
    /// Natural widths: the header and the widest value seen, capped at
    /// `MAX_COL_WIDTH` (or as set with `{` `}`). What is drawn is `shown`,
    /// derived from these and the pane's width each frame.
    widths: Vec<u16>,
    /// The widths of the last render (see [`Results::shown_widths`]);
    /// empty before the first.
    shown: Vec<u16>,
    /// Columns' whole widths, measured as far as the pane could show.
    measured: Measured,
    /// Columns sized to their content (`F`), whatever the room.
    fitted: Vec<bool>,
    numeric: Vec<bool>,
    /// Selected cell (the cursor).
    row: usize,
    col: usize,
    /// Other corner of a range selection; the range runs from here to the
    /// cursor. `None`: only the cursor cell.
    anchor: Option<(usize, usize)>,
    /// First visible row / column.
    row_offset: usize,
    col_offset: usize,
    /// Visible rows in the last render, for paging.
    page: usize,
    pub(crate) summary: Option<ExecSummary>,
    pub(crate) elapsed: Option<Duration>,
    /// Index of the statement (in its run) that produced this result set.
    pub(crate) statement: usize,
    /// That statement's SQL (to re-run it for a full export).
    pub(crate) sql: String,
    /// The connection it ran on: with `sql`, what tells a table's rows
    /// (`crate::structure::Source`) from the same query's rows elsewhere.
    pub(crate) session: Option<super::catalog::SessionId>,
    /// Geometry of the last render, for mouse hit-testing: the grid area and
    /// the visible columns as (column index, x, width).
    last_area: Rect,
    last_columns: Vec<(usize, u16, u16)>,
    /// Sort (column, descending) and filter of the loaded rows; `index`
    /// maps shown rows to `rows` when either is set.
    sort: Option<(usize, bool)>,
    filter: Option<Filter>,
    filter_text: String,
    index: Option<Vec<usize>>,
    /// Per column, a mark shown instead of the type (keys).
    marks: Vec<Option<String>>,
    pending: Pending,
    /// Sort and filter already applied by the database (a browsed table):
    /// shown in the header and title, not applied again.
    server_sort: Option<(usize, bool)>,
    pub(crate) server_filter: String,
    /// Columns hidden from the grid (`x`, `X`); same length as `columns`.
    hidden: Vec<bool>,
    /// Columns whose width the user set (`{` `}`): not grown to fit.
    sized: Vec<bool>,
    /// Display order: position on screen → column index (`X`, then `K`/`J`).
    /// Column indices everywhere else stay those of the result.
    order: Vec<usize>,
    /// This result set's chart (`chart.rs`): shown or not, its choices.
    pub(crate) chart: crate::chart::Chart,
    /// Bumped whenever the shown rows or their values change (rows
    /// arrive, a sort, a filter, an edit), so the chart knows to read
    /// them again.
    version: u64,
}

/// The width each column's content needs to be whole: its header, the
/// first `WIDTH_SAMPLE_ROWS` loaded rows and the rows drawn beyond them,
/// each value measured no further than `bound` cells (the widest pane seen:
/// no value is ever shown wider). Kept across frames and measured again
/// only for new rows, a wider pane (then only the columns cut at the old
/// bound), or rows read again.
#[derive(Debug, Default)]
struct Measured {
    bound: u16,
    /// Loaded rows of the sample measured.
    rows: usize,
    /// Per column, at most `bound`.
    content: Vec<u16>,
    /// The rows drawn beyond the sample, last measured: (version, first,
    /// end); `None` when they need measuring again.
    window: Option<(u64, usize, usize)>,
    /// Values measured, for the tests that check a frame measures none.
    #[cfg(test)]
    values: usize,
}

/// Changes made in the grid, not yet sent to the database (see `edit.rs`).
/// Row numbers are positions in the loaded rows (not the sorted view).
#[derive(Debug, Default)]
pub(crate) struct Pending {
    /// New cell values: of loaded rows (an `UPDATE`) or of added rows.
    pub(crate) changed: std::collections::HashMap<(usize, usize), Value>,
    /// Rows added with `a` (an `INSERT` each).
    pub(crate) inserted: std::collections::BTreeSet<usize>,
    /// Rows marked with `d` (a `DELETE` each).
    pub(crate) deleted: std::collections::BTreeSet<usize>,
    undo: Vec<Undo>,
}

impl Pending {
    /// Statements this will become (added rows, changed rows, deletions).
    pub(crate) fn count(&self) -> usize {
        let updated: std::collections::BTreeSet<usize> = self
            .changed
            .keys()
            .map(|(r, _)| *r)
            .filter(|r| !self.inserted.contains(r) && !self.deleted.contains(r))
            .collect();
        let inserted = self.inserted.difference(&self.deleted).count();
        let deleted = self.deleted.difference(&self.inserted).count();
        updated.len() + inserted + deleted
    }
}

#[derive(Debug)]
enum Undo {
    Cell {
        row: usize,
        col: usize,
        before: Option<Value>,
    },
    Insert(usize),
    Delete(Vec<(usize, bool)>),
}

/// What a click in the grid landed on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Hit {
    Header(usize),
    Cell(usize, usize),
}

impl Results {
    /// Clears everything for a new statement.
    pub(crate) fn reset(&mut self) {
        *self = Self {
            page: self.page,
            ..Self::default()
        };
    }

    /// Visible rows in the last render (kept across result sets for paging).
    pub(crate) fn page_size(&self) -> usize {
        self.page
    }

    /// Clears everything, with `page` as the remembered page size.
    pub(crate) fn reset_keeping_page(&mut self, page: usize) {
        *self = Self {
            page,
            ..Self::default()
        };
    }

    pub(crate) fn set_columns(&mut self, columns: Vec<Column>) {
        self.reset();
        self.widths = columns
            .iter()
            .map(|c| {
                let w = c.name.width().max(type_label(&c.type_name).width());
                clamp_width(w)
            })
            .collect();
        self.numeric = vec![false; columns.len()];
        self.hidden = vec![false; columns.len()];
        self.sized = vec![false; columns.len()];
        self.fitted = vec![false; columns.len()];
        self.order = (0..columns.len()).collect();
        self.columns = columns;
    }

    #[cfg(test)]
    pub(crate) fn column_widths(&self) -> &[u16] {
        &self.widths
    }

    /// The widths of the last render, as drawn.
    #[cfg(test)]
    pub(crate) fn shown_column_widths(&self) -> &[u16] {
        &self.shown
    }

    /// `{` / `}`: narrows or widens the cursor's column by `delta`, from the
    /// width it is drawn at.
    pub(crate) fn resize_column(&mut self, delta: i16) {
        let col = self.col;
        let from = self.shown.get(col).copied();
        let Some(w) = self.widths.get_mut(col) else {
            return;
        };
        *w = from
            .unwrap_or(*w)
            .saturating_add_signed(delta)
            .clamp(MIN_COL_WIDTH, 200);
        if let Some(s) = self.sized.get_mut(col) {
            *s = true;
        }
        if let Some(f) = self.fitted.get_mut(col) {
            *f = false;
        }
    }

    /// `F`: sizes the cursor's column to its widest value, at most the
    /// pane's width (worked out at each render, so it follows the pane);
    /// again, gives it back to the automatic width. A width set by hand is
    /// let go either way. Returns whether the column is now fitted.
    pub(crate) fn fit_column(&mut self) -> bool {
        let col = self.col;
        let Some(fitted) = self.fitted.get_mut(col) else {
            return false;
        };
        *fitted = !*fitted;
        let now = *fitted;
        if self.sized.get(col).copied().unwrap_or(false) {
            self.sized[col] = false;
            self.restore_natural_width(col);
        }
        now
    }

    /// Works out column `col`'s natural width again from its header and
    /// the sample (when a width set by hand is let go).
    fn restore_natural_width(&mut self, col: usize) {
        let Some(c) = self.columns.get(col) else {
            return;
        };
        let bound = usize::from(MAX_COL_WIDTH);
        let values = self
            .rows
            .iter()
            .take(WIDTH_SAMPLE_ROWS)
            .filter_map(|r| r.get(col))
            .map(|v| display_width(v, bound))
            .max()
            .unwrap_or(0);
        let header = c.name.width().max(type_label(&c.type_name).width());
        if let Some(w) = self.widths.get_mut(col) {
            *w = clamp_width(header.max(values));
        }
        // The rows on screen beyond the sample count again at the next
        // render.
        self.measured.window = None;
    }

    fn is_hidden(&self, col: usize) -> bool {
        self.hidden.get(col).copied().unwrap_or(false)
    }

    /// Names of the hidden columns.
    pub(crate) fn hidden_names(&self) -> Vec<String> {
        self.columns
            .iter()
            .enumerate()
            .filter(|(i, _)| self.is_hidden(*i))
            .map(|(_, c)| c.name.clone())
            .collect()
    }

    /// Hides (or shows) column `col`; the last visible one can't be hidden.
    pub(crate) fn set_hidden(&mut self, col: usize, hide: bool) {
        if col >= self.columns.len() {
            return;
        }
        let visible = self.hidden.iter().filter(|h| !**h).count();
        if hide && visible <= 1 && !self.is_hidden(col) {
            return;
        }
        self.hidden[col] = hide;
        if self.is_hidden(self.col) {
            self.move_by(0, 1);
            if self.is_hidden(self.col) {
                self.move_by(0, -1);
            }
        }
    }

    /// Hides the columns named in `names` (unknown names are ignored).
    pub(crate) fn hide_named(&mut self, names: &[String]) {
        for (i, c) in self.columns.clone().iter().enumerate() {
            if names.contains(&c.name) {
                self.set_hidden(i, true);
            }
        }
    }

    /// Columns as (name, hidden) in display order, for the picker.
    pub(crate) fn column_visibility(&self) -> Vec<(String, bool)> {
        self.order
            .iter()
            .filter_map(|&i| Some((self.columns.get(i)?.name.clone(), self.is_hidden(i))))
            .collect()
    }

    /// The column shown at screen position `pos`.
    pub(crate) fn column_at(&self, pos: usize) -> usize {
        self.order.get(pos).copied().unwrap_or(pos)
    }

    /// The screen position of column `col`.
    fn position(&self, col: usize) -> usize {
        self.order.iter().position(|&c| c == col).unwrap_or(col)
    }

    /// Moves the column at position `pos` by `delta` positions; returns its
    /// new position.
    pub(crate) fn move_column(&mut self, pos: usize, delta: isize) -> usize {
        if pos >= self.order.len() {
            return pos;
        }
        let to = offset(pos, delta, self.order.len());
        let col = self.order.remove(pos);
        self.order.insert(to, col);
        to
    }

    /// Names of the columns in display order, if it isn't the result's.
    pub(crate) fn custom_order(&self) -> Option<Vec<String>> {
        self.order
            .iter()
            .enumerate()
            .any(|(p, &c)| p != c)
            .then(|| {
                self.order
                    .iter()
                    .filter_map(|&i| self.columns.get(i).map(|c| c.name.clone()))
                    .collect()
            })
    }

    /// Shows the columns named in `names` in that order, then the others
    /// (new columns, unknown names ignored); an empty list restores the
    /// result's order.
    pub(crate) fn set_order_named(&mut self, names: &[String]) {
        let mut order: Vec<usize> = names
            .iter()
            .filter_map(|n| self.columns.iter().position(|c| &c.name == n))
            .collect();
        order.dedup();
        for i in 0..self.columns.len() {
            if !order.contains(&i) {
                order.push(i);
            }
        }
        self.order = order;
    }

    /// Replaces the rows with a new reading of the same query (a dashboard
    /// page read again): the cursor, scroll, sort, filter, hidden columns
    /// and widths stay when the columns are the same.
    pub(crate) fn refresh_rows(&mut self, columns: Vec<Column>, rows: Vec<Row>) {
        if columns == self.columns {
            self.rows.clear();
            self.pending = Pending::default();
            self.anchor = None;
            self.measured = Measured::default();
        } else {
            self.set_columns(columns);
        }
        self.append(rows);
        if self.index.is_some() {
            self.rebuild_view();
        }
        self.row = self.row.min(self.shown().saturating_sub(1));
    }

    pub(crate) fn append(&mut self, mut rows: Vec<Row>) {
        // Every loaded row has a cell for each column, whatever was sent.
        widen(&mut rows, self.columns.len());
        let sample = WIDTH_SAMPLE_ROWS
            .saturating_sub(self.rows.len())
            .min(rows.len());
        for row in &rows[..sample] {
            for (i, value) in row.iter().enumerate().take(self.widths.len()) {
                let w = clamp_width(display_width(value, MAX_COL_WIDTH.into()));
                if w > self.widths[i] {
                    self.widths[i] = w;
                }
                if value.is_numeric() {
                    self.numeric[i] = true;
                }
            }
        }
        self.rows.extend(rows);
        self.touch();
        if self.index.is_some() {
            self.rebuild_view();
        }
        self.sync_chart_kinds();
    }

    /// Columns that join the result after rows came (a field first seen
    /// in a later document): shown after the others, absent from the
    /// rows already loaded. Sort, filter, hidden columns and the order
    /// chosen stay.
    pub(crate) fn add_columns(&mut self, columns: Vec<Column>) {
        if columns.is_empty() {
            return;
        }
        for c in &columns {
            let w = c.name.width().max(type_label(&c.type_name).width());
            self.widths.push(clamp_width(w));
            self.order.push(self.columns.len());
            self.columns.push(c.clone());
        }
        let n = self.columns.len();
        for v in [
            &mut self.numeric,
            &mut self.hidden,
            &mut self.sized,
            &mut self.fitted,
        ] {
            v.resize(n, false);
        }
        widen(&mut self.rows, n);
        self.measured = Measured::default();
        self.touch();
        self.sync_chart_kinds();
    }

    /// Lets the chart know what the columns hold (cheap: a sample).
    fn sync_chart_kinds(&mut self) {
        let mut chart = std::mem::take(&mut self.chart);
        chart.sync_kinds(self);
        self.chart = chart;
    }

    /// See [`Results::version`].
    fn touch(&mut self) {
        self.version = self.version.wrapping_add(1);
    }

    /// Changes whenever the shown rows or their values do.
    pub(crate) fn version(&self) -> u64 {
        self.version
    }

    /// Shown row `i`'s value in column `col`, as edited (NULL past the end).
    pub(crate) fn shown_value(&self, i: usize, col: usize) -> &Value {
        match self.raw(i) {
            Some(raw) => self.cell(raw, col),
            None => &Value::Null,
        }
    }

    /// The marks shown instead of column types (keys).
    pub(crate) fn marks(&self) -> &[Option<String>] {
        &self.marks
    }

    /// Brings the chart up to date with the rows (see `Chart::sync`).
    pub(crate) fn sync_chart(&mut self) {
        let mut chart = std::mem::take(&mut self.chart);
        chart.sync(self);
        self.chart = chart;
    }

    /// The chart to keep for the next run of the tab, with the columns it
    /// was for; `None` when it was never shown nor chosen.
    pub(crate) fn chart_for_rerun(&self) -> Option<(Vec<Column>, crate::chart::Chart)> {
        (self.chart.shown || self.chart.by_hand)
            .then(|| (self.columns.clone(), self.chart.kept(true)))
    }

    /// Takes over a chart kept from the last run (see
    /// [`Results::chart_for_rerun`]): its choices if the columns are the
    /// same, else only whether it was shown.
    pub(crate) fn restore_chart(&mut self, columns: &[Column], chart: &crate::chart::Chart) {
        let same = columns.len() == self.columns.len()
            && columns
                .iter()
                .zip(&self.columns)
                .all(|(a, b)| a.name == b.name && a.type_name == b.type_name);
        self.chart = chart.kept(same);
        self.sync_chart_kinds();
    }

    /// Rows shown (after the filter).
    fn shown(&self) -> usize {
        self.index.as_ref().map_or(self.rows.len(), Vec::len)
    }

    /// The `i`-th shown row.
    fn row_at(&self, i: usize) -> Option<&Row> {
        match &self.index {
            Some(index) => self.rows.get(*index.get(i)?),
            None => self.rows.get(i),
        }
    }

    /// `s`: sorts by the cursor's column, ascending, then descending, then
    /// back to the original order.
    pub(crate) fn cycle_sort(&mut self) {
        self.sort_column(self.col);
    }

    pub(crate) fn sort_column(&mut self, col: usize) {
        if col >= self.columns.len() {
            return;
        }
        self.sort = match self.sort {
            Some((c, false)) if c == col => Some((col, true)),
            Some((c, true)) if c == col => None,
            _ => Some((col, false)),
        };
        if let Some(w) = self.widths.get_mut(col) {
            // Room for the arrow.
            let name = self.columns[col].name.width() + 2;
            *w = (*w).max(clamp_width(name));
        }
        self.rebuild_view();
    }

    /// Filters the shown rows (`/`); empty text clears the filter.
    pub(crate) fn set_filter(&mut self, text: &str) {
        self.filter = Filter::parse(text, &self.columns);
        self.filter_text = if self.filter.is_some() {
            text.trim().to_owned()
        } else {
            String::new()
        };
        self.rebuild_view();
    }

    pub(crate) fn filter_text(&self) -> &str {
        &self.filter_text
    }

    /// Whether rows are sorted or filtered (shown rows differ from loaded).
    pub(crate) fn is_viewed(&self) -> bool {
        self.index.is_some()
    }

    /// The shown rows, in order, as edited and without rows marked for
    /// deletion (for export and copy: what the grid shows).
    pub(crate) fn shown_rows(&self) -> Vec<Row> {
        self.edited_rows(0, self.shown().saturating_sub(1), 0, usize::MAX)
    }

    /// Shown rows `r0..=r1`, columns `c0..=c1` (clamped), as edited, rows
    /// marked for deletion left out.
    fn edited_rows(&self, r0: usize, r1: usize, c0: usize, c1: usize) -> Vec<Row> {
        if self.shown() == 0 || self.columns.is_empty() {
            return Vec::new();
        }
        let c1 = c1.min(self.columns.len() - 1);
        (r0..=r1.min(self.shown() - 1))
            .filter_map(|i| self.raw(i))
            .filter(|raw| !self.pending.deleted.contains(raw))
            .map(|raw| {
                (c0..=c1)
                    .map(|c| self.cell(raw, c).clone())
                    .collect::<Vec<_>>()
                    .into_boxed_slice()
            })
            .collect()
    }

    /// The selected rows (every column), or the cursor row, as edited.
    pub(crate) fn selected_rows(&self) -> Vec<Row> {
        let (r0, r1) = self
            .selection()
            .map_or((self.row, self.row), |(r0, r1, _, _)| (r0, r1));
        self.edited_rows(r0, r1, 0, usize::MAX)
    }

    fn rebuild_view(&mut self) {
        self.touch();
        self.index = (self.sort.is_some() || self.filter.is_some())
            .then(|| rowview::view(&self.rows, self.sort, self.filter.as_ref()));
        self.anchor = None;
        self.row = self.row.min(self.shown().saturating_sub(1));
    }

    pub(crate) fn has_result_set(&self) -> bool {
        !self.columns.is_empty()
    }

    pub(crate) fn columns(&self) -> &[Column] {
        &self.columns
    }

    /// Rows shown (after a filter).
    pub(crate) fn row_count(&self) -> usize {
        self.shown()
    }

    /// Rows loaded, whatever the filter.
    pub(crate) fn loaded_rows(&self) -> usize {
        self.rows.len()
    }

    /// The selected cell's value (as edited).
    pub(crate) fn selected_value(&self) -> Option<&Value> {
        let raw = self.raw(self.row)?;
        (self.col < self.columns.len()).then(|| self.cell(raw, self.col))
    }

    /// Column name of the selected cell.
    pub(crate) fn selected_column(&self) -> Option<&Column> {
        self.columns.get(self.col)
    }

    /// The selected row.
    pub(crate) fn selected_row(&self) -> Option<&Row> {
        self.row_at(self.row)
    }

    /// Position in the loaded rows of shown row `i`.
    fn raw(&self, i: usize) -> Option<usize> {
        match &self.index {
            Some(index) => index.get(i).copied(),
            None => (i < self.rows.len()).then_some(i),
        }
    }

    /// A loaded row's value, as edited.
    pub(crate) fn cell(&self, raw: usize, col: usize) -> &Value {
        self.pending
            .changed
            .get(&(raw, col))
            .or_else(|| self.rows.get(raw).and_then(|r| r.get(col)))
            .unwrap_or(&Value::Null)
    }

    /// Position in the loaded rows of the cursor's row.
    pub(crate) fn cursor_raw(&self) -> Option<usize> {
        self.raw(self.row)
    }

    /// Positions in the loaded rows of the selected rows (or the
    /// cursor's), as [`Results::toggle_delete`] takes them.
    pub(crate) fn selected_raws(&self) -> Vec<usize> {
        let (r0, r1) = self
            .selection()
            .map_or((self.row, self.row), |(a, b, _, _)| (a, b));
        (r0..=r1).filter_map(|i| self.raw(i)).collect()
    }

    /// A loaded row as it was read.
    pub(crate) fn original(&self, raw: usize) -> Option<&Row> {
        self.rows.get(raw)
    }

    pub(crate) fn pending(&self) -> &Pending {
        &self.pending
    }

    /// Sets the cursor cell to `value` (pending).
    pub(crate) fn set_cell(&mut self, value: Value) {
        let (Some(row), col) = (self.raw(self.row), self.col) else {
            return;
        };
        if col >= self.columns.len() {
            return;
        }
        let before = self.pending.changed.get(&(row, col)).cloned();
        let unchanged = !self.pending.inserted.contains(&row)
            && self.rows.get(row).and_then(|r| r.get(col)) == Some(&value);
        if unchanged {
            self.pending.changed.remove(&(row, col));
        } else {
            self.pending.changed.insert((row, col), value);
        }
        self.touch();
        self.pending.undo.push(Undo::Cell { row, col, before });
    }

    /// Adds a row (pending) holding `values` where they aren't NULL, and
    /// moves to it (`D`, duplicate).
    pub(crate) fn add_row_with(&mut self, values: Vec<Value>) {
        self.add_row();
        let Some(raw) = self.raw(self.row) else {
            return;
        };
        for (col, v) in values.into_iter().enumerate().take(self.columns.len()) {
            if !v.is_null() {
                self.pending.changed.insert((raw, col), v);
            }
        }
        self.touch();
    }

    /// Adds an empty row at the end (pending) and moves to it.
    pub(crate) fn add_row(&mut self) {
        if self.columns.is_empty() {
            return;
        }
        let raw = self.rows.len();
        self.rows
            .push(vec![Value::Null; self.columns.len()].into_boxed_slice());
        self.pending.inserted.insert(raw);
        self.pending.undo.push(Undo::Insert(raw));
        if self.index.is_some() {
            // Keep it visible: added rows go last, whatever the sort.
            if let Some(index) = &mut self.index {
                index.push(raw);
            }
        }
        self.row = self.shown().saturating_sub(1);
        self.anchor = None;
        self.touch();
    }

    /// Marks the selected rows (or the cursor row) for deletion, or unmarks
    /// them when they all are.
    pub(crate) fn toggle_delete(&mut self) {
        let (r0, r1) = self
            .selection()
            .map_or((self.row, self.row), |(a, b, _, _)| (a, b));
        let rows: Vec<usize> = (r0..=r1).filter_map(|i| self.raw(i)).collect();
        if rows.is_empty() {
            return;
        }
        let all = rows.iter().all(|r| self.pending.deleted.contains(r));
        let was: Vec<(usize, bool)> = rows
            .iter()
            .map(|&r| (r, self.pending.deleted.contains(&r)))
            .collect();
        for r in rows {
            if all {
                self.pending.deleted.remove(&r);
            } else {
                self.pending.deleted.insert(r);
            }
        }
        self.pending.undo.push(Undo::Delete(was));
    }

    /// Undoes the last pending change; `false` when there is none.
    pub(crate) fn undo_edit(&mut self) -> bool {
        let Some(op) = self.pending.undo.pop() else {
            return false;
        };
        self.touch();
        match op {
            Undo::Cell { row, col, before } => match before {
                Some(v) => {
                    self.pending.changed.insert((row, col), v);
                }
                None => {
                    self.pending.changed.remove(&(row, col));
                }
            },
            Undo::Insert(raw) => {
                // Added rows are always last, so undo pops in order.
                self.pending.inserted.remove(&raw);
                self.pending.changed.retain(|(r, _), _| *r != raw);
                self.pending.deleted.remove(&raw);
                if raw + 1 == self.rows.len() {
                    self.rows.pop();
                }
                if let Some(index) = &mut self.index {
                    index.retain(|&r| r != raw);
                }
                self.row = self.row.min(self.shown().saturating_sub(1));
            }
            Undo::Delete(was) => {
                for (r, deleted) in was {
                    if deleted {
                        self.pending.deleted.insert(r);
                    } else {
                        self.pending.deleted.remove(&r);
                    }
                }
            }
        }
        true
    }

    /// Marks to show instead of a column's type (`PK int`, `→ users`).
    pub(crate) fn set_marks(&mut self, marks: Vec<Option<String>>) {
        if marks != self.marks {
            self.marks = marks;
            self.sync_chart_kinds();
        }
    }

    pub(crate) fn move_by(&mut self, rows: isize, cols: isize) {
        if self.rows.is_empty() && self.columns.is_empty() {
            return;
        }
        self.row = offset(self.row, rows, self.shown());
        // Step over hidden columns, one visible column per unit of `cols`,
        // in display order.
        let mut pos = self.position(self.col);
        for _ in 0..cols.unsigned_abs() {
            let mut next = pos;
            loop {
                let candidate = offset(next, cols.signum(), self.order.len());
                if candidate == next {
                    break;
                }
                next = candidate;
                if !self.is_hidden(self.column_at(next)) {
                    pos = next;
                    break;
                }
            }
        }
        self.col = self.column_at(pos);
    }

    pub(crate) fn page_down(&mut self) {
        self.move_by(self.page.max(1) as isize, 0);
    }

    pub(crate) fn page_up(&mut self) {
        self.move_by(-(self.page.max(1) as isize), 0);
    }

    pub(crate) fn first_row(&mut self) {
        self.row = 0;
    }

    pub(crate) fn last_row(&mut self) {
        self.row = self.shown().saturating_sub(1);
    }

    pub(crate) fn first_col(&mut self) {
        self.col = self
            .order
            .iter()
            .copied()
            .find(|&i| !self.is_hidden(i))
            .unwrap_or(0);
    }

    pub(crate) fn last_col(&mut self) {
        self.col = self
            .order
            .iter()
            .rev()
            .copied()
            .find(|&i| !self.is_hidden(i))
            .unwrap_or(0);
    }

    /// Renders the grid into `area`.
    pub(crate) fn render(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme) {
        if area.height <= HEADER_HEIGHT || area.width == 0 || self.columns.is_empty() {
            return;
        }
        let body_height = (area.height - HEADER_HEIGHT) as usize;
        self.page = body_height;
        self.scroll_rows_into_view(body_height);
        self.measure(area.width, body_height);
        self.shown = self.shown_widths(area.width);
        self.scroll_cols_into_view(area.width);

        // Visible columns in display order, starting at position
        // col_offset, as many as fit.
        let mut visible = Vec::new();
        let mut x = area.x;
        for &i in self.order.iter().skip(self.col_offset) {
            let Some(&w) = self.shown.get(i) else {
                continue;
            };
            if self.is_hidden(i) {
                continue;
            }
            if x >= area.right() {
                break;
            }
            let w = w.min(area.right() - x);
            visible.push((i, x, w));
            x = x.saturating_add(w + COL_GAP);
        }

        self.last_area = area;
        self.last_columns.clone_from(&visible);
        for &(i, x, w) in &visible {
            let col = &self.columns[i];
            let selected = i == self.col;
            let mut name_style = theme.header;
            if selected {
                name_style = name_style.add_modifier(Modifier::UNDERLINED);
            }
            let name = match self.sort.or(self.server_sort) {
                Some((c, desc)) if c == i => {
                    format!("{} {}", col.name, if desc { "▼" } else { "▲" })
                }
                _ => col.name.clone(),
            };
            put(buf, x, area.y, &name, w, name_style, false);
            match self.marks.get(i).and_then(Option::as_ref) {
                Some(mark) => put(buf, x, area.y + 1, mark, w, theme.accent, false),
                None => put(
                    buf,
                    x,
                    area.y + 1,
                    type_label(&col.type_name),
                    w,
                    theme.dim,
                    false,
                ),
            }
        }

        let range = self.selection();
        let end = (self.row_offset + body_height).min(self.shown());
        for (screen_row, row_idx) in (self.row_offset..end).enumerate() {
            let y = area.y + HEADER_HEIGHT + screen_row as u16;
            let Some(raw) = self.raw(row_idx) else {
                break;
            };
            let Some(row) = self.rows.get(raw) else {
                break;
            };
            let deleted = self.pending.deleted.contains(&raw);
            let inserted = self.pending.inserted.contains(&raw);
            let row_selected = row_idx == self.row;
            if row_selected {
                buf.set_style(Rect::new(area.x, y, area.width, 1), theme.cursor_line);
            }
            for &(i, x, w) in &visible {
                let changed = self.pending.changed.get(&(raw, i));
                let value = changed.or_else(|| row.get(i)).unwrap_or(&Value::Null);
                let mut style = match value.plain() {
                    Value::Null => theme.null,
                    Value::Absent => theme.dim,
                    v if v.is_numeric() => theme.number,
                    Value::Bool(_) => theme.boolean,
                    _ => Style::default(),
                };
                // Pending edits: changed cells, added and deleted rows.
                if deleted {
                    style = theme.error.add_modifier(Modifier::CROSSED_OUT);
                } else if changed.is_some() || inserted {
                    style = style.patch(theme.accent).add_modifier(Modifier::BOLD);
                }
                if row_selected {
                    style = style.patch(theme.cursor_line);
                }
                if range.is_some_and(|(r0, r1, p0, p1)| {
                    (r0..=r1).contains(&row_idx) && (p0..=p1).contains(&self.position(i))
                }) {
                    style = style.patch(theme.selection);
                }
                if row_selected && i == self.col {
                    style = style.patch(theme.cursor_cell);
                }
                let text = match value {
                    Value::Absent => ABSENT_MARK.to_owned(),
                    v => v.to_string(),
                };
                put(buf, x, y, &text, w, style, self.numeric[i]);
            }
        }
    }

    /// Vertical scroll state: (total rows, first visible row, visible rows).
    pub(crate) fn row_scroll(&self) -> (usize, usize, usize) {
        (self.shown(), self.row_offset, self.page)
    }

    /// Horizontal scroll state: (total columns, first visible column,
    /// visible columns).
    pub(crate) fn col_scroll(&self) -> (usize, usize, usize) {
        (self.columns.len(), self.col_offset, self.last_columns.len())
    }

    /// Jumps the selection to row `row` (scrollbar click).
    pub(crate) fn jump_row(&mut self, row: usize) {
        self.row = row.min(self.shown().saturating_sub(1));
    }

    /// Jumps the selection to column `col` (scrollbar click).
    /// The cursor's column.
    pub(crate) fn cursor_col(&self) -> usize {
        self.col
    }

    /// The cursor's row (in the shown rows).
    pub(crate) fn cursor_row(&self) -> usize {
        self.row
    }

    /// Moves the cursor to shown row `row`, column `col` (clamped).
    pub(crate) fn jump_to(&mut self, row: usize, col: usize) {
        self.row = row.min(self.shown().saturating_sub(1));
        self.col = col.min(self.columns.len().saturating_sub(1));
    }

    /// Marks the sort and filter the database applied (see `browse.rs`).
    pub(crate) fn set_server_view(&mut self, sort: Option<(usize, bool)>, filter: &str) {
        self.server_sort = sort;
        self.server_filter = filter.to_owned();
    }

    pub(crate) fn jump_col(&mut self, col: usize) {
        self.col = col.min(self.columns.len().saturating_sub(1));
    }

    /// Moves the cursor to the column at screen position `pos` (a click on
    /// the horizontal scrollbar).
    pub(crate) fn jump_position(&mut self, pos: usize) {
        self.col = self.column_at(pos.min(self.order.len().saturating_sub(1)));
    }

    /// Selects what is under screen position `(x, y)`.
    pub(crate) fn click(&mut self, x: u16, y: u16) -> Option<Hit> {
        let area = self.last_area;
        if !area.contains(ratatui::layout::Position::new(x, y)) {
            return None;
        }
        let &(col, _, _) = self
            .last_columns
            .iter()
            .find(|&&(_, cx, w)| x >= cx && x < cx + w + COL_GAP)?;
        if y < area.y + HEADER_HEIGHT {
            self.col = col;
            return Some(Hit::Header(col));
        }
        let row = self.row_offset + (y - area.y - HEADER_HEIGHT) as usize;
        if row >= self.shown() {
            return None;
        }
        self.anchor = None;
        self.row = row;
        self.col = col;
        Some(Hit::Cell(row, col))
    }

    /// Extends the selection to the cell under `(x, y)` while dragging from
    /// the cursor cell. Positions outside the grid clamp to its edges.
    pub(crate) fn drag_to(&mut self, x: u16, y: u16) {
        let area = self.last_area;
        if self.shown() == 0 || area.height <= HEADER_HEIGHT {
            return;
        }
        let col = self
            .last_columns
            .iter()
            .find(|&&(_, cx, w)| x >= cx && x < cx + w + COL_GAP)
            .map(|&(c, _, _)| c)
            .or_else(|| {
                // Left or right of the visible columns.
                let first = self.last_columns.first()?;
                let last = self.last_columns.last()?;
                Some(if x < first.1 { first.0 } else { last.0 })
            });
        let Some(col) = col else { return };
        let body_top = area.y + HEADER_HEIGHT;
        let row = if y < body_top {
            self.row_offset.saturating_sub(1)
        } else {
            self.row_offset + (y - body_top) as usize
        }
        .min(self.shown() - 1);
        if (row, col) != (self.row, self.col) && self.anchor.is_none() {
            self.anchor = Some((self.row, self.col));
        }
        self.row = row;
        self.col = col;
    }

    /// Moves the cursor, starting a range selection at the current cell if
    /// none is active (Shift+arrows, or motions after `V`).
    pub(crate) fn extend_by(&mut self, rows: isize, cols: isize) {
        if self.anchor.is_none() {
            self.anchor = Some((self.row, self.col));
        }
        self.move_by(rows, cols);
    }

    /// Starts a range selection at the cursor, or ends it (`V`).
    pub(crate) fn toggle_selection(&mut self) {
        self.anchor = match self.anchor {
            Some(_) => None,
            None if self.columns.is_empty() => None,
            None => Some((self.row, self.col)),
        };
    }

    /// Selects every row and column.
    pub(crate) fn select_all(&mut self) {
        if self.shown() == 0 {
            return;
        }
        self.anchor = Some((0, self.column_at(0)));
        self.row = self.shown() - 1;
        self.col = self.column_at(self.order.len().saturating_sub(1));
    }

    /// Drops the range selection; returns whether there was one.
    pub(crate) fn clear_selection(&mut self) -> bool {
        self.anchor.take().is_some()
    }

    /// The selected range as inclusive `(first row, last row, first
    /// position, last position)` (screen positions of columns, which are
    /// their indices unless reordered), or `None` without a range selection.
    pub(crate) fn selection(&self) -> Option<(usize, usize, usize, usize)> {
        let (ar, ac) = self.anchor?;
        let (pa, pc) = (self.position(ac), self.position(self.col));
        Some((ar.min(self.row), ar.max(self.row), pa.min(pc), pa.max(pc)))
    }

    /// The selected block (the range, or just the cursor cell) as its
    /// columns and rows, as edited, copied out for clipboard formats.
    pub(crate) fn selected_block(&self) -> (Vec<Column>, Vec<Row>) {
        let here = self.position(self.col);
        let (r0, r1, p0, p1) = self.selection().unwrap_or((self.row, self.row, here, here));
        if self.shown() == 0 || self.columns.is_empty() {
            return (Vec::new(), Vec::new());
        }
        let p1 = p1.min(self.order.len().saturating_sub(1));
        // In display order; hidden columns stay out of a copied block.
        let keep: Vec<usize> = (p0..=p1)
            .map(|p| self.column_at(p))
            .filter(|&i| !self.is_hidden(i))
            .collect();
        let columns = keep.iter().map(|&i| self.columns[i].clone()).collect();
        let rows = self
            .edited_rows(r0, r1, 0, self.columns.len() - 1)
            .into_iter()
            .map(|row| {
                keep.iter()
                    .map(|&i| row.get(i).cloned().unwrap_or(Value::Null))
                    .collect::<Vec<_>>()
                    .into_boxed_slice()
            })
            .collect();
        (columns, rows)
    }

    /// Brings [`Measured`] up to date for a pane `width` cells wide and the
    /// rows on screen, measuring only what changed since the last frame
    /// (most frames, nothing). Rows beyond the initial sample may be wider:
    /// the natural widths grow (never shrink) for those on screen so their
    /// values are not cut.
    fn measure(&mut self, width: u16, body_height: usize) {
        let n = self.columns.len();
        let sample = self.rows.len().min(WIDTH_SAMPLE_ROWS);
        let m = &mut self.measured;
        if m.content.len() != n || m.rows > sample {
            // New columns, or rows gone (an added row undone).
            *m = Measured {
                content: vec![0; n],
                ..Measured::default()
            };
        }
        if width > m.bound {
            // A wider pane: only the columns cut at the old bound can need
            // more (every column the first time, the bound being 0).
            let old = m.bound;
            m.bound = width;
            let bound = usize::from(width);
            for (i, c) in self.columns.iter().enumerate() {
                if m.content[i] < old {
                    continue;
                }
                let mut w = header_width(c, bound);
                for v in self.rows[..m.rows].iter().filter_map(|r| r.get(i)) {
                    w = w.max(display_width(v, bound));
                    #[cfg(test)]
                    {
                        m.values += 1;
                    }
                }
                m.content[i] = to_u16(w.min(bound));
            }
            m.window = None;
        }
        // Rows of the sample that arrived since.
        let bound = usize::from(m.bound);
        for row in &self.rows[m.rows..sample] {
            for (c, v) in m.content.iter_mut().zip(row.iter()) {
                *c = (*c).max(to_u16(display_width(v, bound).min(bound)));
                #[cfg(test)]
                {
                    m.values += 1;
                }
            }
        }
        m.rows = sample;

        // The rows on screen, when the sample does not cover them, once
        // per window of rows.
        let end = (self.row_offset + body_height).min(self.shown());
        if end <= WIDTH_SAMPLE_ROWS && self.index.is_none() {
            return;
        }
        let start = if self.index.is_none() {
            self.row_offset.max(WIDTH_SAMPLE_ROWS)
        } else {
            self.row_offset
        };
        let window = Some((self.version, start, end));
        if self.measured.window == window {
            return;
        }
        self.measured.window = window;
        for r in start..end {
            let Some(row) = self.raw(r).and_then(|raw| self.rows.get(raw)) else {
                break;
            };
            for (i, v) in row.iter().enumerate().take(n) {
                let w = display_width(v, bound).min(bound);
                let m = &mut self.measured;
                m.content[i] = m.content[i].max(to_u16(w));
                #[cfg(test)]
                {
                    m.values += 1;
                }
                if !self.sized.get(i).copied().unwrap_or(false) {
                    self.widths[i] = self.widths[i].max(clamp_width(w));
                }
            }
        }
    }

    /// The width each column is drawn at in a pane `width` cells wide.
    ///
    /// A column is drawn at its natural width (`widths`), a fitted one
    /// (`F`) at its content's width, at most the pane's. When the columns
    /// shown then take less than the pane, the room left goes to the
    /// columns whose content is wider than their width, the least-cut
    /// first (the one that needs the fewest cells to be whole; the
    /// leftmost of equals), each up to its content's width: as many columns
    /// as the room allows become whole, rather than all of them a little
    /// less cut. Columns sized by hand get nothing.
    ///
    /// Derived at each render from the measured content, never stored as a
    /// column's width, so a narrower pane takes the room back. Only the
    /// columns that fit are walked, so thousands of columns cost no more.
    fn shown_widths(&self, width: u16) -> Vec<u16> {
        let room = usize::from(width);
        let need = |i: usize| -> u16 {
            let content = self.measured.content.get(i).copied().unwrap_or(0);
            // A sorted column's name has its arrow two cells after it.
            let arrow = match (self.sort.or(self.server_sort), self.columns.get(i)) {
                (Some((c, _)), Some(col)) if c == i => {
                    to_u16((header_width(col, room) + 2).min(room))
                }
                _ => 0,
            };
            content.max(arrow)
        };
        let fitted = |i: usize| self.fitted.get(i).copied().unwrap_or(false);
        let sized = |i: usize| self.sized.get(i).copied().unwrap_or(false);
        let mut shown: Vec<u16> = self
            .widths
            .iter()
            .enumerate()
            .map(|(i, &w)| {
                if fitted(i) {
                    need(i).max(MIN_COL_WIDTH).min(width.max(1))
                } else {
                    w
                }
            })
            .collect();
        // What the columns shown take with the gaps between them, until
        // they don't fit (in `usize`: thousands of columns overflow 16
        // bits), and the cut ones as (cells short, position, column).
        let mut used = 0usize;
        let mut cut = Vec::new();
        for (pos, &i) in self.order.iter().enumerate() {
            if self.is_hidden(i) {
                continue;
            }
            let Some(&w) = shown.get(i) else { continue };
            if used > 0 {
                used += usize::from(COL_GAP);
            }
            used += usize::from(w);
            if used > room {
                return shown;
            }
            let short = need(i).saturating_sub(w);
            if short > 0 && !fitted(i) && !sized(i) {
                cut.push((short, pos, i));
            }
        }
        cut.sort_unstable();
        let mut spare = room - used;
        for (short, _, i) in cut {
            if spare == 0 {
                break;
            }
            let give = usize::from(short).min(spare);
            shown[i] = shown[i].saturating_add(to_u16(give));
            spare -= give;
        }
        shown
    }

    /// Whether every column shown fits in `width` cells at the widths drawn.
    fn all_fit(&self, width: u16) -> bool {
        let mut used = 0usize;
        for &i in &self.order {
            if self.is_hidden(i) {
                continue;
            }
            if used > 0 {
                used += usize::from(COL_GAP);
            }
            used += usize::from(self.shown.get(i).copied().unwrap_or(0));
            if used > usize::from(width) {
                return false;
            }
        }
        true
    }

    /// Adjusts the row offset so the selected row is visible.
    fn scroll_rows_into_view(&mut self, body_height: usize) {
        if self.row < self.row_offset {
            self.row_offset = self.row;
        } else if body_height > 0 && self.row >= self.row_offset + body_height {
            self.row_offset = self.row + 1 - body_height;
        }
    }

    /// Adjusts the column offset so the selected column is visible at the
    /// widths drawn (`shown`); when every column fits, none is scrolled off
    /// (a pane made wider brings back the columns left of the window).
    fn scroll_cols_into_view(&mut self, width: u16) {
        if self.all_fit(width) {
            self.col_offset = 0;
            return;
        }
        // Offsets are screen positions (display order).
        let pos = self.position(self.col);
        if pos < self.col_offset {
            self.col_offset = pos;
        }
        // The leftmost window start from which the selected column still
        // fits, walking left from it: only what fits on screen is summed
        // (in `usize`; 1,700 columns of 40 overflow 16 bits).
        let room = usize::from(width) + usize::from(COL_GAP);
        let mut used = 0usize;
        let mut first = pos;
        for p in (self.col_offset..=pos).rev() {
            let i = self.column_at(p);
            if self.is_hidden(i) {
                first = p;
                continue;
            }
            used += usize::from(self.shown.get(i).copied().unwrap_or(0)) + usize::from(COL_GAP);
            if used > room && p < pos {
                break;
            }
            first = p;
        }
        self.col_offset = first;
    }
}

fn offset(current: usize, delta: isize, len: usize) -> usize {
    if len == 0 {
        return 0;
    }
    current.saturating_add_signed(delta).min(len - 1)
}

fn clamp_width(w: usize) -> u16 {
    u16::try_from(w)
        .unwrap_or(u16::MAX)
        .clamp(MIN_COL_WIDTH, MAX_COL_WIDTH)
}

fn to_u16(w: usize) -> u16 {
    u16::try_from(w).unwrap_or(u16::MAX)
}

/// Width of a value as the grid draws it (see [`put`]), measured no further
/// than `bound` cells: anything wider is reported as `bound + 1` or so, and
/// a value of megabytes costs no more than one as wide as the pane.
/// Gives every row of `rows` narrower than `width` cells the cells it
/// lacks, as [`Value::Absent`]: the rows that came before a column was
/// added (`ResultEvent::ColumnsAdded`).
pub(crate) fn widen(rows: &mut [Row], width: usize) {
    for row in rows.iter_mut().filter(|r| r.len() < width) {
        let mut cells = std::mem::take(row).into_vec();
        cells.resize(width, Value::Absent);
        *row = cells.into_boxed_slice();
    }
}

fn display_width(v: &Value, bound: usize) -> usize {
    measure(v, bound).0
}

/// Width of a column's header (its name, its type), bounded like values.
fn header_width(c: &Column, bound: usize) -> usize {
    measure(&c.name, bound)
        .0
        .max(measure(&type_label(&c.type_name), bound).0)
}

/// `(width, characters walked)` of `v`'s text as drawn, control characters
/// made printable, walking until it is wider than `bound` cells or
/// `4 * (bound + 1)` characters were walked: text of zero-width characters
/// (combining marks) is cut short as well; it is cut when drawn anyway.
/// Formats into a writer that stops early, so no value is turned into a
/// whole string to be measured.
fn measure(v: &dyn std::fmt::Display, bound: usize) -> (usize, usize) {
    struct Meter {
        width: usize,
        walked: usize,
        bound: usize,
    }
    impl std::fmt::Write for Meter {
        fn write_str(&mut self, s: &str) -> std::fmt::Result {
            for c in s.chars() {
                self.width += super::printable(c).width().unwrap_or(0);
                self.walked += 1;
                if self.width > self.bound || self.walked >= 4 * (self.bound + 1) {
                    // Stops the formatting: the rest is never shown.
                    return Err(std::fmt::Error);
                }
            }
            Ok(())
        }
    }
    let mut m = Meter {
        width: 0,
        walked: 0,
        bound,
    };
    // An error here only means the meter stopped early.
    let _ = write!(m, "{v}");
    (m.width, m.walked)
}

/// Whether a column type holds a single number, as the built-in adapters
/// name types: `int`, `bigint unsigned`, `numeric(10,2)`, `REAL`, `double
/// precision`, `money`, `year`, DuckDB's `hugeint` and `ubigint`,
/// ClickHouse's `UInt8` and `Nullable(Decimal(10, 2))`. The type's first
/// word decides, not a substring of it: `interval`, `point`, `int4range`
/// and arrays (`int4[]`, `_int4`, `Array(Int32)`) hold no single number.
pub(crate) fn is_numeric_type(type_name: &str) -> bool {
    let mut t = type_name.trim().to_ascii_lowercase();
    // ClickHouse wraps a type: `Nullable(Int64)`, `LowCardinality(…)`.
    loop {
        let inner = ["nullable(", "lowcardinality("]
            .iter()
            .find_map(|w| t.strip_prefix(w).and_then(|r| r.strip_suffix(')')));
        match inner {
            Some(inner) => t = inner.trim().to_owned(),
            None => break,
        }
    }
    // Arrays: `int4[]`, `integer[3]`, Postgres' internal `_int4`.
    if t.ends_with(']') || t.starts_with('_') {
        return false;
    }
    let base = t
        .split(|c: char| c == '(' || c.is_whitespace())
        .next()
        .unwrap_or("");
    // `int2`…`int256`, `uint8`…`uint256`, `float32`, `decimal128`.
    let sized = |prefix: &str| {
        base.strip_prefix(prefix)
            .is_some_and(|rest| rest.chars().all(|c| c.is_ascii_digit()))
    };
    matches!(
        base,
        "integer"
            | "tinyint"
            | "smallint"
            | "mediumint"
            | "bigint"
            | "hugeint"
            | "utinyint"
            | "usmallint"
            | "uinteger"
            | "ubigint"
            | "uhugeint"
            | "varint"
            | "serial"
            | "smallserial"
            | "bigserial"
            | "real"
            | "double"
            | "numeric"
            | "number"
            | "dec"
            | "fixed"
            | "money"
            | "smallmoney"
            | "year"
    ) || ["int", "uint", "float", "decimal", "serial"]
        .iter()
        .any(|p| sized(p))
}

/// Compact type label for column headers (`character varying(255)` →
/// `varchar(255)`, `timestamp with time zone` → `timestamptz`).
pub(crate) fn type_label(type_name: &str) -> &str {
    match type_name.to_ascii_lowercase().as_str() {
        "character varying" => "varchar",
        "timestamp with time zone" => "timestamptz",
        "timestamp without time zone" => "timestamp",
        "time with time zone" => "timetz",
        "time without time zone" => "time",
        "double precision" => "float8",
        _ => type_name,
    }
}

/// Writes `text` into one line of `width` cells, replacing control characters,
/// eliding with `…` when it does not fit, optionally right-aligned.
fn put(buf: &mut Buffer, x: u16, y: u16, text: &str, width: u16, style: Style, right: bool) {
    let width = width as usize;
    if width == 0 {
        return;
    }
    let mut out = String::with_capacity(width.min(text.len()));
    let mut used = 0;
    let mut truncated = false;
    for c in text.chars().map(super::printable) {
        let w = c.width().unwrap_or(0);
        if used + w > width {
            truncated = true;
            break;
        }
        out.push(c);
        used += w;
    }
    if truncated {
        // Make room for the ellipsis.
        while used + 1 > width {
            match out.pop() {
                Some(c) => used -= c.width().unwrap_or(0),
                None => break,
            }
        }
        out.push('…');
        used += 1;
    }
    let pad = if right { width.saturating_sub(used) } else { 0 };
    buf.set_stringn(x + pad as u16, y, &out, width - pad, style);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Type names as the built-in adapters report them (and as catalogs
    /// list them), each decided from what its value is.
    #[test]
    fn numeric_types_by_what_their_values_are() {
        let numbers = [
            // Postgres
            "int2",
            "int4",
            "int8",
            "integer",
            "bigint",
            "smallint",
            "numeric",
            "numeric(10,2)",
            "real",
            "double precision",
            "float4",
            "float8",
            "money",
            "serial",
            "bigserial",
            // MySQL / MariaDB
            "tinyint",
            "mediumint",
            "int",
            "int(11)",
            "bigint unsigned",
            "decimal(10,2) unsigned",
            "double",
            "float",
            "year",
            // SQLite
            "INTEGER",
            "REAL",
            "NUMERIC",
            "DECIMAL(10,5)",
            "BIGINT",
            // DuckDB
            "hugeint",
            "uhugeint",
            "utinyint",
            "usmallint",
            "uinteger",
            "ubigint",
            "decimal",
            "varint",
            // SQL Server
            "smallmoney",
            "decimal(18,4)",
            // ClickHouse
            "UInt8",
            "Int64",
            "Int256",
            "Float32",
            "Float64",
            "Decimal(10, 2)",
            "Decimal64(3)",
            "Nullable(Int64)",
            "LowCardinality(Nullable(Float64))",
            // Oracle through ODBC
            "NUMBER(10)",
        ];
        for t in numbers {
            assert!(is_numeric_type(t), "{t} holds numbers");
        }
        let not_numbers = [
            // Postgres
            "interval",
            "point",
            "int4range",
            "int8range",
            "numrange",
            "int4multirange",
            "int4[]",
            "_int4",
            "numeric[]",
            "int2vector",
            "bit",
            "varbit",
            "oid[]",
            // MySQL
            "bit",
            "geometry",
            "point",
            "multipoint",
            "set",
            "enum",
            // SQLite
            "",
            "TEXT",
            "BLOB",
            "DATETIME",
            // DuckDB
            "INTEGER[]",
            "integer[3]",
            "list",
            "struct",
            "map",
            "union",
            "array",
            "interval",
            "geometry",
            "boolean",
            // SQL Server
            "uniqueidentifier",
            "datetimeoffset",
            "sql_variant",
            "udt",
            // ClickHouse
            "Array(Int32)",
            "Map(String, Int64)",
            "Tuple(Int8, String)",
            "IntervalDay",
            "Nullable(String)",
            "LowCardinality(String)",
            "Point",
            "IPv4",
            // Text that only contains a number's name
            "varchar",
            "print_job",
            "reality",
        ];
        for t in not_numbers {
            assert!(!is_numeric_type(t), "{t} holds no single number");
        }
    }

    fn results(n: i64) -> Results {
        let mut r = Results::default();
        r.set_columns(vec![
            Column::new("id", "integer"),
            Column::new("name", "text"),
        ]);
        r.append(
            (0..n)
                .map(|i| vec![Value::Int(i), Value::text(format!("name-{i}"))].into_boxed_slice())
                .collect(),
        );
        r
    }

    /// Copy and export see the grid as edited: changed cells, added rows,
    /// and no rows marked for deletion.
    #[test]
    fn shown_rows_and_blocks_are_as_edited() {
        let mut r = results(3);
        r.move_by(0, 1);
        r.set_cell(Value::text("changed"));
        r.move_by(1, 0);
        r.toggle_delete();
        r.add_row();
        r.set_cell(Value::text("added"));
        let names =
            |rows: &[Row]| -> Vec<String> { rows.iter().map(|r| r[1].to_string()).collect() };
        assert_eq!(names(&r.shown_rows()), ["changed", "name-2", "added"]);
        r.first_row();
        r.extend_by(3, 0);
        let (columns, block) = r.selected_block();
        assert_eq!(columns.len(), 1);
        assert_eq!(
            block.iter().map(|r| r[0].to_string()).collect::<Vec<_>>(),
            ["changed", "name-2", "added"]
        );
        assert_eq!(names(&r.selected_rows()), ["changed", "name-2", "added"]);
    }

    fn line(buf: &Buffer, y: u16) -> String {
        (0..buf.area.width)
            .map(|x| buf[(x, y)].symbol().to_owned())
            .collect::<String>()
            .trim_end()
            .to_owned()
    }

    #[test]
    fn renders_header_and_rows_right_aligning_numbers() {
        let mut r = results(3);
        let area = Rect::new(0, 0, 20, 5);
        let mut buf = Buffer::empty(area);
        r.render(area, &mut buf, &Theme::default());
        assert_eq!(line(&buf, 0), "id       name");
        assert_eq!(line(&buf, 1), "integer  text");
        assert_eq!(line(&buf, 2), "      0  name-0");
        assert_eq!(line(&buf, 4), "      2  name-2");
    }

    /// A column added after rows came is shown after the others; the rows
    /// already loaded lack it, drawn as the absent mark, apart from NULL.
    /// The sort and the hidden columns chosen stay.
    #[test]
    fn a_column_added_late_is_absent_from_earlier_rows() {
        let mut r = Results::default();
        r.set_columns(vec![Column::new("a", ""), Column::new("x", "")]);
        r.append(vec![
            vec![Value::Int(2), Value::Null].into(),
            vec![Value::Int(1), Value::Absent].into(),
        ]);
        r.sort_column(0);
        r.set_hidden(1, true);
        r.add_columns(vec![Column::new("b", "")]);
        // A short row, as sent before the column came, gets the cell too.
        r.append(vec![
            vec![Value::Int(3), Value::Null, Value::text("y")].into(),
        ]);
        r.append(vec![vec![Value::Int(0)].into()]);
        assert_eq!(r.columns().len(), 3);
        assert_eq!(r.sort, Some((0, false)));
        assert_eq!(r.hidden_names(), ["x"]);
        assert_eq!(r.shown_value(0, 0), &Value::Int(0));
        assert_eq!(r.shown_value(1, 2), &Value::Absent);
        assert_eq!(r.shown_value(3, 2), &Value::text("y"));
        r.set_hidden(1, false);
        let area = Rect::new(0, 0, 20, 6);
        let mut buf = Buffer::empty(area);
        r.render(area, &mut buf, &Theme::default());
        assert_eq!(line(&buf, 0), "a ▲  x     b");
        assert_eq!(line(&buf, 2), "  0  ·     ·");
        assert_eq!(line(&buf, 3), "  1  ·     ·");
        assert_eq!(line(&buf, 4), "  2  NULL  ·");
        assert_eq!(line(&buf, 5), "  3  NULL  y");
    }

    #[test]
    fn only_visible_rows_are_drawn_and_selection_scrolls() {
        let mut r = results(1_000);
        let area = Rect::new(0, 0, 20, 7); // 5 body rows
        let mut buf = Buffer::empty(area);
        r.render(area, &mut buf, &Theme::default());
        r.page_down();
        r.page_down();
        assert_eq!(r.row, 10);
        let mut buf = Buffer::empty(area);
        r.render(area, &mut buf, &Theme::default());
        assert_eq!(line(&buf, 6), "     10  name-10");
        r.last_row();
        let mut buf = Buffer::empty(area);
        r.render(area, &mut buf, &Theme::default());
        assert_eq!(line(&buf, 6), "    999  name-999");
    }

    #[test]
    fn columns_widen_for_rows_beyond_the_sample() {
        let mut r = Results::default();
        r.set_columns(vec![Column::new("v", "")]);
        let rows = (0..1500)
            .map(|i| {
                let v = if i < 1200 {
                    "x".to_owned()
                } else {
                    "wide value here".to_owned()
                };
                vec![Value::text(v)].into_boxed_slice()
            })
            .collect();
        r.append(rows);
        r.last_row();
        let area = Rect::new(0, 0, 30, 5);
        let mut buf = Buffer::empty(area);
        r.render(area, &mut buf, &Theme::default());
        assert_eq!(line(&buf, 4), "wide value here");
    }

    #[test]
    fn clicks_select_cells_and_headers() {
        let mut r = results(100);
        let area = Rect::new(10, 5, 30, 8);
        let mut buf = Buffer::empty(Rect::new(0, 0, 50, 20));
        r.render(area, &mut buf, &Theme::default());
        // Header row of the second column ("name" starts at x = 10 + 7 + 2).
        assert_eq!(r.click(20, 5), Some(Hit::Header(1)));
        // Third data row, first column.
        assert_eq!(r.click(11, 9), Some(Hit::Cell(2, 0)));
        assert_eq!((r.row, r.col), (2, 0));
        assert_eq!(r.click(0, 0), None, "outside the grid");
    }

    #[test]
    fn long_values_are_elided_and_newlines_shown() {
        let area = Rect::new(0, 0, 6, 1);
        let mut buf = Buffer::empty(area);
        put(&mut buf, 0, 0, "ab\ncdefgh", 6, Style::default(), false);
        assert_eq!(line(&buf, 0), "ab↵cd…");
    }

    #[test]
    fn wide_chars_respect_width() {
        let area = Rect::new(0, 0, 5, 1);
        let mut buf = Buffer::empty(area);
        put(&mut buf, 0, 0, "日本語です", 5, Style::default(), false);
        assert_eq!(line(&buf, 0).replace(' ', ""), "日本…");
    }

    #[test]
    fn horizontal_scroll_keeps_selected_column_visible() {
        let mut r = Results::default();
        r.set_columns(
            (0..10)
                .map(|i| Column::new(format!("column_{i}"), ""))
                .collect(),
        );
        r.append(vec![
            (0..10)
                .map(Value::Int)
                .collect::<Vec<_>>()
                .into_boxed_slice(),
        ]);
        r.last_col();
        let area = Rect::new(0, 0, 30, 4);
        let mut buf = Buffer::empty(area);
        r.render(area, &mut buf, &Theme::default());
        assert!(line(&buf, 0).contains("column_9"), "{}", line(&buf, 0));
    }

    /// A result of text columns named `names`, with `rows`.
    fn text_result(names: &[&str], rows: &[&[&str]]) -> Results {
        let mut r = Results::default();
        r.set_columns(names.iter().map(|n| Column::new(*n, "")).collect());
        r.append(
            rows.iter()
                .map(|row| {
                    row.iter()
                        .map(|v| Value::text(*v))
                        .collect::<Vec<_>>()
                        .into()
                })
                .collect(),
        );
        r
    }

    /// Draws `r` in a pane `width` wide and returns the buffer.
    fn draw(r: &mut Results, width: u16) -> Buffer {
        let area = Rect::new(0, 0, width, 6);
        let mut buf = Buffer::empty(area);
        r.render(area, &mut buf, &Theme::default());
        buf
    }

    /// The natural widths and what is drawn before this change: the widest
    /// value, at most 40 cells.
    const LONG: &str = "0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ+-";

    #[test]
    fn one_long_column_in_a_wide_pane_is_shown_whole() {
        assert_eq!(LONG.len(), 64);
        let mut r = text_result(&["id", "note", "x"], &[&["1", LONG, "y"]]);
        let buf = draw(&mut r, 120);
        assert_eq!(r.shown_column_widths(), [3, 64, 3]);
        assert_eq!(line(&buf, 2), format!("1    {LONG}  y"));
        // The natural width is today's: the room is not remembered.
        assert_eq!(r.column_widths(), [3, 40, 3]);
    }

    #[test]
    fn two_cut_columns_share_the_room_the_least_cut_first() {
        let a = "a".repeat(70); // 30 short of whole
        let b = "b".repeat(50); // 10 short
        let mut r = text_result(&["a", "b"], &[&[&a, &b]]);
        // 40 + 2 + 40 = 82: 18 cells left, 10 make `b` whole, 8 go to `a`.
        draw(&mut r, 100);
        assert_eq!(r.shown_column_widths(), [48, 50]);
        // Room for both.
        draw(&mut r, 122);
        assert_eq!(r.shown_column_widths(), [70, 50]);
        // More room than needed: nothing beyond the content.
        draw(&mut r, 200);
        assert_eq!(r.shown_column_widths(), [70, 50]);
    }

    #[test]
    fn a_column_sized_by_hand_is_left_as_set() {
        let mut r = text_result(&["a", "b"], &[&[LONG, LONG]]);
        r.resize_column(-4); // from 40, before any render
        draw(&mut r, 200);
        assert_eq!(r.shown_column_widths(), [36, 64]);
        // `}` widens from the width drawn, not from the natural one.
        r.move_by(0, 1);
        r.resize_column(4);
        draw(&mut r, 200);
        assert_eq!(r.shown_column_widths(), [36, 68]);
    }

    #[test]
    fn a_pane_made_narrower_goes_back_to_todays_widths() {
        let mut r = text_result(&["id", "note", "x"], &[&["1", LONG, "y"]]);
        draw(&mut r, 50);
        let today = r.shown_column_widths().to_vec();
        assert_eq!(today, [3, 40, 3]);
        draw(&mut r, 160);
        assert_eq!(r.shown_column_widths(), [3, 64, 3]);
        draw(&mut r, 50);
        assert_eq!(r.shown_column_widths(), today);
        // Between: whatever room there is, and no more.
        draw(&mut r, 60);
        assert_eq!(r.shown_column_widths(), [3, 50, 3]);
    }

    #[test]
    fn more_columns_than_fit_change_nothing() {
        let row: Vec<&str> = (0..6).map(|_| LONG).collect();
        let mut r = text_result(&["a", "b", "c", "d", "e", "f"], &[&row]);
        let buf = draw(&mut r, 150);
        assert_eq!(r.shown_column_widths(), [40; 6]);
        assert_eq!(r.col_scroll(), (6, 0, 4), "the fourth is cut at the edge");
        assert!(line(&buf, 2).starts_with(&format!("{}…  ", &LONG[..39])));
    }

    #[test]
    fn a_long_value_costs_no_more_than_the_panes_width_to_measure() {
        let long = Value::text("x".repeat(10_000));
        assert_eq!(measure(&long, 120), (121, 121));
        // Zero-width characters are cut short too.
        let marks = Value::text("\u{301}".repeat(10_000));
        assert!(measure(&marks, 120).1 <= 4 * 121);
        // And the grid measures it so: one value as wide as the pane.
        let mut r = text_result(&["v"], &[&[&"y".repeat(10_000)]]);
        draw(&mut r, 120);
        assert_eq!(r.shown_column_widths(), [120]);
    }

    #[test]
    fn a_frame_of_a_large_result_measures_nothing_again() {
        let mut r = Results::default();
        r.set_columns(vec![Column::new("id", "integer"), Column::new("v", "")]);
        r.append(
            (0..100_000)
                .map(|i| vec![Value::Int(i), Value::text(format!("value {i}"))].into())
                .collect(),
        );
        draw(&mut r, 100);
        let first = r.measured.values;
        assert_eq!(first, 2 * WIDTH_SAMPLE_ROWS, "the sample, once");
        draw(&mut r, 100);
        assert_eq!(r.measured.values, first, "a second frame measures nothing");
        draw(&mut r, 60);
        assert_eq!(r.measured.values, first, "nor does a narrower pane");
        // Far down: the rows on screen, once.
        r.last_row();
        draw(&mut r, 100);
        let after = r.measured.values;
        assert_eq!(after, first + 2 * 4);
        draw(&mut r, 100);
        assert_eq!(r.measured.values, after);
    }

    #[test]
    fn wide_characters_and_escape_sequences_count_as_drawn() {
        // Ten wide characters take 20 cells; an escape sequence is drawn
        // with its control character made visible, one cell each.
        let wide = "日本語のテキストです";
        let escape = "\u{1b}[31mred\u{1b}[0m\u{7}";
        let mut r = text_result(&["w", "e"], &[&[wide, escape]]);
        let buf = draw(&mut r, 80);
        assert_eq!(r.shown_column_widths(), [20, 13]);
        assert_eq!(buf[(22, 2)].symbol(), "�");
        assert_eq!(
            line(&buf, 2).replace(' ', ""),
            format!("{wide}�[31mred�[0m�")
        );
        // Past the old cap of 40 cells, the same: 30 wide characters whole.
        let long = "語".repeat(30);
        let mut r = text_result(&["w", "e"], &[&[&long, escape]]);
        let buf = draw(&mut r, 80);
        assert_eq!(r.shown_column_widths(), [60, 13]);
        assert_eq!(buf[(62, 2)].symbol(), "�");
        assert_eq!(
            line(&buf, 2).replace(' ', ""),
            format!("{long}�[31mred�[0m�")
        );
    }

    #[test]
    fn mouse_header_selection_and_scroll_use_the_widths_drawn() {
        let mut r = text_result(&["id", "note", "x"], &[&["1", LONG, "y"], &["2", "z", "w"]]);
        let buf = draw(&mut r, 120);
        // `x` starts after 3 + 2 + 64 + 2 = 71 cells, header and cells.
        assert_eq!(line(&buf, 0), format!("id   note{}x", " ".repeat(62)));
        assert_eq!(r.click(71, 0), Some(Hit::Header(2)));
        assert_eq!(
            r.click(60, 3),
            Some(Hit::Cell(1, 1)),
            "inside the widened column"
        );
        // A range over the first two columns is drawn across all of `note`.
        r.click(0, 2);
        r.drag_to(60, 3);
        let buf = draw(&mut r, 120);
        let theme = Theme::default();
        assert_eq!(buf[(60, 2)].bg, theme.selection.bg.unwrap_or_default());
        assert_ne!(buf[(71, 2)].bg, buf[(60, 2)].bg);
        assert_eq!(r.col_scroll(), (3, 0, 3));
    }

    #[test]
    fn a_wider_pane_brings_back_columns_scrolled_off() {
        let row: Vec<&str> = (0..4).map(|_| "0123456789").collect();
        let mut r = text_result(&["a", "b", "c", "d"], &[&row]);
        r.last_col();
        draw(&mut r, 20);
        assert_eq!(r.col_scroll().1, 3);
        let buf = draw(&mut r, 60);
        assert_eq!(r.col_scroll(), (4, 0, 4));
        assert!(line(&buf, 0).starts_with("a "));
    }

    #[test]
    fn fit_sizes_one_column_and_again_gives_it_back() {
        let row: Vec<&str> = (0..4).map(|_| LONG).collect();
        let mut r = text_result(&["a", "b", "c", "d"], &[&row]);
        r.move_by(0, 1);
        assert!(r.fit_column());
        draw(&mut r, 100);
        assert_eq!(r.shown_column_widths(), [40, 64, 40, 40]);
        // At most the pane's width.
        draw(&mut r, 30);
        assert_eq!(r.shown_column_widths()[1], 30);
        // A width set by hand is let go; again, automatic.
        r.resize_column(4);
        assert!(r.fit_column());
        assert!(!r.fit_column());
        draw(&mut r, 100);
        assert_eq!(r.shown_column_widths(), [40; 4]);
        // The last column fitted: the scroll makes room for all of it.
        r.last_col();
        r.fit_column();
        let buf = draw(&mut r, 100);
        assert_eq!(r.col_scroll(), (4, 3, 1));
        assert_eq!(line(&buf, 2), LONG);
    }

    #[test]
    fn no_width_panics_on_any_pane() {
        let mut r = text_result(&["id", "note"], &[&["1", LONG]]);
        r.fit_column();
        for width in [0, 1, 2, 3, 5, 44, 300] {
            for height in [0, 1, 2, 3, 6] {
                let area = Rect::new(0, 0, width, height);
                let mut buf = Buffer::empty(area);
                r.render(area, &mut buf, &Theme::default());
            }
        }
    }

    #[test]
    fn type_labels_are_compact() {
        assert_eq!(type_label("timestamp with time zone"), "timestamptz");
        assert_eq!(type_label("INTEGER"), "INTEGER");
    }
}
