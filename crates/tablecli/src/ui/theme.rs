//! Styles in one place: a dark and a light theme.
//!
//! Text colours mostly use the terminal's own 16-colour palette, so they
//! follow the user's colour scheme. Backgrounds (bars, buttons, cursor rows,
//! selections) use fixed 256-colour entries, which look the same everywhere —
//! so they must suit the terminal's background, hence two themes. The right
//! one is picked at startup ([`Theme::detect`]), or set with `theme` in
//! `settings.toml` / `--theme`.

use ratatui::style::{Color, Modifier, Style};

#[derive(Debug, Clone)]
pub(crate) struct Theme {
    /// `true` for the light theme.
    pub(crate) light: bool,
    pub(crate) border: Style,
    pub(crate) border_focused: Style,
    pub(crate) title: Style,
    pub(crate) header: Style,
    pub(crate) dim: Style,
    pub(crate) null: Style,
    pub(crate) number: Style,
    pub(crate) boolean: Style,
    pub(crate) cursor_line: Style,
    /// The selected row of a modal list (connections, `?` menu, history):
    /// clearly visible on light and dark themes.
    pub(crate) list_selected: Style,
    pub(crate) cursor_cell: Style,
    pub(crate) selection: Style,
    pub(crate) error: Style,
    pub(crate) success: Style,
    pub(crate) accent: Style,
    pub(crate) key: Style,
    pub(crate) top_bar: Style,
    pub(crate) top_bar_title: Style,
    pub(crate) top_bar_connected: Style,
    pub(crate) button: Style,
    pub(crate) popup: Style,
    pub(crate) tab: Style,
    pub(crate) tab_active: Style,
    pub(crate) badge_normal: Style,
    pub(crate) badge_insert: Style,
    pub(crate) syntax: Syntax,
}

/// Editor syntax colours (foreground only, so selection and cursor
/// backgrounds still show).
#[derive(Debug, Clone)]
pub(crate) struct Syntax {
    pub(crate) keyword: Style,
    pub(crate) type_name: Style,
    pub(crate) function: Style,
    pub(crate) string: Style,
    pub(crate) number: Style,
    pub(crate) comment: Style,
    pub(crate) parameter: Style,
    pub(crate) quoted_identifier: Style,
    pub(crate) operator: Style,
}

impl Syntax {
    fn dark() -> Self {
        Self {
            keyword: Style::new().fg(Color::Magenta).add_modifier(Modifier::BOLD),
            type_name: Style::new().fg(Color::Cyan),
            function: Style::new().fg(Color::Blue),
            string: Style::new().fg(Color::Green),
            number: Style::new().fg(Color::Yellow),
            comment: Style::new()
                .fg(Color::DarkGray)
                .add_modifier(Modifier::ITALIC),
            parameter: Style::new().fg(Color::LightRed),
            quoted_identifier: Style::new().fg(Color::LightCyan),
            operator: Style::new().fg(Color::Gray),
        }
    }

    /// Yellow, light red/cyan and gray are hard to read on white in most
    /// palettes; fixed darker entries replace them.
    fn light() -> Self {
        Self {
            keyword: Style::new().fg(Color::Magenta).add_modifier(Modifier::BOLD),
            type_name: Style::new().fg(Color::Indexed(30)),
            function: Style::new().fg(Color::Blue),
            string: Style::new().fg(Color::Indexed(28)),
            number: Style::new().fg(Color::Indexed(130)),
            comment: Style::new()
                .fg(Color::Indexed(244))
                .add_modifier(Modifier::ITALIC),
            parameter: Style::new().fg(Color::Red),
            quoted_identifier: Style::new().fg(Color::Indexed(30)),
            operator: Style::new().fg(Color::Indexed(240)),
        }
    }
}

impl Default for Theme {
    fn default() -> Self {
        Self::dark()
    }
}

impl Theme {
    /// For dark terminal backgrounds.
    pub(crate) fn dark() -> Self {
        Self {
            light: false,
            border: Style::new().fg(Color::DarkGray),
            border_focused: Style::new().fg(Color::Cyan),
            title: Style::new().add_modifier(Modifier::BOLD),
            header: Style::new().add_modifier(Modifier::BOLD),
            dim: Style::new().fg(Color::DarkGray),
            null: Style::new()
                .fg(Color::DarkGray)
                .add_modifier(Modifier::ITALIC),
            number: Style::new().fg(Color::Cyan),
            boolean: Style::new().fg(Color::Magenta),
            cursor_line: Style::new().bg(Color::Indexed(236)),
            list_selected: Style::new()
                .bg(Color::Indexed(24))
                .fg(Color::Indexed(231))
                .add_modifier(Modifier::BOLD),
            cursor_cell: Style::new().add_modifier(Modifier::REVERSED),
            selection: Style::new().bg(Color::Indexed(238)),
            error: Style::new().fg(Color::Red),
            success: Style::new().fg(Color::Green),
            accent: Style::new().fg(Color::Yellow),
            key: Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD),
            // Chrome uses fixed 256-colour entries (16–255 look the same in
            // every terminal theme) with WCAG contrast ≥ 6:1, so badges, tabs
            // and buttons stay readable on light and dark themes.
            top_bar: Style::new().bg(Color::Indexed(236)).fg(Color::Indexed(252)),
            top_bar_title: Style::new()
                .bg(Color::Indexed(236))
                .fg(Color::Indexed(117))
                .add_modifier(Modifier::BOLD),
            top_bar_connected: Style::new().bg(Color::Indexed(236)).fg(Color::Indexed(114)),
            tab: Style::new().fg(Color::Indexed(252)).bg(Color::Indexed(238)),
            tab_active: Style::new()
                .fg(Color::Indexed(16))
                .bg(Color::Indexed(117))
                .add_modifier(Modifier::BOLD),
            popup: Style::new().bg(Color::Indexed(237)).fg(Color::Indexed(231)),
            button: Style::new().bg(Color::Indexed(239)).fg(Color::Indexed(231)),
            badge_normal: Style::new()
                .fg(Color::Indexed(16))
                .bg(Color::Indexed(39))
                .add_modifier(Modifier::BOLD),
            badge_insert: Style::new()
                .fg(Color::Indexed(16))
                .bg(Color::Indexed(114))
                .add_modifier(Modifier::BOLD),
            syntax: Syntax::dark(),
        }
    }

    /// For light terminal backgrounds: light chrome, dark text, the same
    /// contrast targets (≥ 4.5:1 for text on every background).
    pub(crate) fn light() -> Self {
        let blue = Color::Indexed(25); // #005faf
        let green = Color::Indexed(28); // #008700
        Self {
            light: true,
            border: Style::new().fg(Color::Indexed(248)),
            border_focused: Style::new().fg(blue),
            title: Style::new().add_modifier(Modifier::BOLD),
            header: Style::new().add_modifier(Modifier::BOLD),
            dim: Style::new().fg(Color::Indexed(242)),
            null: Style::new()
                .fg(Color::Indexed(244))
                .add_modifier(Modifier::ITALIC),
            number: Style::new().fg(blue),
            boolean: Style::new().fg(Color::Magenta),
            cursor_line: Style::new().bg(Color::Indexed(254)),
            list_selected: Style::new()
                .bg(blue)
                .fg(Color::Indexed(231))
                .add_modifier(Modifier::BOLD),
            cursor_cell: Style::new().add_modifier(Modifier::REVERSED),
            selection: Style::new().bg(Color::Indexed(153)),
            error: Style::new().fg(Color::Indexed(160)),
            success: Style::new().fg(green),
            accent: Style::new().fg(Color::Indexed(130)),
            key: Style::new().fg(blue).add_modifier(Modifier::BOLD),
            top_bar: Style::new().bg(Color::Indexed(254)).fg(Color::Indexed(236)),
            top_bar_title: Style::new()
                .bg(Color::Indexed(254))
                .fg(blue)
                .add_modifier(Modifier::BOLD),
            top_bar_connected: Style::new().bg(Color::Indexed(254)).fg(green),
            tab: Style::new().fg(Color::Indexed(236)).bg(Color::Indexed(252)),
            tab_active: Style::new()
                .fg(Color::Indexed(231))
                .bg(blue)
                .add_modifier(Modifier::BOLD),
            popup: Style::new().bg(Color::Indexed(254)).fg(Color::Indexed(234)),
            button: Style::new().bg(Color::Indexed(252)).fg(Color::Indexed(234)),
            badge_normal: Style::new()
                .fg(Color::Indexed(231))
                .bg(blue)
                .add_modifier(Modifier::BOLD),
            badge_insert: Style::new()
                .fg(Color::Indexed(231))
                .bg(green)
                .add_modifier(Modifier::BOLD),
            syntax: Syntax::light(),
        }
    }

    /// The theme for `choice`: `auto` asks the terminal for its background
    /// colour (OSC 11, answered by most modern terminals; returns early on
    /// those that don't), then looks at `COLORFGBG`, then assumes dark.
    /// Returns the theme and how it was chosen (for the log). Call before
    /// the terminal enters TUI mode.
    pub(crate) fn detect(choice: tablecli_store::ThemeChoice) -> (Self, &'static str) {
        use tablecli_store::ThemeChoice;
        match choice {
            ThemeChoice::Dark => (Self::dark(), "setting"),
            ThemeChoice::Light => (Self::light(), "setting"),
            ThemeChoice::Auto => {
                let mut options = terminal_colorsaurus::QueryOptions::default();
                // Returns as soon as the terminal answers (or says it can't); the
                // timeout only matters for slow links (SSH) and silent terminals.
                options.timeout = std::time::Duration::from_millis(400);
                match terminal_colorsaurus::theme_mode(options) {
                    Ok(terminal_colorsaurus::ThemeMode::Light) => (Self::light(), "terminal"),
                    Ok(terminal_colorsaurus::ThemeMode::Dark) => (Self::dark(), "terminal"),
                    Err(_) => match light_from_colorfgbg(std::env::var("COLORFGBG").ok()) {
                        Some(true) => (Self::light(), "COLORFGBG"),
                        Some(false) => (Self::dark(), "COLORFGBG"),
                        None => (Self::dark(), "default"),
                    },
                }
            }
        }
    }
}

/// `COLORFGBG` is `fg;bg` (sometimes `fg;default;bg`) in ANSI colour
/// numbers, set by rxvt, Konsole and some others. Light when the background
/// is white or light gray (7, 15) or a light 256-colour entry.
fn light_from_colorfgbg(value: Option<String>) -> Option<bool> {
    let bg: u8 = value?.rsplit(';').next()?.trim().parse().ok()?;
    Some(matches!(bg, 7 | 15) || (bg >= 250))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// WCAG relative luminance of a 256-colour entry (16–255 are fixed).
    fn luminance(index: u8) -> f64 {
        let (r, g, b) = match index {
            16..=231 => {
                let i = index - 16;
                let level = |v: u8| if v == 0 { 0 } else { 55 + 40 * u16::from(v) };
                (level(i / 36), level(i / 6 % 6), level(i % 6))
            }
            232..=255 => {
                let v = 8 + 10 * u16::from(index - 232);
                (v, v, v)
            }
            _ => panic!("test only uses fixed entries, got {index}"),
        };
        let lin = |c: u16| {
            let c = f64::from(c) / 255.0;
            if c <= 0.03928 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b)
    }

    fn contrast(style: Style) -> f64 {
        let idx = |c: Option<Color>| match c {
            Some(Color::Indexed(i)) => i,
            other => panic!("expected a fixed colour, got {other:?}"),
        };
        let (a, b) = (luminance(idx(style.fg)), luminance(idx(style.bg)));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn chrome_text_is_readable_in_both_themes() {
        for (name, t) in [("dark", Theme::dark()), ("light", Theme::light())] {
            for (what, style) in [
                ("top bar", t.top_bar),
                ("button", t.button),
                ("tab", t.tab),
                ("active tab", t.tab_active),
                ("popup", t.popup),
                ("selected row", t.list_selected),
                ("NORMAL badge", t.badge_normal),
                ("INSERT badge", t.badge_insert),
            ] {
                let c = contrast(style);
                assert!(c >= 4.5, "{name} theme: {what} contrast {c:.1} < 4.5");
            }
        }
    }

    #[test]
    fn colorfgbg_decides_light_or_dark() {
        assert_eq!(light_from_colorfgbg(Some("0;15".into())), Some(true));
        assert_eq!(light_from_colorfgbg(Some("15;0".into())), Some(false));
        assert_eq!(light_from_colorfgbg(Some("0;default;7".into())), Some(true));
        assert_eq!(light_from_colorfgbg(Some("garbage".into())), None);
        assert_eq!(light_from_colorfgbg(None), None);
    }
}
