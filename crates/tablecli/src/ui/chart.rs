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
use crate::chart::{Across, Chart, Shape, human};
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
/// values it left out for being NaN or infinite.
pub(crate) fn title_extra(
    chart: &Chart,
    rows: usize,
    more: bool,
    browse: bool,
    theme: &Theme,
) -> Vec<Span<'static>> {
    let mut out = Vec::new();
    if browse {
        out.push(Span::styled(
            format!("· chart of the {} rows loaded ", thousands(rows)),
            theme.accent,
        ));
    } else if more {
        out.push(Span::styled(
            format!("· chart of the first {} rows ", thousands(rows)),
            theme.accent,
        ));
    }
    let skipped = chart.data.skipped;
    if skipped > 0 {
        out.push(Span::styled(
            format!(
                "· {} NaN/∞ value{} left out ",
                thousands(skipped),
                if skipped == 1 { "" } else { "s" }
            ),
            theme.accent,
        ));
    }
    out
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

    /// In words: what the chart draws.
    fn describe(&self) -> String {
        let Some(s) = &self.settings else {
            return "Nothing to chart yet".into();
        };
        let name = |c: usize| self.names.get(c).cloned().unwrap_or_default();
        let up: Vec<String> = s.up.iter().map(|&c| name(c)).collect();
        let across = match s.across {
            Across::Position => "the row's position".to_owned(),
            Across::Column(c) => name(c),
        };
        format!(
            "{} of {} by {across}{}",
            s.shape.label(),
            if up.is_empty() {
                "nothing yet".to_owned()
            } else {
                up.join(", ")
            },
            if self.data.time { " (time)" } else { "" }
        )
    }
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
        // The first row says what is drawn; the second is kept for the
        // value at the marker.
        buf.set_stringn(
            area.x,
            area.y,
            self.describe(),
            usize::from(area.width),
            theme.dim,
        );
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
            Shape::Lines => {}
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

    fn on_key(&mut self, key: &KeyEvent) -> Handled {
        let bars = self.settings.as_ref().map(|s| s.shape) == Some(Shape::Bars);
        if bars {
            // Bars scroll like the grid (Ctrl+D/U included).
            let content = self.bars_content();
            if !matches!(
                key.code,
                KeyCode::Char('h' | 'l' | 'H' | 'L' | '0' | '^' | '$')
            ) && self.drawn.scroll.key(key, content)
            {
                return Handled::Yes;
            }
        }
        if !key.modifiers.difference(KeyModifiers::SHIFT).is_empty() {
            return Handled::No;
        }
        match key.code {
            KeyCode::Char('p') => Handled::Do(Action::ToggleChart),
            KeyCode::Char(c) if GRID_ONLY.contains(c) => Handled::Yes,
            KeyCode::Up
            | KeyCode::Down
            | KeyCode::Left
            | KeyCode::Right
            | KeyCode::PageUp
            | KeyCode::PageDown
            | KeyCode::Home
            | KeyCode::End
            | KeyCode::Enter => Handled::Yes,
            _ => Handled::No,
        }
    }

    /// Every click on the chart is the chart's: none reaches the grid
    /// underneath, which isn't drawn.
    fn on_click(&mut self, _area: Rect, _x: u16, _y: u16, _double: bool) -> Handled {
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
        // Down a row at a time, a page, to the end: nothing is dropped.
        assert_eq!(
            r.chart
                .on_key(&KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE)),
            Handled::Yes
        );
        r.chart.scroll_by(0, 9);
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
            settings(&app).map(|s| (s.up, s.shape)),
            Some((vec![2], Shape::Bars)),
            "SQLite's dates are text: bars by the first text column"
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
