//! The one popup frame every dialog, list and viewer uses, so they look
//! and behave the same: a rounded border with the title on top and the
//! actions in the bottom border as clickable hints (`<enter> connect · e
//! edit · <esc> close`: the key in the key colour, the main action bold, a
//! destructive one in red), sized to fit or tall, recorded as the overlay's
//! area (a click outside closes it, the wheel moves through it).

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Modifier;
use ratatui::widgets::{Block, BorderType};
use unicode_width::UnicodeWidthStr;

use crate::actions::Action;
use crate::app::App;
use crate::ui::menu_list::key_label;

/// How an action looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tone {
    Normal,
    /// What Enter does.
    Primary,
    /// Deletes or drops something.
    Danger,
}

/// One action in the bottom border.
#[derive(Debug, Clone)]
pub(crate) struct Hint {
    /// As in the keys menu's notation (`⏎`, `Esc`, `^P`, `e`).
    pub(crate) key: &'static str,
    pub(crate) label: String,
    /// Run on a click (`None`: a reminder only, such as `↑↓ select`).
    pub(crate) action: Option<Action>,
    pub(crate) tone: Tone,
}

/// A hint that sends `key` to the popup when clicked.
pub(crate) fn hint(key: &'static str, label: impl Into<String>) -> Hint {
    let action = match key {
        "⏎" => Some(Action::OverlayKey('\r')),
        "Esc" => Some(Action::OverlayKey('\u{1b}')),
        "Space" => Some(Action::OverlayKey(' ')),
        k if k.chars().count() == 1 => k.chars().next().map(Action::OverlayKey),
        _ => None,
    };
    Hint {
        key,
        label: label.into(),
        action,
        tone: Tone::Normal,
    }
}

impl Hint {
    pub(crate) fn primary(mut self) -> Self {
        self.tone = Tone::Primary;
        self
    }

    pub(crate) fn danger(mut self) -> Self {
        self.tone = Tone::Danger;
        self
    }

    /// Shown, not clickable.
    pub(crate) fn info(mut self) -> Self {
        self.action = None;
        self
    }
}

/// How big the popup is.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Size {
    /// At most `w`×`h` (the screen is the limit).
    Fit(u16, u16),
    /// Most of the screen's height, `w` columns at most.
    Tall(u16),
}

/// A popup about to be drawn.
pub(crate) struct Modal {
    title: String,
    size: Size,
    hints: Vec<Hint>,
    danger: bool,
}

impl Modal {
    pub(crate) fn new(title: impl Into<String>, size: Size) -> Self {
        Self {
            title: title.into(),
            size,
            hints: Vec::new(),
            danger: false,
        }
    }

    pub(crate) fn hints(mut self, hints: Vec<Hint>) -> Self {
        self.hints = hints;
        self
    }

    /// A red border (confirmations of something destructive).
    pub(crate) fn danger(mut self) -> Self {
        self.danger = true;
        self
    }

    /// Clears the area, draws the frame and the hints, records the clickable
    /// parts; returns (the whole area, the inside).
    pub(crate) fn draw(self, frame: &mut Frame<'_>, app: &mut App) -> (Rect, Rect) {
        let screen = frame.area();
        let area = match self.size {
            Size::Fit(w, h) => super::centered(screen, w, h),
            Size::Tall(w) => super::tall(screen, w),
        };
        super::popup(frame, area);
        let theme = app.theme.clone();
        let border = if self.danger {
            theme.error
        } else {
            theme.border_focused
        };
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(border)
            .title(format!(" {} ", self.title));
        let inner = block.inner(area);
        frame.render_widget(block, area);
        self.draw_hints(frame, app, area, border);
        (area, inner)
    }

    fn draw_hints(
        &self,
        frame: &mut Frame<'_>,
        app: &mut App,
        area: Rect,
        border: ratatui::style::Style,
    ) {
        let theme = app.theme.clone();
        for (rect, i) in hint_line(frame.buffer_mut(), area, &self.hints, border, &theme) {
            if let Some(action) = self.hints[i].action {
                app.areas.clickable.push((rect, action));
            }
        }
    }
}

/// Draws `hints` in the bottom border of `area`; returns where each one
/// landed as (rect, index into `hints`). Too many to fit: they're dropped
/// from the end, keeping the last one (close).
pub(crate) fn hint_line(
    buf: &mut ratatui::buffer::Buffer,
    area: Rect,
    hints: &[Hint],
    border: ratatui::style::Style,
    theme: &crate::ui::theme::Theme,
) -> Vec<(Rect, usize)> {
    let mut out = Vec::new();
    if hints.is_empty() || area.width < 8 || area.height == 0 {
        return out;
    }
    let y = area.bottom().saturating_sub(1);
    let right = area.right().saturating_sub(2);
    let width = |h: &Hint| key_label(h.key).width() + 1 + h.label.width();
    let mut shown: Vec<usize> = (0..hints.len()).collect();
    let total = |v: &[usize]| v.iter().map(|&i| width(&hints[i]) + 3).sum::<usize>() + 1;
    while shown.len() > 1 && total(&shown) > usize::from(area.width.saturating_sub(4)) {
        let drop = shown.len().saturating_sub(2);
        shown.remove(drop);
    }
    let mut x = area.x + 2;
    for (n, &i) in shown.iter().enumerate() {
        if x >= right {
            break;
        }
        let h = &hints[i];
        let room = |x: u16| usize::from(right.saturating_sub(x));
        let (sx, _) = buf.set_stringn(x, y, if n == 0 { " " } else { " · " }, room(x), border);
        let key_style = match h.tone {
            Tone::Normal => theme.key,
            Tone::Primary => theme.key.add_modifier(Modifier::BOLD),
            Tone::Danger => theme.error.add_modifier(Modifier::BOLD),
        };
        let (kx, _) = buf.set_stringn(sx, y, key_label(h.key), room(sx), key_style);
        let label_style = match h.tone {
            Tone::Danger => theme.error,
            _ => theme.dim,
        };
        buf.set_stringn(kx, y, " ", room(kx), border);
        let (lx, _) = buf.set_stringn(kx + 1, y, &h.label, room(kx + 1), label_style);
        out.push((Rect::new(sx, y, lx.saturating_sub(sx), 1), i));
        x = lx;
    }
    if x < right {
        buf.set_stringn(x, y, " ", 1, border);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hints_send_their_key() {
        assert_eq!(hint("⏎", "run").action, Some(Action::OverlayKey('\r')));
        assert_eq!(
            hint("Esc", "close").action,
            Some(Action::OverlayKey('\u{1b}'))
        );
        assert_eq!(hint("e", "edit").action, Some(Action::OverlayKey('e')));
        assert_eq!(hint("↑↓", "select").action, None);
        assert_eq!(hint("e", "edit").info().action, None);
    }
}
