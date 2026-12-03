//! The clickable labels on a results view's first row, and the list one
//! opens: the chart's `Across: day ▾  Up: revenue ▾  As: lines ▾`
//! (milestone 29) and the diagram's `Detail: keys ▾  Around orders: 1 step
//! ▾  ‹ Back` (milestone 30) look and behave the same because they are
//! drawn here. A view keeps the rectangles [`draw_row`] returns and turns
//! a click on one into its action; the list is a modal with a row per
//! choice, the current one in the key colour, what each is at the right.

use crossterm::event::KeyCode;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::actions::Action;
use crate::ui::theme::Theme;

/// One label: `prefix` dim, `value` plain, then ` ▾` when it opens a list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Label {
    pub(crate) action: Action,
    pub(crate) prefix: String,
    pub(crate) value: String,
    /// Opens a list (` ▾`); else it acts at once.
    pub(crate) list: bool,
    /// Drawn dim when there is nothing for it to do (it stays clickable
    /// and says why).
    pub(crate) enabled: bool,
}

impl Label {
    /// A label opening a list: `prefix value ▾`.
    pub(crate) fn list(
        action: Action,
        prefix: impl Into<String>,
        value: impl Into<String>,
    ) -> Self {
        Self {
            action,
            prefix: prefix.into(),
            value: value.into(),
            list: true,
            enabled: true,
        }
    }

    /// A label acting at once, such as `‹ Back`.
    pub(crate) fn button(action: Action, text: impl Into<String>, enabled: bool) -> Self {
        Self {
            action,
            prefix: String::new(),
            value: text.into(),
            list: false,
            enabled,
        }
    }

    /// Its width as drawn.
    pub(crate) fn width(&self) -> usize {
        self.prefix.width() + self.value.width() + if self.list { 2 } else { 0 }
    }
}

/// The gap between two labels.
pub(crate) const GAP: usize = 2;

/// Draws `labels` from the left of `row`, [`GAP`] apart, each cut at the
/// row's end; returns where each landed and its action, for clicks.
/// Callers cut long values to fit first: what doesn't fit is cut off.
pub(crate) fn draw_row(
    buf: &mut Buffer,
    row: Rect,
    labels: &[Label],
    theme: &Theme,
) -> Vec<(Rect, Action)> {
    let mut out = Vec::with_capacity(labels.len());
    let mut x = row.x;
    for label in labels {
        let start = x;
        let value = if label.enabled {
            Style::default()
        } else {
            theme.dim
        };
        put(buf, &mut x, row, &label.prefix, theme.dim);
        put(buf, &mut x, row, &label.value, value);
        if label.list {
            put(buf, &mut x, row, " ▾", theme.key);
        }
        if x > start {
            out.push((Rect::new(start, row.y, x - start, 1), label.action));
        }
        put(buf, &mut x, row, &" ".repeat(GAP), Style::default());
    }
    out
}

/// Writes `text` at `x` on `row`, cut at the row's end, and moves `x`
/// past it. Control characters are replaced (labels hold names from the
/// database).
pub(crate) fn put(buf: &mut Buffer, x: &mut u16, row: Rect, text: &str, style: Style) {
    let room = usize::from(row.right().saturating_sub(*x));
    if room == 0 || text.is_empty() || row.height == 0 {
        return;
    }
    let text: String = text.chars().map(crate::ui::printable).collect();
    let (end, _) = buf.set_stringn(*x, row.y, &text, room, style);
    *x = end.min(row.right());
}

/// `text` cut to `width` columns, with `…` when cut.
pub(crate) fn cut(text: &str, width: usize) -> String {
    if text.width() <= width {
        return text.to_owned();
    }
    let mut out = String::new();
    let mut used = 0;
    for c in text.chars() {
        let w = c.width().unwrap_or(0);
        if used + w + 1 > width {
            break;
        }
        out.push(c);
        used += w;
    }
    if width > 0 {
        out.push('…');
    }
    out
}

/// One entry of a label's list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Entry {
    pub(crate) label: String,
    /// What it is, said briefly, at the right.
    pub(crate) hint: String,
    /// The current choice: in the key colour (or ticked).
    pub(crate) chosen: bool,
}

/// The list a label opens, drawn as the catalog's actions menu is: a row
/// per entry (a click takes it, `app.areas.menu_rows`), what it holds at
/// the right; with `ticks`, a tick box before each.
pub(crate) fn draw_list(
    frame: &mut ratatui::Frame<'_>,
    app: &mut crate::app::App,
    title: &str,
    entries: &[Entry],
    ticks: bool,
    selected: usize,
) {
    use super::modal::{Modal, Size, hint};
    let label = |e: &Entry| {
        if ticks {
            format!("[{}] {}", if e.chosen { "x" } else { " " }, e.label)
        } else {
            e.label.clone()
        }
    };
    let width = entries
        .iter()
        // Room for the hint beside a name of at least 8 columns.
        .map(|e| label(e).width().max(8) + e.hint.width() + 6)
        .chain([34])
        .max()
        .unwrap_or(34)
        .min(usize::from(u16::MAX)) as u16;
    let height = u16::try_from(entries.len().max(1))
        .unwrap_or(u16::MAX)
        .saturating_add(2);
    let hints = if ticks {
        vec![
            hint("Space", "tick").primary(),
            hint("⏎", "done"),
            hint("Esc", "close"),
        ]
    } else {
        vec![hint("⏎", "pick").primary(), hint("Esc", "close")]
    };
    let (_, inner) = Modal::new(title, Size::Fit(width, height.min(30)))
        .hints(hints)
        .draw(frame, app);
    let theme = app.theme.clone();
    let buf = frame.buffer_mut();
    app.areas.menu_rows.clear();
    if entries.is_empty() {
        let mut x = inner.x;
        let row = Rect::new(inner.x, inner.y, inner.width, 1.min(inner.height));
        put(buf, &mut x, row, " Nothing to choose here", theme.dim);
        return;
    }
    let rows = usize::from(inner.height);
    let selected = selected.min(entries.len() - 1);
    let offset = selected.saturating_sub(rows.saturating_sub(1));
    for (n, e) in entries.iter().enumerate().skip(offset).take(rows) {
        let y = inner.y + (n - offset) as u16;
        let rect = Rect::new(inner.x, y, inner.width, 1);
        let mut x = inner.x + 1;
        let style = if e.chosen && !ticks {
            theme.key
        } else {
            Style::default()
        };
        // The name is cut with `…` to keep the column of what each holds,
        // unless that would leave the name almost nothing.
        let hint_w = e.hint.width();
        let room = usize::from(inner.width).saturating_sub(1 + 2 + hint_w + 1);
        let show_hint = hint_w > 0 && room >= 8;
        let text = if show_hint {
            cut(&label(e), room)
        } else {
            label(e)
        };
        put(buf, &mut x, rect, &text, style);
        if show_hint {
            let mut hx = inner.right().saturating_sub(hint_w as u16 + 1);
            put(buf, &mut hx, rect, &e.hint, theme.dim);
        }
        if n == selected {
            buf.set_style(rect, theme.list_selected);
        }
        app.areas.menu_rows.push((rect, n));
    }
    super::list_scrollbar(
        buf,
        Rect::new(inner.right(), inner.y, 1, inner.height),
        (entries.len(), offset, rows),
        &theme,
    );
}

/// The keys that move in a label's list: `↑↓` (`j k`), `Home End` (`g
/// G`). Returns whether `code` was one of them.
pub(crate) fn move_in_list(selected: &mut usize, n: usize, code: KeyCode) -> bool {
    let last = n.saturating_sub(1);
    match code {
        KeyCode::Down | KeyCode::Char('j') => *selected = (*selected + 1).min(last),
        KeyCode::Up | KeyCode::Char('k') => *selected = selected.saturating_sub(1),
        KeyCode::Home | KeyCode::Char('g') => *selected = 0,
        KeyCode::End | KeyCode::Char('G') => *selected = last,
        _ => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(buf: &Buffer) -> String {
        (0..buf.area.width).map(|x| buf[(x, 0)].symbol()).collect()
    }

    #[test]
    fn labels_are_drawn_apart_and_land_where_recorded() {
        let area = Rect::new(0, 0, 40, 1);
        let mut buf = Buffer::empty(area);
        let labels = [
            Label::list(Action::ChartAcross, "Across: ", "day"),
            Label::button(Action::ChartAs, "‹ Back", false),
        ];
        let rects = draw_row(&mut buf, area, &labels, &Theme::default());
        assert_eq!(text(&buf).trim_end(), "Across: day ▾  ‹ Back");
        assert_eq!(
            rects,
            [
                (Rect::new(0, 0, 13, 1), Action::ChartAcross),
                (Rect::new(15, 0, 6, 1), Action::ChartAs)
            ]
        );
        assert_eq!(labels[0].width(), 13);
        // Disabled: dim, still there.
        assert_eq!(buf[(17, 0)].fg, Theme::default().dim.fg.unwrap_or_default());
        // Cut at the row's end; nothing past it.
        let narrow = Rect::new(0, 0, 9, 1);
        let mut buf = Buffer::empty(narrow);
        let rects = draw_row(&mut buf, narrow, &labels, &Theme::default());
        assert_eq!(rects, [(Rect::new(0, 0, 9, 1), Action::ChartAcross)]);
    }

    #[test]
    fn lists_move_within_their_entries() {
        let mut s = 0;
        assert!(move_in_list(&mut s, 3, KeyCode::Down));
        assert!(move_in_list(&mut s, 3, KeyCode::Char('G')));
        assert_eq!(s, 2);
        move_in_list(&mut s, 3, KeyCode::Down);
        assert_eq!(s, 2);
        move_in_list(&mut s, 3, KeyCode::Char('k'));
        assert_eq!(s, 1);
        assert!(!move_in_list(&mut s, 3, KeyCode::Enter));
        assert_eq!(cut("orders_archive", 6), "order…");
        assert_eq!(cut("abc", 3), "abc");
    }
}
