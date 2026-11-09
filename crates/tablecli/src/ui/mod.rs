//! Rendering. Reads [`App`] state; never mutates anything except widget
//! scroll positions and the hit-test areas.

pub(crate) mod catalog;
pub(crate) mod editor;
pub(crate) mod form;
pub(crate) mod results;
pub(crate) mod theme;

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Paragraph, Wrap};

use crate::app::{App, ConfirmAction, Focus, Outcome, Overlay, fmt_duration};

/// How the run shortcut is shown: ⌘ on macOS, Ctrl elsewhere.
const RUN_KEY: &str = if cfg!(target_os = "macos") {
    "⌘⏎"
} else {
    "^⏎"
};

/// Width of the catalog pane.
const CATALOG_WIDTH: u16 = 32;

pub(crate) fn draw(frame: &mut Frame<'_>, app: &mut App) {
    let [main, status] =
        Layout::vertical([Constraint::Min(3), Constraint::Length(1)]).areas(frame.area());

    let (catalog_area, center) = if app.show_catalog {
        let width = CATALOG_WIDTH.min(main.width / 3);
        let [c, rest] =
            Layout::horizontal([Constraint::Length(width), Constraint::Min(10)]).areas(main);
        (c, rest)
    } else {
        (Rect::default(), main)
    };
    let [editor_area, results_area] =
        Layout::vertical([Constraint::Percentage(40), Constraint::Percentage(60)]).areas(center);
    app.areas.catalog = catalog_area;
    app.areas.editor = editor_area;
    app.areas.results = results_area;

    if app.show_catalog {
        draw_catalog(frame, app, catalog_area);
    }
    draw_editor(frame, app, editor_area);
    draw_results(frame, app, results_area);
    draw_status(frame, app, status);

    match &app.overlay {
        Some(Overlay::Help) => draw_help(frame, app),
        Some(Overlay::Cell {
            title,
            text,
            scroll,
        }) => draw_cell(frame, app, title, text, *scroll),
        Some(Overlay::Confirm { message, action }) => draw_confirm(frame, app, message, *action),
        Some(Overlay::History {
            filter,
            selected,
            items,
        }) => draw_history(frame, app, filter, *selected, items),
        None => {}
    }
    if let Some(form) = &app.form {
        form.render(frame, &app.theme);
    }
}

fn pane<'a>(app: &App, title: impl Into<Line<'a>>, focus: Focus) -> Block<'a> {
    let focused = app.focus == focus && app.overlay.is_none();
    Block::bordered()
        .border_type(if focused {
            BorderType::Thick
        } else {
            BorderType::Rounded
        })
        .border_style(if focused {
            app.theme.border_focused
        } else {
            app.theme.border
        })
        .title(title)
        .title_style(app.theme.title)
}

fn draw_catalog(frame: &mut Frame<'_>, app: &mut App, area: Rect) {
    let block = pane(app, " Catalog ", Focus::Catalog);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let focused = app.focus == Focus::Catalog && app.overlay.is_none();
    if !app.catalog.is_empty() {
        let theme = app.theme.clone();
        app.catalog
            .render(inner, frame.buffer_mut(), &theme, focused);
    }
    if let Some(label) = app.connecting() {
        let y = inner.y + inner.height.saturating_sub(1);
        frame.render_widget(
            Paragraph::new(Line::styled(
                format!("Connecting to {label}…"),
                app.theme.dim,
            )),
            Rect::new(inner.x, y, inner.width, 1.min(inner.height)),
        );
    } else if app.catalog.is_empty() {
        frame.render_widget(
            Paragraph::new(
                "No connections yet.\n\nPress n to add one, or start\nwith a file or URL:\n  tablecli app.db",
            )
            .style(app.theme.dim),
            inner,
        );
    }
}

fn draw_editor(frame: &mut Frame<'_>, app: &mut App, area: Rect) {
    let block = pane(app, " Editor ", Focus::Editor);
    let focused = app.focus == Focus::Editor && app.overlay.is_none();
    let textarea = &mut app.editor.textarea;
    textarea.set_block(block);
    // Hide the cursor when the editor is not focused.
    textarea.set_cursor_style(if focused {
        Style::default().add_modifier(ratatui::style::Modifier::REVERSED)
    } else {
        Style::default()
    });
    frame.render_widget(&*textarea, area);
    let dialect = app
        .session()
        .map_or(tablecli_core::Dialect::Ansi, |s| s.adapter.info().dialect);
    let inner = Block::bordered().inner(area);
    app.editor
        .highlight(inner, frame.buffer_mut(), dialect, &app.theme.syntax);
}

fn draw_results(frame: &mut Frame<'_>, app: &mut App, area: Rect) {
    let theme = app.theme.clone();
    let mut title = vec![Span::raw(" Results ")];
    if app.results.has_result_set() {
        let n = app.results.row_count();
        let truncated = app.results.summary.as_ref().is_some_and(|s| s.truncated);
        let rows = if truncated {
            format!("{n}+ rows (limit) ")
        } else {
            format!("{n} row{} ", if n == 1 { "" } else { "s" })
        };
        title.push(Span::styled("· ", theme.dim));
        title.push(Span::styled(
            rows,
            if truncated {
                theme.accent
            } else {
                Style::default()
            },
        ));
        if let Some(elapsed) = app.results.elapsed {
            title.push(Span::styled(
                format!("· {} ", fmt_duration(elapsed)),
                theme.dim,
            ));
        }
    }
    let block = pane(app, Line::from(title), Focus::Results);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    if app.results.has_result_set() {
        app.results.render(inner, frame.buffer_mut(), &theme);
        return;
    }
    let message = match (&app.outcome, &app.running) {
        (Some(Outcome::Error(e)), _) => Paragraph::new(e.as_str()).style(theme.error),
        (Some(Outcome::Info(m)), _) => Paragraph::new(m.as_str()).style(theme.success),
        (None, Some(_)) => Paragraph::new("Running…").style(theme.dim),
        (None, None) => Paragraph::new("Run a query to see results here.").style(theme.dim),
    };
    frame.render_widget(message.wrap(Wrap { trim: false }), inner);
}

fn draw_status(frame: &mut Frame<'_>, app: &App, area: Rect) {
    let theme = &app.theme;
    let badge = if app.is_inserting() {
        Span::styled(" INSERT ", theme.badge_insert)
    } else {
        Span::styled(" NORMAL ", theme.badge_normal)
    };
    let mut left = vec![badge, Span::raw(" ")];
    match (app.session(), app.connecting()) {
        (Some(s), _) => {
            left.push(Span::styled("● ", theme.success));
            left.push(Span::raw(s.label.clone()));
            left.push(Span::styled(
                format!(" ({})", s.adapter.info().name),
                theme.dim,
            ));
        }
        (None, Some(_)) => left.push(Span::styled("◌ connecting", theme.accent)),
        (None, None) => left.push(Span::styled("○ not connected", theme.dim)),
    }
    left.push(Span::raw("  "));
    if let Some(r) = &app.running {
        let progress = if r.total > 1 {
            format!("statement {}/{} ", r.current + 1, r.total)
        } else {
            String::new()
        };
        left.push(Span::styled(
            format!(
                "⏳ running {progress}{} — Esc to cancel",
                fmt_duration(r.started.elapsed())
            ),
            theme.accent,
        ));
    } else {
        match &app.status {
            Some(Outcome::Error(e)) => left.push(Span::styled(e.clone(), theme.error)),
            Some(Outcome::Info(m)) => left.push(Span::styled(m.clone(), theme.dim)),
            None => {}
        }
    }

    let inserting = app.is_inserting();
    let hints: &[(&str, &str)] = match (app.focus, inserting) {
        (Focus::Editor, true) => &[
            ("Esc", "normal mode"),
            (RUN_KEY, "run"),
            ("⇧Tab", "next pane"),
        ],
        (Focus::Editor, false) => &[
            ("i", "type"),
            ("r", "run"),
            ("R", "run all"),
            ("H", "history"),
            ("?", "keys"),
            ("q", "quit"),
        ],
        (Focus::Results, _) => &[
            ("hjkl", "move"),
            ("⏎", "view"),
            ("y", "copy"),
            ("?", "keys"),
            ("q", "quit"),
        ],
        (Focus::Catalog, _) => &[
            ("⏎", "expand"),
            ("p", "preview"),
            ("n", "new conn"),
            ("e", "edit"),
            ("?", "keys"),
            ("q", "quit"),
        ],
    };
    // Leading gap keeps a long status message from running into the hints.
    let mut right = vec![Span::raw("   ")];
    for (key, label) in hints {
        right.push(Span::styled(*key, theme.key));
        right.push(Span::styled(format!(" {label}  "), theme.dim));
    }
    let right = Line::from(right);
    let right_width = right.width() as u16;
    let [l, r] =
        Layout::horizontal([Constraint::Min(0), Constraint::Length(right_width)]).areas(area);
    frame.render_widget(Paragraph::new(Line::from(left)), l);
    frame.render_widget(Paragraph::new(right), r);
}

/// A centred rectangle of at most `w`×`h` inside `area`.
fn centered(area: Rect, w: u16, h: u16) -> Rect {
    let w = w.min(area.width.saturating_sub(4));
    let h = h.min(area.height.saturating_sub(2));
    Rect::new(
        area.x + (area.width - w) / 2,
        area.y + (area.height - h) / 2,
        w,
        h,
    )
}

const HELP: &[(&str, &[(&str, &str)])] = &[
    (
        "Modes",
        &[
            ("Esc", "Leave typing (INSERT) for commands (NORMAL)"),
            ("i, Enter (editor), click", "Start typing in the editor"),
        ],
    ),
    (
        "Anywhere (NORMAL)",
        &[
            ("1 / 2 / 3", "Focus catalog / editor / results"),
            ("Tab / Shift+Tab", "Next pane"),
            ("H", "Query history (type to filter, Enter inserts)"),
            ("n", "New connection"),
            ("?", "This help"),
            ("q", "Quit (asks first; q or Enter confirms)"),
            ("Esc (while running)", "Cancel the running query"),
        ],
    ),
    (
        "Anywhere (any mode)",
        &[
            (
                "Ctrl+Enter, Alt+Enter, Ctrl+J, Ctrl+R",
                "Run statement / selection",
            ),
            ("Ctrl+C (while running)", "Cancel the running query"),
            ("Ctrl+B", "Toggle catalog"),
            (
                "⌘ = Ctrl",
                "⌘ works wherever Ctrl does (kitty-protocol terminals)",
            ),
            ("Ctrl+Q", "Quit immediately"),
            (
                "F1 F2 F3 F4 F5 F6 F8",
                "Aliases: help, panes, run, run all, history",
            ),
        ],
    ),
    (
        "Editor (NORMAL)",
        &[
            ("r / R", "Run statement / run all"),
            ("h j k l, w b, 0 $, g G", "Move the cursor"),
            ("i / a / o", "Type here / after / on a new line"),
            ("u", "Undo"),
        ],
    ),
    (
        "Catalog",
        &[
            ("j k, arrows", "Move"),
            ("l / h, Enter, Space", "Expand / collapse"),
            ("p", "Preview rows (SELECT * … LIMIT)"),
            ("i", "Insert name into the editor"),
            ("s", "Show definition (DDL)"),
            ("r", "Refresh node"),
            ("n / e", "New / edit saved connection"),
            ("S", "Save an ad-hoc connection"),
            ("D", "Delete saved connection (asks first)"),
            ("x", "Disconnect"),
        ],
    ),
    (
        "Results",
        &[
            ("h j k l, arrows", "Move"),
            ("PgUp / PgDn, Ctrl+U / Ctrl+D", "Page"),
            ("g / G, Home / End", "First / last row"),
            ("0 / $", "First / last column"),
            ("Enter, v", "View cell"),
            ("y / Y", "Copy cell / row (OSC 52)"),
        ],
    ),
];

fn draw_help(frame: &mut Frame<'_>, app: &App) {
    let theme = &app.theme;
    let mut lines = Vec::new();
    for (section, keys) in HELP {
        lines.push(Line::styled(*section, theme.header));
        for (key, what) in *keys {
            lines.push(Line::from(vec![
                Span::styled(format!("  {key:<42}"), theme.key),
                Span::raw(*what),
            ]));
        }
        lines.push(Line::raw(""));
    }
    let area = centered(frame.area(), 90, lines.len() as u16 + 2);
    frame.render_widget(Clear, area);
    frame.render_widget(
        Paragraph::new(lines).block(
            Block::bordered()
                .border_type(BorderType::Rounded)
                .border_style(theme.border_focused)
                .title(" Keys · Esc to close "),
        ),
        area,
    );
}

fn draw_cell(frame: &mut Frame<'_>, app: &App, title: &str, text: &str, scroll: u16) {
    let area = centered(frame.area(), 100, 30);
    frame.render_widget(Clear, area);
    frame.render_widget(
        Paragraph::new(text)
            .wrap(Wrap { trim: false })
            .scroll((scroll, 0))
            .block(
                Block::bordered()
                    .border_type(BorderType::Rounded)
                    .border_style(app.theme.border_focused)
                    .title(format!(" {title} · y copy · Esc close ")),
            ),
        area,
    );
}

fn draw_confirm(frame: &mut Frame<'_>, app: &App, message: &str, action: ConfirmAction) {
    let keys = if action == ConfirmAction::Quit {
        "y / q / Enter"
    } else {
        "y"
    };
    let lines: Vec<Line<'_>> = message
        .lines()
        .map(Line::raw)
        .chain([
            Line::raw(""),
            Line::from(vec![
                Span::styled(keys, app.theme.key),
                Span::raw(" confirm   "),
                Span::styled("any other key", app.theme.key),
                Span::raw(" cancel"),
            ]),
        ])
        .collect();
    let width = lines.iter().map(Line::width).max().unwrap_or(20) as u16 + 4;
    let area = centered(frame.area(), width, lines.len() as u16 + 2);
    frame.render_widget(Clear, area);
    frame.render_widget(
        Paragraph::new(lines).block(
            Block::bordered()
                .border_type(BorderType::Rounded)
                .border_style(app.theme.error)
                .title(" Confirm "),
        ),
        area,
    );
}

fn draw_history(
    frame: &mut Frame<'_>,
    app: &App,
    filter: &str,
    selected: usize,
    matches: &[tablecli_store::HistoryEntry],
) {
    let theme = &app.theme;
    let area = centered(frame.area(), 110, 26);
    let selected = selected.min(matches.len().saturating_sub(1));
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let body_rows = area.height.saturating_sub(4) as usize;
    let offset = selected.saturating_sub(body_rows.saturating_sub(1));
    let mut lines = vec![
        Line::from(vec![
            Span::styled(" filter: ", theme.dim),
            Span::raw(filter.to_owned()),
            Span::styled("▏", theme.key),
        ]),
        Line::raw(""),
    ];
    if matches.is_empty() {
        lines.push(Line::styled(" No queries yet.", theme.dim));
    }
    for (i, e) in matches.iter().enumerate().skip(offset).take(body_rows) {
        let mark = if e.ok {
            Span::styled(" ✓ ", theme.success)
        } else {
            Span::styled(" ✗ ", theme.error)
        };
        let sql: String = e.sql.split_whitespace().collect::<Vec<_>>().join(" ");
        let mut line = Line::from(vec![
            mark,
            Span::styled(format!("{:>8}  ", ago(now.saturating_sub(e.at))), theme.dim),
            Span::styled(format!("{:<18.18}  ", e.connection), theme.dim),
            Span::raw(sql),
        ]);
        if i == selected {
            line = line.style(theme.cursor_line);
        }
        lines.push(line);
    }
    frame.render_widget(Clear, area);
    frame.render_widget(
        Paragraph::new(lines).block(
            Block::bordered()
                .border_type(BorderType::Rounded)
                .border_style(theme.border_focused)
                .title(" History ")
                .title_bottom(" ↑↓ select · Enter insert · Esc close "),
        ),
        area,
    );
}

/// `12s`, `5m`, `3h`, `2d` ago.
fn ago(secs: u64) -> String {
    match secs {
        0..60 => format!("{secs}s ago"),
        60..3600 => format!("{}m ago", secs / 60),
        3600..86_400 => format!("{}h ago", secs / 3600),
        _ => format!("{}d ago", secs / 86_400),
    }
}
