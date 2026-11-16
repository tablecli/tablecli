//! The About dialog (a click on "tablecli" in the top bar): the logo drawn
//! in cells, the version, links and licence.

use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::widgets::{Block, BorderType};

use crate::actions::Action;
use crate::app::App;

pub(crate) const SOURCE_URL: &str = env!("CARGO_PKG_REPOSITORY");

/// Who made it (shown in About and the keys menu).
pub(crate) const AUTHOR: &str = "Thomas Gak-Deluen";

pub(crate) fn issues_url() -> String {
    format!("{SOURCE_URL}/issues")
}

/// Where to ask a question.
pub(crate) fn discussions_url() -> String {
    format!("{SOURCE_URL}/discussions")
}

/// `tablecli 0.1.0`.
pub(crate) fn version_line() -> String {
    format!("tablecli {}", env!("CARGO_PKG_VERSION"))
}

/// The logo (assets/logo.svg) in 15×8 cells: the half-block edges make it
/// 7 rows tall, square on screen since a cell is about twice as tall as it
/// is wide. Each row pairs the glyphs with a colour map: `e` square's edge
/// (half blocks in the square's colour, for rounded corners), `.` the
/// square, `a` amber prompt, `g` grey grid.
const LOGO: [(&str, &str); 8] = [
    ("▗▄▄▄▄▄▄▄▄▄▄▄▄▄▖", "eeeeeeeeeeeeeee"),
    ("               ", "..............."),
    ("   ▀▄          ", "...aa.........."),
    ("   ▄▀ ▄▄▄      ", "...aa.aaa......"),
    ("  ┏━━━┳━━┳━━┓  ", "..ggggggggggg.."),
    ("  ┣━━━╋━━╋━━┫  ", "..ggggggggggg.."),
    ("  ┗━━━┻━━┻━━┛  ", "..ggggggggggg.."),
    ("▝▀▀▀▀▀▀▀▀▀▀▀▀▀▘", "eeeeeeeeeeeeeee"),
];
const LOGO_W: u16 = 15;
const LOGO_H: u16 = LOGO.len() as u16;

/// The logo's own colours, the same in both themes (it is a picture).
const SQUARE: Color = Color::Rgb(0x26, 0x29, 0x2e);
const AMBER: Color = Color::Rgb(0xf5, 0xb8, 0x3d);
const GREY: Color = Color::Rgb(0xd6, 0xd9, 0xde);

fn draw_logo(buf: &mut Buffer, x: u16, y: u16) {
    for (row, (glyphs, colours)) in (0u16..).zip(LOGO) {
        for (col, (ch, role)) in (0u16..).zip(glyphs.chars().zip(colours.chars())) {
            let style = match role {
                'e' => Style::new().fg(SQUARE),
                'a' => Style::new().fg(AMBER).bg(SQUARE),
                'g' => Style::new().fg(GREY).bg(SQUARE),
                _ => Style::new().bg(SQUARE),
            };
            if let Some(cell) = buf.cell_mut((x + col, y + row)) {
                cell.set_char(ch).set_style(style);
            }
        }
    }
}

fn platform() -> String {
    format!("{} {}", std::env::consts::OS, std::env::consts::ARCH)
}

/// What a bug report needs (`c` in the dialog): the version, the platform
/// and the adapters found. The adapter list grows with plugins, so it is
/// copied rather than shown.
pub(crate) fn details() -> String {
    format!(
        "tablecli {}\nplatform: {}\nadapters: {}\n",
        env!("CARGO_PKG_VERSION"),
        platform(),
        crate::registry::ids()
    )
}

pub(crate) fn draw(frame: &mut Frame<'_>, app: &mut App) {
    let theme = app.theme.clone();
    let issues = issues_url();
    let discussions = discussions_url();
    let platform = platform();
    let rows: [(&str, &str, Option<Action>); 6] = [
        ("Author", AUTHOR, None),
        ("Source", SOURCE_URL, Some(Action::OverlayKey('s'))),
        ("Questions", &discussions, Some(Action::OverlayKey('a'))),
        ("Issues", &issues, Some(Action::OverlayKey('i'))),
        ("License", "MIT or Apache-2.0", None),
        ("Platform", &platform, None),
    ];
    let text_w = rows
        .iter()
        .map(|(_, v, _)| v.chars().count() as u16 + 11)
        .chain([env!("CARGO_PKG_DESCRIPTION").len() as u16])
        .max()
        .unwrap_or(40)
        + 2;
    let full = frame.area();
    // The logo only when it fits beside the text.
    // Name, description, a gap and the rows.
    let text_h = rows.len() as u16 + 3;
    let with_logo = full.width >= LOGO_W + text_w + 10 && full.height >= text_h.max(LOGO_H) + 6;
    let (w, h) = if with_logo {
        (LOGO_W + text_w + 5, text_h.max(LOGO_H) + 5)
    } else {
        (text_w + 4, rows.len() as u16 + 7)
    };
    // Room for the buttons too.
    let w = w.max(76);
    let area = super::centered(full, w, h);
    super::popup(frame, area);
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(theme.border_focused)
        .title(" About ");
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let buf = frame.buffer_mut();

    let mut x = inner.x + 2;
    let mut y = inner.y + 1;
    if with_logo {
        draw_logo(buf, x, y);
        x += LOGO_W + 3;
    }
    let room = inner.right().saturating_sub(x + 1) as usize;
    let (nx, _) = buf.set_stringn(
        x,
        y,
        "tablecli",
        room,
        Style::new().add_modifier(Modifier::BOLD),
    );
    buf.set_stringn(
        nx + 1,
        y,
        env!("CARGO_PKG_VERSION"),
        room.saturating_sub(9),
        theme.dim,
    );
    buf.set_stringn(x, y + 1, env!("CARGO_PKG_DESCRIPTION"), room, theme.dim);
    y += 3;
    for (label, value, action) in rows {
        buf.set_stringn(x, y, label, room, theme.dim);
        let style = if action.is_some() {
            theme.key.add_modifier(Modifier::UNDERLINED)
        } else {
            Style::default()
        };
        let (end, _) = buf.set_stringn(x + 10, y, value, room.saturating_sub(10), style);
        if let Some(action) = action {
            app.areas
                .clickable
                .push((Rect::new(x + 10, y, end - (x + 10), 1), action));
        }
        y += 1;
    }
    super::draw_buttons(
        buf,
        app,
        inner.x + 2,
        inner.bottom().saturating_sub(1),
        inner.right(),
        &[
            ("Source", "s", Action::OverlayKey('s')),
            ("Ask a question", "a", Action::OverlayKey('a')),
            ("Issues", "i", Action::OverlayKey('i')),
            ("Copy details", "c", Action::OverlayKey('c')),
            ("Close", "Esc", Action::OverlayKey('\u{1b}')),
        ],
    );
}

#[cfg(test)]
mod tests {
    #[test]
    fn logo_rows_line_up() {
        for (glyphs, colours) in super::LOGO {
            assert_eq!(glyphs.chars().count(), super::LOGO_W as usize, "{glyphs}");
            assert_eq!(colours.chars().count(), super::LOGO_W as usize, "{colours}");
        }
    }

    #[test]
    fn details_carry_what_a_bug_report_needs() {
        let d = super::details();
        assert!(
            d.contains(env!("CARGO_PKG_VERSION")) && d.contains("adapters: "),
            "{d}"
        );
    }
}
