//! The ER diagram in the results pane (`:erd`, see `erd.rs`): the visible
//! part of the drawing, coloured from the theme, with scrollbars both
//! ways; and the `/` popup to find a table in it.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use crate::app::{App, Focus, ScrollTarget};
use crate::erd::draw::Cell;

/// Draws the tab's diagram into the results pane `area`.
pub(super) fn draw(frame: &mut Frame<'_>, app: &mut App, area: Rect) {
    let theme = app.theme.clone();
    let Some(view) = app.tabs[app.tab].diagram.as_ref() else {
        return;
    };
    let mut title = vec![
        Span::raw(" [3] Diagram "),
        Span::styled("· ", theme.dim),
        Span::raw(format!(
            "{} table{} · {} key{} ",
            view.tables,
            if view.tables == 1 { "" } else { "s" },
            view.links,
            if view.links == 1 { "" } else { "s" }
        )),
    ];
    if view.skipped > 0 {
        title.push(Span::styled(
            format!("· {} more left out ", view.skipped),
            theme.accent,
        ));
    }
    let block = super::pane(app, Line::from(title), Focus::Results);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let Some(view) = app.tabs[app.tab].diagram.as_mut() else {
        return;
    };
    view.view = (usize::from(inner.width), usize::from(inner.height));
    view.clamp();
    let (sx, sy) = view.scroll;
    let found = view
        .found
        .and_then(|t| view.drawing.boxes.iter().find(|b| b.table == t))
        .cloned();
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
    let buf = frame.buffer_mut();
    for row in 0..usize::from(inner.height) {
        let y = sy + row;
        let (Some(chars), Some(cells)) = (view.drawing.rows.get(y), view.drawing.cells.get(y))
        else {
            break;
        };
        for col in 0..usize::from(inner.width) {
            let x = sx + col;
            let (Some(&ch), Some(&cell)) = (chars.get(x), cells.get(x)) else {
                break;
            };
            if ch == ' ' {
                continue;
            }
            let mut st = style(cell);
            if cell == Cell::Frame
                && found.as_ref().is_some_and(|b| {
                    x >= b.x && x < b.x + b.width && y >= b.y && y < b.y + b.height
                })
            {
                st = theme.accent.add_modifier(Modifier::BOLD);
            }
            let pos = (inner.x + col as u16, inner.y + row as u16);
            buf[pos].set_char(ch).set_style(st);
        }
    }
    let rows = (view.drawing.height(), sy, view.view.1);
    let cols = (view.drawing.width, sx, view.view.0);
    super::scrollbar(frame, app, area, ScrollTarget::DiagramRows, rows);
    super::scrollbar(frame, app, area, ScrollTarget::DiagramCols, cols);
}

/// The `/` popup: tables matching what's typed; Enter scrolls to one.
pub(super) fn draw_find(frame: &mut Frame<'_>, app: &mut App, query: &str, selected: usize) {
    use super::modal::{Modal, Size, hint};
    let hits = app.tabs[app.tab]
        .diagram
        .as_ref()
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
        Rect::new(inner.x, inner.y, inner.width, 1),
    );
    if hits.is_empty() {
        frame.render_widget(
            Paragraph::new(Line::styled(" No table matches.", theme.dim)),
            Rect::new(inner.x, inner.y + 2, inner.width, 1),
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
        Rect::new(area.right() - 1, inner.y + 2, 1, body_rows as u16),
        (hits.len(), offset, body_rows),
        &theme,
    );
}
