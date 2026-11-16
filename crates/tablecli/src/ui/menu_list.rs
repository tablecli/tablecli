//! A tall two-column list in sections, for the keys menu (`?`) and the
//! command palette (`:`): keys (or a command's syntax) right-aligned in
//! the key colour, the description beside them, a green `─── Section`
//! heading before each group, and a scrollbar when it doesn't fit.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::widgets::{Scrollbar, ScrollbarOrientation, ScrollbarState, StatefulWidget};
use unicode_width::UnicodeWidthStr;

use crate::ui::theme::Theme;

/// One entry.
pub(crate) struct Row {
    pub(crate) section: &'static str,
    pub(crate) key: String,
    pub(crate) label: String,
}

/// A line of the list as drawn: a heading, a gap, or entry `i`.
enum Line<'a> {
    Heading(&'a str),
    Gap,
    Entry(usize),
}

fn lines(rows: &[Row], headings: bool) -> Vec<Line<'_>> {
    let mut out = Vec::with_capacity(rows.len() + 8);
    let mut last: Option<&str> = None;
    for (i, r) in rows.iter().enumerate() {
        if headings && last != Some(r.section) {
            if last.is_some() {
                out.push(Line::Gap);
            }
            out.push(Line::Heading(r.section));
            last = Some(r.section);
        }
        out.push(Line::Entry(i));
    }
    out
}

/// Draws `rows` into `area` with entry `selected` highlighted, scrolled so
/// it shows. `headings`: group under section headings (off while
/// filtering, when the order is by relevance). Returns the clickable rows
/// as (rect, entry index).
pub(crate) fn draw(
    buf: &mut Buffer,
    area: Rect,
    rows: &[Row],
    selected: usize,
    headings: bool,
    theme: &Theme,
) -> Vec<(Rect, usize)> {
    let mut hits = Vec::new();
    if area.height == 0 || area.width < 8 {
        return hits;
    }
    let lines = lines(rows, headings);
    let height = usize::from(area.height);
    let selected_line = lines
        .iter()
        .position(|l| matches!(l, Line::Entry(i) if *i == selected))
        .unwrap_or(0);
    // Keep the selection in view, with its heading when it's first.
    let offset = selected_line
        .saturating_add(1)
        .saturating_sub(height)
        .min(lines.len().saturating_sub(height));
    let scrollable = lines.len() > height;
    let width = area.width.saturating_sub(if scrollable { 2 } else { 1 });
    let key_w = rows
        .iter()
        .map(|r| r.key.width())
        .max()
        .unwrap_or(0)
        .clamp(4, usize::from(width / 2).max(4)) as u16;
    let heading_style = theme.success.add_modifier(Modifier::BOLD);
    for (n, line) in lines.iter().enumerate().skip(offset).take(height) {
        let y = area.y + (n - offset) as u16;
        match line {
            Line::Gap => {}
            Line::Heading(title) => {
                buf.set_stringn(
                    area.x + 1,
                    y,
                    format!("─── {title}"),
                    usize::from(width),
                    heading_style,
                );
            }
            Line::Entry(i) => {
                let row = &rows[*i];
                let rect = Rect::new(area.x, y, width, 1);
                let key = truncate(&row.key, usize::from(key_w));
                let pad = key_w.saturating_sub(key.width() as u16);
                buf.set_stringn(area.x + 1 + pad, y, &key, usize::from(key_w), theme.key);
                let x = area.x + 1 + key_w + 2;
                buf.set_stringn(
                    x,
                    y,
                    &row.label,
                    usize::from(area.x + width).saturating_sub(usize::from(x)),
                    Style::default(),
                );
                if *i == selected {
                    buf.set_style(rect, theme.list_selected);
                }
                hits.push((rect, *i));
            }
        }
    }
    if scrollable {
        let mut state = ScrollbarState::new(lines.len().saturating_sub(height)).position(offset);
        Scrollbar::new(ScrollbarOrientation::VerticalRight)
            .begin_symbol(None)
            .end_symbol(None)
            .thumb_style(theme.border_focused)
            .track_style(theme.dim)
            .render(area, buf, &mut state);
    }
    hits
}

/// `text` cut to `width` columns, with `…` when cut.
fn truncate(text: &str, width: usize) -> String {
    if text.width() <= width {
        return text.to_owned();
    }
    let mut out = String::new();
    for c in text.chars() {
        if out.width() + unicode_width::UnicodeWidthChar::width(c).unwrap_or(0) + 1 > width {
            break;
        }
        out.push(c);
    }
    out.push('…');
    out
}

/// Keys as the menu shows them: `^S` → `<ctrl+s>`, `⌥⏎` → `<alt+enter>`,
/// `⌘T` → `<cmd+t>`, `Esc` → `<esc>`; single characters and words such as
/// `:w` or `double-click tab` stay as they are.
pub(crate) fn key_label(keys: &str) -> String {
    keys.split(", ")
        .map(|group| group.split(' ').map(one_key).collect::<Vec<_>>().join(" "))
        .collect::<Vec<_>>()
        .join(", ")
}

fn one_key(token: &str) -> String {
    let name = |rest: &str| -> Option<String> {
        Some(match rest {
            "⏎" => "enter".into(),
            "⇧Tab" => "shift+tab".into(),
            "Tab" => "tab".into(),
            "Esc" => "esc".into(),
            "Space" => "space".into(),
            "←→" => "left/right".into(),
            "↑↓" => "up/down".into(),
            r if r.chars().count() == 1 => r.to_lowercase(),
            r if r.starts_with('F') && r[1..].chars().all(|c| c.is_ascii_digit()) => {
                r.to_lowercase()
            }
            _ => return None,
        })
    };
    let (prefix, rest) = if let Some(r) = token.strip_prefix('^') {
        ("ctrl+", r)
    } else if let Some(r) = token.strip_prefix('⌘') {
        ("cmd+", r)
    } else if let Some(r) = token.strip_prefix('⌥') {
        ("alt+", r)
    } else {
        ("", token)
    };
    if prefix.is_empty() {
        // A bare named key, else the text as written.
        return match token {
            "⏎" | "⇧Tab" | "Tab" | "Esc" | "Space" | "←→" | "↑↓" => {
                format!("<{}>", name(token).unwrap_or_default())
            }
            t if t.starts_with('F')
                && t.len() > 1
                && t[1..].chars().all(|c| c.is_ascii_digit()) =>
            {
                format!("<{}>", t.to_lowercase())
            }
            t => t.to_owned(),
        };
    }
    match name(rest) {
        Some(n) => format!("<{prefix}{n}>"),
        None => token.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_labels() {
        assert_eq!(key_label("^S, :w"), "<ctrl+s>, :w");
        assert_eq!(key_label("^⏎ ⌥⏎ F5"), "<ctrl+enter> <alt+enter> <f5>");
        assert_eq!(key_label("t ⌘T"), "t <cmd+t>");
        assert_eq!(key_label("Esc ^C"), "<esc> <ctrl+c>");
        assert_eq!(key_label("⏎"), "<enter>");
        assert_eq!(key_label("W ⌘W, ×"), "W <cmd+w>, ×");
        assert_eq!(key_label("T, double-click tab"), "T, double-click tab");
        assert_eq!(key_label("s, click a header"), "s, click a header");
    }

    #[test]
    fn draws_headings_rows_and_scrollbar() {
        let theme = Theme::default();
        let rows: Vec<Row> = (0..30)
            .map(|i| Row {
                section: if i < 10 { "Results" } else { "Global" },
                key: format!("k{i}"),
                label: format!("action {i}"),
            })
            .collect();
        let area = Rect::new(0, 0, 40, 10);
        let mut buf = Buffer::empty(area);
        let hits = draw(&mut buf, area, &rows, 20, true, &theme);
        let text: String = (0..10)
            .map(|y| (0..40).map(|x| buf[(x, y)].symbol()).collect::<String>() + "\n")
            .collect();
        assert!(text.contains("action 20"), "{text}");
        assert!(hits.iter().any(|(_, i)| *i == 20));
        assert!(!text.contains("action 0 "), "scrolled: {text}");
        let top = draw(&mut Buffer::empty(area), area, &rows, 0, true, &theme);
        assert_eq!(top.first().map(|h| h.1), Some(0));
        let mut buf = Buffer::empty(area);
        draw(&mut buf, area, &rows, 0, true, &theme);
        let first: String = (0..40).map(|x| buf[(x, 0)].symbol()).collect();
        assert!(first.contains("─── Results"), "{first}");
    }
}
