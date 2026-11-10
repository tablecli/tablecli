//! Results pane: a virtualised grid.
//!
//! Only the visible window of rows and columns is rendered, so the per-frame
//! cost does not depend on the result size. Column widths are computed from the
//! header and a sample of the first rows, capped, as rows arrive.

use std::time::Duration;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use tablecli_core::{Column, ExecSummary, Row, Value};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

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

/// What the results pane currently shows.
#[derive(Debug, Default)]
pub(crate) struct Results {
    columns: Vec<Column>,
    rows: Vec<Row>,
    widths: Vec<u16>,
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
    /// Geometry of the last render, for mouse hit-testing: the grid area and
    /// the visible columns as (column index, x, width).
    last_area: Rect,
    last_columns: Vec<(usize, u16, u16)>,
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
        self.columns = columns;
    }

    pub(crate) fn append(&mut self, rows: Vec<Row>) {
        let sample = WIDTH_SAMPLE_ROWS
            .saturating_sub(self.rows.len())
            .min(rows.len());
        for row in &rows[..sample] {
            for (i, value) in row.iter().enumerate().take(self.widths.len()) {
                let w = clamp_width(display_width(value));
                if w > self.widths[i] {
                    self.widths[i] = w;
                }
                if value.is_numeric() {
                    self.numeric[i] = true;
                }
            }
        }
        self.rows.extend(rows);
    }

    pub(crate) fn has_result_set(&self) -> bool {
        !self.columns.is_empty()
    }

    pub(crate) fn columns(&self) -> &[Column] {
        &self.columns
    }

    pub(crate) fn rows(&self) -> &[Row] {
        &self.rows
    }

    pub(crate) fn row_count(&self) -> usize {
        self.rows.len()
    }

    /// The selected cell's value.
    pub(crate) fn selected_value(&self) -> Option<&Value> {
        self.rows.get(self.row)?.get(self.col)
    }

    /// Column name of the selected cell.
    pub(crate) fn selected_column(&self) -> Option<&Column> {
        self.columns.get(self.col)
    }

    /// The selected row as tab-separated text.
    pub(crate) fn selected_row_tsv(&self) -> Option<String> {
        let row = self.rows.get(self.row)?;
        Some(
            row.iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\t"),
        )
    }

    pub(crate) fn move_by(&mut self, rows: isize, cols: isize) {
        if self.rows.is_empty() && self.columns.is_empty() {
            return;
        }
        self.row = offset(self.row, rows, self.rows.len());
        self.col = offset(self.col, cols, self.columns.len());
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
        self.row = self.rows.len().saturating_sub(1);
    }

    pub(crate) fn first_col(&mut self) {
        self.col = 0;
    }

    pub(crate) fn last_col(&mut self) {
        self.col = self.columns.len().saturating_sub(1);
    }

    /// Renders the grid into `area`.
    pub(crate) fn render(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme) {
        if area.height <= HEADER_HEIGHT || area.width == 0 || self.columns.is_empty() {
            return;
        }
        let body_height = (area.height - HEADER_HEIGHT) as usize;
        self.page = body_height;
        self.scroll_into_view(area.width, body_height);
        self.grow_widths_for_visible_rows(body_height);

        // Visible columns, starting at col_offset, as many as fit.
        let mut visible = Vec::new();
        let mut x = area.x;
        for (i, &w) in self.widths.iter().enumerate().skip(self.col_offset) {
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
            put(buf, x, area.y, &col.name, w, name_style, false);
            put(
                buf,
                x,
                area.y + 1,
                type_label(&col.type_name),
                w,
                theme.dim,
                false,
            );
        }

        let range = self.selection();
        let end = (self.row_offset + body_height).min(self.rows.len());
        for (screen_row, row_idx) in (self.row_offset..end).enumerate() {
            let y = area.y + HEADER_HEIGHT + screen_row as u16;
            let row = &self.rows[row_idx];
            let row_selected = row_idx == self.row;
            if row_selected {
                buf.set_style(Rect::new(area.x, y, area.width, 1), theme.cursor_line);
            }
            for &(i, x, w) in &visible {
                let value = row.get(i).unwrap_or(&Value::Null);
                let mut style = match value {
                    Value::Null => theme.null,
                    v if v.is_numeric() => theme.number,
                    Value::Bool(_) => theme.boolean,
                    _ => Style::default(),
                };
                if row_selected {
                    style = style.patch(theme.cursor_line);
                }
                if range.is_some_and(|(r0, r1, c0, c1)| {
                    (r0..=r1).contains(&row_idx) && (c0..=c1).contains(&i)
                }) {
                    style = style.patch(theme.selection);
                }
                if row_selected && i == self.col {
                    style = style.patch(theme.cursor_cell);
                }
                let text = value.to_string();
                put(buf, x, y, &text, w, style, self.numeric[i]);
            }
        }
    }

    /// Vertical scroll state: (total rows, first visible row, visible rows).
    pub(crate) fn row_scroll(&self) -> (usize, usize, usize) {
        (self.rows.len(), self.row_offset, self.page)
    }

    /// Horizontal scroll state: (total columns, first visible column,
    /// visible columns).
    pub(crate) fn col_scroll(&self) -> (usize, usize, usize) {
        (self.columns.len(), self.col_offset, self.last_columns.len())
    }

    /// Jumps the selection to row `row` (scrollbar click).
    pub(crate) fn jump_row(&mut self, row: usize) {
        self.row = row.min(self.rows.len().saturating_sub(1));
    }

    /// Jumps the selection to column `col` (scrollbar click).
    pub(crate) fn jump_col(&mut self, col: usize) {
        self.col = col.min(self.columns.len().saturating_sub(1));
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
        if row >= self.rows.len() {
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
        if self.rows.is_empty() || area.height <= HEADER_HEIGHT {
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
        .min(self.rows.len() - 1);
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
        if self.rows.is_empty() {
            return;
        }
        self.anchor = Some((0, 0));
        self.row = self.rows.len() - 1;
        self.col = self.columns.len().saturating_sub(1);
    }

    /// Drops the range selection; returns whether there was one.
    pub(crate) fn clear_selection(&mut self) -> bool {
        self.anchor.take().is_some()
    }

    /// The selected range as inclusive `(first row, last row, first column,
    /// last column)`, or `None` without a range selection.
    pub(crate) fn selection(&self) -> Option<(usize, usize, usize, usize)> {
        let (ar, ac) = self.anchor?;
        Some((
            ar.min(self.row),
            ar.max(self.row),
            ac.min(self.col),
            ac.max(self.col),
        ))
    }

    /// The selected block (the range, or just the cursor cell) as its
    /// columns and rows, copied out for clipboard formats.
    pub(crate) fn selected_block(&self) -> (Vec<Column>, Vec<Row>) {
        let (r0, r1, c0, c1) = self
            .selection()
            .unwrap_or((self.row, self.row, self.col, self.col));
        if self.rows.is_empty() || self.columns.is_empty() {
            return (Vec::new(), Vec::new());
        }
        let r1 = r1.min(self.rows.len() - 1);
        let c1 = c1.min(self.columns.len() - 1);
        let columns = self.columns[c0..=c1].to_vec();
        let rows = self.rows[r0..=r1]
            .iter()
            .map(|row| {
                (c0..=c1)
                    .map(|c| row.get(c).cloned().unwrap_or(Value::Null))
                    .collect::<Vec<_>>()
                    .into_boxed_slice()
            })
            .collect();
        (columns, rows)
    }

    /// Rows beyond the initial sample may be wider; widen (never shrink)
    /// columns for the rows on screen so their values are not clipped.
    fn grow_widths_for_visible_rows(&mut self, body_height: usize) {
        let end = (self.row_offset + body_height).min(self.rows.len());
        if end <= WIDTH_SAMPLE_ROWS {
            return; // already covered by the sample
        }
        for row in &self.rows[self.row_offset.max(WIDTH_SAMPLE_ROWS)..end] {
            for (w, value) in self.widths.iter_mut().zip(row.iter()) {
                *w = (*w).max(clamp_width(display_width(value)));
            }
        }
    }

    /// Adjusts offsets so the selected cell is visible.
    fn scroll_into_view(&mut self, width: u16, body_height: usize) {
        if self.row < self.row_offset {
            self.row_offset = self.row;
        } else if body_height > 0 && self.row >= self.row_offset + body_height {
            self.row_offset = self.row + 1 - body_height;
        }
        if self.col < self.col_offset {
            self.col_offset = self.col;
        }
        // Move the column window right until the selected column fits.
        while self.col_offset < self.col {
            let used: u16 = self.widths[self.col_offset..=self.col]
                .iter()
                .map(|w| w + COL_GAP)
                .sum();
            if used <= width + COL_GAP {
                break;
            }
            self.col_offset += 1;
        }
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

/// Display width of a value in the grid, bounded so huge cells stay cheap.
fn display_width(v: &Value) -> usize {
    match v {
        Value::Text(s) | Value::Json(s) | Value::Other(s) => s
            .chars()
            .take(MAX_COL_WIDTH as usize + 1)
            .map(|c| c.width().unwrap_or(1))
            .sum(),
        other => other.to_string().width(),
    }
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
    for c in text.chars() {
        let c = match c {
            '\n' | '\r' => '↵',
            '\t' => ' ',
            c if c.is_control() => '�',
            c => c,
        };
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

    #[test]
    fn type_labels_are_compact() {
        assert_eq!(type_label("timestamp with time zone"), "timestamptz");
        assert_eq!(type_label("INTEGER"), "INTEGER");
    }
}
