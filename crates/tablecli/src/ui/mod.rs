//! Rendering. Reads [`App`] state; never mutates anything except widget
//! scroll positions and the hit-test areas.

pub(crate) mod about;
pub(crate) mod catalog;
pub(crate) mod chart;
pub(crate) mod complete;
pub(crate) mod dashboard;
pub(crate) mod diagram;
pub(crate) mod editor;
pub(crate) mod form;
#[cfg(all(test, feature = "sqlite"))]
mod hostile_tests;
pub(crate) mod json;
pub(crate) mod json_tree;
pub(crate) mod labels;
pub(crate) mod menu_list;
pub(crate) mod modal;
pub(crate) mod mutation;
pub(crate) mod plan;
pub(crate) mod results;
pub(crate) mod rowview;
#[cfg(test)]
mod size_tests;
pub(crate) mod tabstrip;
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

/// `c` as it may be shown in a cell: a line break as `↵`, a tab as a
/// space, any other control character (C0, DEL, C1) as `�`. Text from a
/// database or a file goes through this (or through ratatui's string
/// writers, which drop control characters) before a cell holds it, since
/// the terminal would act on it: an escape sequence can set the window
/// title, change colours or clear the screen.
pub(crate) fn printable(c: char) -> char {
    match c {
        '\n' | '\r' => '↵',
        '\t' => ' ',
        c if c.is_control() => '�',
        c => c,
    }
}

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
    app.areas.tab_arrows.clear();
    app.areas.tab_bar = Rect::default();
    app.areas.result_pages = Rect::default();
    // On a terminal too short for them, the bars get no row at all.
    if !top.is_empty() {
        draw_top_bar(frame, app, top);
    }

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
    if !status.is_empty() {
        draw_status(frame, app, status);
    }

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
    // Hide the cursor when the editor is not focused.
    let cursor = if focused {
        Style::default().add_modifier(ratatui::style::Modifier::REVERSED)
    } else {
        Style::default()
    };
    let dialect = app
        .session()
        .map_or(tablecli_core::Dialect::Ansi, |s| s.adapter.info().dialect);
    // The placeholder names the statements of the connection about to be
    // used: the active one, else the only one there is (still connecting,
    // or asking for its password).
    let mut others = app.sessions.iter().filter(|s| !s.removed);
    let placeholder = match (app.session(), others.next(), others.next()) {
        (Some(s), _, _) | (None, Some(s), None) => s.adapter.info().dialect,
        _ => tablecli_core::Dialect::Ansi,
    };
    let editor = &mut app.tabs[app.tab].editor;
    editor.set_frame(block, cursor);
    editor.set_dialect(placeholder);
    frame.render_widget(editor.textarea(), area);
    let inner = Block::bordered().inner(area);
    app.tabs[app.tab]
        .editor
        .highlight(inner, frame.buffer_mut(), dialect, &app.theme.syntax);
    app.areas.editor_inner = inner;
    let t = app.tabs[app.tab].editor.textarea();
    let scroll = (
        t.lines().len(),
        t.scroll_offset().0 as usize,
        inner.height as usize,
    );
    scrollbar(frame, app, area, ScrollTarget::Editor, scroll);
}

fn draw_results(frame: &mut Frame<'_>, app: &mut App, area: Rect) {
    // A chart is drawn under the grid's title, below.
    if app.tabs[app.tab].pane().is_some() && !app.tabs[app.tab].chart_shown() {
        return draw_view(frame, app, area);
    }
    let charted = app.tabs[app.tab].chart_shown();
    let offered = app.tabs[app.tab].results().has_result_set() && app.tabs[app.tab].chart_offered();
    let theme = app.theme.clone();
    // Parts of the title, each with the order it is dropped in when the
    // pane is too narrow for all of them (highest first; see `fit_title`).
    let label = match app.tabs[app.tab].dashboard_shown() {
        Some(d) => dashboard::grid_title(d),
        None => " [3] Results ".to_owned(),
    };
    let mut parts: Vec<(u8, Vec<Span<'static>>)> = vec![(0, vec![Span::raw(label)])];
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
        let r = app.tabs[app.tab].results();
        let mut count = vec![Span::styled("· ", theme.dim)];
        if !r.filter_text().is_empty() {
            count.push(Span::styled(format!("{} of ", r.row_count()), theme.accent));
        }
        count.push(Span::styled(
            rows,
            if truncated {
                theme.accent
            } else {
                Style::default()
            },
        ));
        parts.push((TITLE_ROWS, count));
        if !r.filter_text().is_empty() {
            parts.push((
                TITLE_FILTER,
                vec![Span::styled(
                    format!("· / {} ", r.filter_text()),
                    theme.accent,
                )],
            ));
        } else if !r.server_filter.is_empty() {
            parts.push((
                TITLE_FILTER,
                vec![Span::styled(
                    format!(
                        "· {} / {} ",
                        app.tab_dialect().browser().filter_label(),
                        r.server_filter
                    ),
                    theme.accent,
                )],
            ));
        }
        let changes = r.pending().count();
        if changes > 0 {
            parts.push((
                TITLE_CHANGES,
                vec![Span::styled(
                    format!(
                        "· {changes} change{} — w to review ",
                        if changes == 1 { "" } else { "s" }
                    ),
                    theme.accent,
                )],
            ));
        }
        if let Some(elapsed) = r.elapsed {
            parts.push((
                TITLE_TIME,
                vec![Span::styled(
                    format!("· {} ", fmt_duration(elapsed)),
                    theme.dim,
                )],
            ));
        }
        if charted {
            let (which, left_out) = chart::title_extra(
                &r.chart,
                n,
                truncated || memory,
                browse.is_some_and(|b| b.has_more(n)),
                &theme,
            );
            parts.extend(which.map(|s| (TITLE_CHART_ROWS, vec![s])));
            parts.extend(left_out.map(|s| (TITLE_LEFT_OUT, vec![s])));
        }
    }
    let switch = if offered { chart::switch_room(area) } else { 0 };
    let room = usize::from(area.width.saturating_sub(2 + switch));
    let title = fit_title(parts, room);
    let block = pane(app, Line::from(title), Focus::Results);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    if app.tabs[app.tab].results().has_result_set() {
        let grid = draw_result_sets(frame, app, inner);
        let marks = app.column_marks();
        app.tabs[app.tab].results_mut().set_marks(marks);
        if offered {
            let hits = chart::draw_switch(frame.buffer_mut(), area, charted, &theme);
            app.areas.clickable.extend(hits);
        }
        if charted && let Some(view) = app.tabs[app.tab].pane() {
            view.render(grid, frame.buffer_mut(), &theme);
            let [rows, cols] = view.bars();
            use crate::view::Axis;
            if let Some(bar) = rows {
                scrollbar(frame, app, area, ScrollTarget::View(Axis::Rows), bar);
            }
            if let Some(bar) = cols {
                scrollbar(frame, app, area, ScrollTarget::View(Axis::Cols), bar);
            }
            return;
        }
        app.tabs[app.tab]
            .results_mut()
            .render(grid, frame.buffer_mut(), &theme);
        let rows = app.tabs[app.tab].results().row_scroll();
        let cols = app.tabs[app.tab].results().col_scroll();
        scrollbar(frame, app, area, ScrollTarget::ResultsRows, rows);
        scrollbar(frame, app, area, ScrollTarget::ResultsCols, cols);
        return;
    }
    // No result set yet: a hint.
    let hint = match &app.tabs[app.tab].running {
        Some(r) if r.waiting.is_some() => "Waiting for the connection…",
        Some(_) => "Running…",
        // A browsed collection whose filter matched no document: a
        // result of no documents has no fields, so no columns to show.
        None => match app.tabs[app.tab]
            .source
            .as_ref()
            .and_then(|s| s.browse.as_ref())
        {
            Some(b) if b.filter.trim().is_empty() => "No rows.",
            Some(_) => "No rows match the filter: / changes it.",
            // A statement that ran and answered with no documents (a
            // `find` nothing matches, an `aggregate` ending in `$out`):
            // it has no columns either, and the pane must not look as if
            // nothing had run.
            None if app.tabs[app.tab].results().summary.is_some() => "No rows.",
            None => "Run a query to see results here.",
        },
    };
    frame.render_widget(
        Paragraph::new(hint)
            .style(theme.dim)
            .wrap(Wrap { trim: false }),
        inner,
    );
}

/// The order parts of the results pane's title are dropped in when it is
/// too narrow for all of them, the highest first: the time a run took,
/// the count of NaN/∞ values a chart left out, which rows a chart draws
/// (the row count beside it already says the result was cut), the
/// filter, the edits waiting to be applied; the row count and the pane's
/// name last.
const TITLE_TIME: u8 = 6;
const TITLE_LEFT_OUT: u8 = 5;
const TITLE_CHART_ROWS: u8 = 4;
const TITLE_FILTER: u8 = 3;
const TITLE_CHANGES: u8 = 2;
const TITLE_ROWS: u8 = 1;

/// The parts of a title (in order, each with its rank: see
/// [`TITLE_TIME`]) that fit in `room` columns, dropping whole parts by
/// rank, so no part is ever cut inside a word.
fn fit_title(mut parts: Vec<(u8, Vec<Span<'static>>)>, room: usize) -> Vec<Span<'static>> {
    use unicode_width::UnicodeWidthStr;
    let width = |p: &[(u8, Vec<Span<'static>>)]| -> usize {
        p.iter()
            .flat_map(|(_, spans)| spans)
            .map(|s| s.content.width())
            .sum()
    };
    while width(&parts) > room {
        // At last the pane's name, rather than have the switch cut it.
        let Some(highest) = parts.iter().map(|(rank, _)| *rank).max() else {
            break;
        };
        // The last part of that rank goes first.
        if let Some(at) = parts.iter().rposition(|(rank, _)| *rank == highest) {
            parts.remove(at);
        }
    }
    parts.into_iter().flat_map(|(_, spans)| spans).collect()
}

/// A results view (`view.rs`): its title, its content, its scrollbars.
fn draw_view(frame: &mut Frame<'_>, app: &mut App, area: Rect) {
    use crate::view::Axis;
    let theme = app.theme.clone();
    let Some(view) = app.tabs[app.tab].pane() else {
        return;
    };
    let title = Line::from(view.title(&theme));
    let block = pane(app, title, Focus::Results);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    // The error page of a run: the pages above it.
    let inner = draw_result_sets(frame, app, inner);
    let Some(view) = app.tabs[app.tab].pane() else {
        return;
    };
    view.render(inner, frame.buffer_mut(), &theme);
    let [rows, cols] = view.bars();
    if let Some(bar) = rows {
        scrollbar(frame, app, area, ScrollTarget::View(Axis::Rows), bar);
    }
    if let Some(bar) = cols {
        scrollbar(frame, app, area, ScrollTarget::View(Axis::Cols), bar);
    }
}

/// When a run has several pages (result sets, the server's messages of
/// its statements, then the error that ended it), draws them as a
/// [`tabstrip::TabStrip`] on the first row of `inner` (clickable, the shown
/// one highlighted; `J`/`K` or the wheel switch) and returns the area left
/// for the page.
fn draw_result_sets(frame: &mut Frame<'_>, app: &mut App, inner: Rect) -> Rect {
    // A dashboard: its pages, and its refresh and repeat controls.
    if app.tabs[app.tab].dashboard_shown().is_some() {
        return dashboard::draw_strip(frame, app, inner);
    }
    use crate::tabs::Page;
    use tabstrip::{StripHit, TabLabel, TabStrip};
    let tab = &app.tabs[app.tab];
    let pages = tab.pages();
    if pages.len() < 2 || inner.height < 3 {
        return inner;
    }
    let theme = app.theme.clone();
    let (sets, _) = tab.result_sets();
    let page = tab.page();
    let mut labels = Vec::with_capacity(pages.len());
    for (i, p) in pages.iter().enumerate() {
        labels.push(match *p {
            Page::Set(k) => TabLabel::new(page_label(&sets[k])),
            Page::Note(k) => {
                let note = &tab.notes()[k];
                TabLabel::new(format!(
                    " #{} · {} ",
                    note.statement + 1,
                    crate::messages::count(note.count)
                ))
            }
            // Drawn by `dashboard::draw_strip` above.
            Page::Dash(_) => TabLabel::new(" "),
            Page::Error => {
                let statement = tab.error_page().unwrap_or_default();
                // In the error colour: as the background when shown (the
                // active tab's text stays readable on it), else as the text.
                let style = match (theme.error.fg, page == i) {
                    (Some(c), true) => theme.tab_active.bg(c),
                    (Some(c), false) => theme.tab.fg(c),
                    (None, true) => theme.tab_active,
                    (None, false) => theme.tab,
                };
                TabLabel::new(format!(" #{} failed ", statement + 1)).styled(style)
            }
        });
    }
    let row = Rect::new(inner.x, inner.y, inner.width, 1);
    app.areas.result_pages = row;
    let strip = TabStrip {
        labels: &labels,
        active: page,
        close: false,
        add: false,
    };
    let buf = frame.buffer_mut();
    let hits = strip.render(row, buf, &theme);
    let mut end = row.x;
    for (rect, hit) in hits {
        end = end.max(rect.right() + 1);
        if let StripHit::Select(i) | StripHit::Reveal(i) = hit {
            app.areas.clickable.push((rect, Action::ShowResult(i)));
        }
    }
    if end < row.right() {
        buf.set_stringn(end, row.y, "J/K", usize::from(row.right() - end), theme.dim);
    }
    Rect::new(inner.x, inner.y + 1, inner.width, inner.height - 1)
}

/// A result set's page label: its statement and how many rows.
fn page_label(r: &crate::ui::results::Results) -> String {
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
}

/// Columns the top bar keeps for the connection on its right before its
/// buttons drop their keys.
const TOP_BAR_CONNECTION: u16 = 24;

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
    let key_of = |action, key| {
        if action == crate::actions::Action::Run {
            crate::actions::run_key()
        } else {
            key
        }
    };
    // Every button with its key when that leaves room for the connection;
    // else without keys (the `?` menu has them), so all stay visible.
    let full: u16 = crate::actions::TOP_BAR
        .iter()
        .map(|&(a, l, k)| button_width(l, key_of(a, k)) + 1)
        .sum();
    let compact = x + full + TOP_BAR_CONNECTION > area.right();
    for &(action, label, key) in crate::actions::TOP_BAR {
        let key = key_of(action, key);
        let width = if compact {
            unicode_width::UnicodeWidthStr::width(label) as u16 + 2
        } else {
            button_width(label, key)
        };
        if x + width > area.right() {
            break;
        }
        if compact {
            buf.set_style(Rect::new(x, area.y, width, 1), theme.button);
            buf.set_stringn(x + 1, area.y, label, width as usize, theme.button);
        } else {
            draw_button(buf, &theme, x, area.y, label, key);
        }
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
        format!("{ZOOMED} · {conn}")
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
        // The zoom label leaves the zoom (listed first, so it wins over the
        // connection's hit area around it).
        if let Some(at) = text.find(ZOOMED) {
            let dx = unicode_width::UnicodeWidthStr::width(&text[..at]) as u16;
            let zw = unicode_width::UnicodeWidthStr::width(ZOOMED) as u16;
            if dx + zw <= w {
                app.areas.clickable.insert(
                    0,
                    (
                        Rect::new(start + dx, area.y, zw, 1),
                        crate::actions::Action::ToggleZoom,
                    ),
                );
            }
        }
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
    if let Some(r) = &app.tabs[app.tab].running
        && let Some(what) = &r.waiting
    {
        left.push(Span::styled(
            format!(
                "⏳ waiting for {what} {} — Esc gives up",
                fmt_duration(r.started.elapsed())
            ),
            theme.accent,
        ));
    } else if let Some(r) = &app.tabs[app.tab].running {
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

    let row_hints = dashboard::row_hints(app);
    // The user's own key for a hint's action (`start_typing = "j"` shows
    // `Type (j)`), in place of the built-in one.
    let own_keys: Vec<Option<String>> = crate::actions::hints(app.scope())
        .map(|i| app.keymap.user_key(i.action).map(str::to_owned))
        .collect();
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
                ("⇧Tab", "Prev pane", None),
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
                ("⇧Tab", "Prev pane", None),
            ]
        } else {
            let mut hints: Vec<_> = crate::actions::hints(app.scope())
                .zip(&own_keys)
                .map(|(i, own)| {
                    let (label, key) = crate::actions::hint_text(i);
                    (own.as_deref().unwrap_or(key), label, Some(i.action))
                })
                .collect();
            // A dashboard row's actions, first.
            for (i, (key, label, action)) in row_hints.iter().enumerate() {
                hints.insert(i, (key.as_str(), label.as_str(), Some(*action)));
            }
            // A table (or a database…) that can be drawn: its diagram.
            if app.scope() == crate::actions::Scope::Catalog && app.selection_draws() {
                hints.insert(0, ("a", "Diagram", Some(crate::actions::Action::Diagram)));
            }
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
    // The status message keeps up to ~55% of the bar, an error ~80% (it
    // is what must be read: on 80 columns a server's error was cut after
    // a few words); hints that don't fit in the rest are dropped from the
    // pane's end, keeping the last two (Keys, Quit) so help stays one key
    // away, or the last one.
    let share =
        if app.tabs[app.tab].running.is_none() && matches!(app.status, Some(Outcome::Error(_))) {
            80
        } else {
            55
        };
    let status_w = u16::try_from(Line::from(left.clone()).width())
        .unwrap_or(u16::MAX)
        .min(u16::try_from(u32::from(area.width) * share / 100).unwrap_or(u16::MAX));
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

/// Writes `text` at (`x`, `y`) when that cell is inside `area`, cut at
/// `max` columns and at `area`'s right edge; returns where it ended
/// (`(x, y)` when nothing was written). Popups write their rows with it:
/// on a screen too short for a popup, the rows that don't fit aren't
/// drawn, where a write below the buffer would panic.
pub(crate) fn put_in(
    buf: &mut Buffer,
    area: Rect,
    x: u16,
    y: u16,
    text: impl AsRef<str>,
    max: usize,
    style: Style,
) -> (u16, u16) {
    let area = area.intersection(buf.area);
    if y < area.top() || y >= area.bottom() || x < area.left() || x >= area.right() {
        return (x, y);
    }
    let room = usize::from(area.right() - x).min(max);
    buf.set_stringn(x, y, text, room, style)
}

/// A popup's scrollbar track: `height` rows from `y` in the right border
/// of `area`, cut to `area`.
fn right_track(area: Rect, y: u16, height: u16) -> Rect {
    Rect::new(area.right().saturating_sub(1), y, 1, height).intersection(area)
}

/// `n` as a popup dimension, `extra` added (saturating: a list of 70,000
/// items asks for the whole screen, not a wrapped size).
fn rows_u16(n: usize, extra: u16) -> u16 {
    u16::try_from(n).unwrap_or(u16::MAX).saturating_add(extra)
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
        Overlay::RowActions { selected } => dashboard::draw_row_actions(frame, app, *selected),
        Overlay::Maintenance {
            on,
            entries,
            selected,
            why,
            ..
        } => dashboard::draw_maintenance(frame, app, on, entries, why.as_deref(), *selected),
        Overlay::Mutation(m) => mutation::draw(frame, app, m),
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
        Overlay::DiagramFind { query, selected } => {
            diagram::draw_find(frame, app, query, *selected);
        }
        Overlay::TabList { query, selected } => draw_tab_list(frame, app, query, *selected),
        Overlay::ChartPick { pick, selected } => chart::draw_pick(frame, app, *pick, *selected),
        Overlay::DiagramChoose { choose, selected } => {
            diagram::draw_choose(frame, app, *choose, *selected);
        }
        Overlay::Themes { selected, .. } => draw_themes(frame, app, *selected),
        Overlay::References { items, selected } => draw_references(frame, app, items, *selected),
        Overlay::Columns { selected } => draw_columns(frame, app, *selected),
    }
}

/// The column picker: a checkbox per column.
fn draw_columns(frame: &mut Frame<'_>, app: &mut App, selected: usize) {
    use modal::{Modal, Size, hint};
    let theme = app.theme.clone();
    let cols = app.tabs[app.tab].results().column_visibility();
    let width = cols
        .iter()
        .map(|(n, _)| unicode_width::UnicodeWidthStr::width(n.as_str()))
        .max()
        .unwrap_or(10)
        .max(50)
        .min(usize::from(u16::MAX)) as u16
        + 8;
    let (_, inner) = Modal::new("Columns", Size::Fit(width, rows_u16(cols.len(), 4).min(30)))
        .hints(vec![
            hint("Space", "show/hide"),
            hint("a", "all"),
            hint("K", "up"),
            hint("J", "down"),
            hint("R", "reset order"),
            hint("⏎", "done").primary(),
        ])
        .draw(frame, app);
    let rows = usize::from(inner.height);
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
    frame.render_widget(Paragraph::new(lines), inner);
    list_scrollbar(
        frame.buffer_mut(),
        Rect::new(inner.right(), inner.y, 1, inner.height),
        (cols.len(), offset, rows),
        &theme,
    );
}

/// Tables whose rows reference the selected row.
fn draw_references(
    frame: &mut Frame<'_>,
    app: &mut App,
    items: &[crate::references::Reference],
    selected: usize,
) {
    use modal::{Modal, Size, hint};
    let theme = app.theme.clone();
    let width = items
        .iter()
        .map(|i| unicode_width::UnicodeWidthStr::width(i.label.as_str()))
        .max()
        .unwrap_or(20)
        .max(36)
        .min(usize::from(u16::MAX) - 4) as u16
        + 4;
    let (_, inner) = Modal::new(
        "Rows referencing this row",
        Size::Fit(width, rows_u16(items.len(), 4)),
    )
    .hints(vec![hint("⏎", "open").primary(), hint("Esc", "close")])
    .draw(frame, app);
    let rows = usize::from(inner.height);
    let offset = selected.saturating_sub(rows.saturating_sub(1));
    let lines: Vec<Line<'_>> = items
        .iter()
        .enumerate()
        .skip(offset)
        .take(rows)
        .map(|(i, r)| {
            let line = Line::raw(format!(" {}", r.label));
            if i == selected {
                line.style(theme.list_selected)
            } else {
                line
            }
        })
        .collect();
    frame.render_widget(Paragraph::new(lines), inner);
    list_scrollbar(
        frame.buffer_mut(),
        Rect::new(inner.right(), inner.y, 1, inner.height),
        (items.len(), offset, rows),
        &theme,
    );
}

/// The theme picker; the app behind already shows the highlighted theme.
fn draw_themes(frame: &mut Frame<'_>, app: &mut App, selected: usize) {
    use modal::{Modal, Size, hint};
    let theme = app.theme.clone();
    let names = crate::themes::names();
    let (_, inner) = Modal::new("Theme", Size::Fit(44, rows_u16(names.len(), 4)))
        .hints(vec![
            hint("↑↓", "preview"),
            hint("⏎", "keep").primary(),
            hint("Esc", "back"),
        ])
        .draw(frame, app);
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
    frame.render_widget(Paragraph::new(lines), inner);
}

/// Catalog search: name, kind, where it is.
fn draw_catalog_search(
    frame: &mut Frame<'_>,
    app: &mut App,
    query: &str,
    selected: usize,
    hits: &[crate::ui::catalog::Found],
) {
    use modal::{Modal, Size, hint};
    let theme = app.theme.clone();
    let theme = &theme;
    let (area, inner) = Modal::new("Find in the catalog", Size::Fit(90, 24))
        .hints(vec![
            hint("↑↓", "select"),
            hint("⏎", "go to").primary(),
            hint("Esc", "close"),
        ])
        .draw(frame, app);
    let selected = selected.min(hits.len().saturating_sub(1));
    let body_rows = inner.height.saturating_sub(2) as usize;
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
    frame.render_widget(Paragraph::new(lines), inner);
    list_scrollbar(
        frame.buffer_mut(),
        right_track(area, inner.y + 2, rows_u16(body_rows, 0)),
        (hits.len(), offset, body_rows),
        theme,
    );
}

/// The saved queries: name, connection, the SQL on one line.
fn draw_saved(
    frame: &mut Frame<'_>,
    app: &mut App,
    filter: &str,
    selected: usize,
    items: &[tablecli_store::SavedQuery],
) {
    use modal::{Modal, Size, hint};
    let theme = app.theme.clone();
    let theme = &theme;
    let (area, inner) = Modal::new("Saved queries", Size::Tall(110))
        .hints(vec![
            hint("↑↓", "select"),
            hint("⏎", "open in a new tab").primary(),
            hint("^D", "delete").danger(),
            hint("Esc", "close"),
        ])
        .draw(frame, app);
    let selected = selected.min(items.len().saturating_sub(1));
    let body_rows = inner.height.saturating_sub(2) as usize;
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
    frame.render_widget(Paragraph::new(lines), inner);
    list_scrollbar(
        frame.buffer_mut(),
        right_track(area, inner.y + 2, rows_u16(body_rows, 0)),
        (items.len(), offset, body_rows),
        theme,
    );
}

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
    app: &mut App,
    title: &str,
    input: &str,
    hints: Vec<modal::Hint>,
) -> (Rect, Rect) {
    let (area, inner) = modal::Modal::new(title, modal::Size::Tall(96))
        .hints(hints)
        .draw(frame, app);
    let theme = app.theme.clone();
    let [input_row, rule, list] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(1),
    ])
    .areas(inner);
    let buf = frame.buffer_mut();
    put_in(
        buf,
        input_row,
        input_row.x + 1,
        input_row.y,
        "›",
        1,
        theme.key,
    );
    put_in(
        buf,
        input_row,
        input_row.x + 3,
        input_row.y,
        format!("{input}▏"),
        input_row.width.saturating_sub(4) as usize,
        Style::default(),
    );
    put_in(
        buf,
        rule,
        rule.x,
        rule.y,
        "─".repeat(rule.width as usize),
        rule.width as usize,
        theme.border,
    );
    (list, area)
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
    let (list, area) = tall_popup(
        frame,
        app,
        "Keybindings",
        filter,
        vec![
            modal::hint("⏎", "run").primary(),
            modal::hint("Esc", "close"),
        ],
    );
    // Who made it, on the right of the bottom border.
    let credit = format!(
        " {} · by {} ",
        crate::ui::about::version_line(),
        crate::ui::about::AUTHOR
    );
    let cw = unicode_width::UnicodeWidthStr::width(credit.as_str()) as u16;
    if area.width > cw + 30 {
        let dim = app.theme.dim;
        put_in(
            frame.buffer_mut(),
            area,
            area.right() - cw - 2,
            area.bottom().saturating_sub(1),
            &credit,
            cw.into(),
            dim,
        );
    }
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
        "Commands",
        text,
        vec![
            modal::hint("⏎", "run").primary(),
            modal::hint("Tab", "complete").info(),
            modal::hint("Esc", "close"),
        ],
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
    use modal::{Modal, Size, hint};
    let theme = app.theme.clone();
    let tree = tree.filter(|t| !t.show_text);
    let hints = if tree.is_some() {
        vec![
            hint("y", "copy value").primary(),
            hint("p", "copy path"),
            hint("←→", "fold"),
            hint("t", "as text"),
            hint("Esc", "close"),
        ]
    } else {
        vec![hint("c", "copy").primary(), hint("Esc", "close")]
    };
    let (area, inner) = Modal::new(title, Size::Tall(110))
        .hints(hints)
        .draw(frame, app);
    if let Some(tree) = tree {
        let [body, footer] =
            Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(inner);
        tree.render(body, frame.buffer_mut(), &theme);
        app.areas.json_tree = Some(body);
        let path = tree.selected_path();
        put_in(
            frame.buffer_mut(),
            footer,
            footer.x + 1,
            footer.y,
            format!("{path} · +/- unfold/fold all"),
            footer.width.saturating_sub(2) as usize,
            theme.dim,
        );
        return;
    }
    let body = Rect::new(
        inner.x,
        inner.y,
        inner.width.saturating_sub(1),
        inner.height,
    );
    let (paragraph, total) = if kind == crate::app::CellKind::Plan {
        // Laid out here, each step going on under its own text, and only
        // the rows in view built: a plan can have thousands of steps.
        let width = usize::from(body.width);
        let total = plan::rows(text, width);
        let last = total.saturating_sub(usize::from(body.height));
        *scroll = (*scroll).min(u16::try_from(last).unwrap_or(u16::MAX));
        let rows = plan::window(text, width, usize::from(*scroll), usize::from(body.height));
        (Paragraph::new(rows), total)
    } else {
        let paragraph = match kind {
            crate::app::CellKind::Json => Paragraph::new(json::highlight(text, &theme)),
            crate::app::CellKind::Sql(dialect) => {
                Paragraph::new(editor::sql_text(text, dialect, &theme.syntax))
            }
            crate::app::CellKind::Text | crate::app::CellKind::Plan => Paragraph::new(text),
        }
        .wrap(Wrap { trim: false });
        // Never scroll past the end.
        let total = paragraph.line_count(body.width);
        let last = total.saturating_sub(usize::from(body.height));
        *scroll = (*scroll).min(u16::try_from(last).unwrap_or(u16::MAX));
        (paragraph.scroll((*scroll, 0)), total)
    };
    frame.render_widget(paragraph, body);
    list_scrollbar(
        frame.buffer_mut(),
        right_track(area, inner.y, inner.height),
        (total, usize::from(*scroll), usize::from(body.height)),
        &theme,
    );
}

fn draw_confirm(frame: &mut Frame<'_>, app: &mut App, message: &str, action: &mut ConfirmAction) {
    use modal::{Modal, Size, hint};
    let yes = match action {
        ConfirmAction::Quit => "quit",
        ConfirmAction::CloseTab(_) => "close",
        ConfirmAction::DeleteSession(_) => "delete",
        ConfirmAction::ForgetRecent(_) => "remove",
        ConfirmAction::TrustProject { .. } => "trust",
        ConfirmAction::RunSql { verb, .. } => verb,
        ConfirmAction::ApplyEdits { .. } => "apply",
        ConfirmAction::Import(_) => "import",
        ConfirmAction::DeleteSavedQuery(_) => "delete",
        ConfirmAction::DiscardEditsAndRun { .. } => "run",
        ConfirmAction::RunProtected { .. } => "run",
        ConfirmAction::DashboardRow { .. } => "run",
        ConfirmAction::Maintenance { .. } => "run",
    };
    let destructive = matches!(
        yes.to_ascii_lowercase().as_str(),
        "delete" | "remove" | "drop" | "vacuum"
    );
    let yes_hint = hint("y", yes.to_ascii_lowercase());
    let yes_hint = if destructive {
        yes_hint.danger()
    } else {
        yes_hint.primary()
    };
    let lines: Vec<Line<'_>> = message.lines().map(Line::raw).collect();
    let width = rows_u16(lines.iter().map(Line::width).max().unwrap_or(20), 0)
        .max(40)
        .saturating_add(6);
    let height = rows_u16(lines.len(), 4);
    // The trust dialog's review is wrapped to the screen and scrolls, so
    // all of it can be read on any terminal before `y`.
    let scroll = match action {
        ConfirmAction::TrustProject { scroll, .. } => Some(scroll),
        _ => None,
    };
    let mut hints = vec![yes_hint, hint("Esc", "cancel")];
    if scroll.is_some() {
        hints.insert(1, hint("↑↓", "scroll"));
    }
    let (area, inner) = Modal::new("Confirm", Size::Fit(width, height))
        .danger()
        .hints(hints)
        .draw(frame, app);
    let body = Rect::new(
        inner.x + 1,
        inner.y + 1,
        inner.width.saturating_sub(2),
        inner.height.saturating_sub(1),
    )
    .intersection(inner);
    let Some(scroll) = scroll else {
        frame.render_widget(Paragraph::new(lines), body);
        return;
    };
    let paragraph = Paragraph::new(lines).wrap(Wrap { trim: false });
    let total = rows_u16(paragraph.line_count(body.width), 0);
    *scroll = (*scroll).min(total.saturating_sub(body.height));
    frame.render_widget(paragraph.scroll((*scroll, 0)), body);
    let theme = app.theme.clone();
    list_scrollbar(
        frame.buffer_mut(),
        right_track(area, body.y, body.height),
        (
            usize::from(total),
            usize::from(*scroll),
            usize::from(body.height),
        ),
        &theme,
    );
}

fn draw_history(
    frame: &mut Frame<'_>,
    app: &mut App,
    filter: &str,
    selected: usize,
    matches: &[tablecli_store::HistoryEntry],
) {
    use modal::{Modal, Size, hint};
    let theme = app.theme.clone();
    let theme = &theme;
    let (area, inner) = Modal::new("History", Size::Tall(110))
        .hints(vec![
            hint("↑↓", "select"),
            hint("⏎", "insert").primary(),
            hint("^P", "pin"),
            hint("Esc", "close"),
        ])
        .draw(frame, app);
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
    frame.render_widget(Paragraph::new(lines), inner);
    // On the border beside the list.
    list_scrollbar(
        frame.buffer_mut(),
        right_track(area, area.y + 3, rows_u16(body_rows, 0)),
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
        rows_u16(rows.len(), 14)
            .max(22)
            .min(screen.height.saturating_sub(4)),
    );
    let recent = rows
        .get(selected)
        .is_some_and(|r| matches!(r.item, crate::connections::ConnItem::Recent(_)));
    let saved = rows
        .get(selected)
        .is_some_and(|r| matches!(r.item, crate::connections::ConnItem::Saved(_)));
    let connected = rows.get(selected).is_some_and(|r| r.connected);
    let mut hints = Vec::new();
    if !rows.is_empty() {
        // Editing a recent entry saves it as a connection; removing one
        // takes it off the list (the file or database is never touched).
        hints.push(modal::hint("⏎", "connect").primary());
        hints.push(modal::hint("e", "edit"));
        hints.push(modal::hint("d", if recent { "remove" } else { "delete" }).danger());
        if saved {
            hints.push(modal::hint("y", "duplicate"));
        }
        if connected {
            hints.push(modal::hint("x", "disconnect"));
        }
    }
    hints.push(modal::hint("n", "new"));
    hints.push(modal::hint("/", "filter"));
    hints.push(modal::hint("Esc", "close"));
    let (area, inner) = modal::Modal::new("Connections", modal::Size::Fit(area.width, area.height))
        .hints(hints)
        .draw(frame, app);
    let buf = frame.buffer_mut();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let w = inner.width as usize;
    let mut y = inner.y;

    // Filter line, or a hint when not filtering.
    match filter {
        Some(f) => {
            put_in(
                buf,
                inner,
                inner.x + 1,
                y,
                format!("filter: {f}▏"),
                w,
                theme.key,
            );
        }
        None => {
            put_in(
                buf,
                inner,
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
        put_in(buf, inner, inner.x + 1, y, msg, w, theme.dim);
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
                Some(f) if row.untrusted => (
                    format!("0{f}"),
                    format!("Saved › {f} (not trusted: choose one to review it)"),
                ),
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
    let height = usize::from(inner.bottom().saturating_sub(list_top));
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
                put_in(buf, inner, inner.x + 1, y, title, w, theme.header);
                continue;
            }
            ConnLine::Row(i) => *i,
        };
        let row = &rows[i];
        let rect = Rect::new(inner.x, y, inner.width.saturating_sub(1), 1);
        if row.untrusted {
            put_in(buf, inner, inner.x + 1, y, "! ", 2, theme.error);
        } else {
            let dot = if row.connected { "● " } else { "  " };
            put_in(buf, inner, inner.x + 1, y, dot, 2, theme.success);
        }
        put_in(
            buf,
            inner,
            inner.x + 3,
            y,
            format!("{:<24.24}", row.label),
            24,
            Style::default(),
        );
        put_in(
            buf,
            inner,
            inner.x + 28,
            y,
            format!("{:<9}", row.adapter),
            9,
            theme.dim,
        );
        let when = row
            .opened_at
            .map(|t| ago(now.saturating_sub(t)))
            .unwrap_or_default();
        let when_w = 10usize;
        let detail_w = w.saturating_sub(28 + 10 + when_w + 3);
        put_in(
            buf,
            inner,
            inner.x + 38,
            y,
            &row.detail,
            detail_w,
            theme.dim,
        );
        put_in(
            buf,
            inner,
            inner.right().saturating_sub(when_w as u16 + 2),
            y,
            format!("{when:>when_w$}"),
            when_w,
            theme.dim,
        );
        if i == selected {
            // After the text, so the dim columns take the highlight colours.
            buf.set_style(rect, theme.list_selected);
            put_in(buf, inner, inner.x, y, "▸", 1, theme.list_selected);
        }
        app.areas.menu_rows.push((rect, i));
    }
    list_scrollbar(
        buf,
        right_track(area, list_top, rows_u16(height, 0)),
        (lines.len(), offset, height),
        &theme,
    );
}

/// `'` / `:tabs`: every tab, filtered as you type; Enter goes to one.
fn draw_tab_list(frame: &mut Frame<'_>, app: &mut App, query: &str, selected: usize) {
    use modal::{Modal, Size, hint};
    let hits = app.tab_list(query);
    let theme = app.theme.clone();
    let (area, inner) = Modal::new("Tabs", Size::Fit(70, 24))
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
            Paragraph::new(Line::styled(" No tab matches.", theme.dim)),
            Rect::new(inner.x, inner.y + 2, inner.width, 1).intersection(inner),
        );
    }
    for (n, (i, label)) in hits.iter().enumerate().skip(offset).take(body_rows) {
        let y = inner.y + 2 + (n - offset) as u16;
        let rect = Rect::new(inner.x, y, inner.width.saturating_sub(1), 1);
        let current = if *i == app.tab { "  (current)" } else { "" };
        let running = if app.tabs[*i].running.is_some() {
            " ⏳"
        } else {
            ""
        };
        let st = if n == selected {
            theme.list_selected
        } else {
            Style::default()
        };
        let line = Line::from(vec![
            Span::raw(format!(" {label}{running}")),
            Span::styled(current, theme.dim),
        ]);
        frame.render_widget(Paragraph::new(line).style(st), rect);
        app.areas.menu_rows.push((rect, n));
    }
    list_scrollbar(
        frame.buffer_mut(),
        right_track(area, inner.y + 2, rows_u16(body_rows, 0)),
        (hits.len(), offset, body_rows),
        &theme,
    );
}

/// The top bar's zoom label; a click on it leaves the zoom.
const ZOOMED: &str = "zoomed (Esc)";

/// Tab bar above the editor: clickable tabs and a "+" button (a
/// [`tabstrip::TabStrip`]).
fn draw_tab_bar(frame: &mut Frame<'_>, app: &mut App, area: Rect) {
    use tabstrip::{StripHit, TabLabel, TabStrip};
    let labels: Vec<TabLabel> = app
        .tabs
        .iter()
        .enumerate()
        .map(|(i, tab)| {
            let running = if tab.running.is_some() { " ⏳" } else { "" };
            TabLabel::new(format!(" {}:{}{running} ", i + 1, tab.name))
        })
        .collect();
    app.areas.tab_bar = area;
    let strip = TabStrip {
        labels: &labels,
        active: app.tab,
        close: true,
        add: true,
    };
    let hits = strip.render(area, frame.buffer_mut(), &app.theme);
    for (rect, hit) in hits {
        match hit {
            StripHit::Select(i) => app.areas.clickable.push((rect, Action::SelectTab(i))),
            // First, so it wins over the label's area.
            StripHit::Close(i) => app.areas.clickable.insert(0, (rect, Action::CloseTabAt(i))),
            StripHit::Add => app.areas.clickable.push((rect, Action::NewTab)),
            StripHit::Reveal(i) => app.areas.tab_arrows.push((rect, i)),
        }
    }
}

fn draw_rename(frame: &mut Frame<'_>, app: &mut App, text: &str) {
    use modal::{Modal, Size, hint};
    let key = app.theme.key;
    let (_, inner) = Modal::new("Rename tab", Size::Fit(56, 5))
        .hints(vec![hint("⏎", "save").primary(), hint("Esc", "cancel")])
        .draw(frame, app);
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::raw(format!(" {text}")),
            Span::styled("▏", key),
        ])),
        Rect::new(inner.x, inner.y + 1, inner.width, 1).intersection(inner),
    );
}

/// A one-line text prompt with a hint under it.
fn draw_prompt(frame: &mut Frame<'_>, app: &mut App, title: &str, text: &str, help: &str) {
    use modal::{Modal, Size, hint};
    let theme = app.theme.clone();
    let (_, inner) = Modal::new(title.trim(), Size::Fit(72, 7))
        .hints(vec![hint("⏎", "OK").primary(), hint("Esc", "cancel")])
        .draw(frame, app);
    frame.render_widget(
        Paragraph::new(vec![
            Line::raw(""),
            Line::from(vec![
                Span::raw(format!(" {text}")),
                Span::styled("▏", theme.key),
            ]),
            Line::raw(""),
            Line::styled(help.to_owned(), theme.dim),
        ])
        .wrap(Wrap { trim: false }),
        inner,
    );
}

/// The catalog's actions menu: one row per action with its key.
fn draw_catalog_menu(frame: &mut Frame<'_>, app: &mut App, selected: usize) {
    use modal::{Modal, Size, hint};
    let actions = app.catalog_menu_actions();
    let name = app.catalog.selection().map(|s| s.name).unwrap_or_default();
    let w = actions
        .iter()
        .map(|a| rows_u16(a.label().len(), 8))
        .chain([rows_u16(name.chars().count(), 6), 34])
        .max()
        .unwrap_or(34);
    let (_, inner) = Modal::new(name, Size::Fit(w, rows_u16(actions.len(), 2)))
        .hints(vec![hint("⏎", "run").primary(), hint("Esc", "close")])
        .draw(frame, app);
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
        put_in(
            buf,
            inner,
            inner.x + 1,
            y,
            action.label(),
            usize::MAX,
            style,
        );
        let key = action.key().to_string();
        put_in(
            buf,
            inner,
            inner.right().saturating_sub(2),
            y,
            &key,
            1,
            theme.key,
        );
        if i == selected {
            buf.set_style(rect, theme.list_selected);
        }
        app.areas.menu_rows.push((rect, i));
    }
}

fn draw_copy_as(frame: &mut Frame<'_>, app: &mut App) {
    use modal::{Modal, Size, hint};
    let (cols, rows) = app.tabs[app.tab].results().selected_block();
    let mut choices = vec![
        ('t', "TSV", "tab-separated, pastes into spreadsheets"),
        ('c', "CSV", "comma-separated, with a header"),
        ('m', "Markdown", "a table for docs and chats"),
        ('j', "JSON", "an array of objects"),
    ];
    // Rows written as statements of the connection's dialect (not
    // MongoDB's yet).
    if app.tab_dialect().browser().edits_rows() {
        choices.push(('i', "INSERT", "statements that recreate the rows"));
    }
    let (_, inner) = Modal::new(
        format!("Copy {}×{} cells as", rows.len(), cols.len()),
        Size::Fit(62, rows_u16(choices.len(), 4)),
    )
    .hints(vec![hint("Esc", "cancel")])
    .draw(frame, app);
    let theme = app.theme.clone();
    let buf = frame.buffer_mut();
    for (i, (key, name, what)) in choices.iter().enumerate() {
        let y = inner.y + 1 + i as u16;
        if y >= inner.bottom() {
            break;
        }
        put_in(buf, inner, inner.x + 2, y, key.to_string(), 1, theme.key);
        let (x, _) = put_in(buf, inner, inner.x + 5, y, name, 10, Style::default());
        put_in(
            buf,
            inner,
            x.max(inner.x + 16),
            y,
            what,
            inner.width.saturating_sub(18) as usize,
            theme.dim,
        );
        app.areas.clickable.push((
            Rect::new(inner.x, y, inner.width, 1),
            Action::OverlayKey(*key),
        ));
    }
}

/// The export dialog: the format (a row of choices; ←→ or a click) and
/// the file name, whose extension follows the format.
fn draw_export(frame: &mut Frame<'_>, app: &mut App, path: &str, format: crate::export::Format) {
    use crate::export::Format;
    let theme = app.theme.clone();
    let (_, inner) = modal::Modal::new("Export results", modal::Size::Fit(78, 10))
        .hints(vec![
            modal::hint("⏎", "export").primary(),
            modal::hint("←→", "format"),
            modal::hint("Esc", "cancel"),
        ])
        .draw(frame, app);
    let truncated = app.tabs[app.tab]
        .results()
        .summary
        .as_ref()
        .is_some_and(|s| s.truncated);
    let buf = frame.buffer_mut();
    let (x0, label_w) = (inner.x + 2, 9u16);
    // Format: every choice, the picked one highlighted.
    let y = inner.y + 1;
    put_in(buf, inner, x0, y, "Format", label_w.into(), theme.dim);
    let mut x = x0 + label_w;
    for (i, f) in Format::ALL.iter().enumerate() {
        let text = format!(" {} ", f.label());
        let style = if *f == format {
            theme.list_selected.add_modifier(Modifier::BOLD)
        } else {
            Style::default()
        };
        let (end, _) = put_in(buf, inner, x, y, &text, usize::MAX, style);
        if end > x {
            app.areas.menu_rows.push((Rect::new(x, y, end - x, 1), i));
        }
        x = end.saturating_add(1);
    }
    // File name.
    let y = inner.y + 3;
    put_in(buf, inner, x0, y, "File", label_w.into(), theme.dim);
    let room = inner.right().saturating_sub(x0 + label_w + 1) as usize;
    let (end, _) = put_in(buf, inner, x0 + label_w, y, path, room, Style::default());
    put_in(buf, inner, end, y, "▏", 1, theme.key);
    // What will happen.
    let note = match (format, truncated) {
        (_, true) => "Only some rows are loaded: a plain read runs again to export them all.",
        (Format::Parquet, false) => "Parquet is written by the DuckDB plugin.",
        _ => "←→ or Tab changes the format (the extension follows); type to rename.",
    };
    put_in(
        buf,
        inner,
        x0,
        inner.y + 5,
        note,
        inner.width.saturating_sub(4) as usize,
        theme.dim,
    );
}

/// A message to acknowledge.
fn draw_alert(frame: &mut Frame<'_>, app: &mut App, title: &str, message: &str) {
    let lines: Vec<&str> = message.lines().collect();
    let width = lines
        .iter()
        .map(|l| unicode_width::UnicodeWidthStr::width(*l))
        .max()
        .unwrap_or(20)
        .max(30);
    let width = rows_u16(width, 6);
    let (_, inner) = modal::Modal::new(title, modal::Size::Fit(width, rows_u16(lines.len(), 4)))
        .hints(vec![modal::hint("⏎", "OK").primary()])
        .draw(frame, app);
    let buf = frame.buffer_mut();
    for (i, l) in lines.iter().enumerate().take(usize::from(inner.height)) {
        put_in(
            buf,
            inner,
            inner.x + 2,
            inner.y + 1 + i as u16,
            l,
            inner.width.saturating_sub(4) as usize,
            Style::default(),
        );
    }
}

/// The password prompt: the connection's name, the masked input, and why
/// it is asked.
fn draw_password(
    frame: &mut Frame<'_>,
    app: &mut App,
    session: catalog::SessionId,
    typed: usize,
    retry: bool,
) {
    use modal::{Modal, Size, hint};
    let label = app
        .sessions
        .get(session)
        .map_or("connection", |s| s.label.as_str())
        .to_owned();
    let theme = app.theme.clone();
    let (_, inner) = Modal::new(format!("Password for {label}"), Size::Fit(66, 7))
        .hints(vec![hint("⏎", "connect").primary(), hint("Esc", "cancel")])
        .draw(frame, app);
    let why = if retry {
        "The server refused that password. Try again:"
    } else {
        "The server asks for a password:"
    };
    let text = vec![
        Line::styled(format!(" {why}"), theme.dim),
        Line::from(vec![
            Span::raw(format!(" {}", "•".repeat(typed))),
            Span::styled("▏", theme.key),
        ]),
        Line::styled(
            " Kept for this session only; save the connection to store it.",
            theme.dim,
        ),
    ];
    frame.render_widget(
        Paragraph::new(text),
        Rect::new(
            inner.x,
            inner.y + 1,
            inner.width,
            inner.height.saturating_sub(1),
        )
        .intersection(inner),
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
    let track = track.intersection(buf.area);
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
    let horizontal = matches!(
        target,
        ScrollTarget::ResultsCols | ScrollTarget::View(crate::view::Axis::Cols)
    );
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
