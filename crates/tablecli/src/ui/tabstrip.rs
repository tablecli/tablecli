//! A row of tabs: the main tab bar above the editor, and the pages of a
//! multi-statement run in the results pane (ADR 0015). One look and one
//! behaviour everywhere: the active tab highlighted and always in view,
//! an optional `×` after each label and `+` at the end, and `‹ N` / `N ›`
//! markers counting the tabs hidden on each side.
//!
//! The strip only draws and says where things are: [`TabStrip::render`]
//! returns hit areas, and each caller maps them to its own actions (and
//! handles the wheel over the strip's area).

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use unicode_width::UnicodeWidthStr;

use super::theme::Theme;

/// One tab: its text (padding included) and a style other than the
/// theme's tab colours, if any (an error page).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TabLabel {
    pub(crate) text: String,
    pub(crate) style: Option<Style>,
}

impl TabLabel {
    pub(crate) fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            style: None,
        }
    }

    #[must_use]
    pub(crate) fn styled(mut self, style: Style) -> Self {
        self.style = Some(style);
        self
    }

    fn width(&self) -> u16 {
        u16::try_from(self.text.width()).unwrap_or(u16::MAX)
    }
}

/// What a click at a hit area means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StripHit {
    /// A tab's label.
    Select(usize),
    /// A tab's `×`.
    Close(usize),
    /// The `+` at the end.
    Add,
    /// A `‹ N` / `N ›` marker: the nearest hidden tab on its side.
    Reveal(usize),
}

/// A row of tabs to draw.
#[derive(Debug, Clone, Copy)]
pub(crate) struct TabStrip<'a> {
    pub(crate) labels: &'a [TabLabel],
    pub(crate) active: usize,
    /// A `×` after each label.
    pub(crate) close: bool,
    /// A `+` after the last label.
    pub(crate) add: bool,
}

/// Width of the `+` button.
const ADD_W: u16 = 3;

impl TabStrip<'_> {
    /// Columns a tab takes: its label, its `×` and the gap after it.
    fn step(&self, label: &TabLabel) -> u16 {
        label.width().saturating_add(if self.close { 3 } else { 1 })
    }

    /// The `N ›` marker for `rest` hidden tabs.
    fn right_marker(rest: usize) -> String {
        format!(" {rest} › ")
    }

    /// The first tab shown: the earliest from which everything up to the
    /// active one fits, leaving room for both markers and `+`.
    fn first_shown(&self, width: u16) -> usize {
        if self.all_fit(0, width) {
            return 0;
        }
        let active = self.active.min(self.labels.len().saturating_sub(1));
        let reserve = 14 + if self.add { ADD_W } else { 0 };
        let room = width.saturating_sub(reserve);
        // Walk back from the active tab while the tabs still fit.
        let mut start = active;
        let mut used = self.labels.get(active).map_or(0, |l| self.step(l));
        while start > 0 {
            let w = self.step(&self.labels[start - 1]);
            if used.saturating_add(w) > room {
                break;
            }
            used += w;
            start -= 1;
        }
        start
    }

    /// Whether the tabs from `from` on, and `+`, fit in `room` columns
    /// (the last tab needs no gap after it): then no marker is needed.
    fn all_fit(&self, from: usize, room: u16) -> bool {
        let tabs: u32 = self.labels[from.min(self.labels.len())..]
            .iter()
            .map(|l| u32::from(self.step(l)))
            .sum();
        let add = if self.add { u32::from(ADD_W) } else { 0 };
        tabs.saturating_sub(u32::from(!self.add && !self.close)) + add <= u32::from(room)
    }

    /// Draws the strip into the one-row `area` and returns where each
    /// clickable part landed.
    pub(crate) fn render(
        &self,
        area: Rect,
        buf: &mut Buffer,
        theme: &Theme,
    ) -> Vec<(Rect, StripHit)> {
        let mut hits = Vec::new();
        if area.height == 0 || area.width == 0 || self.labels.is_empty() {
            return hits;
        }
        let y = area.y;
        let start = self.first_shown(area.width);
        let mut x = area.x;
        if start > 0 {
            let marker = format!("‹ {start} ");
            let w = u16::try_from(marker.chars().count()).unwrap_or(u16::MAX);
            buf.set_stringn(x, y, &marker, usize::from(w), theme.button);
            hits.push((Rect::new(x, y, w, 1), StripHit::Reveal(start - 1)));
            x += w + 1;
        }
        for (i, label) in self.labels.iter().enumerate().skip(start) {
            let w = label.width();
            let rest = self.labels.len() - i;
            let marker = Self::right_marker(rest);
            let marker_w = u16::try_from(marker.chars().count()).unwrap_or(u16::MAX);
            // Room for this tab, and for the marker and `+` when tabs
            // remain after it (else just `+`).
            let add = if self.add { ADD_W } else { 0 };
            let tail = if rest > 1 { marker_w + 1 + add } else { add };
            // No room kept for a marker that isn't needed: the rest fits.
            let rest_fits = self.all_fit(i, area.right().saturating_sub(x));
            if !rest_fits
                && x.saturating_add(self.step(label)).saturating_add(tail) > area.right()
                && i > start
            {
                buf.set_stringn(x, y, &marker, usize::from(marker_w), theme.button);
                hits.push((Rect::new(x, y, marker_w, 1), StripHit::Reveal(i)));
                x += marker_w + 1;
                break;
            }
            let style = label.style.unwrap_or(if i == self.active {
                theme.tab_active
            } else {
                theme.tab
            });
            let room = usize::from(area.right().saturating_sub(x));
            buf.set_stringn(x, y, &label.text, room, style);
            let shown = w.min(area.right().saturating_sub(x));
            hits.push((Rect::new(x, y, shown, 1), StripHit::Select(i)));
            if self.close && x.saturating_add(w).saturating_add(2) <= area.right() {
                buf.set_stringn(x + w, y, "× ", 2, style);
                // Listed first so it wins over the label's area.
                hits.insert(0, (Rect::new(x + w, y, 2, 1), StripHit::Close(i)));
            }
            x = x.saturating_add(self.step(label));
            if x >= area.right() {
                break;
            }
        }
        if self.add && x + ADD_W <= area.right() {
            buf.set_stringn(x, y, " + ", usize::from(ADD_W), theme.button);
            hits.push((Rect::new(x, y, ADD_W, 1), StripHit::Add));
        }
        hits
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The hit at (`x`, `y`), if any (the first listed wins).
    fn hit_at(hits: &[(Rect, StripHit)], x: u16, y: u16) -> Option<StripHit> {
        hits.iter()
            .find(|(r, _)| r.contains(ratatui::layout::Position::new(x, y)))
            .map(|(_, h)| *h)
    }

    fn labels(n: usize) -> Vec<TabLabel> {
        (1..=n)
            .map(|i| TabLabel::new(format!(" {i}:Query {i} ")))
            .collect()
    }

    fn row(buf: &Buffer) -> String {
        (0..buf.area.width).map(|x| buf[(x, 0)].symbol()).collect()
    }

    fn render(strip: &TabStrip<'_>, width: u16) -> (String, Vec<(Rect, StripHit)>) {
        let area = Rect::new(0, 0, width, 1);
        let mut buf = Buffer::empty(area);
        let hits = strip.render(area, &mut buf, &Theme::default());
        (row(&buf), hits)
    }

    #[test]
    fn all_fit_with_close_buttons_and_add() {
        let l = labels(3);
        let strip = TabStrip {
            labels: &l,
            active: 1,
            close: true,
            add: true,
        };
        let (text, hits) = render(&strip, 80);
        assert!(
            text.starts_with(" 1:Query 1 ×   2:Query 2 ×   3:Query 3 ×   + "),
            "{text:?}"
        );
        assert!(!text.contains('‹') && !text.contains('›'), "{text:?}");
        // Close buttons come first, then labels in order, then `+`.
        assert_eq!(hits[0].1, StripHit::Close(2));
        assert_eq!(hit_at(&hits, 1, 0), Some(StripHit::Select(0)));
        let close_x = " 1:Query 1 ".chars().count() as u16;
        assert_eq!(hit_at(&hits, close_x, 0), Some(StripHit::Close(0)));
        let plus = text[..text.find(" + ").expect("present")].chars().count() as u16;
        assert_eq!(hit_at(&hits, plus + 1, 0), Some(StripHit::Add));
    }

    #[test]
    fn active_tab_is_highlighted_and_custom_styles_win() {
        let mut l = labels(3);
        let error = Style::new().fg(ratatui::style::Color::Red);
        l[2] = l[2].clone().styled(error);
        let theme = Theme::default();
        let strip = TabStrip {
            labels: &l,
            active: 1,
            close: false,
            add: false,
        };
        let area = Rect::new(0, 0, 60, 1);
        let mut buf = Buffer::empty(area);
        strip.render(area, &mut buf, &theme);
        let text = row(&buf);
        let at = |s: &str| text[..text.find(s).expect("present")].chars().count() as u16;
        use ratatui::style::Color;
        let colours = |st: Style| (st.fg.unwrap_or(Color::Reset), st.bg.unwrap_or(Color::Reset));
        let cell = |x| (buf[(x, 0)].fg, buf[(x, 0)].bg);
        assert_eq!(cell(at("2:Query")), colours(theme.tab_active), "active");
        assert_eq!(cell(at("1:Query")), colours(theme.tab), "others");
        assert_eq!(buf[(at("3:Query"), 0)].fg, Color::Red);
    }

    #[test]
    fn overflow_shows_counts_and_keeps_the_active_tab_in_view() {
        let l = labels(10);
        for active in 0..10 {
            let strip = TabStrip {
                labels: &l,
                active,
                close: true,
                add: true,
            };
            let (text, hits) = render(&strip, 50);
            let name = format!("{}:Query {}", active + 1, active + 1);
            assert!(text.contains(&name), "active {active} shown: {text:?}");
            // Markers count what's hidden and reveal the nearest tab.
            let shown: Vec<usize> = hits
                .iter()
                .filter_map(|(_, h)| match h {
                    StripHit::Select(i) => Some(*i),
                    _ => None,
                })
                .collect();
            let (first, last) = (shown[0], *shown.last().expect("present"));
            if first > 0 {
                assert!(text.starts_with(&format!("‹ {first} ")), "{text:?}");
                assert!(hits.iter().any(|(_, h)| *h == StripHit::Reveal(first - 1)));
            }
            if last < 9 {
                assert!(text.contains(&format!(" {} › ", 10 - last - 1)), "{text:?}");
                assert!(hits.iter().any(|(_, h)| *h == StripHit::Reveal(last + 1)));
            }
            assert!(text.chars().count() <= 50);
        }
    }

    #[test]
    fn without_buttons_tabs_sit_closer() {
        let l = labels(2);
        let strip = TabStrip {
            labels: &l,
            active: 0,
            close: false,
            add: false,
        };
        let (text, hits) = render(&strip, 40);
        assert!(text.starts_with(" 1:Query 1   2:Query 2 "), "{text:?}");
        assert_eq!(hits.len(), 2);
    }

    #[test]
    fn tiny_or_empty_areas_draw_nothing_and_never_panic() {
        let l = labels(5);
        for width in 0..20 {
            for active in 0..5 {
                let strip = TabStrip {
                    labels: &l,
                    active,
                    close: true,
                    add: true,
                };
                render(&strip, width);
            }
        }
        let strip = TabStrip {
            labels: &[],
            active: 0,
            close: true,
            add: true,
        };
        assert!(render(&strip, 40).1.is_empty());
        // An active index past the end is treated as the last.
        let strip = TabStrip {
            labels: &l,
            active: 99,
            close: false,
            add: false,
        };
        render(&strip, 30);
    }

    #[test]
    fn wide_characters_take_their_width() {
        let l = vec![TabLabel::new(" 1:日本語 "), TabLabel::new(" 2:b ")];
        let strip = TabStrip {
            labels: &l,
            active: 0,
            close: false,
            add: false,
        };
        let (_, hits) = render(&strip, 40);
        assert_eq!(hits[0].0.width, " 1:日本語 ".width() as u16);
    }

    #[test]
    fn rendering_a_thousand_tabs_is_cheap() {
        let l = labels(1000);
        let strip = TabStrip {
            labels: &l,
            active: 999,
            close: true,
            add: true,
        };
        let started = std::time::Instant::now();
        for _ in 0..100 {
            render(&strip, 200);
        }
        // 100 frames; generous even for a debug build.
        assert!(
            started.elapsed() < std::time::Duration::from_secs(2),
            "{:?}",
            started.elapsed()
        );
    }
}
