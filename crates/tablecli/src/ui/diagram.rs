//! The ER diagram as a results view (`:erd`, see `erd.rs`, ADR 0015): the
//! visible part of the drawing, coloured from the theme, scrolling both
//! ways, keys and clicks; and the `/` popup to find a table in it.

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use unicode_width::UnicodeWidthStr;

use crate::actions::{Action, Scope};
use crate::app::App;
use crate::erd::DiagramView;
use crate::erd::draw::Cell;
use crate::ui::labels::{GAP, Label, cut, draw_row, put};
use crate::ui::theme::Theme;
use crate::view::{Axis, Bar, Handled, PaneView};

/// The mark on a box's top border that redraws the diagram around it.
pub(crate) const JUMP_MARK: char = '◎';

/// Where box `b`'s jump mark is in the drawing.
fn mark_at(b: &crate::erd::draw::Placed) -> (usize, usize) {
    (b.x + b.width.saturating_sub(3), b.y)
}

impl DiagramView {
    /// The first row's labels for a row `width` wide: the full form when
    /// it fits (the centre's name cut to the room left), else shorter
    /// ones that stay clickable.
    pub(crate) fn labels(&self, width: usize) -> Vec<Label> {
        let (around, steps) = self.around_text();
        let (back, forward) = (!self.back.is_empty(), !self.forward.is_empty());
        let detail = self.detail.name();
        // (Detail spelt out, Back and Forward spelt out), shortest last.
        let tier = |(long, words): (bool, bool), around: String| {
            vec![
                if long {
                    Label::list(Action::DiagramDetail, "Detail: ", detail)
                } else {
                    Label::list(Action::DiagramDetail, "Detail", "")
                },
                Label::list(Action::DiagramSteps, around, steps.clone()),
                Label::button(
                    Action::DiagramBack,
                    if words { "‹ Back" } else { "‹" },
                    back,
                ),
                Label::button(
                    Action::DiagramForward,
                    if words { "Forward ›" } else { "›" },
                    forward,
                ),
            ]
        };
        let total = |labels: &[Label]| labels.iter().map(|l| l.width() + GAP).sum::<usize>() - GAP;
        // The Around label's prefix holds the centre's name: the longest
        // form it fits in whole, else cut to fit, keeping a few letters.
        let forms = [(true, true), (true, false), (false, false)];
        let room = |form| width.saturating_sub(total(&tier(form, String::new())));
        if let Some(&form) = forms.iter().find(|&&f| around.width() <= room(f)) {
            return tier(form, around);
        }
        for form in forms {
            let room = room(form);
            if room >= 12 {
                let cut_name = cut(around.trim_end_matches(": "), room - 2);
                return tier(form, format!("{cut_name}: "));
            }
        }
        vec![
            Label::list(Action::DiagramDetail, "Detail", ""),
            Label::list(Action::DiagramSteps, "Around", ""),
            Label::button(Action::DiagramBack, "‹", back),
            Label::button(Action::DiagramForward, "›", forward),
        ]
    }

    /// Draws the first row: the labels, then the note, dim, if one fits.
    fn render_labels(&mut self, row: Rect, buf: &mut Buffer, theme: &Theme) {
        let labels = self.labels(usize::from(row.width));
        self.drawn.labels = draw_row(buf, row, &labels, theme);
        if let Some(note) = &self.note {
            let used: usize = labels.iter().map(|l| l.width() + GAP).sum();
            let x = row
                .x
                .saturating_add(u16::try_from(used).unwrap_or(u16::MAX));
            if x < row.right() {
                let room = usize::from(row.right() - x);
                let mut at = x;
                // Notes hold table names: cleaned and cut like a box's.
                let text: String = note.chars().map(crate::ui::printable).collect();
                put(buf, &mut at, row, &cut(&text, room), theme.dim);
            }
        }
    }
}

impl PaneView for DiagramView {
    fn title(&self, theme: &Theme) -> Vec<Span<'static>> {
        let mut title = vec![
            Span::raw(" [3] Diagram "),
            Span::styled("· ", theme.dim),
            Span::raw(format!(
                "{} table{} · {} key{} ",
                self.tables,
                if self.tables == 1 { "" } else { "s" },
                self.links,
                if self.links == 1 { "" } else { "s" }
            )),
        ];
        if self.skipped > 0 {
            title.push(Span::styled(
                format!("· {} more left out ", self.skipped),
                theme.accent,
            ));
        }
        title
    }

    fn scope(&self) -> Scope {
        Scope::Diagram
    }

    /// The labels on the first row; the drawing under them.
    fn render(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme) {
        self.drawn = crate::erd::Drawn::default();
        if area.is_empty() {
            return;
        }
        self.render_labels(Rect::new(area.x, area.y, area.width, 1), buf, theme);
        let body = Rect::new(area.x, area.y + 1, area.width, area.height - 1);
        self.drawn.body = body;
        self.scroll.viewport = (usize::from(body.width), usize::from(body.height));
        // Just read: the view starts on the outlined table (the centre).
        if std::mem::take(&mut self.recentre)
            && let Some(t) = self.found
            && !body.is_empty()
        {
            self.scroll_to(t);
        }
        let content = self.content();
        self.scroll.clamp(content);
        let (sx, sy) = self.scroll.offset;
        let found = self
            .found
            .and_then(|t| self.drawing.boxes.iter().find(|b| b.table == t))
            .cloned();
        let centre = self
            .centre()
            .and_then(|t| self.drawing.boxes.iter().find(|b| b.table == t))
            .cloned();
        // A mark on every box but the centre's: a click on it jumps.
        let marks: Vec<(usize, usize)> = self
            .drawing
            .boxes
            .iter()
            .filter(|b| centre.as_ref().is_none_or(|c| c.table != b.table) && b.width >= 5)
            .map(mark_at)
            .collect();
        let style = |cell: Cell| -> Style {
            match cell {
                Cell::Blank | Cell::Column => Style::default(),
                Cell::Line => theme.border_focused,
                Cell::Arrow => theme.accent,
                Cell::Frame => theme.border,
                Cell::Name => theme.accent.add_modifier(Modifier::BOLD),
                Cell::Type | Cell::More => theme.dim,
                Cell::Key => theme.key,
            }
        };
        // Only the visible part is copied.
        for row in 0..usize::from(body.height) {
            let y = sy + row;
            let (Some(chars), Some(cells)) = (self.drawing.rows.get(y), self.drawing.cells.get(y))
            else {
                break;
            };
            for col in 0..usize::from(body.width) {
                let x = sx + col;
                let (Some(&ch), Some(&cell)) = (chars.get(x), cells.get(x)) else {
                    break;
                };
                if ch == ' ' {
                    continue;
                }
                let mut st = style(cell);
                let within = |b: &crate::erd::draw::Placed| {
                    x >= b.x && x < b.x + b.width && y >= b.y && y < b.y + b.height
                };
                // The centre stands out even when another table is outlined.
                if cell == Cell::Frame && centre.as_ref().is_some_and(within) {
                    st = theme.key.add_modifier(Modifier::BOLD);
                }
                if cell == Cell::Frame && found.as_ref().is_some_and(within) {
                    st = theme.accent.add_modifier(Modifier::BOLD);
                }
                let mut ch = ch;
                if cell == Cell::Frame && marks.contains(&(x, y)) {
                    ch = JUMP_MARK;
                    st = theme.key;
                }
                let pos = (body.x + col as u16, body.y + row as u16);
                // `draw` cleaned the texts; this holds whatever it's given.
                buf[pos].set_char(crate::ui::printable(ch)).set_style(st);
            }
        }
    }

    fn bars(&self) -> [Option<Bar>; 2] {
        self.scroll.bars(self.content())
    }

    fn scroll_by(&mut self, dx: isize, dy: isize) {
        let content = self.content();
        self.scroll.by(dx, dy, content);
    }

    fn jump(&mut self, axis: Axis, index: usize) {
        let content = self.content();
        self.scroll.jump(axis, index, content);
    }

    fn on_key(&mut self, key: &KeyEvent) -> Handled {
        let plain = !crate::keys::cmd(key);
        match key.code {
            KeyCode::Char('/') if plain => Handled::Do(Action::DiagramFind),
            KeyCode::Char('y') if plain => Handled::Do(Action::DiagramCopy),
            KeyCode::Char('d') if plain => Handled::Do(Action::DiagramDetail),
            KeyCode::Char('s') if plain => Handled::Do(Action::DiagramSteps),
            KeyCode::Char('a') if plain => Handled::Do(Action::DiagramJump),
            KeyCode::Char('b') if plain => Handled::Do(Action::DiagramBack),
            KeyCode::Char('f') if plain => Handled::Do(Action::DiagramForward),
            KeyCode::Enter => Handled::Do(Action::DiagramOpen),
            KeyCode::Esc if self.found.is_some() => {
                self.found = None;
                Handled::Yes
            }
            _ => {
                let content = self.content();
                if self.scroll.key(key, content) {
                    Handled::Yes
                } else {
                    Handled::No
                }
            }
        }
    }

    fn saved(&self) -> Option<crate::view::SavedView> {
        // The level, when it isn't the one the diagram opens at.
        let detail =
            (self.detail != crate::erd::opening_detail(self.tables)).then_some(self.detail);
        self.parent
            .as_ref()
            .map(|parent| crate::view::SavedView::diagram_at(parent, &self.picks, detail))
    }

    /// A label opens its list (or goes back); a click on a box's `◎`
    /// redraws the diagram around it; a click outlines the box under it
    /// (or clears the outline); a double-click on a box opens its table.
    fn on_click(&mut self, _area: Rect, x: u16, y: u16, double: bool) -> Handled {
        let at = ratatui::layout::Position::new(x, y);
        if let Some(&(_, action)) = self.drawn.labels.iter().find(|(r, _)| r.contains(at)) {
            return Handled::Do(action);
        }
        let body = self.drawn.body;
        if !body.contains(at) {
            return Handled::Yes;
        }
        let cx = usize::from(x - body.x) + self.scroll.offset.0;
        let cy = usize::from(y - body.y) + self.scroll.offset.1;
        let hit = self.drawing.box_at(cx, cy).cloned();
        self.found = hit.as_ref().map(|b| b.table);
        if let Some(b) = hit
            && mark_at(&b) == (cx, cy)
            && b.width >= 5
            && self.centre() != Some(b.table)
        {
            return Handled::Do(Action::DiagramJump);
        }
        if self.found.is_some() && double {
            Handled::Do(Action::DiagramOpen)
        } else {
            Handled::Yes
        }
    }
}

/// The list a label of the diagram opens (`ui/labels.rs`).
pub(super) fn draw_choose(
    frame: &mut Frame<'_>,
    app: &mut App,
    choose: crate::erd::Choose,
    selected: usize,
) {
    let Some(entries) = app.tabs[app.tab].view.diagram().map(|v| v.entries(choose)) else {
        return;
    };
    let title = match choose {
        crate::erd::Choose::Detail => "Detail: what each table's box shows",
        crate::erd::Choose::Steps => "Around: how far from the centre",
    };
    super::labels::draw_list(frame, app, title, &entries, false, selected);
}

/// The `/` popup: tables matching what's typed; Enter scrolls to one.
pub(super) fn draw_find(frame: &mut Frame<'_>, app: &mut App, query: &str, selected: usize) {
    use super::modal::{Modal, Size, hint};
    let hits = app.tabs[app.tab]
        .view
        .diagram()
        .map(|v| v.find(query))
        .unwrap_or_default();
    let theme = app.theme.clone();
    let (area, inner) = Modal::new("Find a table in the diagram", Size::Fit(70, 24))
        .hints(vec![
            hint("↑↓", "select"),
            hint("⏎", "go to").primary(),
            hint("Esc", "close"),
        ])
        .draw(frame, app);
    let selected = selected.min(hits.len().saturating_sub(1));
    let body_rows = usize::from(inner.height.saturating_sub(2));
    let offset = selected.saturating_sub(body_rows.saturating_sub(1));
    let prompt = Line::from(vec![
        Span::styled(" find: ", theme.dim),
        Span::raw(query.to_owned()),
        Span::styled("▏", theme.key),
    ]);
    frame.render_widget(
        Paragraph::new(prompt),
        Rect::new(inner.x, inner.y, inner.width, 1).intersection(inner),
    );
    if hits.is_empty() {
        frame.render_widget(
            Paragraph::new(Line::styled(" No table matches.", theme.dim)),
            Rect::new(inner.x, inner.y + 2, inner.width, 1).intersection(inner),
        );
    }
    for (n, (_, label)) in hits.iter().enumerate().skip(offset).take(body_rows) {
        let y = inner.y + 2 + (n - offset) as u16;
        let rect = Rect::new(inner.x, y, inner.width.saturating_sub(1), 1);
        let st = if n == selected {
            theme.list_selected
        } else {
            Style::default()
        };
        frame.render_widget(Paragraph::new(format!(" {label}")).style(st), rect);
        app.areas.menu_rows.push((rect, n));
    }
    super::list_scrollbar(
        frame.buffer_mut(),
        Rect::new(
            area.right().saturating_sub(1),
            inner.y + 2,
            1,
            u16::try_from(body_rows).unwrap_or(u16::MAX),
        )
        .intersection(area),
        (hits.len(), offset, body_rows),
        &theme,
    );
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::erd::Went;
    use crossterm::event::KeyModifiers;
    use tablecli_core::erd::{Diagram, DiagramTable};
    use tablecli_core::{ColumnInfo, ForeignKey, ObjectKind, ObjectPath, TableInfo};

    fn table(name: &str, refs: &[&str]) -> DiagramTable {
        let mut columns = vec![ColumnInfo {
            name: "id".into(),
            type_name: "INTEGER".into(),
            nullable: false,
            default: None,
            primary_key: true,
        }];
        let mut foreign_keys = Vec::new();
        for r in refs {
            columns.push(ColumnInfo {
                name: format!("{r}_id"),
                type_name: "INTEGER".into(),
                nullable: false,
                default: None,
                primary_key: false,
            });
            foreign_keys.push(ForeignKey {
                name: None,
                columns: vec![format!("{r}_id")],
                ref_schema: None,
                ref_table: (*r).into(),
                ref_columns: vec!["id".into()],
            });
        }
        DiagramTable {
            database: None,
            schema: None,
            name: name.into(),
            path: ObjectPath::root().child(ObjectKind::Table, name),
            info: TableInfo {
                columns,
                foreign_keys,
                ..TableInfo::default()
            },
        }
    }

    /// A chain of `n` tables, each referencing the previous one.
    pub(crate) fn view(n: usize) -> DiagramView {
        let tables: Vec<DiagramTable> = (0..n)
            .map(|i| {
                let prev = format!("t{}", i.saturating_sub(1));
                if i == 0 {
                    table("t0", &[])
                } else {
                    table(&format!("t{i}"), &[prev.as_str()])
                }
            })
            .collect();
        let diagram = Diagram { tables, skipped: 0 };
        DiagramView::new(diagram, crate::erd::Detail::Columns)
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn render(v: &mut DiagramView, w: u16, h: u16) -> String {
        let area = Rect::new(0, 0, w, h);
        let mut buf = Buffer::empty(area);
        v.render(area, &mut buf, &Theme::default());
        (0..h)
            .map(|y| (0..w).map(|x| buf[(x, y)].symbol()).collect::<String>() + "\n")
            .collect()
    }

    #[test]
    fn draws_the_visible_part_and_scrolls_both_ways() {
        let mut v = view(6);
        let shown = render(&mut v, 30, 9);
        assert!(shown.contains("t0"), "{shown}");
        // The first row holds the labels; 8 rows of drawing under them.
        assert!(shown.starts_with("Detail ▾  Around ▾"), "narrow: {shown}");
        let [rows, _] = v.bars();
        let (total, _, visible) = rows.expect("taller than 8 rows");
        assert_eq!((total, visible), (v.drawing.height(), 8));
        assert_eq!(v.on_key(&key(KeyCode::Char('G'))), Handled::Yes);
        render(&mut v, 30, 9);
        assert_eq!(v.scroll.offset.1, v.drawing.height() - 8);
        assert!(render(&mut v, 30, 9).contains("t5"));
        v.scroll_by(0, -1000);
        assert_eq!(v.scroll.offset, (0, 0));
        v.jump(Axis::Rows, 3);
        assert_eq!(v.scroll.offset.1, 3);
        // A resize keeps the scroll inside the drawing.
        v.scroll.offset = (10_000, 10_000);
        render(&mut v, 200, 200);
        assert_eq!(v.scroll.offset, (0, 0));
    }

    #[test]
    fn keys_ask_the_app_for_diagram_actions() {
        let mut v = view(2);
        render(&mut v, 40, 10);
        assert_eq!(
            v.on_key(&key(KeyCode::Char('/'))),
            Handled::Do(Action::DiagramFind)
        );
        assert_eq!(
            v.on_key(&key(KeyCode::Char('y'))),
            Handled::Do(Action::DiagramCopy)
        );
        assert_eq!(
            v.on_key(&key(KeyCode::Enter)),
            Handled::Do(Action::DiagramOpen)
        );
        assert_eq!(
            v.on_key(&key(KeyCode::Char('d'))),
            Handled::Do(Action::DiagramDetail)
        );
        // Esc clears an outline, else is left to the app (unzoom…).
        assert_eq!(v.on_key(&key(KeyCode::Esc)), Handled::No);
        v.found = Some(0);
        assert_eq!(v.on_key(&key(KeyCode::Esc)), Handled::Yes);
        assert_eq!(v.found, None);
        assert_eq!(v.on_key(&key(KeyCode::Char('?'))), Handled::No);
        assert_eq!(v.scope(), Scope::Diagram);
        let ctrl_slash = KeyEvent::new(KeyCode::Char('/'), KeyModifiers::CONTROL);
        assert_eq!(v.on_key(&ctrl_slash), Handled::No);
    }

    #[test]
    fn clicks_outline_and_double_clicks_open() {
        let mut v = view(2);
        render(&mut v, 60, 20);
        let b = v.drawing.boxes[0].clone();
        // The drawing starts under the labels' row.
        let pane = Rect::new(0, 0, 62, 22);
        let (x, y) = (b.x as u16 + 2, b.y as u16 + 2);
        assert_eq!(v.on_click(pane, x, y, false), Handled::Yes);
        assert_eq!(v.found, Some(b.table));
        assert_eq!(
            v.on_click(pane, x, y, true),
            Handled::Do(Action::DiagramOpen)
        );
        // Outside any box: the outline goes, nothing opens.
        let blank = v.drawing.width as u16 + 1;
        assert_eq!(v.on_click(pane, blank, 2, true), Handled::Yes);
        assert_eq!(v.found, None);
        // The Detail label opens its list.
        assert_eq!(
            v.on_click(pane, 3, 0, false),
            Handled::Do(Action::DiagramDetail)
        );
    }

    #[test]
    fn the_outlined_box_is_drawn_in_the_accent() {
        let mut v = view(2);
        v.found = Some(v.drawing.boxes[0].table);
        let theme = Theme::default();
        let area = Rect::new(0, 0, 60, 20);
        let mut buf = Buffer::empty(area);
        v.render(area, &mut buf, &theme);
        let b = &v.drawing.boxes[0];
        let corner = &buf[(b.x as u16, b.y as u16 + 1)];
        assert_eq!(corner.symbol(), "┌");
        assert_eq!(Some(corner.fg), theme.accent.fg);
        let other = &v.drawing.boxes[1];
        let corner = &buf[(other.x as u16, other.y as u16 + 1)];
        assert_eq!(Some(corner.fg), theme.border.fg);
    }

    #[test]
    fn a_drawing_holding_control_characters_puts_none_on_screen() {
        // Whatever the drawing holds, the cells don't get it as it is.
        let rows = vec!["a\x1b]0;x\x07\u{9b}\x7f\tb".chars().collect::<Vec<char>>()];
        let width = rows[0].len();
        let mut v = DiagramView {
            drawing: crate::erd::draw::Drawing {
                cells: vec![vec![Cell::Name; width]],
                rows,
                width,
                boxes: Vec::new(),
            },
            ..DiagramView::default()
        };
        let shown = render(&mut v, 20, 2);
        assert_eq!(shown.lines().nth(1).map(str::trim_end), Some("a�]0;x��� b"));
    }

    /// A chain of six tables drawn around `t2` at one step, with every
    /// table's keys held.
    fn around_t2() -> DiagramView {
        let mut v = view(6);
        let all = std::sync::Arc::clone(&v.shown);
        v.all = Some(all);
        assert_eq!(
            v.go(tablecli_core::erd::Pick::parse("t2+")),
            Ok(Went::Drawn)
        );
        v.back.clear();
        v
    }

    #[test]
    fn the_first_row_names_the_centre_and_every_label_clicks() {
        let mut v = around_t2();
        let first = |v: &mut DiagramView, w: u16| -> String {
            render(v, w, 12)
                .lines()
                .next()
                .unwrap_or("")
                .trim_end()
                .to_owned()
        };
        assert_eq!(
            first(&mut v, 80),
            "Detail: columns ▾  Around t2: 1 step ▾  ‹ Back  Forward ›"
        );
        // Each label is a click away from its action.
        let pane = Rect::new(0, 0, 82, 14);
        let actions: Vec<Action> = v.drawn.labels.iter().map(|l| l.1).collect();
        assert_eq!(
            actions,
            [
                Action::DiagramDetail,
                Action::DiagramSteps,
                Action::DiagramBack,
                Action::DiagramForward
            ]
        );
        for (rect, action) in v.drawn.labels.clone() {
            assert_eq!(v.on_click(pane, rect.x, rect.y, false), Handled::Do(action));
        }
        // Narrower: shorter words, still four labels.
        assert_eq!(first(&mut v, 35), "Detail ▾  Around t2: 1 step ▾  ‹  ›");
        assert_eq!(first(&mut v, 22), "Detail ▾  Around ▾  ‹");
        assert_eq!(v.drawn.labels.len(), 3, "cut at the row's end");
        // Keys open the lists, jump and go back.
        for (c, action) in [
            ('s', Action::DiagramSteps),
            ('a', Action::DiagramJump),
            ('b', Action::DiagramBack),
            ('f', Action::DiagramForward),
        ] {
            assert_eq!(v.on_key(&key(KeyCode::Char(c))), Handled::Do(action));
        }
    }

    #[test]
    fn a_click_on_a_boxs_mark_jumps_and_the_centre_has_none() {
        let mut v = around_t2();
        let text = render(&mut v, 80, 40);
        let centre = v.centre().expect("a centre");
        assert_eq!(v.found, Some(centre), "outlined");
        // A mark on t1 and t3, none on t2.
        assert_eq!(text.matches(JUMP_MARK).count(), 2, "{text}");
        let pane = Rect::new(0, 0, 82, 42);
        let t1 = v
            .drawing
            .boxes
            .iter()
            .find(|b| b.label == "t1")
            .cloned()
            .expect("drawn");
        let (mx, my) = mark_at(&t1);
        let (x, y) = (mx as u16, my as u16 + 1);
        assert_eq!(
            v.on_click(pane, x, y, false),
            Handled::Do(Action::DiagramJump)
        );
        assert_eq!(v.found, Some(t1.table), "the jump goes around it");
        // Next to the mark: an outline only.
        assert_eq!(v.on_click(pane, x - 1, y, false), Handled::Yes);
        let t2 = v
            .drawing
            .boxes
            .iter()
            .find(|b| b.table == centre)
            .cloned()
            .expect("drawn");
        let (mx, my) = mark_at(&t2);
        assert_eq!(
            v.on_click(pane, mx as u16, my as u16 + 1, false),
            Handled::Yes,
            "the centre has no mark"
        );
        // The jump itself, then back.
        assert_eq!(v.jump_around(t1.table), Ok(Went::Drawn));
        assert_eq!(
            v.centre().map(|c| v.shown.tables[c].name.as_str()),
            Some("t1")
        );
        assert_eq!(v.back(false), Ok(()));
        assert_eq!(
            v.centre().map(|c| v.shown.tables[c].name.as_str()),
            Some("t2")
        );
        assert!(v.back(false).is_err(), "nothing before");
    }

    #[test]
    fn the_title_counts_tables_keys_and_what_was_left_out() {
        let mut v = view(3);
        let text = |v: &DiagramView| -> String {
            v.title(&Theme::default())
                .iter()
                .map(|s| s.content.to_string())
                .collect()
        };
        assert_eq!(text(&v), " [3] Diagram · 3 tables · 2 keys ");
        v.skipped = 4;
        v.tables = 1;
        v.links = 1;
        assert_eq!(
            text(&v),
            " [3] Diagram · 1 table · 1 key · 4 more left out "
        );
    }

    #[test]
    fn a_300_table_diagram_draws_a_frame_quickly() {
        let mut v = view(300);
        let started = std::time::Instant::now();
        for i in 0..100 {
            v.scroll_by(i % 7, i % 5);
            render(&mut v, 200, 60);
        }
        // 100 frames of the visible part only; generous for a debug build.
        assert!(
            started.elapsed() < std::time::Duration::from_secs(2),
            "{:?}",
            started.elapsed()
        );
    }
}
