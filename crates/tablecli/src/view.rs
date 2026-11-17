//! What a tab's results pane shows, behind one interface (ADR 0015): each
//! view draws itself, scrolls, takes keys and clicks, names its scope for
//! the `?` menu and says how to rebuild itself after a restart. Views
//! never see the [`App`](crate::app::App): their handlers return
//! [`Handled`], and the app performs any action they ask for.
//!
//! [`Scroll`] is the shared part of every view larger than the pane: an
//! offset and a viewport, kept inside the content, with the same keys,
//! wheel and scrollbars everywhere.

#![expect(dead_code, reason = "the views move in from 17.4 on")]

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::Span;

use crate::actions::{Action, Scope};
use crate::ui::theme::Theme;

/// What a view did with a key or a click.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Handled {
    /// Not for this view: the app goes on with its own handling.
    No,
    /// Done.
    Yes,
    /// The app should perform this action.
    Do(Action),
}

/// A scroll direction: rows (vertical) or columns (horizontal).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Axis {
    Rows,
    Cols,
}

/// One scrollbar's state: (positions in total, first shown, shown).
pub(crate) type Bar = (usize, usize, usize);

/// What every view offers the results pane.
pub(crate) trait PaneView {
    /// The pane title after ` [3] `.
    fn title(&self, theme: &Theme) -> Vec<Span<'static>>;
    /// Whose actions the `?` menu and the hint bar list.
    fn scope(&self) -> Scope;
    /// Draws the visible part into `area` (inside the pane's border),
    /// remembering its size and keeping the scroll inside the content.
    fn render(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme);
    /// The scrollbars: rows, then columns; `None` where nothing is hidden.
    fn bars(&self) -> [Option<Bar>; 2];
    /// The wheel: columns and rows.
    fn scroll_by(&mut self, dx: isize, dy: isize);
    /// A click on a scrollbar: show from `index` on that axis.
    fn jump(&mut self, axis: Axis, index: usize);
    /// A key while the pane has the focus (NORMAL mode).
    fn on_key(&mut self, _key: &KeyEvent) -> Handled {
        Handled::No
    }
    /// A click at screen cell (`x`, `y`) inside the pane's `area`.
    fn on_click(&mut self, _area: Rect, _x: u16, _y: u16, _double: bool) -> Handled {
        Handled::No
    }
}

/// Offset and viewport of content larger than the pane, as (columns,
/// rows). The content size is passed in, as views know it best.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Scroll {
    /// The first column and row shown.
    pub(crate) offset: (usize, usize),
    /// Columns and rows shown, at the last frame.
    pub(crate) viewport: (usize, usize),
}

/// Columns moved by `h` / `l` and the arrows.
const COLUMN_STEP: isize = 4;

impl Scroll {
    fn max(&self, content: (usize, usize)) -> (usize, usize) {
        (
            content.0.saturating_sub(self.viewport.0),
            content.1.saturating_sub(self.viewport.1),
        )
    }

    /// Keeps the offset inside `content` (after a resize too).
    pub(crate) fn clamp(&mut self, content: (usize, usize)) {
        let (mx, my) = self.max(content);
        self.offset = (self.offset.0.min(mx), self.offset.1.min(my));
    }

    /// Moves by `dx` columns and `dy` rows, staying inside.
    pub(crate) fn by(&mut self, dx: isize, dy: isize, content: (usize, usize)) {
        self.offset = (
            self.offset.0.saturating_add_signed(dx),
            self.offset.1.saturating_add_signed(dy),
        );
        self.clamp(content);
    }

    /// Shows from `index` on `axis`.
    pub(crate) fn jump(&mut self, axis: Axis, index: usize, content: (usize, usize)) {
        match axis {
            Axis::Rows => self.offset.1 = index,
            Axis::Cols => self.offset.0 = index,
        }
        self.clamp(content);
    }

    /// Scrollbars for `content`: rows, then columns; `None` where it fits.
    pub(crate) fn bars(&self, content: (usize, usize)) -> [Option<Bar>; 2] {
        let bar = |total: usize, at: usize, shown: usize| {
            (total > shown && shown > 0).then_some((total, at, shown))
        };
        [
            bar(content.1, self.offset.1, self.viewport.1),
            bar(content.0, self.offset.0, self.viewport.0),
        ]
    }

    /// The scrolling keys: `j k` and arrows by a row, `h l` by a few
    /// columns, `H L` half a screen across, PgUp/PgDn/Space and
    /// Ctrl+D/U by a page, `g G` Home/End top and bottom, `0 ^ $` the
    /// left and right edges. Returns whether the key was one of them.
    pub(crate) fn key(&mut self, key: &KeyEvent, content: (usize, usize)) -> bool {
        let ctrl = crate::keys::cmd(key);
        let page = self.viewport.1.max(2) as isize - 1;
        let half = (self.viewport.0 / 2).max(1) as isize;
        match key.code {
            KeyCode::Char('d') if ctrl => self.by(0, page, content),
            KeyCode::Char('u') if ctrl => self.by(0, -page, content),
            _ if ctrl => return false,
            KeyCode::Down | KeyCode::Char('j') => self.by(0, 1, content),
            KeyCode::Up | KeyCode::Char('k') => self.by(0, -1, content),
            KeyCode::Right | KeyCode::Char('l') => self.by(COLUMN_STEP, 0, content),
            KeyCode::Left | KeyCode::Char('h') => self.by(-COLUMN_STEP, 0, content),
            KeyCode::Char('L') => self.by(half, 0, content),
            KeyCode::Char('H') => self.by(-half, 0, content),
            KeyCode::PageDown | KeyCode::Char(' ') => self.by(0, page, content),
            KeyCode::PageUp => self.by(0, -page, content),
            KeyCode::Home | KeyCode::Char('g') => self.offset = (0, 0),
            KeyCode::End | KeyCode::Char('G') => self.jump(Axis::Rows, usize::MAX, content),
            KeyCode::Char('0' | '^') => self.offset.0 = 0,
            KeyCode::Char('$') => self.jump(Axis::Cols, usize::MAX, content),
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn ctrl(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
    }

    /// 100 columns × 50 rows of content in a 20 × 10 viewport.
    const CONTENT: (usize, usize) = (100, 50);

    fn scroll() -> Scroll {
        Scroll {
            offset: (0, 0),
            viewport: (20, 10),
        }
    }

    #[test]
    fn clamp_keeps_the_offset_inside() {
        let mut s = scroll();
        s.offset = (500, 500);
        s.clamp(CONTENT);
        assert_eq!(s.offset, (80, 40));
        // Content smaller than the viewport: nothing to scroll.
        s.clamp((5, 5));
        assert_eq!(s.offset, (0, 0));
        // A zero viewport (not drawn yet) allows the whole content.
        let mut z = Scroll {
            offset: (7, 7),
            viewport: (0, 0),
        };
        z.clamp(CONTENT);
        assert_eq!(z.offset, (7, 7));
    }

    #[test]
    fn by_moves_and_stops_at_the_edges() {
        let mut s = scroll();
        s.by(3, 4, CONTENT);
        assert_eq!(s.offset, (3, 4));
        s.by(-10, -10, CONTENT);
        assert_eq!(s.offset, (0, 0));
        s.by(isize::MAX, isize::MAX, CONTENT);
        assert_eq!(s.offset, (80, 40));
        s.by(isize::MIN, isize::MIN, CONTENT);
        assert_eq!(s.offset, (0, 0));
    }

    #[test]
    fn jump_sets_one_axis() {
        let mut s = scroll();
        s.jump(Axis::Rows, 12, CONTENT);
        assert_eq!(s.offset, (0, 12));
        s.jump(Axis::Cols, 1000, CONTENT);
        assert_eq!(s.offset, (80, 12));
    }

    #[test]
    fn bars_only_where_content_is_hidden() {
        let mut s = scroll();
        s.offset = (5, 6);
        assert_eq!(s.bars(CONTENT), [Some((50, 6, 10)), Some((100, 5, 20))]);
        assert_eq!(s.bars((20, 10)), [None, None], "exactly fits");
        assert_eq!(s.bars((10, 60)), [Some((60, 6, 10)), None]);
        assert_eq!(
            Scroll::default().bars(CONTENT),
            [None, None],
            "not drawn yet"
        );
    }

    #[test]
    fn every_scrolling_key() {
        let cases: &[(KeyEvent, (usize, usize))] = &[
            (key(KeyCode::Char('j')), (10, 21)),
            (key(KeyCode::Down), (10, 21)),
            (key(KeyCode::Char('k')), (10, 19)),
            (key(KeyCode::Up), (10, 19)),
            (key(KeyCode::Char('l')), (14, 20)),
            (key(KeyCode::Right), (14, 20)),
            (key(KeyCode::Char('h')), (6, 20)),
            (key(KeyCode::Left), (6, 20)),
            (key(KeyCode::Char('L')), (20, 20)),
            (key(KeyCode::Char('H')), (0, 20)),
            (key(KeyCode::PageDown), (10, 29)),
            (key(KeyCode::Char(' ')), (10, 29)),
            (ctrl('d'), (10, 29)),
            (key(KeyCode::PageUp), (10, 11)),
            (ctrl('u'), (10, 11)),
            (key(KeyCode::Char('g')), (0, 0)),
            (key(KeyCode::Home), (0, 0)),
            (key(KeyCode::Char('G')), (10, 40)),
            (key(KeyCode::End), (10, 40)),
            (key(KeyCode::Char('0')), (0, 20)),
            (key(KeyCode::Char('^')), (0, 20)),
            (key(KeyCode::Char('$')), (80, 20)),
        ];
        for (k, want) in cases {
            let mut s = scroll();
            s.offset = (10, 20);
            assert!(s.key(k, CONTENT), "{k:?} is a scrolling key");
            assert_eq!(s.offset, *want, "{k:?}");
        }
    }

    #[test]
    fn other_keys_are_left_alone() {
        for k in [
            key(KeyCode::Char('x')),
            key(KeyCode::Char('/')),
            key(KeyCode::Enter),
            key(KeyCode::Esc),
            key(KeyCode::Tab),
            ctrl('j'),
            ctrl('w'),
        ] {
            let mut s = scroll();
            s.offset = (10, 20);
            assert!(!s.key(&k, CONTENT), "{k:?}");
            assert_eq!(s.offset, (10, 20));
        }
    }

    #[test]
    fn a_tiny_viewport_still_pages_by_one() {
        let mut s = Scroll {
            offset: (0, 0),
            viewport: (1, 1),
        };
        s.key(&key(KeyCode::PageDown), CONTENT);
        assert_eq!(s.offset.1, 1);
        s.key(&key(KeyCode::Char('L')), CONTENT);
        assert_eq!(s.offset.0, 1);
    }
}
