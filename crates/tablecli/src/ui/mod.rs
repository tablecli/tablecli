//! Rendering. Reads [`App`] state; never mutates anything except widget
//! scroll positions and the hit-test areas.

pub(crate) mod about;
pub(crate) mod catalog;
pub(crate) mod complete;
pub(crate) mod editor;
pub(crate) mod form;
pub(crate) mod json;
pub(crate) mod json_tree;
pub(crate) mod menu_list;
pub(crate) mod results;
pub(crate) mod rowview;
#[cfg(test)]
mod tests;
pub(crate) mod theme;

use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Paragraph, Wrap};

use crate::actions::Action;
use crate::app::{App, ConfirmAction, Focus, Outcome, Overlay, ScrollTarget, fmt_duration};

pub(crate) fn draw(frame: &mut Frame<'_>, app: &mut App) {
    let [top, main, status] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(3),
        Constraint::Length(1),
    ])
    .areas(frame.area());
    app.areas.clickable.clear();
    app.areas.menu_rows.clear();
    app.areas.scrollbars.clear();
    draw_top_bar(frame, app, top);

    // Zoomed: the focused pane takes the whole middle (the others aren't
    // drawn, so they take no clicks either).
    let zoom = app.zoomed.then_some(app.focus);
    let (catalog_area, center) = if zoom == Some(Focus::Catalog) && app.show_catalog {
        (main, Rect::default())
    } else if zoom.is_some() {
        (Rect::default(), main)
    } else if app.show_catalog {
        // Leave the centre column at least 30 columns.
        let width = app
            .layout
            .catalog_width
            .min(main.width.saturating_sub(30))
            .max(10);
        let [c, rest] =
            Layout::horizontal([Constraint::Length(width), Constraint::Min(10)]).areas(main);
        (c, rest)
    } else {
        (Rect::default(), main)
    };
    let [tabs_area, center] =
        Layout::vertical([Constraint::Length(1), Constraint::Min(4)]).areas(center);
    let editor_pct = match zoom {
        Some(Focus::Editor) => 100,
        Some(Focus::Results) => 0,
        _ => app.layout.editor_percent,
    };
    let [editor_area, results_area] = Layout::vertical([
        Constraint::Percentage(editor_pct),
        Constraint::Percentage(100 - editor_pct),
    ])
    .areas(center);
    if !tabs_area.is_empty() {
        draw_tab_bar(frame, app, tabs_area);
    }
    app.areas.catalog = catalog_area;
    app.areas.editor = editor_area;
    app.areas.results = results_area;

    if app.show_catalog && !catalog_area.is_empty() {
        draw_catalog(frame, app, catalog_area);
    }
    if !editor_area.is_empty() {
        draw_editor(frame, app, editor_area);
    }
    if !results_area.is_empty() {
        draw_results(frame, app, results_area);
    }
    draw_status(frame, app, status);

    // The completion popup goes on top of every pane.
    if app.is_inserting()
        && let Some(c) = &app.completion
        && let Some((x, y)) = app.tabs[app.tab]
            .editor
            .cursor_screen(app.areas.editor_inner)
    {
        let screen = frame.area();
        c.render(x, y, screen, frame.buffer_mut(), &app.theme);
    }

    // Layers: overlays underneath (dimmed), the top overlay, then the form.
    // Only the top layer is clickable.
    if app.overlay.is_some() || app.form.is_some() {
        app.areas.clickable.clear();
        app.areas.menu_rows.clear();
    }
    let mut below = std::mem::take(&mut app.overlay_stack);
    for overlay in &mut below {
        draw_overlay(frame, app, overlay);
    }
    app.overlay_stack = below;
    if !app.overlay_stack.is_empty() {
        let area = frame.area();
        frame
            .buffer_mut()
            .set_style(area, Style::new().add_modifier(Modifier::DIM));
        app.areas.clickable.clear();
        app.areas.menu_rows.clear();
    }
    app.areas.overlay = None;
    app.areas.json_tree = None;
    if let Some(mut overlay) = app.overlay.take() {
        POPUP.set(None);
        draw_overlay(frame, app, &mut overlay);
        app.areas.overlay = POPUP.take();
        app.overlay = Some(overlay);
    }
    let theme = app.theme.clone();
    if let Some(form) = &mut app.form {
        form.render(frame, &theme);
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
    let block = pane(app, " [1] Catalog ", Focus::Catalog);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let focused = app.focus == Focus::Catalog && app.overlay.is_none();
    if !app.catalog.is_empty() {
        let theme = app.theme.clone();
        app.catalog
            .render(inner, frame.buffer_mut(), &theme, focused);
        let scroll = app.catalog.scroll();
        scrollbar(frame, app, area, ScrollTarget::Catalog, scroll);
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
    let block = pane(app, " [2] Editor ", Focus::Editor);
    let focused = app.focus == Focus::Editor && app.overlay.is_none();
    let textarea = &mut app.tabs[app.tab].editor.textarea;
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
    app.tabs[app.tab]
        .editor
        .highlight(inner, frame.buffer_mut(), dialect, &app.theme.syntax);
    app.areas.editor_inner = inner;
    let t = &app.tabs[app.tab].editor.textarea;
    let scroll = (
        t.lines().len(),
        t.scroll_offset().0 as usize,
        inner.height as usize,
    );
    scrollbar(frame, app, area, ScrollTarget::Editor, scroll);
}

fn draw_results(frame: &mut Frame<'_>, app: &mut App, area: Rect) {
    let theme = app.theme.clone();
    let mut title = vec![Span::raw(" [3] Results ")];
    if app.tabs[app.tab].results().has_result_set() {
        let n = app.tabs[app.tab].results().loaded_rows();
        let summary = app.tabs[app.tab].results().summary.as_ref();
        let truncated = summary.is_some_and(|s| s.truncated);
        let memory = summary.is_some_and(|s| s.memory_capped);
        let browse = app.browsing();
        let total = browse.and_then(crate::browse::Browse::current_count);
        let truncated = truncated || browse.is_some_and(|b| b.has_more(n));
        let rows = if memory {
            format!("{n}+ rows (memory cap) ")
        } else if truncated && browse.is_some() {
            use crate::browse::{Count, short};
            match total {
                Some(Count::Exact(t)) => format!("{n} of {t} rows (scroll for more) "),
                Some(Count::Estimate(t)) => {
                    format!("{n} of ~{} rows (scroll for more, # counts) ", short(t))
                }
                Some(Count::Counting) => format!("{n}+ rows (counting…) "),
                None => format!("{n}+ rows (scroll for more, # counts) "),
            }
        } else if truncated {
            format!("{n}+ rows (limit) ")
        } else {
            format!("{n} row{} ", if n == 1 { "" } else { "s" })
        };
        title.push(Span::styled("· ", theme.dim));
        let r = app.tabs[app.tab].results();
        if !r.filter_text().is_empty() {
            title.push(Span::styled(format!("{} of ", r.row_count()), theme.accent));
        }
        title.push(Span::styled(
            rows,
            if truncated {
                theme.accent
            } else {
                Style::default()
            },
        ));
        if !r.filter_text().is_empty() {
            title.push(Span::styled(
                format!("· / {} ", r.filter_text()),
                theme.accent,
            ));
        } else if !r.server_filter.is_empty() {
            title.push(Span::styled(
                format!("· WHERE / {} ", r.server_filter),
                theme.accent,
            ));
        }
        let changes = r.pending().count();
        if changes > 0 {
            title.push(Span::styled(
                format!(
                    "· {changes} change{} — w to review ",
                    if changes == 1 { "" } else { "s" }
                ),
                theme.accent,
            ));
        }
        if let Some(elapsed) = app.tabs[app.tab].results().elapsed {
            title.push(Span::styled(
                format!("· {} ", fmt_duration(elapsed)),
                theme.dim,
            ));
        }
    }
    let block = pane(app, Line::from(title), Focus::Results);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    if app.tabs[app.tab].results().has_result_set() {
        let grid = draw_result_sets(frame, app, inner);
        let marks = app.column_marks();
        app.tabs[app.tab].results_mut().set_marks(marks);
        app.tabs[app.tab]
            .results_mut()
            .render(grid, frame.buffer_mut(), &theme);
        let rows = app.tabs[app.tab].results().row_scroll();
        let cols = app.tabs[app.tab].results().col_scroll();
        scrollbar(frame, app, area, ScrollTarget::ResultsRows, rows);
        scrollbar(frame, app, area, ScrollTarget::ResultsCols, cols);
        return;
    }
    let message = match (&app.tabs[app.tab].outcome, &app.tabs[app.tab].running) {
        (Some(Outcome::Error(e)), _) => Paragraph::new(e.as_str()).style(theme.error),
        (Some(Outcome::Info(m)), _) => Paragraph::new(m.as_str()).style(theme.success),
        (None, Some(_)) => Paragraph::new("Running…").style(theme.dim),
        (None, None) => Paragraph::new("Run a query to see results here.").style(theme.dim),
    };
    frame.render_widget(message.wrap(Wrap { trim: false }), inner);
}

/// When a run produced several result sets, draws their labels on the first
/// row of `inner` (clickable, the shown one highlighted; `J`/`K` switch) and
/// returns the area left for the grid.
fn draw_result_sets(frame: &mut Frame<'_>, app: &mut App, inner: Rect) -> Rect {
    let (sets, active) = app.tabs[app.tab].result_sets();
    if sets.len() < 2 || inner.height < 3 {
        return inner;
    }
    let labels: Vec<String> = sets
        .iter()
        .map(|r| {
            let n = r.row_count();
            let more = r
                .summary
                .as_ref()
                .is_some_and(|s| s.truncated || s.memory_capped);
            format!(
                " #{} · {n}{} row{} ",
                r.statement + 1,
                if more { "+" } else { "" },
                if n == 1 && !more { "" } else { "s" }
            )
        })
        .collect();
    let theme = app.theme.clone();
    let buf = frame.buffer_mut();
    let mut x = inner.x;
    // Keep the shown label visible: start late enough that it fits.
    let widths: Vec<u16> = labels
        .iter()
        .map(|l| unicode_width::UnicodeWidthStr::width(l.as_str()) as u16 + 1)
        .collect();
    let mut first = 0;
    while first < active && widths[first..=active].iter().sum::<u16>() > inner.width {
        first += 1;
    }
    for (i, label) in labels.iter().enumerate().skip(first) {
        let w = widths[i] - 1;
        if x + w > inner.right() {
            break;
        }
        let style = if i == active {
            theme.tab_active
        } else {
            theme.tab
        };
        buf.set_string(x, inner.y, label, style);
        app.areas
            .clickable
            .push((Rect::new(x, inner.y, w, 1), Action::ShowResult(i)));
        x += w + 1;
    }
    if x < inner.right() {
        buf.set_stringn(x, inner.y, "J/K", (inner.right() - x) as usize, theme.dim);
    }
    Rect::new(inner.x, inner.y + 1, inner.width, inner.height - 1)
}

/// Top bar: app name, clickable buttons with underlined shortcut letters,
/// and the active connection on the right.
fn draw_top_bar(frame: &mut Frame<'_>, app: &mut App, area: Rect) {
    let theme = app.theme.clone();
    let buf = frame.buffer_mut();
    buf.set_style(area, theme.top_bar);
    let mut x = area.x;
    let (nx, _) = buf.set_stringn(
        x,
        area.y,
        " tablecli ",
        area.width as usize,
        theme.top_bar_title,
    );
    app.areas.clickable.push((
        Rect::new(x, area.y, nx - x, 1),
        crate::actions::Action::About,
    ));
    x = nx + 1;
    for &(action, label, key) in crate::actions::TOP_BAR {
        let key = if action == crate::actions::Action::Run {
            crate::actions::run_key()
        } else {
            key
        };
        let width = button_width(label, key);
        if x + width > area.right() {
            break;
        }
        draw_button(buf, &theme, x, area.y, label, key);
        app.areas
            .clickable
            .push((Rect::new(x, area.y, width, 1), action));
        x += width + 1;
    }
    // Active connection, right-aligned.
    let conn = match (app.session(), app.connecting()) {
        (Some(s), _) if s.conn.is_some() && app.is_read_only() => {
            format!("● {} ({}, read-only) ", s.label, s.adapter.info().name)
        }
        (Some(s), _) if s.conn.is_some() => format!("● {} ({}) ", s.label, s.adapter.info().name),
        (_, Some(label)) => format!("◌ connecting to {label}… "),
        (Some(s), None) => format!("○ {} ", s.label),
        (None, None) => "○ not connected ".to_owned(),
    };
    // The environment badge, before everything else on the right.
    let env = app
        .session()
        .filter(|s| s.conn.is_some())
        .and_then(|s| crate::protect::Env::of(&s.values));
    let conn = if app.zoomed {
        format!("zoomed (z) · {conn}")
    } else {
        conn
    };
    // Resident memory of the process (helps spot heavy results).
    let conn = match app.resident_memory() {
        Some(bytes) => format!("{} · {conn}", fmt_bytes(bytes)),
        None => conn,
    };
    // Shortened rather than dropped when the bar is narrow; a click opens
    // the connections list.
    let style = if conn.contains('●') {
        theme.top_bar_connected
    } else {
        theme.top_bar
    };
    let badge = env.map(crate::protect::Env::badge);
    let badge_w = badge.map_or(0, |b| b.len() as u16 + 1);
    let room = area.right().saturating_sub(x + 1 + badge_w);
    let mut text = conn;
    if unicode_width::UnicodeWidthStr::width(text.as_str()) as u16 > room
        && let Some((_, rest)) = text.split_once(" · ")
    {
        text = rest.to_owned(); // drop the memory figure first
    }
    let full = unicode_width::UnicodeWidthStr::width(text.as_str()) as u16;
    let w = full.min(room);
    let mut right = area.right();
    if w >= 8 {
        let start = area.right() - w;
        right = start;
        buf.set_stringn(start, area.y, &text, w as usize, style);
        if w < full {
            buf.set_stringn(area.right() - 2, area.y, "… ", 2, style);
        }
        app.areas.clickable.push((
            Rect::new(start, area.y, w, 1),
            crate::actions::Action::Connections,
        ));
    }
    if let (Some(env), Some(text)) = (env, badge) {
        let bw = text.len() as u16;
        if right > x + bw {
            let style = match env {
                crate::protect::Env::Prod => Style::new()
                    .bg(ratatui::style::Color::Red)
                    .fg(ratatui::style::Color::White)
                    .add_modifier(Modifier::BOLD),
                crate::protect::Env::Staging => Style::new()
                    .bg(ratatui::style::Color::Yellow)
                    .fg(ratatui::style::Color::Black)
                    .add_modifier(Modifier::BOLD),
                crate::protect::Env::Dev => Style::new()
                    .bg(ratatui::style::Color::Green)
                    .fg(ratatui::style::Color::Black)
                    .add_modifier(Modifier::BOLD),
            };
            buf.set_stringn(right - bw - 1, area.y, text, bw as usize, style);
        }
    }
}

/// Bottom bar: mode badge, status or running query, and clickable key hints
/// for the focused pane.
fn draw_status(frame: &mut Frame<'_>, app: &mut App, area: Rect) {
    let theme = app.theme.clone();
    // Bottom right, when there's room: where to ask, and the version.
    let mut area = area;
    let ask = "Ask a question";
    let version = env!("CARGO_PKG_VERSION");
    let info_w = (ask.len() + version.len() + 4) as u16;
    if area.width >= 110 {
        let x = area.right() - info_w;
        let buf = frame.buffer_mut();
        let (end, _) = buf.set_stringn(
            x + 1,
            area.y,
            ask,
            ask.len(),
            theme.key.add_modifier(Modifier::UNDERLINED),
        );
        app.areas.clickable.push((
            Rect::new(x + 1, area.y, end - (x + 1), 1),
            crate::actions::Action::AskQuestion,
        ));
        buf.set_stringn(end + 2, area.y, version, version.len(), theme.dim);
        area.width -= info_w;
    }
    let inserting = app.is_inserting();
    // No mode badge in the modeless preset: there is only one mode.
    let mut left = if app.keymap.modeless() {
        vec![Span::raw(" ")]
    } else if inserting {
        vec![Span::styled(" INSERT ", theme.badge_insert), Span::raw(" ")]
    } else {
        vec![Span::styled(" NORMAL ", theme.badge_normal), Span::raw(" ")]
    };
    // Manual commit mode and open transactions (Auto mode shows nothing
    // until a transaction is opened by hand).
    let tx = app.active.map(|id| app.tx_state(id)).unwrap_or_default();
    if tx.open {
        left.push(Span::styled(" TRANSACTION OPEN ", theme.badge_insert));
        left.push(Span::raw(" "));
    } else if tx.manual {
        left.push(Span::styled(" MANUAL COMMIT ", theme.badge_normal));
        left.push(Span::raw(" "));
    }
    if let Some(r) = &app.tabs[app.tab].running {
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

    // Hints: (keys, label, action to run on click).
    let mut hints: Vec<(&str, &str, Option<crate::actions::Action>)> =
        if app.overlay.is_some() || app.form.is_some() {
            // A modal is open: its own buttons say what to do.
            vec![("Esc", "Close", None)]
        } else if inserting && app.keymap.modeless() {
            vec![
                (
                    crate::actions::run_key(),
                    "Run",
                    Some(crate::actions::Action::Run),
                ),
                ("F4", "Format", Some(crate::actions::Action::FormatSql)),
                ("⇧Tab", "Next pane", None),
                ("F1", "Keys", Some(crate::actions::Action::Keys)),
            ]
        } else if inserting {
            vec![
                ("Esc", "Normal mode", None),
                (
                    crate::actions::run_key(),
                    "Run",
                    Some(crate::actions::Action::Run),
                ),
                ("⇧Tab", "Next pane", None),
            ]
        } else {
            let mut hints: Vec<_> = crate::actions::hints(app.focus)
                .map(|i| {
                    let (label, key) = crate::actions::hint_text(i);
                    (key, label, Some(i.action))
                })
                .collect();
            if tx.open {
                hints.insert(
                    0,
                    (
                        ":rollback",
                        "Rollback",
                        Some(crate::actions::Action::Rollback),
                    ),
                );
                hints.insert(
                    0,
                    (":commit", "Commit", Some(crate::actions::Action::Commit)),
                );
            }
            hints
        };
    // The status message keeps up to ~55% of the bar; hints that don't fit
    // in the rest are dropped from the pane's end, keeping the last two
    // (Keys, Quit) so help stays one key away.
    let status_w = (Line::from(left.clone()).width() as u16).min(area.width * 55 / 100);
    let budget = area.width.saturating_sub(status_w + 1);
    let total = |h: &[(&str, &str, Option<crate::actions::Action>)]| {
        h.iter().map(|(k, l, _)| hint_width(l, k) + 2).sum::<u16>() + 1
    };
    while total(&hints) > budget && hints.len() > 1 {
        let drop = if hints.len() > 2 { hints.len() - 3 } else { 0 };
        hints.remove(drop);
    }
    let width = total(&hints).min(area.width);
    let [l, r] = Layout::horizontal([Constraint::Min(0), Constraint::Length(width)]).areas(area);
    frame.render_widget(Paragraph::new(Line::from(left)), l);
    let buf = frame.buffer_mut();
    let mut x = r.x + 1;
    for (keys, label, action) in hints {
        if x >= r.right() {
            break;
        }
        let room = r.right().saturating_sub(x) as usize;
        let (nx, _) = buf.set_stringn(x, r.y, label, room, theme.dim);
        let room = r.right().saturating_sub(nx) as usize;
        let (nx, _) = buf.set_stringn(nx, r.y, format!(" ({keys})"), room, theme.key);
        if let Some(action) = action {
            app.areas
                .clickable
                .push((Rect::new(x, r.y, nx - x, 1), action));
        }
        x = nx + 2;
    }
}

/// Width of a hint drawn as `Label (key)`.
fn hint_width(label: &str, key: &str) -> u16 {
    use unicode_width::UnicodeWidthStr;
    (label.width() + key.width() + 3) as u16
}

thread_local! {
    /// The area the overlay being drawn covers (the union of its popups),
    /// so a click outside it can close it.
    static POPUP: std::cell::Cell<Option<Rect>> = const { std::cell::Cell::new(None) };
}

/// Clears `area` for a popup and records it as part of the overlay.
pub(crate) fn popup(frame: &mut Frame<'_>, area: Rect) {
    frame.render_widget(Clear, area);
    POPUP.set(Some(POPUP.get().map_or(area, |a| a.union(area))));
}

fn draw_overlay(frame: &mut Frame<'_>, app: &mut App, overlay: &mut Overlay) {
    match overlay {
        Overlay::RenameTab { text, .. } => draw_rename(frame, app, text),
        Overlay::Export { path, format } => draw_export(frame, app, path, *format),
        Overlay::Alert { title, message } => draw_alert(frame, app, title, message),
        Overlay::CopyAs => draw_copy_as(frame, app),
        Overlay::About => about::draw(frame, app),
        Overlay::CatalogMenu { selected } => draw_catalog_menu(frame, app, *selected),
        Overlay::Find { text } => draw_prompt(
            frame,
            app,
            " Find ",
            text,
            " Enter finds the next match; then n / N in NORMAL mode, Esc ends.",
        ),
        Overlay::EditCell { column, null, text } => draw_prompt(
            frame,
            app,
            &format!(" {column} "),
            if *null && text.is_empty() {
                "NULL"
            } else {
                text
            },
            " Enter keeps the change (pending until w) · Ctrl+N sets NULL · Esc cancels",
        ),
        Overlay::Filter { text, .. } => draw_prompt(
            frame,
            app,
            " Filter rows ",
            text,
            " text in any cell · col = 5 · col > 5 · col ~ text · col is null — Enter keeps, Esc undoes",
        ),
        Overlay::JumpColumn { text, .. } => draw_prompt(
            frame,
            app,
            " Jump to column ",
            text,
            " type part of a name (oi finds order_id) — Enter stays, Esc goes back",
        ),
        Overlay::Command { text, selected } => draw_palette(frame, app, text, *selected),
        Overlay::Password {
            session,
            text,
            retry,
        } => draw_password(frame, app, *session, text.0.chars().count(), *retry),
        Overlay::Connections { filter, selected } => {
            draw_connections(frame, app, filter.as_deref(), *selected);
        }
        Overlay::Keys { filter, selected } => draw_keys(frame, app, filter, *selected),
        Overlay::Cell {
            title,
            text,
            scroll,
            kind,
            tree,
        } => draw_cell(frame, app, title, text, scroll, *kind, tree.as_deref_mut()),
        Overlay::Confirm { message, action } => draw_confirm(frame, app, message, action),
        Overlay::History {
            filter,
            selected,
            items,
        } => draw_history(frame, app, filter, *selected, items),
        Overlay::Saved {
            items,
            filter,
            selected,
        } => draw_saved(frame, app, filter, *selected, items),
        Overlay::CatalogSearch {
            query,
            hits,
            selected,
        } => draw_catalog_search(frame, app, query, *selected, hits),
        Overlay::Themes { selected, .. } => draw_themes(frame, app, *selected),
        Overlay::References { items, selected } => draw_references(frame, app, items, *selected),
        Overlay::Columns { selected } => draw_columns(frame, app, *selected),
    }
}

/// The column picker: a checkbox per column.
fn draw_columns(frame: &mut Frame<'_>, app: &App, selected: usize) {
    let theme = &app.theme;
    let cols = app.tabs[app.tab].results().column_visibility();
    let width = cols
        .iter()
        .map(|(n, _)| unicode_width::UnicodeWidthStr::width(n.as_str()))
        .max()
        .unwrap_or(10)
        .max(30) as u16
        + 8;
    let area = centered(frame.area(), width, (cols.len() as u16 + 4).min(30));
    let rows = area.height.saturating_sub(2) as usize;
    let offset = selected.saturating_sub(rows.saturating_sub(1));
    let lines: Vec<Line<'_>> = cols
        .iter()
        .enumerate()
        .skip(offset)
        .take(rows)
        .map(|(i, (name, hidden))| {
            let line = Line::raw(format!(" [{}] {name}", if *hidden { " " } else { "x" }));
            if i == selected {
                line.style(theme.list_selected)
            } else {
                line
            }
        })
        .collect();
    popup(frame, area);
    frame.render_widget(
        Paragraph::new(lines).block(
            Block::bordered()
                .border_type(BorderType::Rounded)
                .border_style(theme.border_focused)
                .title(" Columns ")
                .title_bottom(" Show/hide (Space) · All (a) · Move (K/J) · Reset (R) · Done (⏎) "),
        ),
        area,
    );
}

/// Tables whose rows reference the selected row.
fn draw_references(
    frame: &mut Frame<'_>,
    app: &App,
    items: &[crate::references::Reference],
    selected: usize,
) {
    let theme = &app.theme;
    let width = items
        .iter()
        .map(|i| unicode_width::UnicodeWidthStr::width(i.label.as_str()))
        .max()
        .unwrap_or(20)
        .max(36) as u16
        + 4;
    let area = centered(frame.area(), width, items.len() as u16 + 4);
    let lines: Vec<Line<'_>> = items
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let line = Line::raw(format!(" {}", r.label));
            if i == selected {
                line.style(theme.list_selected)
            } else {
                line
            }
        })
        .collect();
    popup(frame, area);
    frame.render_widget(
        Paragraph::new(lines).block(
            Block::bordered()
                .border_type(BorderType::Rounded)
                .border_style(theme.border_focused)
                .title(" Rows referencing this row ")
                .title_bottom(" Open (⏎) · Close (Esc) "),
        ),
        area,
    );
}

/// The theme picker; the app behind already shows the highlighted theme.
fn draw_themes(frame: &mut Frame<'_>, app: &App, selected: usize) {
    let theme = &app.theme;
    let names = crate::themes::names();
    let area = centered(frame.area(), 40, names.len() as u16 + 4);
    let lines: Vec<Line<'_>> = names
        .iter()
        .enumerate()
        .map(|(i, n)| {
            let line = Line::raw(format!(" {n}"));
            if i == selected {
                line.style(theme.list_selected)
            } else {
                line
            }
        })
        .collect();
    popup(frame, area);
    frame.render_widget(
        Paragraph::new(lines).block(
            Block::bordered()
                .border_type(BorderType::Rounded)
                .border_style(theme.border_focused)
                .title(" Theme ")
                .title_bottom(" Preview (↑↓) · Keep (⏎) · Back (Esc) "),
        ),
        area,
    );
}

/// Catalog search: name, kind, where it is.
fn draw_catalog_search(
    frame: &mut Frame<'_>,
    app: &App,
    query: &str,
    selected: usize,
    hits: &[crate::ui::catalog::Found],
) {
    let theme = &app.theme;
    let area = centered(frame.area(), 90, 24);
    let selected = selected.min(hits.len().saturating_sub(1));
    let body_rows = area.height.saturating_sub(4) as usize;
    let offset = selected.saturating_sub(body_rows.saturating_sub(1));
    let mut lines = vec![
        Line::from(vec![
            Span::styled(" find: ", theme.dim),
            Span::raw(query.to_owned()),
            Span::styled("▏", theme.key),
        ]),
        Line::raw(""),
    ];
    if hits.is_empty() {
        lines.push(Line::styled(
            if query.is_empty() {
                " Nothing loaded yet: connect first."
            } else {
                " No match in the loaded catalog."
            },
            theme.dim,
        ));
    }
    let name_w = hits
        .iter()
        .map(|h| unicode_width::UnicodeWidthStr::width(h.name.as_str()))
        .max()
        .unwrap_or(0)
        .clamp(12, 40);
    for (i, h) in hits.iter().enumerate().skip(offset).take(body_rows) {
        // `MaterializedView` → "materialized view".
        let kind = format!("{:?}", h.kind)
            .chars()
            .enumerate()
            .flat_map(|(i, c)| {
                let space = (i > 0 && c.is_uppercase()).then_some(' ');
                space.into_iter().chain(c.to_lowercase())
            })
            .collect::<String>();
        let line = Line::from(vec![
            Span::raw(format!(" {:<name_w$.name_w$}  ", h.name)),
            Span::styled(format!("{kind:<17.17} "), theme.dim),
            Span::styled(h.place.clone(), theme.dim),
        ]);
        lines.push(if i == selected {
            Line::from(
                line.spans
                    .into_iter()
                    .map(|s| Span::raw(s.content))
                    .collect::<Vec<_>>(),
            )
            .style(theme.list_selected)
        } else {
            line
        });
    }
    popup(frame, area);
    frame.render_widget(
        Paragraph::new(lines).block(
            Block::bordered()
                .border_type(BorderType::Rounded)
                .border_style(theme.border_focused)
                .title(" Find in the catalog ")
                .title_bottom(" Select (↑↓) · Go to (⏎) · Close (Esc) "),
        ),
        area,
    );
}

/// The saved queries: name, connection, the SQL on one line.
fn draw_saved(
    frame: &mut Frame<'_>,
    app: &App,
    filter: &str,
    selected: usize,
    items: &[tablecli_store::SavedQuery],
) {
    let theme = &app.theme;
    let area = centered(frame.area(), 110, 26);
    let selected = selected.min(items.len().saturating_sub(1));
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
    if items.is_empty() {
        lines.push(Line::styled(
            " No saved queries. :save name keeps the editor's text.",
            theme.dim,
        ));
    }
    for (i, q) in items.iter().enumerate().skip(offset).take(body_rows) {
        let sql: String = q.sql.split_whitespace().collect::<Vec<_>>().join(" ");
        let line = Line::from(vec![
            Span::raw(format!(" {:<24.24}  ", q.name)),
            Span::styled(
                format!("{:<16.16}  ", q.connection.as_deref().unwrap_or("")),
                theme.dim,
            ),
            Span::styled(sql, theme.dim),
        ]);
        lines.push(if i == selected {
            Line::from(
                line.spans
                    .into_iter()
                    .map(|s| Span::raw(s.content))
                    .collect::<Vec<_>>(),
            )
            .style(theme.list_selected)
        } else {
            line
        });
    }
    popup(frame, area);
    frame.render_widget(
        Paragraph::new(lines).block(
            Block::bordered()
                .border_type(BorderType::Rounded)
                .border_style(theme.border_focused)
                .title(" Saved queries ")
                .title_bottom(" Select (↑↓) · Open in a new tab (⏎) · Delete (^D) · Close (Esc) "),
        ),
        area,
    );
}

/// A modal's button: label, key, and what a click does. Drawn as
/// `Label (key)`, the one button style used everywhere.
type Button<'a> = (&'a str, &'a str, Action);

/// Width of a button drawn by [`draw_button`].
pub(crate) fn button_width(label: &str, key: &str) -> u16 {
    use unicode_width::UnicodeWidthStr;
    (label.width() + key.width() + 5) as u16
}

/// Draws ` Label (key) ` in the button style; returns its width.
pub(crate) fn draw_button(
    buf: &mut Buffer,
    theme: &crate::ui::theme::Theme,
    x: u16,
    y: u16,
    label: &str,
    key: &str,
) -> u16 {
    let w = button_width(label, key);
    buf.set_style(Rect::new(x, y, w, 1), theme.button);
    let (nx, _) = buf.set_stringn(x + 1, y, label, w as usize, theme.button);
    buf.set_stringn(
        nx + 1,
        y,
        format!("({key})"),
        w as usize,
        theme.button.add_modifier(Modifier::BOLD),
    );
    w
}

/// Draws buttons left to right from `x` (stopping before `right`), each
/// clickable. Returns the x after the last one.
pub(crate) fn draw_buttons(
    buf: &mut Buffer,
    app: &mut App,
    mut x: u16,
    y: u16,
    right: u16,
    buttons: &[Button<'_>],
) -> u16 {
    let theme = app.theme.clone();
    for &(label, key, action) in buttons {
        let w = button_width(label, key);
        if x + w > right {
            break;
        }
        draw_button(buf, &theme, x, y, label, key);
        app.areas.clickable.push((Rect::new(x, y, w, 1), action));
        x += w + 1;
    }
    x
}

/// A centred rectangle of at most `w`×`h` inside `area`.
pub(crate) fn centered(area: Rect, w: u16, h: u16) -> Rect {
    let w = w.min(area.width.saturating_sub(4));
    let h = h.min(area.height.saturating_sub(2));
    Rect::new(
        area.x + (area.width - w) / 2,
        area.y + (area.height - h) / 2,
        w,
        h,
    )
}

/// The `?` menu: filterable list of actions; Enter or a click runs one.
/// A tall centred popup with a title, an input line and a footer; returns
/// (list area, footer area).
fn tall_popup(
    frame: &mut Frame<'_>,
    app: &App,
    title: &str,
    input: &str,
    footer: &str,
) -> (Rect, Rect) {
    let screen = frame.area();
    let area = centered(screen, 96, screen.height.saturating_sub(4));
    popup(frame, area);
    let theme = &app.theme;
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(theme.border_focused)
        .title(title.to_owned())
        .title_bottom(Line::from(Span::styled(footer.to_owned(), theme.dim)).right_aligned());
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let [input_row, rule, list] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(1),
    ])
    .areas(inner);
    let buf = frame.buffer_mut();
    buf.set_stringn(input_row.x + 1, input_row.y, "›", 1, theme.key);
    buf.set_stringn(
        input_row.x + 3,
        input_row.y,
        format!("{input}▏"),
        input_row.width.saturating_sub(4) as usize,
        Style::default(),
    );
    buf.set_stringn(
        rule.x,
        rule.y,
        "─".repeat(rule.width as usize),
        rule.width as usize,
        theme.border,
    );
    (
        list,
        Rect::new(area.x, area.bottom().saturating_sub(1), area.width, 1),
    )
}

/// The keys menu (`?`): the focused pane's keys, then the global ones,
/// then the other panes', as two columns under green headings; type to
/// filter, Enter (or a click) runs one.
fn draw_keys(frame: &mut Frame<'_>, app: &mut App, filter: &str, selected: usize) {
    let entries = app.keys_entries(filter);
    let selected = selected.min(entries.len().saturating_sub(1));
    let rows: Vec<menu_list::Row> = entries
        .iter()
        .map(|e| {
            // The user's own keys (settings.toml) first, then the built-in ones.
            let extra = app.keymap.keys_for(e.action);
            let keys = menu_list::key_label(e.keys);
            menu_list::Row {
                section: e.scope.title(),
                key: if extra.is_empty() {
                    keys
                } else {
                    format!("{}, {keys}", extra.join(", "))
                },
                label: e.label.to_owned(),
            }
        })
        .collect();
    let footer = format!(
        " {} · by {} ",
        crate::ui::about::version_line(),
        crate::ui::about::AUTHOR
    );
    let (list, _) = tall_popup(
        frame,
        app,
        " Keybindings · type to filter · run (⏎) · close (Esc) ",
        filter,
        &footer,
    );
    let theme = app.theme.clone();
    let hits = menu_list::draw(
        frame.buffer_mut(),
        list,
        &rows,
        selected,
        filter.is_empty(),
        &theme,
    );
    app.areas.menu_rows.extend(hits);
}

/// The command palette (`:`): `:` commands and every action, filtered by
/// what's typed; Enter runs, Tab completes.
fn draw_palette(frame: &mut Frame<'_>, app: &mut App, text: &str, selected: usize) {
    let items = crate::commands::suggestions(text);
    let selected = selected.min(items.len().saturating_sub(1));
    let rows: Vec<menu_list::Row> = items
        .iter()
        .map(|i| menu_list::Row {
            section: i.section(),
            key: i.key(),
            label: i.label().to_owned(),
        })
        .collect();
    let (list, _) = tall_popup(
        frame,
        app,
        " Commands · run (⏎) · complete (Tab) · close (Esc) ",
        text,
        " a line number goes to it · :w file, :save name, :compare 2 by id run as typed ",
    );
    let theme = app.theme.clone();
    if rows.is_empty() {
        frame.buffer_mut().set_stringn(
            list.x + 1,
            list.y,
            "⏎ runs it as typed",
            list.width.saturating_sub(2) as usize,
            theme.dim,
        );
        return;
    }
    let hits = menu_list::draw(
        frame.buffer_mut(),
        list,
        &rows,
        selected,
        text.trim().is_empty(),
        &theme,
    );
    app.areas.menu_rows.extend(hits);
}

fn draw_cell(
    frame: &mut Frame<'_>,
    app: &mut App,
    title: &str,
    text: &str,
    scroll: &mut u16,
    kind: crate::app::CellKind,
    tree: Option<&mut json_tree::JsonTree>,
) {
    let area = centered(frame.area(), 100, 30);
    popup(frame, area);
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(app.theme.border_focused)
        .title(format!(" {title} "));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let [body, _, footer] = Layout::vertical([
        Constraint::Min(1),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .areas(inner);
    if let Some(tree) = tree.filter(|t| !t.show_text) {
        tree.render(body, frame.buffer_mut(), &app.theme);
        app.areas.json_tree = Some(body);
        let path = tree.selected_path();
        let buf = frame.buffer_mut();
        let x = draw_buttons(
            buf,
            app,
            footer.x,
            footer.y,
            footer.right(),
            &[
                ("Copy value", "y", Action::OverlayKey('y')),
                ("Copy path", "p", Action::OverlayKey('p')),
                ("Text", "t", Action::OverlayKey('t')),
                ("Close", "Esc", Action::OverlayKey('\u{1b}')),
            ],
        );
        buf.set_stringn(
            x + 1,
            footer.y,
            format!("{path} · ←→ fold · +/- all"),
            footer.right().saturating_sub(x + 1) as usize,
            app.theme.dim,
        );
        return;
    }
    let paragraph = match kind {
        crate::app::CellKind::Json => Paragraph::new(json::highlight(text, &app.theme)),
        crate::app::CellKind::Sql(dialect) => {
            Paragraph::new(editor::sql_text(text, dialect, &app.theme.syntax))
        }
        crate::app::CellKind::Text => Paragraph::new(text),
    }
    .wrap(Wrap { trim: false });
    // Never scroll past the end.
    let total = paragraph.line_count(body.width) as u16;
    *scroll = (*scroll).min(total.saturating_sub(body.height));
    frame.render_widget(paragraph.scroll((*scroll, 0)), body);
    let buf = frame.buffer_mut();
    let x = draw_buttons(
        buf,
        app,
        footer.x,
        footer.y,
        footer.right(),
        &[
            ("Copy", "c", Action::OverlayKey('c')),
            ("Close", "Esc", Action::OverlayKey('\u{1b}')),
        ],
    );
    if total > body.height {
        let info = format!(
            "↑↓ scroll · lines {}–{} of {total}",
            *scroll + 1,
            (*scroll + body.height).min(total)
        );
        buf.set_stringn(
            x + 1,
            footer.y,
            info,
            footer.right().saturating_sub(x + 1) as usize,
            app.theme.dim,
        );
    }
}

fn draw_confirm(frame: &mut Frame<'_>, app: &mut App, message: &str, action: &ConfirmAction) {
    let (yes, yes_keys) = match action {
        ConfirmAction::Quit => ("Quit", "y/q/⏎"),
        ConfirmAction::CloseTab(_) => ("Close", "y"),
        ConfirmAction::DeleteSession(_) => ("Delete", "y"),
        ConfirmAction::ForgetRecent(_) => ("Remove", "y"),
        ConfirmAction::RunSql { verb, .. } => (*verb, "y"),
        ConfirmAction::ApplyEdits { .. } => ("Apply", "y"),
        ConfirmAction::Import(_) => ("Import", "y"),
        ConfirmAction::DeleteSavedQuery(_) => ("Delete", "y"),
        ConfirmAction::DiscardEditsAndRun { .. } => ("Run", "y"),
        ConfirmAction::RunProtected { .. } => ("Run", "y"),
    };
    let mut lines: Vec<Line<'_>> = message.lines().map(Line::raw).collect();
    lines.push(Line::raw(""));
    let buttons_w = button_width(yes, yes_keys) + 1 + button_width("Cancel", "Esc") + 2;
    let width = (lines.iter().map(Line::width).max().unwrap_or(20) as u16).max(buttons_w) + 4;
    let height = lines.len() as u16 + 3;
    let area = centered(frame.area(), width, height);
    popup(frame, area);
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(app.theme.error)
        .title(" Confirm ");
    let inner = block.inner(area);
    frame.render_widget(Paragraph::new(lines).block(block), area);
    let y = inner.bottom().saturating_sub(1);
    let buf = frame.buffer_mut();
    draw_buttons(
        buf,
        app,
        inner.x + 1,
        y,
        inner.right(),
        &[
            (yes, yes_keys, Action::OverlayKey('y')),
            ("Cancel", "Esc", Action::OverlayKey('\u{1b}')),
        ],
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
    let area = tall(frame.area(), 110);
    let selected = selected.min(matches.len().saturating_sub(1));
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    // The selected statement in full below the list.
    const PREVIEW: usize = 6;
    let body_rows = (area.height.saturating_sub(4) as usize).saturating_sub(PREVIEW + 1);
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
        let mark = if e.pinned {
            Span::styled(" ★ ", theme.accent)
        } else if e.ok {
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
            // Plain spans so the dim columns stay readable on the highlight.
            let spans: Vec<Span<'_>> = line
                .spans
                .into_iter()
                .enumerate()
                .map(|(j, s)| if j == 0 { s } else { Span::raw(s.content) })
                .collect();
            line = Line::from(spans).style(theme.list_selected);
        }
        lines.push(line);
    }
    if let Some(e) = matches.get(selected) {
        while lines.len() < body_rows + 2 {
            lines.push(Line::raw(""));
        }
        lines.push(Line::styled(
            format!(" {}", "─".repeat(area.width.saturating_sub(4) as usize)),
            theme.dim,
        ));
        let preview: Vec<&str> = e.sql.lines().collect();
        for l in preview.iter().take(PREVIEW) {
            lines.push(Line::raw(format!(" {l}")));
        }
        if preview.len() > PREVIEW {
            lines.push(Line::styled(
                format!(" … {} more lines", preview.len() - PREVIEW),
                theme.dim,
            ));
        }
    }
    popup(frame, area);
    frame.render_widget(
        Paragraph::new(lines).block(
            Block::bordered()
                .border_type(BorderType::Rounded)
                .border_style(theme.border_focused)
                .title(" History ")
                .title_bottom(" Select (↑↓) · Insert (⏎) · Pin (^P) · Close (Esc) "),
        ),
        area,
    );
    // On the border beside the list.
    list_scrollbar(
        frame.buffer_mut(),
        Rect::new(area.right() - 1, area.y + 3, 1, body_rows as u16),
        (matches.len(), offset, body_rows),
        theme,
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

/// The connections modal: saved connections, then recent unsaved targets.
fn draw_connections(frame: &mut Frame<'_>, app: &mut App, filter: Option<&str>, selected: usize) {
    let theme = app.theme.clone();
    let rows = app.connection_rows(filter);
    let selected = selected.min(rows.len().saturating_sub(1));
    // Room for the rows and their headings, at least 22 lines, at most
    // the screen; a scrollbar when it isn't enough.
    let screen = frame.area();
    let area = centered(
        screen,
        104,
        (rows.len() as u16 + 14)
            .max(22)
            .min(screen.height.saturating_sub(4)),
    );
    popup(frame, area);
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(theme.border_focused)
        .title(" Connections ")
        .title_bottom(Line::from(vec![
            Span::styled(" Select ", theme.dim),
            Span::styled("(↑↓ / click)", theme.key),
            Span::styled(" · Open ", theme.dim),
            Span::styled("(double-click) ", theme.key),
        ]));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let buf = frame.buffer_mut();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let w = inner.width as usize;
    let mut y = inner.y;

    // Filter line, or a hint when not filtering.
    match filter {
        Some(f) => {
            buf.set_stringn(inner.x + 1, y, format!("filter: {f}▏"), w, theme.key);
        }
        None => {
            buf.set_stringn(
                inner.x + 1,
                y,
                "Open a saved connection or a recent file, or create a new one.",
                w,
                theme.dim,
            );
        }
    }
    y += 2;

    if rows.is_empty() {
        let msg = if filter.is_some() {
            "No matches."
        } else {
            "No connections yet."
        };
        buf.set_stringn(inner.x + 1, y, msg, w, theme.dim);
        y += 2;
    }
    // Lines: a heading before each group, then its rows.
    enum ConnLine {
        Heading(String),
        Row(usize),
    }
    let mut lines = Vec::with_capacity(rows.len() + 4);
    let mut section = None;
    for (i, row) in rows.iter().enumerate() {
        let (key, title) = match &row.item {
            crate::connections::ConnItem::Saved(_) => match &row.folder {
                Some(f) => (format!("0{f}"), format!("Saved › {f}")),
                None => ("0".to_owned(), "Saved".to_owned()),
            },
            crate::connections::ConnItem::Recent(_) => {
                ("1".to_owned(), "Recent files & URLs".to_owned())
            }
            crate::connections::ConnItem::Docker(_) => {
                ("2".to_owned(), "Docker containers".to_owned())
            }
        };
        if section.as_ref() != Some(&key) {
            lines.push(ConnLine::Heading(title));
            section = Some(key);
        }
        lines.push(ConnLine::Row(i));
    }
    // The list between the hint and the buttons (a blank line above them).
    let list_top = y;
    let height = usize::from(inner.bottom().saturating_sub(2).saturating_sub(list_top));
    let selected_line = lines
        .iter()
        .position(|l| matches!(l, ConnLine::Row(i) if *i == selected))
        .unwrap_or(0);
    // Keep the selection in view.
    let offset = (selected_line + 1).saturating_sub(height);
    for (n, line) in lines.iter().enumerate().skip(offset).take(height) {
        let y = list_top + (n - offset) as u16;
        let i = match line {
            ConnLine::Heading(title) => {
                buf.set_stringn(inner.x + 1, y, title, w, theme.header);
                continue;
            }
            ConnLine::Row(i) => *i,
        };
        let row = &rows[i];
        let rect = Rect::new(inner.x, y, inner.width.saturating_sub(1), 1);
        let dot = if row.connected { "● " } else { "  " };
        buf.set_stringn(inner.x + 1, y, dot, 2, theme.success);
        buf.set_stringn(
            inner.x + 3,
            y,
            format!("{:<24.24}", row.label),
            24,
            Style::default(),
        );
        buf.set_stringn(inner.x + 28, y, format!("{:<9}", row.adapter), 9, theme.dim);
        let when = row
            .opened_at
            .map(|t| ago(now.saturating_sub(t)))
            .unwrap_or_default();
        let when_w = 10usize;
        let detail_w = w.saturating_sub(28 + 10 + when_w + 3);
        buf.set_stringn(inner.x + 38, y, &row.detail, detail_w, theme.dim);
        buf.set_stringn(
            inner.right().saturating_sub(when_w as u16 + 2),
            y,
            format!("{when:>when_w$}"),
            when_w,
            theme.dim,
        );
        if i == selected {
            // After the text, so the dim columns take the highlight colours.
            buf.set_style(rect, theme.list_selected);
            buf.set_stringn(inner.x, y, "▸", 1, theme.list_selected);
        }
        app.areas.menu_rows.push((rect, i));
    }
    list_scrollbar(
        buf,
        Rect::new(area.right() - 1, list_top, 1, height as u16),
        (lines.len(), offset, height),
        &theme,
    );

    // Buttons for the selected row on the last line. Editing a recent entry
    // saves it as a connection; it is removed from the list, not deleted
    // (the file or database is never touched).
    let recent = rows
        .get(selected)
        .is_some_and(|r| matches!(r.item, crate::connections::ConnItem::Recent(_)));
    let connected = rows.get(selected).is_some_and(|r| r.connected);
    let mut buttons: Vec<Button<'_>> = Vec::new();
    if !rows.is_empty() {
        buttons.push(("Connect", "⏎", Action::OverlayKey('\r')));
        let delete = if recent { "Remove" } else { "Delete" };
        buttons.push(("Edit", "e", Action::OverlayKey('e')));
        buttons.push((delete, "d", Action::OverlayKey('d')));
        let saved = rows
            .get(selected)
            .is_some_and(|r| matches!(r.item, crate::connections::ConnItem::Saved(_)));
        if saved {
            buttons.push(("Duplicate", "y", Action::OverlayKey('y')));
        }
        if connected {
            buttons.push(("Disconnect", "x", Action::OverlayKey('x')));
        }
    }
    buttons.push(("New", "n", Action::OverlayKey('n')));
    buttons.push(("Filter", "/", Action::OverlayKey('/')));
    buttons.push(("Close", "Esc", Action::OverlayKey('\u{1b}')));
    draw_buttons(
        buf,
        app,
        inner.x + 1,
        inner.bottom().saturating_sub(1),
        inner.right(),
        &buttons,
    );
}

/// Tab bar above the editor: clickable tabs and a "+" button.
fn draw_tab_bar(frame: &mut Frame<'_>, app: &mut App, area: Rect) {
    let theme = app.theme.clone();
    let buf = frame.buffer_mut();
    let labels: Vec<(String, u16)> = app
        .tabs
        .iter()
        .enumerate()
        .map(|(i, tab)| {
            let running = if tab.running.is_some() { " ⏳" } else { "" };
            let label = format!(" {}:{}{running} ", i + 1, tab.name);
            let w = unicode_width::UnicodeWidthStr::width(label.as_str()) as u16;
            (label, w)
        })
        .collect();
    // Scroll so the active tab is always shown: start at the first tab from
    // which everything up to the active one fits (room for `‹`, `…`, `+`).
    let room = area.width.saturating_sub(8);
    let mut start = 0;
    while start < app.tab
        && labels[start..=app.tab]
            .iter()
            .map(|(_, w)| w + 3)
            .sum::<u16>()
            > room
    {
        start += 1;
    }
    let mut x = area.x;
    if start > 0 {
        buf.set_stringn(x, area.y, "‹ ", 2, theme.dim);
        x += 2;
    }
    for (i, (label, w)) in labels.iter().enumerate().skip(start) {
        let w = *w;
        if x + w + 6 > area.right() {
            buf.set_stringn(x, area.y, "…", 1, theme.dim);
            x += 2;
            break;
        }
        let style = if i == app.tab {
            theme.tab_active
        } else {
            theme.tab
        };
        buf.set_stringn(x, area.y, label, w as usize, style);
        app.areas.clickable.push((
            Rect::new(x, area.y, w, 1),
            crate::actions::Action::SelectTab(i),
        ));
        // A close button right after the label (clicks on it close the tab;
        // listed first so it wins over the label's hit area).
        buf.set_stringn(x + w, area.y, "× ", 2, style);
        app.areas.clickable.insert(
            0,
            (
                Rect::new(x + w, area.y, 2, 1),
                crate::actions::Action::CloseTabAt(i),
            ),
        );
        x += w + 3;
    }
    if x + 3 <= area.right() {
        buf.set_stringn(x, area.y, " + ", 3, theme.button);
        app.areas
            .clickable
            .push((Rect::new(x, area.y, 3, 1), crate::actions::Action::NewTab));
    }
}

fn draw_rename(frame: &mut Frame<'_>, app: &App, text: &str) {
    let area = centered(frame.area(), 50, 3);
    popup(frame, area);
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::raw(format!(" {text}")),
            Span::styled("▏", app.theme.key),
        ]))
        .block(
            Block::bordered()
                .border_type(BorderType::Rounded)
                .border_style(app.theme.border_focused)
                .title(" Rename tab · Save (⏎) · Cancel (Esc) "),
        ),
        area,
    );
}

/// A one-line text prompt with a hint under it.
fn draw_prompt(frame: &mut Frame<'_>, app: &App, title: &str, text: &str, hint: &str) {
    let area = centered(frame.area(), 60, 5);
    popup(frame, area);
    frame.render_widget(
        Paragraph::new(vec![
            Line::from(vec![
                Span::raw(format!(" {text}")),
                Span::styled("▏", app.theme.key),
            ]),
            Line::raw(""),
            Line::styled(hint.to_owned(), app.theme.dim),
        ])
        .block(
            Block::bordered()
                .border_type(BorderType::Rounded)
                .border_style(app.theme.border_focused)
                .title(title.to_owned())
                .title_bottom(Line::from(vec![
                    Span::styled(" OK ", app.theme.dim),
                    Span::styled("(⏎)", app.theme.key),
                    Span::styled(" · Cancel ", app.theme.dim),
                    Span::styled("(Esc) ", app.theme.key),
                ])),
        ),
        area,
    );
}

/// The catalog's actions menu: one row per action with its key.
fn draw_catalog_menu(frame: &mut Frame<'_>, app: &mut App, selected: usize) {
    let actions = app.catalog_menu_actions();
    let name = app.catalog.selection().map(|s| s.name).unwrap_or_default();
    let w = actions
        .iter()
        .map(|a| a.label().len() as u16 + 8)
        .chain([name.chars().count() as u16 + 6, 30])
        .max()
        .unwrap_or(30);
    let area = centered(frame.area(), w, actions.len() as u16 + 2);
    popup(frame, area);
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(app.theme.border_focused)
        .title(format!(" {name} "));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let theme = app.theme.clone();
    let buf = frame.buffer_mut();
    app.areas.menu_rows.clear();
    for (i, action) in actions.iter().enumerate() {
        let y = inner.y + i as u16;
        if y >= inner.bottom() {
            break;
        }
        let rect = Rect::new(inner.x, y, inner.width, 1);
        let style = if *action == crate::catalog_menu::MenuAction::Drop {
            theme.error
        } else {
            Style::default()
        };
        buf.set_stringn(inner.x + 1, y, action.label(), inner.width as usize, style);
        let key = action.key().to_string();
        buf.set_stringn(inner.right().saturating_sub(2), y, &key, 1, theme.key);
        if i == selected {
            buf.set_style(rect, theme.list_selected);
        }
        app.areas.menu_rows.push((rect, i));
    }
}

fn draw_copy_as(frame: &mut Frame<'_>, app: &mut App) {
    let (cols, rows) = app.tabs[app.tab].results().selected_block();
    let area = centered(frame.area(), 76, 5);
    popup(frame, area);
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(app.theme.border_focused)
        .title(format!(" Copy {}×{} cells as ", rows.len(), cols.len()));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let y = inner.y + inner.height / 2;
    draw_buttons(
        frame.buffer_mut(),
        app,
        inner.x + 1,
        y,
        inner.right(),
        &[
            ("TSV", "t", Action::OverlayKey('t')),
            ("CSV", "c", Action::OverlayKey('c')),
            ("Markdown", "m", Action::OverlayKey('m')),
            ("JSON", "j", Action::OverlayKey('j')),
            ("INSERT", "i", Action::OverlayKey('i')),
            ("Cancel", "Esc", Action::OverlayKey('\u{1b}')),
        ],
    );
}

/// The export dialog: the format (a row of choices; ←→ or a click) and
/// the file name, whose extension follows the format.
fn draw_export(frame: &mut Frame<'_>, app: &mut App, path: &str, format: crate::export::Format) {
    use crate::export::Format;
    let theme = app.theme.clone();
    let area = centered(frame.area(), 78, 11);
    popup(frame, area);
    let truncated = app.tabs[app.tab]
        .results()
        .summary
        .as_ref()
        .is_some_and(|s| s.truncated);
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(theme.border_focused)
        .title(" Export results ");
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let buf = frame.buffer_mut();
    let (x0, label_w) = (inner.x + 2, 9u16);
    // Format: every choice, the picked one highlighted.
    let y = inner.y + 1;
    buf.set_stringn(x0, y, "Format", label_w.into(), theme.dim);
    let mut x = x0 + label_w;
    for (i, f) in Format::ALL.iter().enumerate() {
        let text = format!(" {} ", f.label());
        let style = if *f == format {
            theme.list_selected.add_modifier(Modifier::BOLD)
        } else {
            Style::default()
        };
        let (end, _) =
            buf.set_stringn(x, y, &text, inner.right().saturating_sub(x) as usize, style);
        app.areas.menu_rows.push((Rect::new(x, y, end - x, 1), i));
        x = end + 1;
    }
    // File name.
    let y = inner.y + 3;
    buf.set_stringn(x0, y, "File", label_w.into(), theme.dim);
    let room = inner.right().saturating_sub(x0 + label_w + 1) as usize;
    let (end, _) = buf.set_stringn(x0 + label_w, y, path, room, Style::default());
    buf.set_stringn(end, y, "▏", 1, theme.key);
    // What will happen.
    let note = match (format, truncated) {
        (_, true) => "Only some rows are loaded: a plain read runs again to export them all.",
        (Format::Parquet, false) => "Parquet is written by the DuckDB plugin.",
        _ => "←→ or Tab changes the format (the extension follows); type to rename.",
    };
    buf.set_stringn(
        x0,
        inner.y + 5,
        note,
        inner.width.saturating_sub(4) as usize,
        theme.dim,
    );
    draw_buttons(
        buf,
        app,
        x0,
        inner.bottom().saturating_sub(1),
        inner.right(),
        &[
            ("Export", "⏎", Action::OverlayKey('\r')),
            ("Cancel", "Esc", Action::OverlayKey('\u{1b}')),
        ],
    );
}

/// A message to acknowledge.
fn draw_alert(frame: &mut Frame<'_>, app: &mut App, title: &str, message: &str) {
    let theme = app.theme.clone();
    let lines: Vec<&str> = message.lines().collect();
    let width = lines
        .iter()
        .map(|l| unicode_width::UnicodeWidthStr::width(*l))
        .max()
        .unwrap_or(20)
        .max(30) as u16
        + 6;
    let area = centered(frame.area(), width, lines.len() as u16 + 6);
    popup(frame, area);
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(theme.border_focused)
        .title(format!(" {title} "));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let buf = frame.buffer_mut();
    for (i, l) in lines.iter().enumerate() {
        buf.set_stringn(
            inner.x + 2,
            inner.y + 1 + i as u16,
            l,
            inner.width.saturating_sub(4) as usize,
            Style::default(),
        );
    }
    draw_buttons(
        buf,
        app,
        inner.x + 2,
        inner.bottom().saturating_sub(1),
        inner.right(),
        &[("OK", "⏎", Action::OverlayKey('\r'))],
    );
}

/// The password prompt: the connection's name, the masked input, and why
/// it is asked.
fn draw_password(
    frame: &mut Frame<'_>,
    app: &App,
    session: catalog::SessionId,
    typed: usize,
    retry: bool,
) {
    let label = app
        .sessions
        .get(session)
        .map_or("connection", |s| s.label.as_str());
    let area = centered(frame.area(), 60, 5);
    popup(frame, area);
    let why = if retry {
        "The server refused that password. Try again:"
    } else {
        "The server asks for a password:"
    };
    let text = vec![
        Line::styled(format!(" {why}"), app.theme.dim),
        Line::from(vec![
            Span::raw(format!(" {}", "•".repeat(typed))),
            Span::styled("▏", app.theme.key),
        ]),
        Line::styled(
            " Kept for this session only; save the connection to store it.",
            app.theme.dim,
        ),
    ];
    frame.render_widget(
        Paragraph::new(text).block(
            Block::bordered()
                .border_type(BorderType::Rounded)
                .border_style(app.theme.border_focused)
                .title(format!(" Password for {label} "))
                .title_bottom(Line::from(vec![
                    Span::styled(" Connect ", app.theme.dim),
                    Span::styled("(⏎)", app.theme.key),
                    Span::styled(" · Cancel ", app.theme.dim),
                    Span::styled("(Esc) ", app.theme.key),
                ])),
        ),
        area,
    );
}

/// The one scrollbar style, for panes and popups alike: a half-block thumb
/// (between a line and a full block) on a thin track.
pub(crate) fn scrollbar_widget(
    vertical: bool,
    theme: &theme::Theme,
) -> ratatui::widgets::Scrollbar<'static> {
    use ratatui::widgets::{Scrollbar, ScrollbarOrientation};
    let orientation = if vertical {
        ScrollbarOrientation::VerticalRight
    } else {
        ScrollbarOrientation::HorizontalBottom
    };
    Scrollbar::new(orientation)
        .begin_symbol(None)
        .end_symbol(None)
        .track_symbol(Some(if vertical { "│" } else { "─" }))
        .thumb_symbol(if vertical { "▐" } else { "▄" })
        .track_style(theme.border)
        .thumb_style(theme.border_focused)
}

/// A vertical scrollbar in the one column `track` when a popup's list of
/// `total` rows shows `visible` from `offset`.
pub(crate) fn list_scrollbar(
    buf: &mut ratatui::buffer::Buffer,
    track: Rect,
    (total, offset, visible): (usize, usize, usize),
    theme: &theme::Theme,
) {
    use ratatui::widgets::{ScrollbarState, StatefulWidget};
    if total <= visible || visible == 0 || track.height == 0 {
        return;
    }
    let mut state = ScrollbarState::new(total.saturating_sub(visible))
        .viewport_content_length(visible)
        .position(offset.min(total.saturating_sub(visible)));
    scrollbar_widget(true, theme).render(track, buf, &mut state);
}

/// A tall popup: most of the screen's height, `width` columns at most.
pub(crate) fn tall(screen: Rect, width: u16) -> Rect {
    centered(screen, width, screen.height.saturating_sub(4))
}

/// Draws a scrollbar on a pane border when `total > visible`, and records
/// its track for clicks.
fn scrollbar(
    frame: &mut Frame<'_>,
    app: &mut App,
    pane: Rect,
    target: ScrollTarget,
    (total, position, visible): (usize, usize, usize),
) {
    use ratatui::widgets::ScrollbarState;
    if total <= visible || visible == 0 || pane.width < 3 || pane.height < 3 {
        return;
    }
    let horizontal = target == ScrollTarget::ResultsCols;
    let bar = scrollbar_widget(!horizontal, &app.theme);
    // Positions range over [0, total - visible] so the thumb reaches the end.
    let mut state = ScrollbarState::new(total.saturating_sub(visible))
        .viewport_content_length(visible)
        .position(position.min(total.saturating_sub(visible)));
    let inner = Rect::new(
        pane.x,
        pane.y + 1,
        pane.width,
        pane.height.saturating_sub(2),
    );
    let area = if horizontal {
        Rect::new(
            pane.x + 1,
            pane.y,
            pane.width.saturating_sub(2),
            pane.height,
        )
    } else {
        inner
    };
    frame.render_stateful_widget(bar, area, &mut state);
    let track = if horizontal {
        Rect::new(area.x, pane.bottom() - 1, area.width, 1)
    } else {
        Rect::new(pane.right() - 1, area.y, 1, area.height)
    };
    app.areas.scrollbars.push((track, target, total));
}

/// `12 MB`, `1.4 GB`.
fn fmt_bytes(b: u64) -> String {
    const MB: f64 = 1024.0 * 1024.0;
    let mb = b as f64 / MB;
    if mb >= 1024.0 {
        format!("{:.1} GB", mb / 1024.0)
    } else {
        format!("{mb:.0} MB")
    }
}
