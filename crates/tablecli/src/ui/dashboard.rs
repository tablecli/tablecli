//! Drawing the dashboard (`dashboard.rs`): its strip of pages with the
//! refresh and repeat controls at its end, a figures page, a list of
//! actions, a note, the row actions menu, and the row actions in the hint
//! bar. Text from the server (a version, an error) and from the adapter
//! (names, titles) is shown with control characters made harmless.

use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};
use tablecli_core::Value;
use tablecli_core::dashboard::{Content, Figures, Unit};
use unicode_width::UnicodeWidthStr;

use crate::actions::Action;
use crate::app::App;
use crate::dashboard::{Dashboard, PageState, Read, Sample};
use crate::ui::theme::Theme;

/// Shown for a rate until there are two readings.
pub(crate) const PENDING: &str = "…";

/// Width of a figure's bar, its ends included.
const BAR_W: usize = 12;

/// `text` with every control character made harmless (one line).
fn clean(text: &str) -> String {
    text.chars().map(super::printable).collect()
}

/// The pane's title.
pub(crate) fn title(d: &Dashboard, theme: &Theme) -> Vec<Span<'static>> {
    let mut spans = vec![Span::raw(" [3] Dashboard ")];
    if let Some(p) = d.current() {
        spans.push(Span::styled("· ", theme.dim));
        spans.push(Span::raw(format!("{} ", clean(&p.spec.title))));
        match (&p.read, p.elapsed) {
            (Read::Loading, _) => spans.push(Span::styled("· reading… ", theme.dim)),
            (Read::Done, Some(e)) => spans.push(Span::styled(
                format!("· {} ", crate::app::fmt_duration(e)),
                theme.dim,
            )),
            _ => {}
        }
    }
    spans
}

/// The first part of the results pane's title over a dashboard's grid.
pub(crate) fn grid_title(d: &Dashboard) -> String {
    match d.current() {
        Some(p) => format!(" [3] Dashboard · {} ", clean(&p.spec.title)),
        None => " [3] Dashboard ".into(),
    }
}

/// A number from a value, if it holds one.
pub(crate) fn number(v: &Value) -> Option<f64> {
    match v {
        Value::Int(i) => Some(*i as f64),
        Value::UInt(u) => Some(*u as f64),
        Value::Float(f) if f.is_finite() => Some(*f),
        Value::Decimal(s) | Value::Text(s) | Value::Other(s) => s.trim().parse().ok(),
        Value::Bool(b) => Some(f64::from(u8::from(*b))),
        _ => None,
    }
}

/// `n` in a readable unit: `412 MiB`, `87 %`, `3 min`, `12,345`.
pub(crate) fn format(unit: Unit, n: f64) -> String {
    match unit {
        Unit::Bytes => bytes(n),
        Unit::Percent if n.fract() == 0.0 || n >= 100.0 => format!("{n:.0} %"),
        Unit::Percent => format!("{n:.1} %"),
        Unit::Seconds => seconds(n),
        Unit::Count | Unit::Text => count(n),
    }
}

/// A rate per second of `unit`: `23 /s`, `1.5 MiB/s`.
pub(crate) fn rate(unit: Unit, per_second: f64) -> String {
    match unit {
        Unit::Bytes => format!("{}/s", bytes(per_second)),
        _ if per_second == 0.0 => "0 /s".into(),
        _ if per_second < 10.0 => format!("{per_second:.1} /s"),
        _ => format!("{} /s", count(per_second.round())),
    }
}

fn count(n: f64) -> String {
    if n.fract() != 0.0 && n.abs() < 100.0 {
        return format!("{n:.1}");
    }
    let whole = n.round() as i64;
    let digits = whole.unsigned_abs().to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3 + 1);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    if whole < 0 {
        out.insert(0, '-');
    }
    out
}

pub(crate) fn bytes(n: f64) -> String {
    const UNITS: [&str; 6] = ["bytes", "KiB", "MiB", "GiB", "TiB", "PiB"];
    let mut v = n.max(0.0);
    let mut u = 0;
    while v >= 1024.0 && u + 1 < UNITS.len() {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 {
        format!("{v:.0} {}", UNITS[0])
    } else if v < 10.0 {
        format!("{v:.1} {}", UNITS[u])
    } else {
        format!("{v:.0} {}", UNITS[u])
    }
}

fn seconds(n: f64) -> String {
    let s = n.max(0.0);
    if s < 60.0 {
        return if s < 10.0 && s.fract() != 0.0 {
            format!("{s:.1} s")
        } else {
            format!("{s:.0} s")
        };
    }
    let total = s as u64;
    let (d, h, m) = (total / 86_400, total / 3600 % 24, total / 60 % 60);
    if d > 0 {
        format!("{d} d {h} h")
    } else if h > 0 {
        format!("{h} h {m} min")
    } else {
        format!("{m} min {} s", total % 60)
    }
}

/// One figure as shown: its label, its value, and how full its bar is.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Cell {
    pub(crate) label: String,
    pub(crate) value: String,
    pub(crate) bar: Option<f64>,
    /// It gets a line of its readings (a counter, or with a maximum).
    pub(crate) line: bool,
}

/// The figures of `page` from its last two readings: a counter as the
/// rate between them (`…` until there are two), a value with a maximum
/// as `n of max` and a bar.
pub(crate) fn cells(page: &PageState, figures: &Figures) -> Vec<Cell> {
    let cur = page.samples.last();
    let prev = (page.samples.len() >= 2).then(|| &page.samples[page.samples.len() - 2]);
    figures
        .figures
        .iter()
        .map(|f| {
            let value = cur.and_then(|s| s.get(&f.column));
            let n = value.and_then(number);
            let mut bar = None;
            let text = if f.counter {
                counter_rate(prev, cur, &f.column)
                    .map_or_else(|| PENDING.to_owned(), |r| rate(f.unit, r))
            } else {
                match (value, n) {
                    (None | Some(Value::Null), _) => "–".to_owned(),
                    (Some(v), _) if f.unit == Unit::Text => clean(&v.to_string()),
                    (Some(v), None) => clean(&v.to_string()),
                    (Some(_), Some(n)) => {
                        let max = f
                            .max
                            .as_deref()
                            .and_then(|m| cur.and_then(|s| s.get(m)))
                            .and_then(number);
                        match max {
                            Some(max) if max > 0.0 => {
                                bar = Some((n / max).clamp(0.0, 1.0));
                                format!("{} of {}", format(f.unit, n), format(f.unit, max))
                            }
                            _ => {
                                if f.unit == Unit::Percent {
                                    bar = Some((n / 100.0).clamp(0.0, 1.0));
                                }
                                format(f.unit, n)
                            }
                        }
                    }
                }
            };
            Cell {
                label: clean(&f.label),
                value: text,
                bar,
                line: f.counter || f.max.is_some(),
            }
        })
        .collect()
}

/// The rate of counter `column` between two readings; `None` until there
/// are two, or when it went down (the statistics were reset).
fn counter_rate(prev: Option<&Sample>, cur: Option<&Sample>, column: &str) -> Option<f64> {
    let (prev, cur) = (prev?, cur?);
    let a = number(prev.get(column)?)?;
    let b = number(cur.get(column)?)?;
    let dt = cur.at.saturating_duration_since(prev.at).as_secs_f64();
    (b >= a && dt > 0.0).then_some((b - a) / dt)
}

/// `▕████░░░░▏` for `fill` (0 to 1).
fn bar(fill: f64) -> String {
    let inner = BAR_W - 2;
    let full = ((fill * inner as f64).round() as usize).min(inner);
    format!("▕{}{}▏", "█".repeat(full), "░".repeat(inner - full))
}

/// The narrowest line of readings worth drawing, and the widest.
const SPARK_MIN: usize = 10;
const SPARK_MAX: usize = 48;

/// A page laid out: its lines, its actions' entries (first line, past the
/// last, entry) and where the figures' lines of readings go.
type Laid = (Vec<Line<'static>>, Vec<(usize, usize, usize)>, Vec<Spark>);

/// Where a figure's line of readings goes: (row of the page, column,
/// width, figure).
pub(crate) type Spark = (usize, u16, u16, usize);

/// Cells laid out in as many columns as fit `width`, wrapping to more
/// rows when narrower; with the room left in each column, a line of
/// readings beside each cell that has one (the figures win: no line when
/// there is no room for one). Returns the rows and where the lines go
/// (rows counted from the first returned).
fn figure_lines(
    cells: &[Cell],
    width: usize,
    rows: usize,
    theme: &Theme,
) -> (Vec<Line<'static>>, Vec<Spark>) {
    let label_w = cells
        .iter()
        .map(|c| c.label.width())
        .max()
        .unwrap_or(0)
        .min(24);
    let value_w = cells
        .iter()
        .map(|c| c.value.width())
        .max()
        .unwrap_or(0)
        .min(24);
    let with_bar = cells.iter().any(|c| c.bar.is_some());
    let cell_w = label_w + 2 + value_w + if with_bar { 1 + BAR_W } else { 0 };
    let gap = 4;
    let plain = ((width + gap) / (cell_w + gap)).max(1);
    // With lines, a cell is wider: fewer columns, more rows. Only when
    // those rows fit the `rows` there are (the figures win), and at least
    // one column of them does.
    let with = (width + gap) / (cell_w + 1 + SPARK_MIN + gap);
    let lines_fit = cells.iter().any(|c| c.line) && with >= 1 && cells.len().div_ceil(with) <= rows;
    let (cols, spark_w) = if lines_fit {
        let w = ((width + gap) / with)
            .saturating_sub(gap + cell_w + 1)
            .min(SPARK_MAX);
        (with, w)
    } else {
        (plain, 0)
    };
    let mut lines = Vec::new();
    let mut sparks = Vec::new();
    let ids: Vec<usize> = (0..cells.len()).collect();
    for (row, (chunk, ids)) in cells.chunks(cols).zip(ids.chunks(cols)).enumerate() {
        let mut spans: Vec<Span<'static>> = Vec::new();
        for (i, c) in chunk.iter().enumerate() {
            if i > 0 {
                spans.push(Span::raw(" ".repeat(gap)));
            }
            // Columns line up: every cell takes the same width.
            let start = (cell_w + (if spark_w > 0 { 1 + spark_w } else { 0 }) + gap) * i;
            let label = elide(&c.label, label_w);
            let pad = label_w.saturating_sub(label.width());
            spans.push(Span::styled(
                format!("{label}{}  ", " ".repeat(pad)),
                theme.dim,
            ));
            let value = elide(&c.value, value_w.max(1));
            let pad = value_w.saturating_sub(value.width());
            let style = if c.value == PENDING {
                theme.dim
            } else {
                Style::default().add_modifier(Modifier::BOLD)
            };
            spans.push(Span::raw(" ".repeat(pad)));
            spans.push(Span::styled(value, style));
            match c.bar {
                Some(fill) => {
                    spans.push(Span::styled(format!(" {}", bar(fill)), theme.accent));
                }
                None if with_bar && (i + 1 < chunk.len() || spark_w > 0) => {
                    spans.push(Span::raw(" ".repeat(1 + BAR_W)));
                }
                None => {}
            }
            if spark_w > 0 {
                let x = start + cell_w + 1;
                if c.line {
                    sparks.push((
                        row,
                        u16::try_from(x).unwrap_or(u16::MAX),
                        u16::try_from(spark_w).unwrap_or(u16::MAX),
                        ids[i],
                    ));
                }
                if i + 1 < chunk.len() {
                    spans.push(Span::raw(" ".repeat(1 + spark_w)));
                }
            }
        }
        lines.push(Line::from(spans));
    }
    (lines, sparks)
}

/// Draws figure `fig`'s line of readings of `page` into the one-row
/// `area`, as the charts draw theirs (Braille dots on a canvas): from
/// the first kept reading to the last, the value up from zero (to the
/// figure's maximum when it has one), broken at a gap and at a reading
/// that isn't a number. Fewer than two readings: nothing.
pub(crate) fn draw_spark(
    page: &PageState,
    fig: usize,
    area: Rect,
    buf: &mut Buffer,
    theme: &Theme,
) {
    use ratatui::widgets::canvas::{Canvas, Line as Segment, Points};
    let points: Vec<(f64, Option<f64>, bool)> = {
        let first = page.history.front().map(|p| p.at);
        page.history
            .iter()
            .map(|p| {
                let x = first.map_or(0.0, |f| p.at.saturating_duration_since(f).as_secs_f64());
                (x, p.values.get(fig).copied().flatten(), p.gap_before)
            })
            .collect()
    };
    if points.iter().filter(|(_, v, _)| v.is_some()).count() < 2 || area.width < 2 {
        return;
    }
    let x1 = points.last().map_or(1.0, |p| p.0).max(1.0);
    // Up to the figure's maximum, as of the last reading, or the most read.
    let max = match &page.spec.content {
        Content::Figures(f) => f
            .figures
            .get(fig)
            .and_then(|f| f.max.as_deref())
            .and_then(|m| page.samples.last().and_then(|s| s.get(m)))
            .and_then(number),
        _ => None,
    };
    let top = max
        .unwrap_or_else(|| points.iter().filter_map(|p| p.1).fold(0.0, f64::max))
        .max(1e-9);
    let color = theme.chart[0].fg.unwrap_or_default();
    Canvas::default()
        .marker(ratatui::symbols::Marker::Braille)
        .x_bounds([0.0, x1])
        .y_bounds([0.0, top])
        .paint(|ctx| {
            for (i, &(x, v, gap)) in points.iter().enumerate() {
                let Some(y) = v else { continue };
                let prev = i
                    .checked_sub(1)
                    .and_then(|j| points.get(j))
                    .filter(|_| !gap)
                    .and_then(|&(px, pv, _)| pv.map(|py| (px, py)));
                let next = points.get(i + 1).filter(|n| !n.2).and_then(|n| n.1);
                match prev {
                    Some((px, py)) => ctx.draw(&Segment {
                        x1: px,
                        y1: py.min(top),
                        x2: x,
                        y2: y.min(top),
                        color,
                    }),
                    // Alone between gaps: a dot.
                    None if next.is_none() => ctx.draw(&Points {
                        coords: &[(x, y.min(top))],
                        color,
                    }),
                    None => {}
                }
            }
        })
        .render(area, buf);
}

/// `text` cut to `width` columns, with `…` when cut.
fn elide(text: &str, width: usize) -> String {
    if text.width() <= width {
        return text.to_owned();
    }
    let mut out = String::new();
    for c in text.chars() {
        if out.width() + c.to_string().width() + 1 > width {
            break;
        }
        out.push(c);
    }
    out.push('…');
    out
}

/// `text` wrapped at word boundaries to `width` columns (long words cut),
/// every line made harmless.
pub(crate) fn wrap(text: &str, width: usize) -> Vec<String> {
    let width = width.max(8);
    let mut out = Vec::new();
    for raw in crate::messages::harmless(text).lines() {
        let mut line = String::new();
        for word in raw.split(' ') {
            let w = word.width();
            if !line.is_empty() && line.width() + 1 + w > width {
                out.push(std::mem::take(&mut line));
            }
            if !line.is_empty() {
                line.push(' ');
            }
            if w > width {
                for c in word.chars() {
                    if line.width() + 1 > width {
                        out.push(std::mem::take(&mut line));
                    }
                    line.push(c);
                }
            } else {
                line.push_str(word);
            }
        }
        out.push(line);
    }
    out
}

/// The lines of what the pane shows for `d` at `width`.
pub(crate) fn lines(d: &Dashboard, width: usize, theme: &Theme) -> Vec<Line<'static>> {
    layout(d, width, theme).0
}

/// The database's actions of the page shown, when it is an actions page.
pub(crate) fn database_actions(d: &Dashboard) -> Vec<tablecli_core::dashboard::Maintenance> {
    match d.current().map(|p| &p.spec.content) {
        Some(Content::Actions(list)) => list
            .iter()
            .filter(|a| a.scope == tablecli_core::dashboard::ActionScope::Database)
            .cloned()
            .collect(),
        _ => Vec::new(),
    }
}

/// [`lines`], and the lines each of an actions page's entries takes:
/// (first, past the last, entry), for clicks.
fn layout(
    d: &Dashboard,
    width: usize,
    theme: &Theme,
) -> (Vec<Line<'static>>, Vec<(usize, usize, usize)>) {
    let (lines, entries, _) = layout_all(d, width, usize::MAX, theme);
    (lines, entries)
}

/// [`layout`], and where the figures' lines of readings go (rows of the
/// page).
fn layout_all(d: &Dashboard, width: usize, height: usize, theme: &Theme) -> Laid {
    let mut entries = Vec::new();
    let mut sparks = Vec::new();
    let styled = |text: &str, style: Style| -> Vec<Line<'static>> {
        wrap(text, width)
            .into_iter()
            .map(|l| Line::styled(l, style))
            .collect()
    };
    if let Some((error, text)) = d.stage_text() {
        return (
            styled(&text, if error { theme.error } else { theme.dim }),
            entries,
            sparks,
        );
    }
    let Some(p) = d.current() else {
        return (Vec::new(), entries, sparks);
    };
    let mut out = Vec::new();
    if let Some(why) = &d.shared_why {
        out.extend(styled(
            &format!("On the tab's connection: {why}."),
            theme.accent,
        ));
    }
    // Figures first, so they fit a small terminal; what they are after.
    let figures = matches!(p.spec.content, Content::Figures(_));
    if !figures && !p.spec.about.is_empty() {
        out.extend(styled(&p.spec.about, theme.dim));
    }
    if !out.is_empty() {
        out.push(Line::raw(""));
    }
    match (&p.read, &p.spec.content) {
        (_, Content::Note(note)) => out.extend(styled(note, Style::default())),
        (_, Content::Actions(_)) if d.read_only => {
            out.extend(styled(crate::maintenance::READ_ONLY, theme.accent));
        }
        (_, Content::Actions(_)) => {
            let list = database_actions(d);
            if list.is_empty() {
                out.extend(styled("No maintenance for the database here.", theme.dim));
            }
            for (i, a) in list.iter().enumerate() {
                let first = out.len();
                out.push(Line::from(vec![
                    Span::styled(format!("{}  ", i + 1), theme.key),
                    Span::styled(
                        clean(&a.name),
                        Style::default().add_modifier(Modifier::BOLD),
                    ),
                ]));
                // Under its name, wrapped lines too.
                let under = |text: &str, style: Style| -> Vec<Line<'static>> {
                    wrap(text, width.saturating_sub(3))
                        .into_iter()
                        .map(|l| Line::styled(format!("   {l}"), style))
                        .collect()
                };
                out.extend(under(&a.about, Style::default()));
                out.extend(under(&format!("Locks: {}", a.locks), theme.dim));
                out.extend(under(&a.statement, theme.accent));
                entries.push((first, out.len(), i));
                out.push(Line::raw(""));
            }
            if !list.is_empty() {
                out.extend(styled(
                    "A click on an action (or m, then its number) shows what it will run \
                     and asks first.",
                    theme.dim,
                ));
            }
        }
        (Read::Failed(e), _) => out.extend(styled(e, theme.error)),
        (Read::NotRun | Read::Loading, Content::Rows(_)) => {
            out.extend(styled("Reading…", theme.dim));
        }
        (Read::Done, Content::Rows(_)) => out.extend(styled("No rows.", theme.dim)),
        (_, Content::Figures(_)) if p.samples.is_empty() => {
            out.extend(styled("Reading…", theme.dim));
        }
        (_, Content::Figures(f)) => {
            let room = height.saturating_sub(out.len());
            let (rows, at) = figure_lines(&cells(p, f), width, room, theme);
            let first = out.len();
            sparks.extend(at.into_iter().map(|(r, x, w, fig)| (first + r, x, w, fig)));
            out.extend(rows);
        }
    }
    if figures && !p.spec.about.is_empty() {
        out.push(Line::raw(""));
        out.extend(styled(&p.spec.about, theme.dim));
    }
    (out, entries, sparks)
}

/// Draws the page into `area`, scrolled.
pub(crate) fn render(d: &mut Dashboard, area: Rect, buf: &mut Buffer, theme: &Theme) {
    let (lines, entries, sparks) =
        layout_all(d, usize::from(area.width), usize::from(area.height), theme);
    d.drawn_rows = lines.len();
    d.drawn_area = area;
    d.drawn_entries = entries;
    d.scroll.viewport = (usize::from(area.width), usize::from(area.height));
    d.scroll.clamp((usize::from(area.width), lines.len()));
    let top = d.scroll.offset.1;
    let shown: Vec<Line<'static>> = lines
        .into_iter()
        .skip(top)
        .take(usize::from(area.height))
        .collect();
    Paragraph::new(shown).render(area, buf);
    // The figures' lines, on the rows shown.
    if let Some(p) = d.current() {
        for (row, x, w, fig) in sparks {
            let Some(y) = row
                .checked_sub(top)
                .filter(|y| *y < usize::from(area.height))
            else {
                continue;
            };
            let rect = Rect::new(
                area.x.saturating_add(x),
                area.y + u16::try_from(y).unwrap_or(0),
                w,
                1,
            )
            .intersection(area);
            draw_spark(p, fig, rect, buf, theme);
        }
    }
}

/// The page as text, for copying.
pub(crate) fn page_text(d: &Dashboard) -> Option<String> {
    let theme = Theme::default();
    let text: Vec<String> = lines(d, 100, &theme)
        .iter()
        .map(|l| {
            l.spans
                .iter()
                .map(|s| s.content.as_ref())
                .collect::<String>()
        })
        .collect();
    let text = text.join("\n");
    (!text.trim().is_empty()).then_some(text)
}

/// The refresh control and the repeat switch, as drawn; `short` when
/// the pages need the room (`○ 5 s`).
fn controls(d: &Dashboard, short: bool) -> (&'static str, String) {
    let every = crate::dashboard::REPEAT_EVERY.as_secs();
    let mark = if d.repeat { '●' } else { '○' };
    let switch = if short {
        format!(" {mark} {every} s ")
    } else {
        format!(" {mark} every {every} s ")
    };
    (" ↻ ", switch)
}

/// The dashboard's strip on the first row of `inner`: its pages as labels
/// (a click shows one), then `↻` and the repeat switch at its end, always
/// in view. Returns the area left for the page.
pub(crate) fn draw_strip(frame: &mut Frame<'_>, app: &mut App, inner: Rect) -> Rect {
    use super::tabstrip::{StripHit, TabLabel, TabStrip};
    let Some(d) = app.tabs[app.tab].dashboard_shown() else {
        return inner;
    };
    if inner.height < 2 || inner.width < 4 {
        return inner;
    }
    let theme = app.theme.clone();
    let row = Rect::new(inner.x, inner.y, inner.width, 1);
    app.areas.result_pages = row;
    let labels: Vec<TabLabel> = d
        .labels()
        .iter()
        .map(|name| TabLabel::new(format!(" {} ", clean(name))))
        .collect();
    let active = d.page;
    // The pages' labels, with a column between them: when they don't fit
    // beside the long controls, the controls give up their words first.
    let labels_w: usize = labels.iter().map(|l| l.text.width() + 1).sum::<usize>();
    let long = {
        let (r, sw) = controls(d, false);
        r.width() + sw.width() + 2
    };
    let short = labels_w.saturating_sub(1) + long > usize::from(row.width);
    let (refresh, switch) = controls(d, short);
    let on = d.repeat;
    let refresh_w = u16::try_from(refresh.width()).unwrap_or(3);
    let switch_w = u16::try_from(switch.width()).unwrap_or(14);
    let controls_w = (refresh_w + switch_w + 1).min(row.width);
    let strip = Rect::new(row.x, row.y, row.width.saturating_sub(controls_w + 1), 1);
    let buf = frame.buffer_mut();
    if !labels.is_empty() && strip.width >= 4 {
        let hits = TabStrip {
            labels: &labels,
            active,
            close: false,
            add: false,
        }
        .render(strip, buf, &theme);
        for (rect, hit) in hits {
            if let StripHit::Select(i) | StripHit::Reveal(i) = hit {
                app.areas.clickable.push((rect, Action::ShowResult(i)));
            }
        }
    }
    let x = row.right().saturating_sub(controls_w);
    let (end, _) = buf.set_stringn(x, row.y, refresh, usize::from(refresh_w), theme.key);
    app.areas
        .clickable
        .push((Rect::new(x, row.y, end - x, 1), Action::DashboardRefresh));
    let sx = end + 1;
    if sx < row.right() {
        let style = if on { theme.tab_active } else { theme.tab };
        let room = usize::from(row.right() - sx);
        let (end, _) = buf.set_stringn(sx, row.y, &switch, room, style);
        app.areas
            .clickable
            .push((Rect::new(sx, row.y, end - sx, 1), Action::DashboardRepeat));
    }
    Rect::new(inner.x, inner.y + 1, inner.width, inner.height - 1)
}

/// The row actions offered, as hints: (key, label, action).
pub(crate) fn row_hints(app: &App) -> Vec<(String, String, Action)> {
    // An actions page: its actions.
    if let Some(d) = app.tabs[app.tab]
        .dashboard_shown()
        .filter(|d| d.is_pane() && !d.read_only)
    {
        return database_actions(d)
            .iter()
            .enumerate()
            .map(|(i, a)| {
                (
                    format!("m {}", i + 1),
                    clean(&a.name),
                    Action::DashboardRowPick(i),
                )
            })
            .collect();
    }
    app.dashboard_row_actions()
        .iter()
        .enumerate()
        .map(|(i, a)| {
            (
                format!("m {}", i + 1),
                clean(&a.label),
                Action::DashboardRowPick(i),
            )
        })
        .collect()
}

/// The menu of the row's actions (`m`, a right-click on a row): each with
/// what it does; one that writes in the error colour.
pub(crate) fn draw_row_actions(frame: &mut Frame<'_>, app: &mut App, selected: usize) {
    let entries: Vec<Entry> = app
        .dashboard_row_actions()
        .iter()
        .map(|a| Entry {
            label: clean(&a.label),
            about: clean(&a.about),
            danger: a.writes,
        })
        .collect();
    draw_menu(frame, app, "Actions on the row", &entries, selected);
}

/// The list of maintenance actions (`maintenance.rs`): each with what it
/// does; empty, why.
pub(crate) fn draw_maintenance(
    frame: &mut Frame<'_>,
    app: &mut App,
    on: &str,
    entries: &[crate::maintenance::Entry],
    why: Option<&str>,
    selected: usize,
) {
    let title = format!("Maintenance of {}", clean(on));
    if entries.is_empty() {
        // Nothing to choose: a sentence, and a way out.
        use super::modal::{Modal, Size, hint};
        let text = why.unwrap_or("No maintenance here");
        let screen = frame.area();
        let w = (text.width() + 4)
            .max(title.width() + 6)
            .min(usize::from(screen.width.saturating_sub(2)).max(12));
        let lines = wrap(text, w.saturating_sub(4));
        let h = lines.len() + 4;
        let (_, inner) = Modal::new(
            &title,
            Size::Fit(
                u16::try_from(w).unwrap_or(u16::MAX),
                u16::try_from(h).unwrap_or(u16::MAX),
            ),
        )
        .hints(vec![hint("Esc", "close")])
        .draw(frame, app);
        app.areas.menu_rows.clear();
        let theme = app.theme.clone();
        let buf = frame.buffer_mut();
        for (k, line) in lines.iter().enumerate() {
            let y = inner.y + 1 + u16::try_from(k).unwrap_or(u16::MAX);
            super::put_in(buf, inner, inner.x + 1, y, line, usize::MAX, theme.accent);
        }
        return;
    }
    let list: Vec<Entry> = entries
        .iter()
        .map(|e| Entry {
            label: clean(&e.action.name),
            about: clean(&e.action.about),
            danger: false,
        })
        .collect();
    draw_menu(frame, app, &title, &list, selected);
}

/// An entry of a two-line menu: its name, and what it does under it.
pub(crate) struct Entry {
    pub(crate) label: String,
    pub(crate) about: String,
    /// It writes: in the error colour.
    pub(crate) danger: bool,
}

/// The entries of a menu shown in `rows`, given each entry's height:
/// the first shown and how many, so that `selected` is whole (from the
/// top while it fits).
pub(crate) fn menu_window(heights: &[usize], selected: usize, rows: u16) -> (usize, usize) {
    let rows = usize::from(rows);
    let selected = selected.min(heights.len().saturating_sub(1));
    // Back from the selected entry as far as it fits, but from the top
    // when that fits too.
    let mut first = selected;
    let mut used = heights.get(selected).copied().unwrap_or(0);
    while first > 0 && used + heights[first - 1] <= rows {
        first -= 1;
        used += heights[first];
    }
    let mut count = selected + 1 - first;
    while first + count < heights.len() && used + heights[first + count] <= rows {
        used += heights[first + count];
        count += 1;
    }
    (first, count.max(1).min(heights.len()))
}

/// A menu whose entries are a numbered name, then what it does wrapped
/// to the width there is; taller than the screen, it scrolls to keep
/// the selected entry whole. The entries drawn are clickable
/// (`menu_rows`).
pub(crate) fn draw_menu(
    frame: &mut Frame<'_>,
    app: &mut App,
    title: &str,
    entries: &[Entry],
    selected: usize,
) {
    use super::modal::{Modal, Size, hint};
    let screen = frame.area();
    let natural = entries
        .iter()
        .flat_map(|e| [e.label.width() + 8, e.about.width() + 8])
        .chain([40, title.width() + 6])
        .max()
        .unwrap_or(40);
    let w = natural.min(usize::from(screen.width.saturating_sub(2)).max(12));
    // Inside the borders, after the indent of the description.
    let text_w = w.saturating_sub(6).max(8);
    let abouts: Vec<Vec<String>> = entries
        .iter()
        .map(|e| {
            if e.about.is_empty() {
                Vec::new()
            } else {
                wrap(&e.about, text_w)
            }
        })
        .collect();
    let heights: Vec<usize> = abouts.iter().map(|a| 1 + a.len()).collect();
    let h = heights.iter().sum::<usize>() + 2;
    let (area, inner) = Modal::new(
        title,
        Size::Fit(
            u16::try_from(w).unwrap_or(u16::MAX),
            u16::try_from(h).unwrap_or(u16::MAX),
        ),
    )
    .hints(vec![hint("⏎", "choose").primary(), hint("Esc", "close")])
    .draw(frame, app);
    let theme = app.theme.clone();
    app.areas.menu_rows.clear();
    let (first, count) = menu_window(&heights, selected, inner.height);
    let buf = frame.buffer_mut();
    let mut y = inner.y;
    for i in first..first + count {
        let (e, about) = (&entries[i], &abouts[i]);
        if y >= inner.bottom() {
            break;
        }
        let height = u16::try_from(heights[i]).unwrap_or(u16::MAX);
        let rect = Rect::new(inner.x, y, inner.width, height).intersection(inner);
        let style = if e.danger {
            theme.error
        } else {
            Style::default()
        };
        let label = format!("{}  {}", i + 1, e.label);
        super::put_in(buf, inner, inner.x + 1, y, &label, usize::MAX, style);
        for (k, line) in about.iter().enumerate() {
            let ly = y + 1 + u16::try_from(k).unwrap_or(u16::MAX);
            super::put_in(buf, inner, inner.x + 4, ly, line, usize::MAX, theme.dim);
        }
        if i == selected {
            buf.set_style(rect, theme.list_selected);
        }
        app.areas.menu_rows.push((rect, i));
        y = y.saturating_add(height);
    }
    if count < entries.len() {
        let theme = app.theme.clone();
        super::list_scrollbar(
            frame.buffer_mut(),
            Rect::new(area.right().saturating_sub(1), inner.y, 1, inner.height),
            (entries.len(), first, count),
            &theme,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_read_in_their_unit() {
        assert_eq!(format(Unit::Bytes, 412.0 * 1024.0 * 1024.0), "412 MiB");
        assert_eq!(format(Unit::Bytes, 1536.0), "1.5 KiB");
        assert_eq!(format(Unit::Bytes, 12.0), "12 bytes");
        assert_eq!(format(Unit::Percent, 87.0), "87 %");
        assert_eq!(format(Unit::Percent, 99.94), "99.9 %");
        assert_eq!(format(Unit::Seconds, 3.0), "3 s");
        assert_eq!(format(Unit::Seconds, 250.0), "4 min 10 s");
        assert_eq!(format(Unit::Seconds, 7300.0), "2 h 1 min");
        assert_eq!(format(Unit::Seconds, 200_000.0), "2 d 7 h");
        assert_eq!(format(Unit::Count, 1_234_567.0), "1,234,567");
        assert_eq!(rate(Unit::Count, 23.4), "23 /s");
        assert_eq!(rate(Unit::Count, 0.0), "0 /s");
        assert_eq!(rate(Unit::Count, 0.5), "0.5 /s");
        assert_eq!(bar(0.5), "▕█████░░░░░▏");
    }

    #[test]
    fn a_menu_window_keeps_the_selected_entry_whole() {
        assert_eq!(menu_window(&[2, 3, 2], 0, 20), (0, 3), "all fit");
        assert_eq!(menu_window(&[2, 3, 2], 2, 5), (1, 2));
        assert_eq!(menu_window(&[2, 3, 2], 1, 3), (1, 1), "only it");
        assert_eq!(menu_window(&[4], 0, 2), (0, 1), "too tall: still it");
    }

    /// On an actions page, every line under an action's name keeps the
    /// indent, wrapped ones too.
    #[test]
    fn an_actions_wrapped_lines_keep_their_indent() {
        use tablecli_core::dashboard::{Dashboard as Pages, Maintenance, Page};
        let long = "word ".repeat(30);
        let pages = Pages {
            pages: vec![Page::actions(
                "Maintenance",
                "Maintenance",
                "",
                vec![Maintenance::new("Vacuum", &long, &long, &long)],
            )],
        };
        let d = Dashboard::with_pages(0, pages);
        let lines: Vec<String> = lines(&d, 40, &Theme::default())
            .iter()
            .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect())
            .collect();
        let name = lines
            .iter()
            .position(|l| l.contains("Vacuum"))
            .expect("name");
        let under: Vec<&String> = lines[name + 1..]
            .iter()
            .take_while(|l| !l.trim().is_empty())
            .collect();
        assert!(under.len() > 6, "wrapped: {lines:?}");
        assert!(under.iter().all(|l| l.starts_with("   ")), "{lines:?}");
    }

    #[test]
    fn wrapping_keeps_words_and_cuts_long_ones() {
        assert_eq!(wrap("one two three", 8), ["one two", "three"]);
        assert_eq!(wrap("abcdefghijkl", 8), ["abcdefgh", "ijkl"]);
        assert_eq!(wrap("a\x1b[2Jb", 20), ["a�[2Jb"]);
    }
}
