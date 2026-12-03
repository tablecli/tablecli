//! A result set's chart as a results view (`chart.rs`, milestone 29): the
//! `Grid │ Chart` switch in the pane's title, what the title adds while a
//! chart is shown, and the chart itself with its keys and clicks.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::Span;

use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::actions::{Action, Scope};
use crate::chart::{Across, Chart, Shape, TimeForm, axis_time_form, axis_value, human, time_label};
use crate::ui::theme::Theme;
use crate::view::{Axis, Bar, Handled, PaneView, Scroll};

/// Keys of the grid that act on its cells or columns (move the cursor,
/// edit, select, sort, hide…): on a chart they do nothing, rather than
/// change a grid nobody sees.
const GRID_ONLY: &str = "hjklgG0^$vVsoeaduwfx#ODrXA{}";

/// Narrower or lower than this, the chart only says it is too small.
pub(crate) const MIN_WIDTH: u16 = 20;
pub(crate) const MIN_HEIGHT: u16 = 6;

/// What the last frame drew where, for clicks and the next frame, and
/// what it computed from the data that the next frame can reuse.
#[derive(Debug, Default)]
pub(crate) struct Drawn {
    /// The area the chart was drawn in.
    pub(crate) area: Rect,
    /// Where the bars or the plot are.
    pub(crate) body: Rect,
    /// Bars: the first shown and how many fit (a scrolled list).
    pub(crate) scroll: Scroll,
    /// Bars: what depends only on the data (see [`BarsFit`]), and the
    /// data's generation it was computed for.
    bars: Option<(u64, BarsFit)>,
    /// Lines: each line's points thinned to the plot's width, for the
    /// data's generation and the width they were thinned for.
    lines: Option<((u64, u16), Vec<Thinned>)>,
    /// The three labels of the first row, and what a click on each does.
    pub(crate) labels: Vec<(Rect, Action)>,
    /// Lines: the plot (inside the axes) and its bounds, for clicks.
    pub(crate) plot: Rect,
    pub(crate) bounds: ((f64, f64), (f64, f64)),
}

/// A line's points as drawn, `None` where it breaks.
type Thinned = Vec<Option<(f64, f64)>>;

/// Bounds that are never empty: a single value gets room around it.
fn widen((lo, hi): (f64, f64), by: f64) -> (f64, f64) {
    if hi > lo {
        (lo, hi)
    } else if lo == 0.0 {
        (-by, by)
    } else {
        (lo - by.max(lo.abs() / 10.0), hi + by.max(hi.abs() / 10.0))
    }
}

/// What every frame of bars needs from all the rows loaded, computed once
/// per reading of the data: the widest name and value label, and the
/// largest value each side of zero (bars are scaled to all the rows
/// loaded, not to those on screen, so scrolling keeps their lengths).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct BarsFit {
    name_width: usize,
    label_width: usize,
    largest: f64,
    smallest: f64,
}

impl BarsFit {
    fn of(chart: &Chart) -> Self {
        let values = chart.data.series.first();
        let mut fit = Self {
            name_width: chart
                .data
                .names
                .iter()
                .map(|n| n.width())
                .max()
                .unwrap_or(0),
            ..Self::default()
        };
        for v in values.into_iter().flatten().flatten() {
            fit.largest = fit.largest.max(*v);
            fit.smallest = fit.smallest.min(*v);
            fit.label_width = fit.label_width.max(human(*v).width());
        }
        fit
    }
}

/// `text` cut to `width` columns, with `…` when cut.
fn cut(text: &str, width: usize) -> String {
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

/// Partial blocks, an eighth of a cell more each.
const EIGHTHS: [char; 7] = ['▏', '▎', '▍', '▌', '▋', '▊', '▉'];

/// The switch's labels.
const GRID: &str = " Grid ";
const CHART: &str = " Chart ";

/// Draws `Grid │ Chart` at the right end of the results pane's top border
/// (`pane`, border included), the one shown highlighted; returns where a
/// click switches. Nothing on a pane too narrow for it and some title.
pub(crate) fn draw_switch(
    buf: &mut Buffer,
    pane: Rect,
    chart: bool,
    theme: &Theme,
) -> Vec<(Rect, Action)> {
    let (gw, cw) = (GRID.len() as u16, CHART.len() as u16);
    let width = gw + 1 + cw;
    if pane.height == 0 || pane.width < width + 16 {
        return Vec::new();
    }
    let x = pane.right() - 2 - width;
    let y = pane.y;
    let style = |on: bool| {
        if on {
            theme.tab_active
        } else {
            Style::default()
        }
    };
    buf.set_string(x, y, GRID, style(!chart));
    buf.set_string(x + gw, y, "│", theme.border);
    buf.set_string(x + gw + 1, y, CHART, style(chart));
    vec![
        (Rect::new(x, y, gw, 1), Action::ShowGrid),
        (Rect::new(x + gw + 1, y, cw, 1), Action::ShowChart),
    ]
}

/// `n` with a comma between thousands (`10,000`).
pub(crate) fn thousands(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// What the results pane's title adds while the chart is shown: how many
/// rows it draws when the result was cut (at the row limit or the memory
/// cap: `more`; a browsed table with more to load: `browse`), and how many
/// values it left out for being NaN or infinite. Two parts of the title,
/// each dropped whole when there is no room for it (`draw_results`).
pub(crate) fn title_extra(
    chart: &Chart,
    rows: usize,
    more: bool,
    browse: bool,
    theme: &Theme,
) -> (Option<Span<'static>>, Option<Span<'static>>) {
    let which = if browse {
        Some(format!("· chart of the {} rows loaded ", thousands(rows)))
    } else if more {
        Some(format!("· chart of the first {} rows ", thousands(rows)))
    } else {
        None
    };
    let skipped = chart.data.skipped;
    let left_out = (skipped > 0).then(|| {
        format!(
            "· {} NaN/∞ value{} left out ",
            thousands(skipped),
            if skipped == 1 { "" } else { "s" }
        )
    });
    (
        which.map(|t| Span::styled(t, theme.accent)),
        left_out.map(|t| Span::styled(t, theme.accent)),
    )
}

/// The width the switch takes at the right end of the title, with the
/// border before it and a column of gap; 0 when it isn't drawn.
pub(crate) fn switch_room(pane: Rect) -> u16 {
    let width = (GRID.len() + 1 + CHART.len()) as u16;
    if pane.height == 0 || pane.width < width + 16 {
        0
    } else {
        width + 2 + 1
    }
}

impl Chart {
    /// The bars as content to scroll: the pane's width, a row each.
    fn bars_content(&self) -> (usize, usize) {
        (self.drawn.scroll.viewport.0, self.data.points.len())
    }

    /// One row per value across: its name at the left (cut with `…` at a
    /// third of the width), a bar, the number at the right end. Negative
    /// numbers draw to the left of a zero line. Only the rows on screen
    /// are drawn; what depends on all of them is computed once per
    /// reading of the data.
    fn render_bars(&mut self, body: Rect, buf: &mut Buffer, theme: &Theme) {
        let fit = match self.drawn.bars {
            Some((generation, fit)) if generation == self.generation => fit,
            _ => {
                let fit = BarsFit::of(self);
                self.drawn.bars = Some((self.generation, fit));
                fit
            }
        };
        let n = self.data.points.len();
        let scroll = &mut self.drawn.scroll;
        scroll.viewport = (usize::from(body.width), usize::from(body.height));
        scroll.clamp((scroll.viewport.0, n));
        let first = scroll.offset.1;
        let width = usize::from(body.width);
        let name_w = fit.name_width.min(width / 3).max(1);
        let label_w = fit.label_width;
        // Name, a space, the bars, a space, the label.
        let bar_w = width.saturating_sub(name_w + 2 + label_w);
        let (neg, pos) = (-fit.smallest, fit.largest);
        // Where zero is: one unit is as long either side of it (the zero
        // line takes a column of its own).
        let zero = if neg > 0.0 && pos > 0.0 {
            ((bar_w.saturating_sub(1) as f64) * neg / (neg + pos)).round() as usize
        } else if neg > 0.0 {
            bar_w
        } else {
            0
        };
        let colour = theme.chart[0];
        let values = self.data.series.first();
        for row in 0..usize::from(body.height) {
            let i = first + row;
            if i >= n {
                break;
            }
            let y = body.y + row as u16;
            if self.marker == Some(i) {
                buf.set_style(Rect::new(body.x, y, body.width, 1), theme.cursor_line);
            }
            let name = self.data.names.get(i).map_or("", String::as_str);
            buf.set_stringn(body.x, y, cut(name, name_w), name_w, Style::default());
            let value = values.and_then(|v| v.get(i).copied().flatten());
            let label = value.map_or_else(|| "–".to_owned(), human);
            let lx = body.right().saturating_sub(label.width() as u16);
            let style = if value.is_some() {
                theme.number
            } else {
                theme.dim
            };
            buf.set_stringn(lx, y, &label, label_w.max(1), style);
            let bx = body.x + (name_w + 1) as u16;
            if bar_w == 0 {
                continue;
            }
            if neg > 0.0 {
                buf.set_string(bx + zero.min(bar_w - 1) as u16, y, "│", theme.border);
            }
            let Some(v) = value else { continue };
            if v > 0.0 {
                // Right of zero, to an eighth of a cell.
                let room = bar_w.saturating_sub(zero + usize::from(neg > 0.0));
                if room == 0 {
                    continue;
                }
                let len = v / pos * room as f64;
                let mut full = len.floor() as usize;
                let mut eighth = ((len - full as f64) * 8.0).round() as usize;
                if eighth == 8 {
                    full += 1;
                    eighth = 0;
                }
                if full == 0 && eighth == 0 {
                    eighth = 1;
                }
                let start = bx + (zero + usize::from(neg > 0.0)) as u16;
                let mut bar = "█".repeat(full.min(room));
                if eighth > 0 && full < room {
                    bar.push(EIGHTHS[eighth - 1]);
                }
                buf.set_string(start, y, bar, colour);
            } else if v < 0.0 {
                // Left of zero, in whole cells.
                let len = ((-v / neg) * zero as f64).round().max(1.0) as usize;
                let len = len.min(zero);
                let start = bx + (zero - len) as u16;
                buf.set_string(start, y, "█".repeat(len), colour);
            }
        }
    }

    /// A label for a value across: a time in the shortest form that tells
    /// the labels apart, a row's position counted from 1 (`None` where no
    /// row is: between two rows, or around the only one), a number.
    fn across_label(&self, x: f64, span: f64, form: Option<TimeForm>) -> Option<String> {
        match (form, self.settings.as_ref().map(|s| s.across)) {
            (Some(form), _) => Some(time_label(x, form)),
            (None, Some(Across::Position)) => {
                let (first, last) = self.data.x;
                (x.fract() == 0.0 && x >= first && x <= last).then(|| human(x + 1.0))
            }
            (None, _) => Some(human(axis_value(x, span))),
        }
    }

    /// A line per column up over the values across, in Braille dots, each
    /// in a colour of the theme; the least, middle and greatest value at
    /// the ends and middle of each axis; a legend under it when there is
    /// more than one line. Each line is thinned to the plot's width once
    /// per reading of the data and width (`thin`), so a frame of 100,000
    /// points draws a few hundred.
    fn render_lines(&mut self, body: Rect, buf: &mut Buffer, theme: &Theme) {
        use ratatui::widgets::Widget;
        use ratatui::widgets::canvas::{Canvas, Line as Segment, Points};
        let series = self.data.series.len();
        let legend = series > 1;
        let below = 1 + u16::from(legend);
        let plot_h = body.height.saturating_sub(below);
        if plot_h < 2 {
            return;
        }
        let y = widen(self.data.y, 1.0);
        let x = widen(self.data.x, if self.data.time { 43_200.0 } else { 0.5 });
        // The value axis: greatest at the top, least at the bottom.
        // Rounded to what the axis can show: the middle of -100…100 is 0.
        let y_labels = [y.1, (y.0 + y.1) / 2.0, y.0].map(|v| human(axis_value(v, y.1 - y.0)));
        let label_w = y_labels.iter().map(|l| l.width()).max().unwrap_or(1);
        let gutter = (label_w + 1).min(usize::from(body.width / 3)) as u16;
        let plot = Rect::new(
            body.x + gutter,
            body.y,
            body.width.saturating_sub(gutter),
            plot_h,
        );
        if plot.width < 2 {
            return;
        }
        self.drawn.plot = plot;
        self.drawn.bounds = (x, y);
        let axis_x = plot.x - 1;
        let mid_row = plot_h / 2;
        for row in 0..plot_h {
            let at = match row {
                0 => Some(&y_labels[0]),
                r if r == mid_row && plot_h > 2 => Some(&y_labels[1]),
                r if r == plot_h - 1 => Some(&y_labels[2]),
                _ => None,
            };
            let yy = plot.y + row;
            if gutter > 0 {
                buf.set_string(
                    axis_x,
                    yy,
                    if at.is_some() { "┤" } else { "│" },
                    theme.border,
                );
            }
            if let Some(label) = at {
                let room = usize::from(gutter.saturating_sub(1));
                let text = cut(label, room);
                let lx = axis_x.saturating_sub(text.width() as u16);
                buf.set_stringn(lx, yy, &text, room, theme.dim);
            }
        }
        // The axis across: least, middle, greatest, as many as fit.
        let ly = plot.bottom();
        let form = self
            .data
            .time
            .then(|| axis_time_form(&[x.0, (x.0 + x.1) / 2.0, x.1], self.data.months));
        let [left, middle, right] =
            [x.0, (x.0 + x.1) / 2.0, x.1].map(|v| self.across_label(v, x.1 - x.0, form));
        // Left first, then right, then the middle, each only with a column
        // of gap to the others.
        let pw = usize::from(plot.width);
        let mut free = usize::from(plot.x);
        if let Some(left) = &left
            && left.width() <= pw
        {
            buf.set_stringn(plot.x, ly, left, pw, theme.dim);
            free += left.width() + 1;
        }
        let mut end = usize::from(plot.right());
        if let Some(right) = &right {
            let rx = usize::from(plot.right()).saturating_sub(right.width());
            if rx >= free {
                buf.set_stringn(rx as u16, ly, right, pw, theme.dim);
                end = rx.saturating_sub(1);
            }
        }
        if let Some(middle) = &middle {
            let mx = usize::from(plot.x + plot.width / 2).saturating_sub(middle.width() / 2);
            if mx >= free && mx + middle.width() <= end {
                buf.set_string(mx as u16, ly, middle, theme.dim);
            }
        }
        // The lines, thinned once per data and width.
        let key = (self.generation, plot.width);
        if self.drawn.lines.as_ref().map(|(k, _)| *k) != Some(key) {
            let xs: Vec<f64> = self.data.points.iter().map(|p| p.x).collect();
            let buckets = usize::from(plot.width) * 2;
            let thinned = self
                .data
                .series
                .iter()
                .map(|ys| crate::chart::thin(&xs, ys, x, buckets))
                .collect();
            self.drawn.lines = Some((key, thinned));
        }
        let lines = self.drawn.lines.as_ref().map_or(&[][..], |(_, l)| l);
        let colour = |k: usize| theme.chart[k % theme.chart.len()].fg.unwrap_or_default();
        let marked = self
            .marker
            .and_then(|m| self.data.points.get(m))
            .map(|p| p.x);
        let marker_colour = theme.dim.fg.unwrap_or_default();
        Canvas::default()
            .marker(ratatui::symbols::Marker::Braille)
            .x_bounds([x.0, x.1])
            .y_bounds([y.0, y.1])
            .paint(|ctx| {
                if let Some(mx) = marked {
                    // The marker: a dim line across the plot, under the lines.
                    ctx.draw(&Segment {
                        x1: mx,
                        y1: y.0,
                        x2: mx,
                        y2: y.1,
                        color: marker_colour,
                    });
                    ctx.layer();
                }
                for (k, points) in lines.iter().enumerate() {
                    let color = colour(k);
                    for (i, p) in points.iter().enumerate() {
                        let Some((px, py)) = *p else { continue };
                        let prev = i.checked_sub(1).and_then(|j| points[j]);
                        let next = points.get(i + 1).copied().flatten();
                        if let Some((ax, ay)) = prev {
                            ctx.draw(&Segment {
                                x1: ax,
                                y1: ay,
                                x2: px,
                                y2: py,
                                color,
                            });
                        } else if next.is_none() {
                            // Alone between two nulls: a dot.
                            ctx.draw(&Points {
                                coords: &[(px, py)],
                                color,
                            });
                        }
                    }
                    ctx.layer();
                }
            })
            .render(plot, buf);
        if legend {
            let mut lx = body.x + gutter;
            let names = self.settings.as_ref().map_or(&[][..], |s| &s.up[..]);
            for (k, &c) in names.iter().enumerate() {
                let name = self.names.get(c).map_or("", String::as_str);
                let room = usize::from(body.right().saturating_sub(lx));
                if room < 4 {
                    break;
                }
                buf.set_string(lx, ly + 1, "──", Style::new().fg(colour(k)));
                let text = cut(name, room - 3);
                buf.set_stringn(lx + 3, ly + 1, &text, room - 3, Style::default());
                lx = lx.saturating_add(3 + text.width() as u16 + 2);
            }
        }
    }

    /// The first row: `Across: day ▾  Up: revenue, orders ▾  As: lines ▾`,
    /// each a click away from its list. Names are cut to fit; on a narrow
    /// pane only `Across ▾  Up ▾  As ▾`, still clickable.
    fn render_labels(&mut self, row: Rect, buf: &mut Buffer, theme: &Theme) {
        self.drawn.labels.clear();
        let Some(s) = &self.settings else {
            return;
        };
        let name = |c: usize| self.names.get(c).map_or("", String::as_str);
        let across = match s.across {
            Across::Position => "row".to_owned(),
            Across::Column(c) => name(c).to_owned(),
        };
        let up = if s.up.is_empty() {
            "none".to_owned()
        } else {
            s.up.iter().map(|&c| name(c)).collect::<Vec<_>>().join(", ")
        };
        let shape = s.shape.label();
        // "Across: " "Up: " "As: ", three " ▾" and two gaps.
        let fixed = 8 + 4 + 4 + 3 * 2 + 2 * 2;
        let room = usize::from(row.width).saturating_sub(fixed + shape.len());
        let labels: [(Action, &str, String); 3] = if room >= 6 {
            let a = cut(
                &across,
                room.saturating_sub(up.width().min(room / 2)).max(1),
            );
            let u = cut(&up, room.saturating_sub(a.width()).max(1));
            [
                (Action::ChartAcross, "Across: ", a),
                (Action::ChartUp, "Up: ", u),
                (Action::ChartAs, "As: ", shape.to_owned()),
            ]
        } else {
            [
                (Action::ChartAcross, "Across", String::new()),
                (Action::ChartUp, "Up", String::new()),
                (Action::ChartAs, "As", String::new()),
            ]
        };
        let mut x = row.x;
        for (action, prefix, value) in labels {
            let start = x;
            put(buf, &mut x, row, prefix, theme.dim);
            put(buf, &mut x, row, &value, Style::default());
            put(buf, &mut x, row, " ▾", theme.key);
            if x > start {
                self.drawn
                    .labels
                    .push((Rect::new(start, row.y, x - start, 1), action));
            }
            put(buf, &mut x, row, "  ", Style::default());
        }
    }

    /// The second row: at the marker, the value across and each value up
    /// as the grid shows them (exact, not rounded), each after a swatch of
    /// its colour; without a marker, how to put one.
    fn render_readout(&self, row: Rect, buf: &mut Buffer, theme: &Theme) {
        let mut x = row.x;
        if self.readout.is_empty() {
            let keys = match self.settings.as_ref().map(|s| s.shape) {
                Some(Shape::Bars) => "↑↓",
                _ => "← →",
            };
            let hint = format!("{keys} or a click reads a value · ⏎ goes to its row");
            put(buf, &mut x, row, &hint, theme.dim);
            return;
        }
        for (k, (name, value)) in self.readout.iter().enumerate() {
            if k > 0 {
                put(buf, &mut x, row, "  ", Style::default());
                let swatch = theme.chart[(k - 1) % theme.chart.len()];
                put(buf, &mut x, row, "■ ", swatch);
            }
            put(buf, &mut x, row, name, theme.dim);
            put(buf, &mut x, row, " ", Style::default());
            put(buf, &mut x, row, value, Style::default());
        }
    }

    /// Moves the marker by `step` points (`isize::MIN`/`MAX`: to the first
    /// or last); from none, a step forward starts at the first point shown,
    /// back at the last. Bars scroll to keep it on screen.
    fn move_marker(&mut self, step: isize) {
        let n = self.data.points.len();
        let Some(last) = n.checked_sub(1) else {
            return;
        };
        let bars = self.settings.as_ref().map(|s| s.shape) == Some(Shape::Bars);
        let (top, shown) = (self.drawn.scroll.offset.1, self.drawn.scroll.viewport.1);
        let m = match (self.marker, step) {
            (_, isize::MIN) => 0,
            (_, isize::MAX) => last,
            (None, s) if s > 0 => {
                if bars {
                    top.min(last)
                } else {
                    0
                }
            }
            (None, _) => {
                if bars {
                    (top + shown.max(1) - 1).min(last)
                } else {
                    last
                }
            }
            (Some(m), s) => m.saturating_add_signed(s).min(last),
        };
        self.marker = Some(m);
        if bars && shown > 0 {
            let scroll = &mut self.drawn.scroll;
            if m < scroll.offset.1 {
                scroll.offset.1 = m;
            } else if m >= scroll.offset.1 + shown {
                scroll.offset.1 = m + 1 - shown;
            }
        }
    }

    /// The point nearest across to column `x` of the plot.
    fn nearest(&self, x: u16) -> Option<usize> {
        let plot = self.drawn.plot;
        let ((x0, x1), _) = self.drawn.bounds;
        let points = &self.data.points;
        if points.is_empty() || plot.width == 0 {
            return None;
        }
        let at =
            x0 + (f64::from(x.saturating_sub(plot.x)) + 0.5) / f64::from(plot.width) * (x1 - x0);
        let i = points.partition_point(|p| p.x < at);
        [i.checked_sub(1), (i < points.len()).then_some(i)]
            .into_iter()
            .flatten()
            .min_by(|&a, &b| {
                (points[a].x - at)
                    .abs()
                    .total_cmp(&(points[b].x - at).abs())
            })
    }
}

/// The list of a chart's label, drawn as the catalog's actions menu is: a
/// row per entry (a click takes it), what it holds at the right; `Up`'s
/// entries with a tick box.
pub(crate) fn draw_pick(
    frame: &mut ratatui::Frame<'_>,
    app: &mut crate::app::App,
    pick: crate::chart::Pick,
    selected: usize,
) {
    use super::modal::{Modal, Size, hint};
    use crate::chart::Pick;
    let choices = app.tabs[app.tab].results().chart.choices(pick);
    let ticks = pick == Pick::Up;
    let label = |c: &crate::chart::Choice| {
        if ticks {
            format!("[{}] {}", if c.chosen { "x" } else { " " }, c.label)
        } else {
            c.label.clone()
        }
    };
    let width = choices
        .iter()
        .map(|c| label(c).width() + c.hint.width() + 6)
        .chain([34])
        .max()
        .unwrap_or(34)
        .min(usize::from(u16::MAX)) as u16;
    let height = u16::try_from(choices.len().max(1))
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
    let title = match pick {
        Pick::Across => "Across: what runs along the chart",
        Pick::Up => "Up: the numbers drawn",
        Pick::As => "As",
    };
    let (_, inner) = Modal::new(title, Size::Fit(width, height.min(30)))
        .hints(hints)
        .draw(frame, app);
    let theme = app.theme.clone();
    let buf = frame.buffer_mut();
    app.areas.menu_rows.clear();
    if choices.is_empty() {
        let mut x = inner.x;
        let row = Rect::new(inner.x, inner.y, inner.width, 1.min(inner.height));
        put(buf, &mut x, row, " Nothing to choose here", theme.dim);
        return;
    }
    let rows = usize::from(inner.height);
    let selected = selected.min(choices.len() - 1);
    let offset = selected.saturating_sub(rows.saturating_sub(1));
    for (n, c) in choices.iter().enumerate().skip(offset).take(rows) {
        let y = inner.y + (n - offset) as u16;
        let rect = Rect::new(inner.x, y, inner.width, 1);
        let mut x = inner.x + 1;
        let style = if c.chosen && !ticks {
            theme.key
        } else {
            Style::default()
        };
        // The name is cut with `…` to keep the column of what each holds,
        // unless that would leave the name almost nothing.
        let hint_w = c.hint.width();
        let room = usize::from(inner.width).saturating_sub(1 + 2 + hint_w + 1);
        let show_hint = hint_w > 0 && room >= 8;
        let text = if show_hint {
            cut(&label(c), room)
        } else {
            label(c)
        };
        put(buf, &mut x, rect, &text, style);
        if show_hint {
            let mut hx = inner.right().saturating_sub(hint_w as u16 + 1);
            put(buf, &mut hx, rect, c.hint, theme.dim);
        }
        if n == selected {
            buf.set_style(rect, theme.list_selected);
        }
        app.areas.menu_rows.push((rect, n));
    }
    super::list_scrollbar(
        buf,
        Rect::new(inner.right(), inner.y, 1, inner.height),
        (choices.len(), offset, rows),
        &theme,
    );
}

/// Writes `text` at `x` on `row`, cut at the row's end, and moves `x`
/// past it.
fn put(buf: &mut Buffer, x: &mut u16, row: Rect, text: &str, style: Style) {
    let room = usize::from(row.right().saturating_sub(*x));
    if room == 0 || text.is_empty() {
        return;
    }
    let (end, _) = buf.set_stringn(*x, row.y, text, room, style);
    *x = end.min(row.right());
}

impl PaneView for Chart {
    /// Not used: the chart sits under the grid's title (rows, filter,
    /// time), which `draw_results` draws for both.
    fn title(&self, _theme: &Theme) -> Vec<Span<'static>> {
        vec![Span::raw(" [3] Results ")]
    }

    fn scope(&self) -> Scope {
        Scope::Chart
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme) {
        self.drawn.area = area;
        self.drawn.body = Rect::default();
        self.drawn.plot = Rect::default();
        self.drawn.labels.clear();
        if area.is_empty() {
            return;
        }
        if area.width < MIN_WIDTH || area.height < MIN_HEIGHT {
            buf.set_stringn(
                area.x,
                area.y,
                "Too small for a chart",
                usize::from(area.width),
                theme.dim,
            );
            return;
        }
        // What is drawn, each label a click away; then the values at the
        // marker.
        self.render_labels(Rect::new(area.x, area.y, area.width, 1), buf, theme);
        self.render_readout(Rect::new(area.x, area.y + 1, area.width, 1), buf, theme);
        let body = Rect::new(area.x, area.y + 2, area.width, area.height - 2);
        self.drawn.body = body;
        let Some(settings) = &self.settings else {
            return;
        };
        if settings.up.is_empty() || self.data.points.is_empty() {
            let why = if settings.up.is_empty() {
                "Nothing up: choose a number column"
            } else {
                "No rows to draw"
            };
            buf.set_stringn(body.x, body.y, why, usize::from(body.width), theme.dim);
            return;
        }
        match settings.shape {
            Shape::Bars => self.render_bars(body, buf, theme),
            Shape::Lines => self.render_lines(body, buf, theme),
        }
    }

    fn bars(&self) -> [Option<Bar>; 2] {
        match self.settings.as_ref().map(|s| s.shape) {
            Some(Shape::Bars) => [self.drawn.scroll.bars(self.bars_content())[0], None],
            _ => [None, None],
        }
    }

    fn scroll_by(&mut self, _dx: isize, dy: isize) {
        let content = self.bars_content();
        self.drawn.scroll.by(0, dy, content);
    }

    fn jump(&mut self, axis: Axis, index: usize) {
        if axis == Axis::Rows {
            let content = self.bars_content();
            self.drawn.scroll.jump(axis, index, content);
        }
    }

    /// `h`/`l` and the arrows move the marker point to point (bars: `j`/`k`
    /// and ↑↓ too, and the page keys); `g`/`G` to the first and last;
    /// `Enter` goes to its row in the grid; `a`, `u`, `m` open the lists of
    /// the three labels; `p` goes back to the grid.
    fn on_key(&mut self, key: &KeyEvent) -> Handled {
        let bars = self.settings.as_ref().map(|s| s.shape) == Some(Shape::Bars);
        if !key.modifiers.difference(KeyModifiers::SHIFT).is_empty() {
            // Ctrl+D/U page through bars; other chords are the app's.
            let page = self.drawn.scroll.viewport.1.max(2) as isize - 1;
            return match key.code {
                KeyCode::Char('d') if bars && crate::keys::cmd(key) => {
                    self.move_marker(page);
                    Handled::Yes
                }
                KeyCode::Char('u') if bars && crate::keys::cmd(key) => {
                    self.move_marker(-page);
                    Handled::Yes
                }
                _ => Handled::No,
            };
        }
        let page = self.drawn.scroll.viewport.1.max(2) as isize - 1;
        let step = match key.code {
            KeyCode::Left | KeyCode::Char('h') => Some(-1),
            KeyCode::Right | KeyCode::Char('l') => Some(1),
            KeyCode::Up | KeyCode::Char('k') if bars => Some(-1),
            KeyCode::Down | KeyCode::Char('j') if bars => Some(1),
            KeyCode::PageUp if bars => Some(-page),
            KeyCode::PageDown | KeyCode::Char(' ') if bars => Some(page),
            KeyCode::Home | KeyCode::Char('g' | '0' | '^') => Some(isize::MIN),
            KeyCode::End | KeyCode::Char('G' | '$') => Some(isize::MAX),
            _ => None,
        };
        if let Some(step) = step {
            self.move_marker(step);
            return Handled::Yes;
        }
        match key.code {
            KeyCode::Char('p') => Handled::Do(Action::ToggleChart),
            KeyCode::Char('a') => Handled::Do(Action::ChartAcross),
            KeyCode::Char('u') => Handled::Do(Action::ChartUp),
            KeyCode::Char('m') => Handled::Do(Action::ChartAs),
            KeyCode::Enter => Handled::Do(Action::ChartRow),
            KeyCode::Esc if self.marker.is_some() => {
                self.marker = None;
                Handled::Yes
            }
            KeyCode::Char(c) if GRID_ONLY.contains(c) || c == ' ' => Handled::Yes,
            KeyCode::Up | KeyCode::Down | KeyCode::PageUp | KeyCode::PageDown => Handled::Yes,
            _ => Handled::No,
        }
    }

    /// A label opens its list; a click on a bar, or on the plot (the
    /// nearest point across), puts the marker there, and a double-click
    /// goes to that row in the grid. Every click on the chart is the
    /// chart's: none reaches the grid underneath, which isn't drawn.
    fn on_click(&mut self, _area: Rect, x: u16, y: u16, double: bool) -> Handled {
        let at = ratatui::layout::Position::new(x, y);
        if let Some(&(_, action)) = self.drawn.labels.iter().find(|(r, _)| r.contains(at)) {
            return Handled::Do(action);
        }
        let marked = match self.settings.as_ref().map(|s| s.shape) {
            Some(Shape::Bars) if self.drawn.body.contains(at) => {
                let i = self.drawn.scroll.offset.1 + usize::from(y - self.drawn.body.y);
                (i < self.data.points.len()).then_some(i)
            }
            Some(Shape::Lines) if self.drawn.plot.contains(at) => self.nearest(x),
            _ => None,
        };
        if let Some(m) = marked {
            self.marker = Some(m);
            if double {
                return Handled::Do(Action::ChartRow);
            }
        }
        Handled::Yes
    }
}

/// The chart drawn on its own, from a result set, into a buffer.
#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::chart::Settings;
    use crate::ui::results::Results;
    use tablecli_core::{Column, Value};

    /// A result set of `columns` (`name:type`) and `rows`, its chart shown;
    /// `settings` chosen by hand, else guessed.
    pub(crate) fn charted(
        columns: &[&str],
        rows: Vec<Vec<Value>>,
        settings: Option<Settings>,
    ) -> Results {
        let mut r = Results::default();
        r.set_columns(
            columns
                .iter()
                .map(|c| {
                    let (name, ty) = c.split_once(':').unwrap_or((c, ""));
                    Column::new(name, ty)
                })
                .collect(),
        );
        r.append(rows.into_iter().map(Vec::into_boxed_slice).collect());
        r.chart.shown = true;
        if let Some(s) = settings {
            r.chart.settings = Some(s);
            r.chart.by_hand = true;
        }
        r.sync_chart();
        r
    }

    pub(crate) fn render_with(r: &mut Results, w: u16, h: u16, theme: &Theme) -> Buffer {
        r.sync_chart();
        let area = Rect::new(0, 0, w, h);
        let mut buf = Buffer::empty(area);
        r.chart.render(area, &mut buf, theme);
        buf
    }

    pub(crate) fn render(r: &mut Results, w: u16, h: u16) -> Buffer {
        render_with(r, w, h, &Theme::default())
    }

    pub(crate) fn lines(buf: &Buffer) -> Vec<String> {
        (0..buf.area.height)
            .map(|y| {
                (0..buf.area.width)
                    .map(|x| buf[(x, y)].symbol())
                    .collect::<String>()
                    .trim_end()
                    .to_owned()
            })
            .collect()
    }

    /// Every cell holds printable text: nothing a terminal would act on.
    pub(crate) fn assert_printable(buf: &Buffer) {
        for y in 0..buf.area.height {
            for x in 0..buf.area.width {
                let sym = buf[(x, y)].symbol();
                assert!(
                    !sym.chars().any(char::is_control),
                    "control character at ({x}, {y}): {sym:?}"
                );
            }
        }
    }

    fn row(name: &str, n: f64) -> Vec<Value> {
        vec![Value::text(name), Value::Float(n)]
    }

    fn bar_len(line: &str) -> usize {
        line.chars().filter(|c| *c == '█').count()
    }

    #[test]
    fn a_bar_per_row_with_its_name_and_number() {
        let mut r = charted(
            &["country:text", "total:real"],
            vec![
                row("France", 1_200_000.0),
                row("Chile", 600_000.0),
                row("Laos", 300.0),
                row("France", 300_000.0),
            ],
            None,
        );
        let s = r.chart.settings.clone().expect("guessed");
        assert_eq!(s.shape, Shape::Bars);
        let buf = render(&mut r, 60, 10);
        let l = lines(&buf);
        // Two rows of labels first; then one row per row of the grid, in its
        // order, with no adding up of the two Frances.
        assert!(l[2].starts_with("France "), "{l:#?}");
        assert!(l[2].ends_with("1.2M"), "{l:#?}");
        assert!(l[3].starts_with("Chile"));
        assert!(l[3].ends_with("600k"), "{l:#?}");
        assert!(l[4].ends_with(" 300"));
        assert!(l[5].starts_with("France"), "one bar per row");
        // Lengths in proportion: the largest fills the bars' width.
        let width = 60 - (6 + 1) - 1 - 4;
        assert_eq!(bar_len(&l[2]), width);
        assert_eq!(bar_len(&l[3]), width / 2);
        assert_eq!(bar_len(&l[4]), 0, "a sliver");
        assert!(l[4].contains('▏'), "but not nothing: {}", l[4]);
        // In the theme's first chart colour.
        let x = l[2].find('█').expect("a bar") as u16;
        assert_eq!(
            buf[(x, 2)].fg,
            Theme::default().chart[0].fg.expect("colour")
        );
    }

    #[test]
    fn long_names_are_cut_at_a_third_of_the_width() {
        let name = "a very long name that does not fit at all";
        let mut r = charted(&["name:text", "n:integer"], vec![row(name, 5.0)], None);
        let l = lines(&render(&mut r, 60, 6));
        assert!(l[2].starts_with("a very long name th…"), "{l:#?}");
        let cut_at = l[2].find('…').expect("cut");
        assert_eq!(l[2][..cut_at].chars().count(), 19, "20 columns with the …");
    }

    #[test]
    fn more_bars_than_rows_scroll_and_keep_their_lengths() {
        let rows = (0..50)
            .map(|i| row(&format!("n{i:02}"), i as f64))
            .collect();
        let mut r = charted(&["name:text", "n:integer"], rows, None);
        let l = lines(&render(&mut r, 40, 12));
        assert!(
            l[2].starts_with("n00") && l[11].starts_with("n09"),
            "{l:#?}"
        );
        let len_10 = |l: &[String]| {
            l.iter()
                .find(|s| s.starts_with("n10"))
                .map(|s| bar_len(s))
                .expect("n10 shown")
        };
        assert_eq!(r.chart.bars(), [Some((50, 0, 10)), None], "a scrollbar");
        // The wheel, to the end: nothing is dropped.
        r.chart.scroll_by(0, 10);
        let l = lines(&render(&mut r, 40, 12));
        assert!(l[2].starts_with("n10"), "{l:#?}");
        let at_top = len_10(&l);
        r.chart
            .on_key(&KeyEvent::new(KeyCode::Char('G'), KeyModifiers::NONE));
        let l = lines(&render(&mut r, 40, 12));
        assert!(l[11].starts_with("n49"), "the last bar: {l:#?}");
        r.chart.jump(Axis::Rows, 5);
        let l = lines(&render(&mut r, 40, 12));
        assert_eq!(len_10(&l), at_top, "scaled to every row, not those shown");
        assert!(l[2].starts_with("n05"));
    }

    #[test]
    fn negative_numbers_go_left_of_a_zero_line() {
        let mut r = charted(
            &["name:text", "n:integer"],
            vec![row("up", 10.0), row("down", -10.0), row("none", f64::NAN)],
            None,
        );
        let l = lines(&render(&mut r, 50, 6));
        let zero = |s: &str| s.chars().position(|c| c == '│').expect("zero line");
        let first = |s: &str| s.chars().position(|c| c == '█').expect("bar");
        let last = |s: &str| {
            s.chars()
                .rev()
                .position(|c| c == '█')
                .map(|p| s.chars().count() - 1 - p)
        };
        assert_eq!(zero(&l[3]), zero(&l[4]), "{l:#?}");
        assert!(first(&l[2]) > zero(&l[3]), "up is right of zero");
        assert!(
            last(&l[3]).expect("bar") < zero(&l[3]),
            "down is left of it"
        );
        assert_eq!(
            bar_len(&l[2]),
            bar_len(&l[3]),
            "the same length for the same size"
        );
        assert!(l[3].ends_with("-10"));
        assert!(l[4].ends_with('–'), "NaN: no bar, no number: {}", l[4]);
        assert_eq!(bar_len(&l[4]), 0);
        assert_eq!(r.chart.data.skipped, 1);
    }

    #[test]
    fn hostile_names_and_any_size_draw_safely() {
        let nasty = "a\x1b]0;PWNED\x07b\x1b[31mc\x1b[2Jd\ne\tf\rg\x7fh\u{9b}2Ji";
        let wide = "界".repeat(300);
        let mut r = charted(
            &[&format!("{nasty}:text"), &format!("{wide}:integer")],
            vec![
                vec![Value::text(nasty), Value::Int(3)],
                vec![Value::text(&*wide), Value::Int(-1)],
            ],
            None,
        );
        assert_eq!(
            r.chart.settings.as_ref().map(|s| s.shape),
            Some(Shape::Bars)
        );
        for w in 0..=45 {
            for h in 0..=9 {
                let buf = render(&mut r, w, h);
                assert_printable(&buf);
            }
        }
        let l = lines(&render(&mut r, 15, 10));
        assert_eq!(l[0], "Too small for a");
        let l = lines(&render(&mut r, 40, 5));
        assert_eq!(l[0], "Too small for a chart");
        // Back to a usable size: drawn again.
        let l = lines(&render(&mut r, 40, 10));
        assert!(l[2].starts_with("a�]0;PWNED�b"), "{l:#?}");
    }

    fn day(i: usize) -> Value {
        Value::Date(format!("2026-01-{:02}", i + 1).into())
    }

    /// Cells holding Braille dots, and the colours they are drawn in.
    fn dots(buf: &Buffer) -> (usize, Vec<ratatui::style::Color>) {
        let mut n = 0;
        let mut colours = Vec::new();
        for y in 0..buf.area.height {
            for x in 0..buf.area.width {
                let cell = &buf[(x, y)];
                if cell
                    .symbol()
                    .chars()
                    .any(|c| ('\u{2801}'..='\u{28ff}').contains(&c))
                {
                    n += 1;
                    if !colours.contains(&cell.fg) {
                        colours.push(cell.fg);
                    }
                }
            }
        }
        (n, colours)
    }

    #[test]
    fn a_line_per_column_with_axes_and_a_legend_only_for_several() {
        let rows: Vec<Vec<Value>> = (0..10)
            .map(|i| vec![day(i), Value::Int(i as i64 * 100), Value::Int(50)])
            .collect();
        let one = Settings {
            across: crate::chart::Across::Column(0),
            up: vec![1],
            shape: Shape::Lines,
        };
        let mut r = charted(
            &["day:date", "revenue:int", "orders:int"],
            rows.clone(),
            Some(one),
        );
        let theme = Theme::default();
        let buf = render_with(&mut r, 60, 14, &theme);
        let l = lines(&buf);
        // The greatest value at the top, the least at the bottom, of the
        // axis; dates under it at the ends and the middle.
        assert!(l[2].starts_with("900┤"), "{l:#?}");
        assert!(l[12].starts_with("  0┤"), "{l:#?}");
        assert!(
            l[13].contains("2026-01-01") && l[13].ends_with("2026-01-10"),
            "{l:#?}"
        );
        assert!(l[13].contains("2026-01-05"), "the middle: {l:#?}");
        let (n, colours) = dots(&buf);
        assert!(n > 20, "a line of dots: {l:#?}");
        assert_eq!(colours, [theme.chart[0].fg.expect("colour")]);
        assert!(
            !l.iter().any(|s| s.contains("── revenue")),
            "one line: no legend"
        );

        // Two lines: two colours, a legend with their names.
        let mut r = charted(&["day:date", "revenue:int", "orders:int"], rows, None);
        let buf = render_with(&mut r, 60, 14, &theme);
        let l = lines(&buf);
        assert!(
            l[13].contains("── revenue") && l[13].contains("── orders"),
            "{l:#?}"
        );
        let (_, colours) = dots(&buf);
        assert_eq!(colours.len(), 2, "{colours:?}");
    }

    #[test]
    fn axis_labels_are_rounded_to_what_the_axis_shows() {
        // A sine from -100 to 100, as floats give it: the middle of the axis
        // computes as -0.000001.
        let rows: Vec<Vec<Value>> = [-100.000_001, 99.999_999, 0.5]
            .iter()
            .enumerate()
            .map(|(i, &y)| vec![Value::Float(i as f64 * 1e-7), Value::Float(y)])
            .collect();
        let mut r = charted(&["x:real", "y:real"], rows, None);
        let l = lines(&render(&mut r, 50, 12));
        assert!(!l.iter().any(|s| s.contains("0.000")), "{l:#?}");
        assert!(l[2].starts_with(" 100┤"), "{l:#?}");
        assert!(l.iter().any(|s| s.starts_with("   0┤")), "{l:#?}");
        assert!(l[10].starts_with("-100┤"), "{l:#?}");
        // Across too, at the axis' own precision.
        assert!(l[11].contains("1e-7") && l[11].ends_with("2e-7"), "{l:#?}");
    }

    /// Across the row's position, only rows are labelled: one row is a
    /// single `1`, never `0.5 · 1 · 1.5`; between two rows, nothing.
    #[test]
    fn positions_are_labelled_only_where_rows_are() {
        let across = |n: i64| -> String {
            let mut r = charted(
                &["n:int"],
                (0..n).map(|i| vec![Value::Int(i)]).collect(),
                None,
            );
            let l = lines(&render(&mut r, 40, 10));
            l[9].clone()
        };
        let one = across(1);
        assert_eq!(one.split_whitespace().collect::<Vec<_>>(), ["1"], "{one:?}");
        let at = one.find('1').expect("labelled");
        assert!(
            (18..=24).contains(&at),
            "in the middle, where the row is: {one:?}"
        );
        assert_eq!(across(2).split_whitespace().collect::<Vec<_>>(), ["1", "2"]);
        assert_eq!(across(4).split_whitespace().collect::<Vec<_>>(), ["1", "4"]);
        assert_eq!(
            across(5).split_whitespace().collect::<Vec<_>>(),
            ["1", "3", "5"]
        );
    }

    #[test]
    fn a_line_runs_in_the_order_across_whatever_the_grid_shows() {
        let rows: Vec<Vec<Value>> = [3, 0, 2, 1]
            .iter()
            .map(|&i| vec![day(i), Value::Int(i as i64 * i as i64)])
            .collect();
        let mut r = charted(&["day:date", "n:int"], rows, None);
        let before = lines(&render(&mut r, 50, 12));
        r.sort_column(1);
        r.sort_column(1);
        let after = lines(&render(&mut r, 50, 12));
        assert_eq!(
            before, after,
            "sorted descending in the grid, the same line"
        );
        let order: Vec<usize> = r.chart.data.points.iter().map(|p| p.row).collect();
        assert_eq!(order, [3, 2, 1, 0], "shown rows, by day");
    }

    /// Text of months (`2024-01`, as `strftime('%Y-%m', …)` gives) draws a
    /// line over time, labelled as months.
    #[test]
    fn text_of_months_draws_a_line_labelled_by_month() {
        let rows: Vec<Vec<Value>> = (1..=12)
            .map(|m| vec![Value::text(format!("2024-{m:02}")), Value::Int(m * 10)])
            .collect();
        let mut r = charted(&["month:", "revenue:"], rows, None);
        assert_eq!(
            r.chart.settings.as_ref().map(|s| s.shape),
            Some(Shape::Lines),
            "lines, not bars"
        );
        let l = lines(&render(&mut r, 50, 10));
        assert!(
            l[9].starts_with("    2024-01") || l[9].contains(" 2024-01"),
            "{l:#?}"
        );
        assert!(l[9].ends_with("2024-12"), "{l:#?}");
        assert!(!l[9].contains("2024-01-01"), "months, not days: {l:#?}");
    }

    #[test]
    fn axis_labels_take_the_shortest_form_of_time() {
        let ts = |texts: &[&str]| -> Vec<Vec<Value>> {
            texts
                .iter()
                .enumerate()
                .map(|(i, t)| vec![Value::TimestampTz((*t).into()), Value::Int(i as i64)])
                .collect()
        };
        // The same day: times.
        let mut r = charted(
            &["at:timestamptz", "n:int"],
            ts(&["2026-01-01 09:00:00+00", "2026-01-01 17:00:00+00"]),
            None,
        );
        let l = lines(&render(&mut r, 50, 10));
        assert!(l[9].contains("09:00") && l[9].ends_with("17:00"), "{l:#?}");
        // Within an hour: to the minute; the zone is placed by the instant.
        let mut r = charted(
            &["at:timestamptz", "n:int"],
            ts(&["2026-01-01 10:00:00+01", "2026-01-01 09:30:00Z"]),
            None,
        );
        let l = lines(&render(&mut r, 50, 10));
        assert!(l[9].contains("09:00") && l[9].ends_with("09:30"), "{l:#?}");
    }

    #[test]
    fn a_line_of_numbers_or_positions_and_lines_at_every_size() {
        let mut r = charted(
            &["x:real", "y:real", "z:real"],
            vec![
                vec![Value::Float(1.0), Value::Float(2.0), Value::Null],
                vec![Value::Float(2.0), Value::Float(f64::NAN), Value::Float(1.0)],
                vec![Value::Float(3.0), Value::Float(1.0), Value::Float(5.0)],
            ],
            None,
        );
        let s = r.chart.settings.clone().expect("guessed");
        assert_eq!(
            (s.across, s.up.clone()),
            (crate::chart::Across::Column(0), vec![1, 2])
        );
        let l = lines(&render(&mut r, 40, 10));
        assert!(
            l[8].trim_start().starts_with('1') && l[8].ends_with('3'),
            "{l:#?}"
        );
        assert_eq!(r.chart.data.skipped, 1);
        for w in 0..=45 {
            for h in 0..=12 {
                assert_printable(&render(&mut r, w, h));
            }
        }
        // One number: across is the row's position, counted from 1.
        let mut r = charted(
            &["n:int"],
            (0..5).map(|i| vec![Value::Int(i)]).collect(),
            None,
        );
        let l = lines(&render(&mut r, 40, 10));
        assert!(l[9].contains('1') && l[9].ends_with('5'), "{l:#?}");
        // One row, only nulls: drawn without a panic, nothing to read.
        let mut r = charted(&["n:int"], vec![vec![Value::Int(7)]], None);
        let l = lines(&render(&mut r, 40, 10));
        assert!(l[2].contains('┤'), "{l:#?}");
        let mut r = charted(&["n:int"], vec![vec![Value::Null], vec![Value::Null]], None);
        assert!(r.chart.offered(), "typed int: a chart, with nothing in it");
        render(&mut r, 40, 10);
    }

    #[test]
    fn a_hundred_thousand_points_draw_quickly() {
        let rows = (0..100_000)
            .map(|i| vec![Value::Int(i), Value::Float(((i % 977) as f64).sin())])
            .collect();
        let mut r = charted(&["x:int", "y:real"], rows, None);
        let started = std::time::Instant::now();
        render(&mut r, 200, 50);
        let first = started.elapsed();
        let started = std::time::Instant::now();
        for _ in 0..50 {
            render(&mut r, 200, 50);
        }
        let frames = started.elapsed();
        assert!(first < std::time::Duration::from_secs(2), "first {first:?}");
        assert!(
            frames < std::time::Duration::from_secs(1),
            "50 frames {frames:?}"
        );
    }

    #[test]
    fn a_hundred_thousand_bars_draw_quickly() {
        let rows = (0..100_000)
            .map(|i| row(&format!("row {i}"), (i % 977) as f64))
            .collect();
        let mut r = charted(&["name:text", "n:integer"], rows, None);
        let started = std::time::Instant::now();
        render(&mut r, 120, 40);
        let first = started.elapsed();
        let started = std::time::Instant::now();
        for i in 0..50 {
            r.chart.scroll_by(0, i * 1_000);
            render(&mut r, 120, 40);
        }
        let frames = started.elapsed();
        // The first frame reads every row once; the next ones draw only
        // the rows on screen. Loose bounds for a busy debug build.
        assert!(first < std::time::Duration::from_secs(2), "first {first:?}");
        assert!(
            frames < std::time::Duration::from_secs(1),
            "50 frames {frames:?}"
        );
    }
}

/// The chart in the app: the switch, its keys and commands, its state per
/// result set and across runs.
#[cfg(test)]
pub(crate) mod app_tests {
    use crossterm::event::{
        Event, KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
    };
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use tablecli_core::{Column, Value};

    use crate::actions::Scope;
    use crate::app::{App, Focus, Outcome, Overlay};
    use ratatui::layout::Rect;

    /// The app drawn on a test terminal.
    pub(crate) struct Screen {
        pub(crate) app: App,
        pub(crate) term: Terminal<TestBackend>,
    }

    impl Screen {
        pub(crate) fn new(width: u16, height: u16) -> Self {
            let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
            let mut app = App::new(
                tx,
                None,
                None,
                std::sync::Arc::new(tablecli_store::MemoryStore::default()),
            );
            app.dismiss_overlays();
            app.set_focus(Focus::Results);
            Self {
                app,
                term: Terminal::new(TestBackend::new(width, height)).expect("terminal"),
            }
        }

        /// Gives the shown tab a result set: `columns` as `name:type`.
        pub(crate) fn result(&mut self, columns: &[&str], rows: Vec<Vec<Value>>) {
            let tab = &mut self.app.tabs[self.app.tab];
            let columns = columns
                .iter()
                .map(|c| {
                    let (name, ty) = c.split_once(':').unwrap_or((c, ""));
                    Column::new(name, ty)
                })
                .collect();
            let statement = if tab.results().has_result_set() {
                tab.result_sets().0.len()
            } else {
                0
            };
            tab.begin_result_set(statement, columns);
            tab.streaming()
                .append(rows.into_iter().map(Vec::into_boxed_slice).collect());
        }

        pub(crate) fn draw(&mut self) {
            let app = &mut self.app;
            self.term.draw(|f| crate::ui::draw(f, app)).expect("draw");
        }

        pub(crate) fn row(&self, y: u16) -> String {
            let b = self.term.backend().buffer();
            (0..b.area.width).map(|x| b[(x, y)].symbol()).collect()
        }

        pub(crate) fn screen(&self) -> String {
            let h = self.term.backend().buffer().area.height;
            (0..h)
                .map(|y| self.row(y).trim_end().to_owned())
                .collect::<Vec<_>>()
                .join("\n")
        }

        /// Where `text` starts on screen (text of single-width characters).
        pub(crate) fn find(&self, text: &str) -> Option<(u16, u16)> {
            let h = self.term.backend().buffer().area.height;
            (0..h).find_map(|y| {
                let line = self.row(y);
                let at = line.find(text)?;
                Some((line[..at].chars().count() as u16, y))
            })
        }

        pub(crate) fn click_at(&mut self, x: u16, y: u16) {
            for kind in [
                MouseEventKind::Down(MouseButton::Left),
                MouseEventKind::Up(MouseButton::Left),
            ] {
                self.app.on_event(Event::Mouse(MouseEvent {
                    kind,
                    column: x,
                    row: y,
                    modifiers: KeyModifiers::NONE,
                }));
            }
            self.draw();
        }

        /// Clicks the first cell of `text`.
        pub(crate) fn click(&mut self, text: &str) {
            let (x, y) = self
                .find(text)
                .unwrap_or_else(|| panic!("{text:?} not on screen:\n{}", self.screen()));
            self.click_at(x, y);
        }

        pub(crate) fn key(&mut self, code: KeyCode) {
            self.app
                .on_event(Event::Key(KeyEvent::new(code, KeyModifiers::NONE)));
            self.draw();
        }

        pub(crate) fn command(&mut self, text: &str) {
            self.app.run_command(text);
            self.draw();
        }

        pub(crate) fn charted(&self) -> bool {
            self.app.tabs[self.app.tab].chart_shown()
        }
    }

    /// Days and amounts: a time column and two numbers.
    pub(crate) fn sales(n: usize) -> Vec<Vec<Value>> {
        (0..n)
            .map(|i| {
                vec![
                    Value::Date(format!("2026-01-{:02}", i % 28 + 1).into()),
                    Value::Int(i as i64 * 10),
                    Value::Float(i as f64 / 2.0),
                ]
            })
            .collect()
    }

    pub(crate) const SALES: &[&str] = &["day:date", "revenue:integer", "orders:real"];

    #[test]
    fn the_switch_is_offered_only_with_a_number_column_and_works_by_mouse() {
        let mut s = Screen::new(100, 30);
        s.result(
            &["name:text", "day:date"],
            vec![vec![Value::text("a"), Value::Date("2026-01-01".into())]],
        );
        s.draw();
        assert!(s.find(" Grid │ Chart ").is_none(), "{}", s.screen());
        s.command("chart");
        assert!(!s.charted());
        assert!(
            matches!(&s.app.status, Some(Outcome::Error(e)) if e.contains("No number column")),
            "{:?}",
            s.app.status
        );

        let mut s = Screen::new(100, 30);
        s.result(SALES, sales(5));
        s.draw();
        // At the right end of the results pane's title.
        let (x, y) = s.find(" Grid │ Chart ").expect("the switch");
        assert_eq!(y, s.app.areas.results.y, "{}", s.screen());
        assert_eq!(x + 14 + 2, s.app.areas.results.right(), "at the right end");
        // Highlighted: the one shown.
        let bg = s.app.theme.tab_active.bg.expect("bg");
        assert_eq!(s.term.backend().buffer()[(x + 1, y)].bg, bg);
        // The mouse only: Chart, then Grid.
        s.click("Chart ");
        assert!(s.charted(), "{}", s.screen());
        assert_eq!(s.app.scope(), Scope::Chart);
        assert_eq!(
            s.term.backend().buffer()[(x + 8, y)].bg,
            bg,
            "Chart highlighted"
        );
        s.click("Grid ");
        assert!(!s.charted());
        assert_eq!(s.app.scope(), Scope::Results);
    }

    #[test]
    fn a_key_and_commands_switch_too_and_the_hint_bar_says_so() {
        let mut s = Screen::new(160, 30);
        s.result(SALES, sales(5));
        s.draw();
        assert!(s.find("Chart (p)").is_some(), "{}", s.screen());
        s.key(KeyCode::Char('p'));
        assert!(s.charted());
        assert!(s.find("Grid (p)").is_some(), "{}", s.screen());
        s.key(KeyCode::Char('p'));
        assert!(!s.charted());
        s.command("chart");
        assert!(s.charted());
        s.command("grid");
        assert!(!s.charted());
        s.command("plot");
        assert!(s.charted());
    }

    #[test]
    fn each_result_set_has_its_own_switch() {
        let mut s = Screen::new(100, 30);
        s.result(SALES, sales(3));
        s.result(&["n:integer"], vec![vec![Value::Int(1)]]);
        s.draw();
        assert_eq!(s.app.tabs[0].page(), 1);
        s.key(KeyCode::Char('p'));
        assert!(s.charted());
        s.key(KeyCode::Char('J'));
        assert_eq!(s.app.tabs[0].page(), 0, "J goes on working from a chart");
        assert!(!s.charted(), "the first page is still a grid");
        s.key(KeyCode::Char('K'));
        assert!(s.charted(), "the second still a chart");
    }

    #[test]
    fn grid_keys_do_nothing_on_a_chart_and_export_still_works() {
        let mut s = Screen::new(100, 30);
        s.result(SALES, sales(5));
        s.draw();
        s.key(KeyCode::Char('p'));
        for c in "jjlaedDuxsVfrX".chars() {
            s.key(KeyCode::Char(c));
        }
        s.key(KeyCode::Enter);
        let r = s.app.tabs[0].results();
        assert_eq!(r.pending().count(), 0, "no edits");
        assert_eq!(
            (r.cursor_row(), r.cursor_col()),
            (0, 0),
            "the grid didn't move"
        );
        assert!(r.hidden_names().is_empty());
        assert!(!r.is_viewed(), "not sorted");
        assert!(s.app.overlay.is_none(), "{:?}", s.app.overlay);
        assert!(s.charted());
        // Export and copy are the result's.
        s.key(KeyCode::Char('E'));
        assert!(matches!(s.app.overlay, Some(Overlay::Export { .. })));
        s.key(KeyCode::Esc);
        s.key(KeyCode::Char('C'));
        assert!(matches!(s.app.overlay, Some(Overlay::CopyAs)));
        s.key(KeyCode::Esc);
        // A click on the chart doesn't select a cell of the grid.
        let area = s.app.areas.results;
        s.click_at(area.x + 10, area.y + 6);
        assert_eq!(s.app.tabs[0].results().cursor_row(), 0);
        // Global keys still work, and the menu lists the chart's keys.
        s.key(KeyCode::Char('?'));
        assert!(matches!(s.app.overlay, Some(Overlay::Keys { .. })));
        let menu = s.screen();
        assert!(menu.contains("─── Chart"), "{menu}");
        assert!(
            !menu.contains("Edit the cell"),
            "the grid's keys aren't listed"
        );
    }

    #[test]
    fn the_chart_draws_the_rows_the_grid_shows_as_they_arrive() {
        let mut s = Screen::new(100, 30);
        s.result(SALES, sales(10));
        s.key(KeyCode::Char('p'));
        let points = |s: &Screen| s.app.tabs[0].results().chart.data.points.len();
        assert_eq!(points(&s), 10);
        s.app.tabs[0]
            .streaming()
            .append(sales(5).into_iter().map(Vec::into_boxed_slice).collect());
        s.draw();
        assert_eq!(points(&s), 15, "drawn again as rows come");
        s.app.tabs[0].results_mut().set_filter("revenue > 60");
        s.draw();
        assert_eq!(points(&s), 3, "the grid's filter is the chart's");
    }

    fn settings(s: &Screen) -> crate::chart::Settings {
        s.app.tabs[s.app.tab]
            .results()
            .chart
            .settings
            .clone()
            .expect("settings")
    }

    /// Everything about choosing, with the mouse only.
    #[test]
    fn the_three_labels_choose_by_mouse() {
        use crate::chart::{Across, Shape};
        let mut s = Screen::new(120, 34);
        s.result(SALES, sales(10));
        s.draw();
        s.click("Chart ");
        assert!(s.find("Across: day ▾").is_some(), "{}", s.screen());
        assert!(s.find("Up: revenue, orders ▾").is_some(), "{}", s.screen());
        assert!(s.find("As: lines ▾").is_some());
        // Across: a list like the catalog's menu; a click picks and closes.
        s.click("Across: day");
        assert!(matches!(s.app.overlay, Some(Overlay::ChartPick { .. })));
        assert!(s.find("the row's position").is_some(), "{}", s.screen());
        s.click("the row's position");
        assert!(s.app.overlay.is_none());
        assert_eq!(settings(&s).across, Across::Position);
        assert!(s.find("Across: row ▾").is_some(), "{}", s.screen());
        // Up: a click ticks or unticks, the list stays open.
        s.click("Up: revenue");
        assert!(s.find("[x] revenue").is_some(), "{}", s.screen());
        s.click("[x] orders");
        assert_eq!(settings(&s).up, vec![1]);
        assert!(matches!(s.app.overlay, Some(Overlay::ChartPick { .. })));
        s.click("close");
        assert!(s.app.overlay.is_none(), "{}", s.screen());
        // As: bars.
        s.click("As: lines");
        s.click("bars");
        assert_eq!(settings(&s).shape, Shape::Bars);
        assert!(s.app.tabs[0].results().chart.by_hand);
        // A click on a bar marks it; a double-click goes to its row.
        let body = s.app.tabs[0].results().chart.drawn.body;
        s.click_at(body.x + 3, body.y + 4);
        assert_eq!(s.app.tabs[0].results().chart.marker, Some(4));
        assert!(s.find("row 5").is_some(), "{}", s.screen());
        s.click_at(body.x + 3, body.y + 4);
        assert!(!s.charted(), "a double-click: the grid");
        assert_eq!(s.app.tabs[0].results().cursor_row(), 4);
    }

    #[test]
    fn keys_choose_and_read_values() {
        use crate::chart::Shape;
        let mut s = Screen::new(120, 34);
        let mut rows = sales(10);
        rows[3][1] = Value::Decimal("1234567.891".into());
        s.result(SALES, rows);
        s.key(KeyCode::Char('p'));
        // `u`: Space ticks, Enter closes.
        s.key(KeyCode::Char('u'));
        assert!(matches!(s.app.overlay, Some(Overlay::ChartPick { .. })));
        s.key(KeyCode::Char(' '));
        s.key(KeyCode::Enter);
        assert!(s.app.overlay.is_none());
        assert_eq!(settings(&s).up, vec![2], "revenue unticked");
        // `m`: Enter picks.
        s.key(KeyCode::Char('m'));
        s.key(KeyCode::Char('j'));
        s.key(KeyCode::Enter);
        assert_eq!(settings(&s).shape, Shape::Bars);
        s.key(KeyCode::Char('m'));
        s.key(KeyCode::Char('k'));
        s.key(KeyCode::Enter);
        assert_eq!(settings(&s).shape, Shape::Lines);
        // The list opens on the column drawn; revenue is above it.
        s.key(KeyCode::Char('u'));
        s.key(KeyCode::Char('k'));
        s.key(KeyCode::Char(' '));
        s.key(KeyCode::Esc);
        assert_eq!(settings(&s).up, vec![1, 2]);
        // `a`: the row's position, then back to the day.
        s.key(KeyCode::Char('a'));
        s.key(KeyCode::Char('g'));
        s.key(KeyCode::Enter);
        assert_eq!(settings(&s).across, crate::chart::Across::Position);
        s.key(KeyCode::Char('a'));
        s.key(KeyCode::Char('j'));
        s.key(KeyCode::Enter);
        assert_eq!(settings(&s).across, crate::chart::Across::Column(0));
        // The marker: l from none is the first point; values exact.
        assert!(
            s.find("or a click reads a value").is_some(),
            "{}",
            s.screen()
        );
        for _ in 0..4 {
            s.key(KeyCode::Char('l'));
        }
        let read = s.row(s.app.tabs[0].results().chart.drawn.area.y + 1);
        assert!(read.contains("day 2026-01-04"), "{read}");
        assert!(read.contains("revenue 1234567.891"), "exact: {read}");
        assert!(read.contains("orders 1.5"), "{read}");
        s.key(KeyCode::Char('h'));
        s.key(KeyCode::Left);
        assert_eq!(s.app.tabs[0].results().chart.marker, Some(1));
        s.key(KeyCode::End);
        assert_eq!(s.app.tabs[0].results().chart.marker, Some(9));
        // A click on the plot: the nearest point across.
        let plot = s.app.tabs[0].results().chart.drawn.plot;
        s.click_at(plot.x, plot.y + 2);
        assert_eq!(s.app.tabs[0].results().chart.marker, Some(0));
        s.click_at(plot.right() - 1, plot.y + 2);
        assert_eq!(s.app.tabs[0].results().chart.marker, Some(9));
        // Enter: that row in the grid.
        s.key(KeyCode::Enter);
        assert!(!s.charted());
        assert_eq!(s.app.tabs[0].results().cursor_row(), 9);
        // Esc drops the marker; Enter without one says how to put one.
        s.key(KeyCode::Char('p'));
        s.key(KeyCode::Esc);
        assert_eq!(s.app.tabs[0].results().chart.marker, None);
        s.key(KeyCode::Enter);
        assert!(s.charted());
        assert!(matches!(&s.app.status, Some(Outcome::Info(m)) if m.contains("marker")));
    }

    #[test]
    fn bars_follow_the_marker_and_at_most_six_lines_go_up() {
        let mut s = Screen::new(100, 24);
        let rows: Vec<Vec<Value>> = (0..40)
            .map(|i| vec![Value::text(format!("r{i}")), Value::Int(i)])
            .collect();
        s.result(&["name:text", "n:integer"], rows);
        s.key(KeyCode::Char('p'));
        for _ in 0..30 {
            s.key(KeyCode::Char('j'));
        }
        let chart = &s.app.tabs[0].results().chart;
        assert_eq!(chart.marker, Some(29));
        let (top, shown) = (chart.drawn.scroll.offset.1, chart.drawn.scroll.viewport.1);
        assert!((top..top + shown).contains(&29), "scrolled to it");
        assert!(s.find("r29").is_some());
        s.key(KeyCode::Char('g'));
        assert_eq!(s.app.tabs[0].results().chart.drawn.scroll.offset.1, 0);

        let mut s = Screen::new(120, 30);
        let cols = [
            "x:int", "a:int", "b:int", "c:int", "d:int", "e:int", "f:int", "g:int",
        ];
        let row: Vec<Value> = (0..8).map(Value::Int).collect();
        s.result(&cols, vec![row.clone(), row]);
        s.key(KeyCode::Char('p'));
        assert_eq!(settings(&s).up.len(), 6);
        s.key(KeyCode::Char('u'));
        s.key(KeyCode::End);
        s.key(KeyCode::Char(' '));
        assert!(
            matches!(&s.app.status, Some(Outcome::Error(e)) if e.contains("At most 6")),
            "{:?}",
            s.app.status
        );
        assert_eq!(settings(&s).up.len(), 6);
    }

    #[test]
    fn a_narrow_chart_keeps_its_labels_clickable() {
        let mut s = Screen::new(60, 24);
        s.app.show_catalog = false;
        s.result(SALES, sales(5));
        s.key(KeyCode::Char('p'));
        s.app.layout.editor_percent = 30;
        // Zoomed in and out, resized to nothing and back.
        for (w, h) in [(28, 24), (21, 9), (3, 2), (1, 1), (60, 24)] {
            s.term.backend_mut().resize(w, h);
            s.term
                .resize(Rect::new(0, 0, w, h))
                .expect("the test backend doesn't fail");
            s.draw();
        }
        s.term.backend_mut().resize(30, 24);
        s.term.resize(Rect::new(0, 0, 30, 24)).expect("resize");
        s.draw();
        assert!(s.find("Across ▾  Up ▾  As ▾").is_some(), "{}", s.screen());
        s.click("Up ▾");
        assert!(matches!(s.app.overlay, Some(Overlay::ChartPick { .. })));
    }

    /// Why there is no chart fits in the status bar at 80 columns, beside
    /// the hints.
    #[test]
    fn why_there_is_no_chart_fits_at_80_columns() {
        let whole = |s: &Screen, want: &str| {
            let Some(Outcome::Error(message)) = &s.app.status else {
                panic!("{:?}", s.app.status);
            };
            assert!(message.contains(want), "{message}");
            let status = s.row(23);
            assert!(status.contains(message.as_str()), "cut: {status}");
            assert!(status.contains("Quit (q)"), "{status}");
        };
        let mut s = Screen::new(80, 24);
        s.draw();
        s.key(KeyCode::Char('p'));
        whole(&s, "No rows");
        s.result(&["name:text"], vec![vec![Value::text("a")]]);
        s.key(KeyCode::Char('p'));
        whole(&s, "No number column");
    }

    /// A long column name is cut in the lists, so what it holds stays.
    #[test]
    fn long_names_in_the_lists_keep_the_column_of_kinds() {
        let long = format!("{}:integer", "a_very_long_column_name_".repeat(6));
        let mut s = Screen::new(80, 24);
        s.result(
            &["day:date", &long, "n:integer"],
            vec![vec![
                Value::Date("2026-01-01".into()),
                Value::Int(1),
                Value::Int(2),
            ]],
        );
        s.key(KeyCode::Char('p'));
        s.key(KeyCode::Char('u'));
        let rows: Vec<String> = s
            .screen()
            .lines()
            .filter(|l| l.contains("[x]") || l.contains("[ ]"))
            .map(str::to_owned)
            .collect();
        assert_eq!(rows.len(), 2, "{}", s.screen());
        for row in &rows {
            assert!(row.contains("number"), "{row}\n{}", s.screen());
        }
        assert!(rows[0].contains("a_very_long_column_name_a_very") && rows[0].contains('…'));
    }

    /// A narrow pane drops parts of the title whole, the time first, and
    /// never cuts one inside a word nor the switch.
    #[test]
    fn the_title_drops_whole_parts_when_narrow() {
        let parts = [
            "· 10+ rows (limit) ",
            "· chart of the first 10 rows ",
            "· 1 NaN/∞ value left out ",
            "· 18 ms ",
        ];
        let mut seen = Vec::new();
        for width in [60, 70, 80, 90, 100, 110, 120, 140, 200] {
            let mut s = Screen::new(width, 30);
            let mut rows = sales(10);
            rows[2][2] = Value::Float(f64::NAN);
            s.result(SALES, rows);
            let r = s.app.tabs[0].results_mut();
            r.summary = Some(tablecli_core::ExecSummary {
                has_result_set: true,
                rows: 10,
                truncated: true,
                rows_affected: None,
                memory_capped: false,
                messages_dropped: 0,
            });
            r.elapsed = Some(std::time::Duration::from_millis(18));
            s.key(KeyCode::Char('p'));
            let title = s.row(s.app.areas.results.y);
            assert!(title.contains(" Grid │ Chart "), "{width}: {title}");
            assert!(
                title.contains(" [3] Results ") || !title.contains("[3]"),
                "{width}: {title}"
            );
            let present: Vec<bool> = parts
                .iter()
                .map(|p| {
                    let start = &p[..p.char_indices().nth(6).map_or(p.len(), |(i, _)| i)];
                    let whole = title.contains(p.trim_end());
                    assert!(
                        whole || !title.contains(start),
                        "{width}: {p:?} cut in {title}"
                    );
                    whole
                })
                .collect();
            // Dropped in order: the time, the NaN note, which rows.
            for i in 1..parts.len() {
                assert!(
                    !present[i] || present[i - 1],
                    "{width}: {:?} kept over {:?}: {title}",
                    parts[i],
                    parts[i - 1]
                );
            }
            seen.push(present.iter().filter(|p| **p).count());
        }
        assert_eq!(seen.first(), Some(&0), "at 60, only the switch");
        assert_eq!(seen.last(), Some(&4), "at 200, everything");
        assert!(seen.contains(&2) && seen.contains(&3), "{seen:?}");
    }

    #[test]
    fn a_cut_result_says_how_many_rows_the_chart_draws() {
        let mut s = Screen::new(140, 30);
        s.result(SALES, sales(10));
        s.app.tabs[0].results_mut().summary = Some(tablecli_core::ExecSummary {
            has_result_set: true,
            rows: 10,
            truncated: true,
            rows_affected: None,
            memory_capped: false,
            messages_dropped: 0,
        });
        s.key(KeyCode::Char('p'));
        let title = s.row(s.app.areas.results.y);
        assert!(title.contains("chart of the first 10 rows"), "{title}");
    }
}

/// The chart through real runs on SQLite.
#[cfg(all(test, feature = "sqlite"))]
mod run_tests {
    use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
    use tablecli_core::{ObjectKind, ObjectPath};

    use crate::app::{App, Msg};
    use crate::chart::{Across, Settings, Shape};
    use crate::test_support::settle;

    async fn app() -> (App, tokio::sync::mpsc::UnboundedReceiver<Msg>) {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            tx,
            None,
            None,
            std::sync::Arc::new(tablecli_store::MemoryStore::default()),
        );
        let adapter = crate::registry::by_id("sqlite").expect("sqlite");
        let parsed = adapter.parse_target("sqlite::memory:").expect("target");
        app.init_connections(Some(crate::connections::StartTarget::Adhoc(
            adapter, parsed,
        )));
        settle(&mut app, &mut rx).await;
        app.dismiss_overlays();
        (app, rx)
    }

    fn key(app: &mut App, c: char) {
        app.on_event(Event::Key(KeyEvent::new(
            KeyCode::Char(c),
            KeyModifiers::NONE,
        )));
    }

    fn settings(app: &App) -> Option<Settings> {
        app.tabs[app.tab].results().chart.settings.clone()
    }

    #[tokio::test]
    async fn running_again_keeps_the_chart_when_the_columns_are_the_same() {
        let (mut app, mut rx) = app().await;
        let query = "select 'a' as name, 1 as n, 2 as m union all select 'b', 3, 4";
        app.run(vec![query.into()]);
        settle(&mut app, &mut rx).await;
        app.set_focus(crate::app::Focus::Results);
        key(&mut app, 'p');
        assert!(app.tabs[app.tab].chart_shown());
        assert_eq!(
            settings(&app),
            Some(Settings {
                across: Across::Column(0),
                up: vec![1],
                shape: Shape::Bars
            })
        );
        // Chosen by hand: m up, as lines.
        let chosen = Settings {
            across: Across::Position,
            up: vec![1, 2],
            shape: Shape::Lines,
        };
        {
            let chart = &mut app.tabs[app.tab].results_mut().chart;
            chart.settings = Some(chosen.clone());
            chart.by_hand = true;
        }
        app.run(vec![query.into()]);
        settle(&mut app, &mut rx).await;
        assert!(app.tabs[app.tab].chart_shown(), "still a chart");
        assert_eq!(settings(&app), Some(chosen), "and its choices");

        // Other columns: still a chart, guessed again.
        app.run(vec![
            "select '2026-01-01' as t, date('2026-01-02') as d, 5 as total".into(),
        ]);
        settle(&mut app, &mut rx).await;
        assert!(app.tabs[app.tab].chart_shown());
        assert_eq!(
            settings(&app).map(|s| (s.across, s.up, s.shape)),
            Some((Across::Column(0), vec![2], Shape::Lines)),
            "SQLite's dates are text of ISO dates: lines over the first"
        );
        // A result without numbers: the grid.
        app.run(vec!["select 'x' as name".into()]);
        settle(&mut app, &mut rx).await;
        assert!(!app.tabs[app.tab].chart_shown());
        // A run whose second statement fails: the error page is shown, the
        // first page is still a chart (as asked two runs ago).
        app.run(vec!["select 1 as n, 2 as m".into(), "select nope".into()]);
        settle(&mut app, &mut rx).await;
        assert_eq!(app.tabs[app.tab].page(), 1, "the error page");
        assert!(!app.tabs[app.tab].chart_shown());
        assert_eq!(
            app.tabs[app.tab].pane().map(|p| p.scope()),
            Some(crate::actions::Scope::Message)
        );
        app.tabs[app.tab].show_result(0);
        assert!(app.tabs[app.tab].chart_shown());
        assert_eq!(
            app.tabs[app.tab].pane().map(|p| p.scope()),
            Some(crate::actions::Scope::Chart)
        );
        key(&mut app, 'p');
        assert!(!app.tabs[app.tab].chart_shown());
        assert!(app.tabs[app.tab].pane().is_none(), "the grid");
    }

    /// A browsed table loads more rows when the grid's cursor reaches the
    /// end; a chart draws what is loaded and never loads more.
    #[tokio::test]
    async fn a_browsed_table_is_not_loaded_to_draw_it() {
        let (mut app, mut rx) = app().await;
        app.run(vec![
            "create table t(day text, n integer)".into(),
            "with recursive s(i) as (select 1 union all select i + 1 from s where i < 1500) \
             insert into t select date('2026-01-01', '+' || i || ' days'), i from s"
                .into(),
        ]);
        settle(&mut app, &mut rx).await;
        let session = app.active.expect("connected");
        let t = ObjectPath::root()
            .child(ObjectKind::Database, "main")
            .child(ObjectKind::Table, "t");
        app.open_path_in_tab(session, t, "t".into());
        settle(&mut app, &mut rx).await;
        let rows = |app: &App| app.tabs[app.tab].results().row_count();
        assert_eq!(rows(&app), 1001);
        app.set_focus(crate::app::Focus::Results);
        app.tabs[app.tab].results_mut().last_row();
        app.show_chart(true);
        assert!(app.tabs[app.tab].chart_shown());
        key(&mut app, 'G');
        settle(&mut app, &mut rx).await;
        assert_eq!(rows(&app), 1001, "nothing more loaded");
        // Back on the grid, at its end: more rows come, and the chart is
        // kept for the same table.
        app.show_chart(false);
        key(&mut app, 'G');
        settle(&mut app, &mut rx).await;
        assert_eq!(rows(&app), 1500);
        assert!(!app.tabs[app.tab].results().chart.shown);
        app.show_chart(true);
        assert_eq!(
            app.tabs[app.tab].results().chart.data.points.len(),
            1500,
            "drawn from every loaded row"
        );
    }
}
