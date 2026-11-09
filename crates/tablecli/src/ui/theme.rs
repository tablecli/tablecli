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
    pub(crate) cursor_cell: Style,
    pub(crate) selection: Style,
    pub(crate) error: Style,
    pub(crate) success: Style,
    pub(crate) accent: Style,
    pub(crate) key: Style,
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
            cursor_cell: Style::new().add_modifier(Modifier::REVERSED),
            selection: Style::new().bg(Color::Indexed(238)),
            error: Style::new().fg(Color::Red),
            success: Style::new().fg(Color::Green),
            accent: Style::new().fg(Color::Yellow),
            key: Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD),
        }
    }
}
