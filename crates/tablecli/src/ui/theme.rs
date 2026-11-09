//! Styles in one place, so a configurable theme can replace this later.
//!
//! The default uses the terminal's own palette (ANSI colours and modifiers)
//! rather than fixed RGB values, so it follows the user's light/dark theme.

use ratatui::style::{Color, Modifier, Style};

#[derive(Debug, Clone)]
pub(crate) struct Theme {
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

impl Default for Syntax {
    fn default() -> Self {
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
}

impl Default for Theme {
    fn default() -> Self {
        Self {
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
            syntax: Syntax::default(),
        }
    }
}
