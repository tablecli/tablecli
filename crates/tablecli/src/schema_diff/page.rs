//! The page of a `:diff`: the tables on the left, each with a mark (`+`
//! added, `-` removed, `~` changed) and what changed in it counted; the
//! selected table's differences on the right, grouped (columns, primary
//! key, indexes, foreign keys, checks, triggers, comments), each changed
//! thing with its left and right definitions one above the other.
//! Tables alike on both sides are hidden until `u`.

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};
use tablecli_core::schema_diff::{Change, ColumnAttribute, Counts, Diff, Status, TableDiff};
use tablecli_core::{ColumnInfo, ForeignKey, IndexInfo, TableInfo};

use super::Loaded;
use crate::actions::{Action, Scope};
use crate::ui::catalog::SessionId;
use crate::ui::theme::Theme;
use crate::view::{Bar, Handled, PaneView};

/// How a line of the page reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tone {
    Heading,
    Added,
    Removed,
    Changed,
    /// A left definition under a changed thing.
    Left,
    /// A right definition under a changed thing.
    Right,
    Plain,
    Dim,
}

/// A table in the list: its name, and what happened to it (`None`: alike).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Row {
    pub(crate) name: String,
    pub(crate) status: Option<Status>,
    pub(crate) counts: Counts,
}

impl Row {
    fn mark(&self) -> char {
        match self.status {
            Some(Status::Added) => '+',
            Some(Status::Removed) => '-',
            Some(Status::Changed) => '~',
            None => '=',
        }
    }

    /// What follows the name: `+1 -2 ~3` for a changed table.
    fn counts_text(&self) -> String {
        if self.status != Some(Status::Changed) {
            return String::new();
        }
        let c = self.counts;
        [(c.added, '+'), (c.removed, '-'), (c.changed, '~')]
            .iter()
            .filter(|(n, _)| *n > 0)
            .map(|(n, m)| format!("{m}{n}"))
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// The status bar's line once a diff is read.
pub(crate) fn summary(l: &Loaded) -> String {
    let left_out = match l.problems.len() {
        0 => String::new(),
        n => format!(
            "; {n} table{} left out, unreadable (listed on the page)",
            if n == 1 { "" } else { "s" }
        ),
    };
    if l.diff.is_empty() {
        return format!(
            "{} and {} are alike: {} table{}, no differences{left_out}",
            l.left_label,
            l.right_label,
            l.left_tables,
            if l.left_tables == 1 { "" } else { "s" }
        );
    }
    let c = l.diff.counts();
    format!(
        "{} → {}: {} added, {} removed, {} changed, {} alike · s writes the script{left_out}",
        l.left_label,
        l.right_label,
        c.added,
        c.removed,
        c.changed,
        l.diff.unchanged.len()
    )
}

/// A `:diff`'s page.
#[derive(Debug)]
pub(crate) struct DiffView {
    pub(crate) loaded: Loaded,
    /// The left side's session: the script's tab is for it.
    pub(crate) session: SessionId,
    show_unchanged: bool,
    filter: String,
    filtering: bool,
    /// Index into [`DiffView::rows`].
    selected: usize,
    list_offset: usize,
    detail_offset: usize,
    /// The details have the keys (Tab), not the list.
    on_detail: bool,
    /// As last drawn: the list's rows and area, the details' rows and
    /// their wrapped length.
    list_area: Rect,
    detail_rows: usize,
    detail_len: usize,
}

impl DiffView {
    pub(crate) fn new(loaded: Loaded, session: SessionId) -> Self {
        Self {
            loaded,
            session,
            show_unchanged: false,
            filter: String::new(),
            filtering: false,
            selected: 0,
            list_offset: 0,
            detail_offset: 0,
            on_detail: false,
            list_area: Rect::default(),
            detail_rows: 0,
            detail_len: 0,
        }
    }

    /// The tables listed: those that differ (and the alike ones, with
    /// `u`), by name, those the filter keeps.
    pub(crate) fn rows(&self) -> Vec<Row> {
        let needle = self.filter.to_lowercase();
        let keep = |n: &str| needle.is_empty() || n.to_lowercase().contains(&needle);
        let mut rows: Vec<Row> = self
            .loaded
            .diff
            .tables
            .iter()
            .filter(|t| keep(&t.name))
            .map(|t| Row {
                name: t.name.clone(),
                status: Some(t.status()),
                counts: t.counts(),
            })
            .collect();
        if self.show_unchanged {
            rows.extend(
                self.loaded
                    .diff
                    .unchanged
                    .iter()
                    .filter(|n| keep(n))
                    .map(|n| Row {
                        name: n.clone(),
                        status: None,
                        counts: Counts::default(),
                    }),
            );
            rows.sort_by(|a, b| a.name.cmp(&b.name));
        }
        rows
    }

    /// The name of the selected table, if any is listed.
    pub(crate) fn selected_name(&self) -> Option<String> {
        self.rows().get(self.selected).map(|r| r.name.clone())
    }

    fn select_name(&mut self, name: Option<String>) {
        let rows = self.rows();
        self.selected = name
            .and_then(|n| rows.iter().position(|r| r.name == n))
            .unwrap_or(0)
            .min(rows.len().saturating_sub(1));
        self.detail_offset = 0;
    }

    /// `u`: the tables alike on both sides listed too, or hidden again.
    pub(crate) fn toggle_unchanged(&mut self) {
        let name = self.selected_name();
        self.show_unchanged = !self.show_unchanged;
        self.select_name(name);
    }

    /// `/`: typing filters the tables by name.
    pub(crate) fn start_filter(&mut self) {
        self.filtering = true;
        self.on_detail = false;
    }

    /// Tab: the keys go to the details, or back to the list.
    pub(crate) fn switch_side(&mut self) {
        self.on_detail = !self.on_detail;
    }

    fn move_by(&mut self, delta: isize) {
        if self.on_detail {
            let max = self.detail_len.saturating_sub(self.detail_rows.max(1));
            self.detail_offset = self.detail_offset.saturating_add_signed(delta).min(max);
        } else {
            let last = self.rows().len().saturating_sub(1);
            let next = self.selected.saturating_add_signed(delta).min(last);
            if next != self.selected {
                self.selected = next;
                self.detail_offset = 0;
            }
        }
    }

    fn page(&self) -> isize {
        let rows = if self.on_detail {
            self.detail_rows
        } else {
            usize::from(self.list_area.height)
        };
        rows.max(2) as isize - 1
    }

    /// The details of the selected table, a line each.
    pub(crate) fn detail(&self) -> Vec<(Tone, String)> {
        let Some(name) = self.selected_name() else {
            return Vec::new();
        };
        let l = &self.loaded;
        match l.diff.table(&name) {
            Some(t) => table_detail(t, &l.left_label, &l.right_label),
            None => vec![
                (Tone::Heading, format!("= {name}")),
                (Tone::Dim, "Alike on both sides.".into()),
            ],
        }
    }

    /// What the page says above the list, and the tables left out.
    fn header(&self) -> Vec<(Tone, String)> {
        let l = &self.loaded;
        let c = l.diff.counts();
        let alike = l.diff.unchanged.len();
        let mut out = vec![(
            Tone::Dim,
            format!(
                "{} → {}  ·  {} added · {} removed · {} changed · {alike} alike{}",
                l.left_label,
                l.right_label,
                c.added,
                c.removed,
                c.changed,
                match (alike, self.show_unchanged) {
                    (0, _) => "",
                    (_, false) => " (u lists them)",
                    (_, true) => " (u hides them)",
                }
            ),
        )];
        if !l.problems.is_empty() {
            let names: Vec<String> = l
                .problems
                .iter()
                .map(|(t, why)| format!("{t} ({why})"))
                .collect();
            out.push((
                Tone::Removed,
                format!("Left out, unreadable: {}", names.join("; ")),
            ));
        }
        out
    }
}

/// `text` as a cell may hold it ([`crate::ui::printable`]): names and
/// definitions come from the database.
pub(super) fn clean(text: &str) -> String {
    text.chars().map(crate::ui::printable).collect()
}

fn plural(n: usize, one: &str) -> String {
    format!("{n} {one}{}", if n == 1 { "" } else { "s" })
}

fn column_text(c: &ColumnInfo) -> String {
    let mut s = c.name.clone();
    if !c.type_name.is_empty() {
        s.push(' ');
        s.push_str(&c.type_name);
    }
    if !c.nullable {
        s.push_str(" NOT NULL");
    }
    if let Some(d) = &c.default {
        s.push_str(" DEFAULT ");
        s.push_str(d);
    }
    if c.primary_key {
        s.push_str(" PRIMARY KEY");
    }
    s
}

/// An index as the page shows it: a Postgres definition from its method
/// on (where order, method and predicate show), else its columns and
/// what else was read of it (MySQL: prefix lengths, order, type), which
/// the diff compares too.
fn index_text(i: &IndexInfo) -> String {
    let unique = if i.unique { " UNIQUE" } else { "" };
    let note = i.spec_note();
    if i.create_index_spec().is_some() {
        return format!("{}{unique} {}", i.name, note.unwrap_or_default());
    }
    if i.constraint_spec().is_some() {
        return format!("{} constraint {}", i.name, note.unwrap_or_default());
    }
    let text = format!("{}{unique} ({})", i.name, i.columns.join(", "));
    match note {
        Some(note) => format!("{text} {note}"),
        None => text,
    }
}

fn key_text(k: &ForeignKey) -> String {
    let to = match &k.ref_schema {
        Some(s) => format!("{s}.{}", k.ref_table),
        None => k.ref_table.clone(),
    };
    let arrow = format!(
        "({}) → {to} ({})",
        k.columns.join(", "),
        k.ref_columns.join(", ")
    );
    match &k.name {
        Some(n) => format!("{n} {arrow}"),
        None => arrow,
    }
}

fn named_text((name, text): &(String, String)) -> String {
    format!("{name}: {text}")
}

fn attribute_name(a: ColumnAttribute) -> &'static str {
    match a {
        ColumnAttribute::Type => "type",
        ColumnAttribute::Nullability => "nullability",
        ColumnAttribute::Default => "default",
        ColumnAttribute::PrimaryKey => "primary key",
    }
}

/// `text` as lines at `indent`, those after the first indented two more.
fn push_text(out: &mut Vec<(Tone, String)>, tone: Tone, indent: &str, text: &str) {
    for (i, line) in text.lines().enumerate() {
        let pad = if i == 0 { "" } else { "  " };
        out.push((tone, format!("{indent}{pad}{line}")));
    }
    if text.is_empty() {
        out.push((tone, indent.trim_end().to_owned()));
    }
}

/// Two definitions of several lines (a trigger's body) as one: the lines
/// both have once, dim, and those that differ marked `left` and `right`
/// where they differ, rather than both texts whole one above the other.
fn push_changed_lines(out: &mut Vec<(Tone, String)>, left: &str, right: &str) {
    use similar::{ChangeTag, TextDiff};
    let diff = TextDiff::from_lines(left, right);
    for change in diff.iter_all_changes() {
        let line = change.value().trim_end_matches(['\n', '\r']);
        out.push(match change.tag() {
            ChangeTag::Equal => (Tone::Dim, format!("             {line}")),
            ChangeTag::Delete => (Tone::Left, format!("      left   {line}")),
            ChangeTag::Insert => (Tone::Right, format!("      right  {line}")),
        });
    }
}

/// One group of a changed table: each added, removed and changed thing;
/// a changed one with its left and right definitions under it.
fn group<T>(
    out: &mut Vec<(Tone, String)>,
    title: &str,
    items: &[Diff<T>],
    text: impl Fn(&T) -> String,
    name: impl Fn(&T) -> String,
    what: impl Fn(&Change<T>) -> String,
) {
    if items.is_empty() {
        return;
    }
    out.push((Tone::Plain, String::new()));
    out.push((Tone::Heading, title.to_owned()));
    for item in items {
        match item {
            Diff::Added(t) => push_text(out, Tone::Added, "  + ", &text(t)),
            Diff::Removed(t) => push_text(out, Tone::Removed, "  - ", &text(t)),
            Diff::Changed(c) => {
                let what = what(c);
                let head = if what.is_empty() {
                    name(&c.right)
                } else {
                    format!("{}: {what}", name(&c.right))
                };
                out.push((Tone::Changed, format!("  ~ {head}")));
                let (left, right) = (text(&c.left), text(&c.right));
                if left.lines().nth(1).is_some() || right.lines().nth(1).is_some() {
                    push_changed_lines(out, &left, &right);
                } else {
                    push_text(out, Tone::Left, "      left   ", &left);
                    push_text(out, Tone::Right, "      right  ", &right);
                }
            }
        }
    }
}

/// The whole of a table only one side has.
fn table_whole(out: &mut Vec<(Tone, String)>, info: &TableInfo) {
    let mut plain = |title: &str, lines: Vec<String>| {
        if lines.is_empty() {
            return;
        }
        out.push((Tone::Plain, String::new()));
        out.push((Tone::Heading, title.to_owned()));
        for l in lines {
            push_text(out, Tone::Plain, "    ", &l);
        }
    };
    plain("Columns", info.columns.iter().map(column_text).collect());
    let pk = info.primary_key();
    if !pk.is_empty() {
        plain("Primary key", vec![format!("({})", pk.join(", "))]);
    }
    plain(
        "Indexes",
        info.indexes
            .iter()
            .filter(|i| !i.primary)
            .map(index_text)
            .collect(),
    );
    plain(
        "Foreign keys",
        info.foreign_keys.iter().map(key_text).collect(),
    );
    plain("Checks", info.checks.iter().map(named_text).collect());
    plain("Triggers", info.triggers.iter().map(named_text).collect());
    plain("Comments", info.comments.iter().map(named_text).collect());
}

/// The differences of one table, a line each.
pub(crate) fn table_detail(t: &TableDiff, left: &str, right: &str) -> Vec<(Tone, String)> {
    let mut out = Vec::new();
    match (&t.left, &t.right) {
        (None, Some(r)) => {
            out.push((Tone::Added, format!("+ {}", t.name)));
            out.push((Tone::Dim, format!("Only in {right}: added")));
            table_whole(&mut out, r);
        }
        (Some(l), None) => {
            out.push((Tone::Removed, format!("- {}", t.name)));
            out.push((Tone::Dim, format!("Only in {left}: removed")));
            table_whole(&mut out, l);
        }
        _ => {
            let c = t.counts();
            out.push((Tone::Changed, format!("~ {}", t.name)));
            out.push((
                Tone::Dim,
                format!(
                    "left: {left} · right: {right} · {} added, {} removed, {} changed",
                    c.added, c.removed, c.changed
                ),
            ));
            let ch = &t.changes;
            group(
                &mut out,
                "Columns",
                &ch.columns,
                column_text,
                |c| c.name.clone(),
                |c| {
                    c.attributes()
                        .into_iter()
                        .map(attribute_name)
                        .collect::<Vec<_>>()
                        .join(", ")
                },
            );
            if let Some(pk) = &ch.primary_key {
                let cols = |v: &Vec<String>| {
                    if v.is_empty() {
                        "none".to_owned()
                    } else {
                        format!("({})", v.join(", "))
                    }
                };
                out.push((Tone::Plain, String::new()));
                out.push((Tone::Heading, "Primary key".into()));
                out.push((Tone::Changed, "  ~ its columns".into()));
                out.push((Tone::Left, format!("      left   {}", cols(&pk.left))));
                out.push((Tone::Right, format!("      right  {}", cols(&pk.right))));
            }
            group(
                &mut out,
                "Indexes",
                &ch.indexes,
                index_text,
                |i| i.name.clone(),
                |_| String::new(),
            );
            group(
                &mut out,
                "Foreign keys",
                &ch.foreign_keys,
                key_text,
                |k| {
                    k.name
                        .clone()
                        .unwrap_or_else(|| format!("({})", k.columns.join(", ")))
                },
                |_| String::new(),
            );
            let name = |n: &(String, String)| n.0.clone();
            let none = |_: &Change<(String, String)>| String::new();
            group(&mut out, "Checks", &ch.checks, named_text, name, none);
            group(&mut out, "Triggers", &ch.triggers, named_text, name, none);
            group(&mut out, "Comments", &ch.comments, named_text, name, none);
            if let Some(r) = &ch.rowid {
                let rowid = |b: bool| if b { "with rowid" } else { "WITHOUT ROWID" };
                out.push((Tone::Plain, String::new()));
                out.push((Tone::Heading, "Rows".into()));
                out.push((Tone::Changed, "  ~ rowid".into()));
                out.push((Tone::Left, format!("      left   {}", rowid(r.left))));
                out.push((Tone::Right, format!("      right  {}", rowid(r.right))));
            }
        }
    }
    out
}

/// `text` cut into pieces of at most `width` characters, the pieces after
/// the first indented by four.
fn wrap(text: &str, width: usize) -> Vec<String> {
    let width = width.max(8);
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= width {
        return vec![text.to_owned()];
    }
    let mut out = vec![chars[..width].iter().collect::<String>()];
    let rest = &chars[width..];
    for piece in rest.chunks(width - 4) {
        out.push(format!("    {}", piece.iter().collect::<String>()));
    }
    out
}

fn style(theme: &Theme, tone: Tone) -> Style {
    match tone {
        Tone::Heading => theme.header.add_modifier(Modifier::BOLD),
        Tone::Added => theme.success,
        Tone::Removed => theme.error,
        Tone::Changed => theme.accent,
        Tone::Left => theme.error.remove_modifier(Modifier::BOLD),
        Tone::Right => theme.success.remove_modifier(Modifier::BOLD),
        Tone::Plain => Style::default(),
        Tone::Dim => theme.dim,
    }
}

fn mark_style(theme: &Theme, status: Option<Status>) -> Style {
    match status {
        Some(Status::Added) => theme.success,
        Some(Status::Removed) => theme.error,
        Some(Status::Changed) => theme.accent,
        None => theme.dim,
    }
}

impl PaneView for DiffView {
    fn title(&self, theme: &Theme) -> Vec<Span<'static>> {
        let c = self.loaded.diff.counts();
        vec![
            Span::raw(" [3] Schema diff "),
            Span::styled("· ", theme.dim),
            Span::raw(format!(
                "{} → {} · {} ",
                clean(&self.loaded.left_label),
                clean(&self.loaded.right_label),
                if self.loaded.diff.is_empty() {
                    "alike".to_owned()
                } else {
                    plural(c.total(), "table") + " differ"
                }
            )),
        ]
    }

    fn scope(&self) -> Scope {
        Scope::SchemaDiff
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme) {
        if area.is_empty() {
            return;
        }
        let mut y = area.y;
        let width = usize::from(area.width);
        for (tone, text) in self.header() {
            if y >= area.bottom() {
                return;
            }
            let shown: String = text.chars().map(crate::ui::printable).take(width).collect();
            buf.set_string(area.x, y, shown, style(theme, tone));
            y += 1;
        }
        if y < area.bottom() {
            y += 1;
        }
        let body = Rect::new(area.x, y, area.width, area.bottom().saturating_sub(y));
        if body.is_empty() {
            return;
        }
        let rows = self.rows();
        if self.loaded.diff.is_empty() && !self.show_unchanged {
            let l = &self.loaded;
            let lines = vec![
                Line::styled(
                    clean(&format!(
                        "{} and {} are alike.",
                        l.left_label, l.right_label
                    )),
                    theme.success.add_modifier(Modifier::BOLD),
                ),
                Line::raw(format!(
                    "{} on the left, {} on the right: no table, column, key, index, check \
                     or trigger differs.",
                    plural(l.left_tables, "table"),
                    plural(l.right_tables, "table")
                )),
                Line::styled(
                    if l.diff.unchanged.is_empty() {
                        String::new()
                    } else {
                        "u lists the tables.".to_owned()
                    },
                    theme.dim,
                ),
            ];
            Paragraph::new(lines)
                .wrap(ratatui::widgets::Wrap { trim: false })
                .render(body, buf);
            self.list_area = Rect::default();
            return;
        }
        // The list: as wide as its names, at most two fifths of the pane.
        let longest = rows
            .iter()
            .map(|r| r.name.chars().count() + r.counts_text().chars().count() + 4)
            .max()
            .unwrap_or(10)
            .max(self.filter.chars().count() + 3);
        let list_w = (longest as u16)
            .clamp(18, (area.width * 2 / 5).max(18))
            .min(area.width);
        let filter_row = self.filtering || !self.filter.is_empty();
        let list_h = body.height.saturating_sub(u16::from(filter_row));
        self.list_area = Rect::new(body.x, body.y, list_w, list_h);
        self.selected = self.selected.min(rows.len().saturating_sub(1));
        let h = usize::from(list_h);
        if self.selected < self.list_offset {
            self.list_offset = self.selected;
        } else if h > 0 && self.selected >= self.list_offset + h {
            self.list_offset = self.selected + 1 - h;
        }
        for (i, row) in rows.iter().enumerate().skip(self.list_offset).take(h) {
            let ry = body.y + (i - self.list_offset) as u16;
            let selected = i == self.selected;
            let base = if selected {
                if self.on_detail {
                    theme.cursor_line
                } else {
                    theme.list_selected
                }
            } else {
                Style::default()
            };
            if selected {
                buf.set_style(Rect::new(body.x, ry, list_w, 1), base);
            }
            let w = usize::from(list_w);
            let counts = row.counts_text();
            let name_w = w.saturating_sub(2 + counts.chars().count() + 1);
            let mut name: String = row
                .name
                .chars()
                .map(crate::ui::printable)
                .take(name_w)
                .collect();
            if row.name.chars().count() > name_w && name_w > 0 {
                name.pop();
                name.push('…');
            }
            buf.set_string(
                body.x,
                ry,
                row.mark().to_string(),
                mark_style(theme, row.status).patch(base),
            );
            let name_style = if row.status.is_none() {
                theme.dim.patch(base)
            } else {
                base
            };
            buf.set_string(body.x + 2, ry, &name, name_style);
            if !counts.is_empty() && w > counts.chars().count() {
                let cx = body.x + (w - counts.chars().count()) as u16;
                buf.set_string(cx, ry, &counts, theme.dim.patch(base));
            }
        }
        if rows.is_empty() {
            buf.set_string(
                body.x,
                body.y,
                if self.filter.is_empty() {
                    "No table differs"
                } else {
                    "No table matches"
                },
                theme.dim,
            );
        }
        if filter_row {
            let text = format!(
                "/{}{}",
                clean(&self.filter),
                if self.filtering { "▏" } else { "" }
            );
            let shown: String = text.chars().take(usize::from(list_w)).collect();
            buf.set_string(body.x, body.bottom() - 1, shown, theme.accent);
        }
        // The separator, then the details.
        let sx = body.x + list_w;
        if sx >= body.right() {
            return;
        }
        let sep = if self.on_detail {
            theme.border_focused
        } else {
            theme.border
        };
        for ry in body.y..body.bottom() {
            buf.set_string(sx, ry, "│", sep);
        }
        let dx = sx + 2;
        if dx >= body.right() {
            return;
        }
        let dw = usize::from(body.right() - dx);
        let lines: Vec<(Tone, String)> = self
            .detail()
            .into_iter()
            .flat_map(|(tone, text)| wrap(&clean(&text), dw).into_iter().map(move |t| (tone, t)))
            .collect();
        self.detail_rows = usize::from(body.height);
        self.detail_len = lines.len();
        let max = self.detail_len.saturating_sub(self.detail_rows);
        self.detail_offset = self.detail_offset.min(max);
        for (i, (tone, text)) in lines
            .iter()
            .skip(self.detail_offset)
            .take(self.detail_rows)
            .enumerate()
        {
            buf.set_string(dx, body.y + i as u16, text, style(theme, *tone));
        }
    }

    fn bars(&self) -> [Option<Bar>; 2] {
        let rows = (self.detail_len > self.detail_rows && self.detail_rows > 0).then_some((
            self.detail_len,
            self.detail_offset,
            self.detail_rows,
        ));
        [rows, None]
    }

    fn scroll_by(&mut self, _dx: isize, dy: isize) {
        let max = self.detail_len.saturating_sub(self.detail_rows.max(1));
        self.detail_offset = self.detail_offset.saturating_add_signed(dy).min(max);
    }

    fn jump(&mut self, _axis: crate::view::Axis, index: usize) {
        let max = self.detail_len.saturating_sub(self.detail_rows.max(1));
        self.detail_offset = index.min(max);
    }

    fn on_key(&mut self, key: &KeyEvent) -> Handled {
        if self.filtering {
            match key.code {
                KeyCode::Esc => {
                    self.filtering = false;
                    self.filter.clear();
                    self.select_name(None);
                }
                KeyCode::Enter => self.filtering = false,
                KeyCode::Down | KeyCode::Up => {
                    self.move_by(if key.code == KeyCode::Down { 1 } else { -1 });
                }
                _ => {
                    if crate::keys::edit_line(&mut self.filter, key) {
                        self.select_name(None);
                    } else {
                        return Handled::No;
                    }
                }
            }
            return Handled::Yes;
        }
        let ctrl = crate::keys::cmd(key);
        let page = self.page();
        match key.code {
            KeyCode::Char('d') if ctrl => self.move_by(page),
            KeyCode::Char('u') if ctrl => self.move_by(-page),
            _ if ctrl || key.modifiers.contains(crossterm::event::KeyModifiers::ALT) => {
                return Handled::No;
            }
            KeyCode::Down | KeyCode::Char('j') => self.move_by(1),
            KeyCode::Up | KeyCode::Char('k') => self.move_by(-1),
            KeyCode::PageDown | KeyCode::Char(' ') => self.move_by(page),
            KeyCode::PageUp => self.move_by(-page),
            KeyCode::Home | KeyCode::Char('g') => self.move_by(isize::MIN / 2),
            KeyCode::End | KeyCode::Char('G') => self.move_by(isize::MAX / 2),
            // Two sides: Shift+Tab, the way back, is the same switch.
            KeyCode::Tab | KeyCode::BackTab => self.switch_side(),
            KeyCode::Enter | KeyCode::Right | KeyCode::Char('l') => self.on_detail = true,
            KeyCode::Left | KeyCode::Char('h') => self.on_detail = false,
            KeyCode::Char('u') => self.toggle_unchanged(),
            KeyCode::Char('/') => self.start_filter(),
            KeyCode::Char('s') => return Handled::Do(Action::SchemaDiffScript),
            KeyCode::Esc if self.on_detail => self.on_detail = false,
            KeyCode::Esc if !self.filter.is_empty() => {
                self.filter.clear();
                self.select_name(None);
            }
            _ => return Handled::No,
        }
        Handled::Yes
    }

    fn on_click(&mut self, _area: Rect, x: u16, y: u16, _double: bool) -> Handled {
        let a = self.list_area;
        if x >= a.x && x < a.right() && y >= a.y && y < a.bottom() {
            let i = self.list_offset + usize::from(y - a.y);
            if i < self.rows().len() {
                if i != self.selected {
                    self.detail_offset = 0;
                }
                self.selected = i;
            }
            self.on_detail = false;
        } else if x >= a.right() && a.width > 0 {
            self.on_detail = true;
        }
        Handled::Yes
    }
}

#[cfg(test)]
mod tests {
    use tablecli_core::TableInfo;
    use tablecli_core::schema_diff::{Snapshot, diff};

    use super::{Tone, table_detail};

    fn with_trigger(body: &str) -> Snapshot {
        let info = TableInfo {
            triggers: vec![("audit".into(), body.into())],
            ..TableInfo::default()
        };
        Snapshot::new("main", vec![("t".into(), info)])
    }

    /// A trigger of several lines changed in one: its lines shown once,
    /// the one that differs as left and right.
    #[test]
    fn a_changed_definition_of_several_lines_marks_its_changed_lines() {
        let d = diff(
            &with_trigger("CREATE TRIGGER audit\nBEGIN\n  SET x = 1;\nEND"),
            &with_trigger("CREATE TRIGGER audit\nBEGIN\n  SET x = 2;\nEND"),
        );
        let lines = table_detail(&d.tables[0], "main", "next");
        let from = lines
            .iter()
            .position(|(_, l)| l == "  ~ audit")
            .expect("the trigger");
        assert_eq!(
            &lines[from + 1..],
            &[
                (
                    Tone::Dim,
                    "             audit: CREATE TRIGGER audit".to_owned()
                ),
                (Tone::Dim, "             BEGIN".to_owned()),
                (Tone::Left, "      left     SET x = 1;".to_owned()),
                (Tone::Right, "      right    SET x = 2;".to_owned()),
                (Tone::Dim, "             END".to_owned()),
            ]
        );
        // One line each: both shown whole, as before.
        let d = diff(&with_trigger("a"), &with_trigger("b"));
        let lines = table_detail(&d.tables[0], "main", "next");
        assert!(lines.contains(&(Tone::Left, "      left   audit: a".to_owned())));
        assert!(lines.contains(&(Tone::Right, "      right  audit: b".to_owned())));
    }
}
