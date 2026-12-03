//! Styles in one place: a dark and a light theme.
//!
//! Text colours mostly use the terminal's own 16-colour palette, so they
//! follow the user's colour scheme. Backgrounds (bars, buttons, cursor rows,
//! selections) use fixed 256-colour entries, which look the same everywhere —
//! so they must suit the terminal's background, hence two themes. The right
//! one is picked at startup ([`Theme::detect`]), or set with `theme` in
//! `settings.toml` / `--theme`.
//!
//! Presets ([`PRESETS`]) and `[colors]` in settings.toml change colours by
//! name on top of the dark or light theme ([`Theme::apply`]). Hex colours
//! are sent as 24-bit colour only when the terminal says it supports it
//! (`COLORTERM`); otherwise the nearest 256-colour entry is used, since
//! Terminal.app and others misread 24-bit sequences.

use ratatui::style::{Color, Modifier, Style};

#[derive(Debug, Clone, PartialEq, Eq)]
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
    /// A chart's lines and bars, one colour per column drawn up
    /// (`chart_1` … `chart_6`).
    pub(crate) chart: [Style; 6],
}

/// Editor syntax colours (foreground only, so selection and cursor
/// backgrounds still show).
#[derive(Debug, Clone, PartialEq, Eq)]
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
            // Fixed entries, readable on a dark background, told apart
            // from each other: blue, yellow, pink, green, sky, orange.
            chart: [75, 221, 213, 114, 117, 209].map(|i| Style::new().fg(Color::Indexed(i))),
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
            // Darker entries for a light background: blue, brown, purple,
            // green, teal, red.
            chart: [25, 130, 127, 28, 30, 160].map(|i| Style::new().fg(Color::Indexed(i))),
        }
    }

    /// Changes colours by name (`keyword = "#c678dd"`, `tab_active = "16 on
    /// 117"`); returns a message per unknown name or unreadable colour.
    pub(crate) fn apply<'a>(
        &mut self,
        colors: impl IntoIterator<Item = (&'a str, &'a str)>,
    ) -> Vec<String> {
        let mut problems = Vec::new();
        for (name, value) in colors {
            let Some((fg, bg)) = parse_pair(value) else {
                problems.push(format!("colors.{name}: can't read colour “{value}”"));
                continue;
            };
            let Some((style, channel)) = self.slot(name) else {
                problems.push(format!(
                    "colors.{name}: unknown name (see docs/usage.md, Themes)"
                ));
                continue;
            };
            *style = match (channel, bg) {
                (_, Some(bg)) => style.fg(fg).bg(bg),
                (Channel::Bg, None) => style.bg(fg),
                (Channel::Fg, None) => style.fg(fg),
            };
        }
        problems
    }

    /// The style named `name` and which colour a single value sets.
    fn slot(&mut self, name: &str) -> Option<(&mut Style, Channel)> {
        use Channel::{Bg, Fg};
        let s = &mut self.syntax;
        Some(match name {
            "keyword" => (&mut s.keyword, Fg),
            "type" => (&mut s.type_name, Fg),
            "function" => (&mut s.function, Fg),
            "string" => (&mut s.string, Fg),
            "syntax_number" => (&mut s.number, Fg),
            "comment" => (&mut s.comment, Fg),
            "parameter" => (&mut s.parameter, Fg),
            "quoted_identifier" => (&mut s.quoted_identifier, Fg),
            "operator" => (&mut s.operator, Fg),
            "border" => (&mut self.border, Fg),
            "border_focused" => (&mut self.border_focused, Fg),
            "title" => (&mut self.title, Fg),
            "header" => (&mut self.header, Fg),
            "dim" => (&mut self.dim, Fg),
            "null" => (&mut self.null, Fg),
            "number" => (&mut self.number, Fg),
            "boolean" => (&mut self.boolean, Fg),
            "error" => (&mut self.error, Fg),
            "success" => (&mut self.success, Fg),
            "accent" => (&mut self.accent, Fg),
            "key" => (&mut self.key, Fg),
            "cursor_line" => (&mut self.cursor_line, Bg),
            "list_selected" => (&mut self.list_selected, Bg),
            "cursor_cell" => (&mut self.cursor_cell, Bg),
            "selection" => (&mut self.selection, Bg),
            "top_bar" => (&mut self.top_bar, Bg),
            "top_bar_title" => (&mut self.top_bar_title, Fg),
            "top_bar_connected" => (&mut self.top_bar_connected, Fg),
            "button" => (&mut self.button, Bg),
            "popup" => (&mut self.popup, Bg),
            "tab" => (&mut self.tab, Bg),
            "tab_active" => (&mut self.tab_active, Bg),
            "badge_normal" => (&mut self.badge_normal, Bg),
            "badge_insert" => (&mut self.badge_insert, Bg),
            "chart_1" => (&mut self.chart[0], Fg),
            "chart_2" => (&mut self.chart[1], Fg),
            "chart_3" => (&mut self.chart[2], Fg),
            "chart_4" => (&mut self.chart[3], Fg),
            "chart_5" => (&mut self.chart[4], Fg),
            "chart_6" => (&mut self.chart[5], Fg),
            _ => return None,
        })
    }

    /// A bundled preset by name.
    pub(crate) fn preset(name: &str) -> Option<Self> {
        let (_, light, colors) = PRESETS.iter().find(|(n, _, _)| *n == name)?;
        let mut theme = if *light { Self::light() } else { Self::dark() };
        let problems = theme.apply(colors.iter().copied());
        debug_assert!(problems.is_empty(), "{problems:?}");
        Some(theme)
    }

    /// The theme for `choice` with `colors` on top; problems (an unknown
    /// preset, a bad colour) are returned for the status bar.
    pub(crate) fn from_settings(
        choice: tablecli_store::ThemeChoice,
        colors: &std::collections::BTreeMap<String, String>,
    ) -> (Self, &'static str, Vec<String>) {
        let mut problems = Vec::new();
        let (mut theme, how) = match &choice {
            tablecli_store::ThemeChoice::Preset(name) => match Self::preset(name) {
                Some(t) => (t, "preset"),
                None => {
                    problems.push(format!(
                        "Unknown theme “{name}” (auto, dark, light, {})",
                        PRESETS.iter().map(|p| p.0).collect::<Vec<_>>().join(", ")
                    ));
                    Self::detect(tablecli_store::ThemeChoice::Auto)
                }
            },
            other => Self::detect(other.clone()),
        };
        problems.extend(theme.apply(colors.iter().map(|(k, v)| (k.as_str(), v.as_str()))));
        (theme, how, problems)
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
            ThemeChoice::Preset(name) => (Self::preset(&name).unwrap_or_else(Self::dark), "preset"),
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

/// Which colour of a style a single value sets.
#[derive(Clone, Copy)]
enum Channel {
    Fg,
    Bg,
}

/// A bundled preset: name, whether built on the light theme, colours by name.
pub(crate) type Preset = (&'static str, bool, &'static [(&'static str, &'static str)]);

/// Bundled presets.
pub(crate) const PRESETS: &[Preset] = &[
    (
        "nord",
        false,
        &[
            ("border", "#4c566a"),
            ("border_focused", "#88c0d0"),
            ("dim", "#616e88"),
            ("null", "#616e88"),
            ("number", "#b48ead"),
            ("boolean", "#b48ead"),
            ("cursor_line", "#3b4252"),
            ("selection", "#434c5e"),
            ("list_selected", "#eceff4 on #5e81ac"),
            ("error", "#bf616a"),
            ("success", "#a3be8c"),
            ("accent", "#ebcb8b"),
            ("key", "#88c0d0"),
            ("top_bar", "#d8dee9 on #3b4252"),
            ("top_bar_title", "#88c0d0 on #3b4252"),
            ("top_bar_connected", "#a3be8c on #3b4252"),
            ("tab", "#d8dee9 on #434c5e"),
            ("tab_active", "#2e3440 on #88c0d0"),
            ("popup", "#eceff4 on #3b4252"),
            ("button", "#eceff4 on #4c566a"),
            ("badge_normal", "#2e3440 on #81a1c1"),
            ("badge_insert", "#2e3440 on #a3be8c"),
            ("keyword", "#81a1c1"),
            ("type", "#8fbcbb"),
            ("function", "#88c0d0"),
            ("string", "#a3be8c"),
            ("syntax_number", "#b48ead"),
            ("comment", "#616e88"),
            ("parameter", "#d08770"),
            ("quoted_identifier", "#8fbcbb"),
            ("operator", "#81a1c1"),
            ("chart_1", "#88c0d0"),
            ("chart_2", "#ebcb8b"),
            ("chart_3", "#b48ead"),
            ("chart_4", "#a3be8c"),
            ("chart_5", "#81a1c1"),
            ("chart_6", "#d08770"),
        ],
    ),
    (
        "gruvbox",
        false,
        &[
            ("border", "#665c54"),
            ("border_focused", "#fabd2f"),
            ("dim", "#928374"),
            ("null", "#928374"),
            ("number", "#d3869b"),
            ("boolean", "#d3869b"),
            ("cursor_line", "#3c3836"),
            ("selection", "#504945"),
            ("list_selected", "#282828 on #fabd2f"),
            ("error", "#fb4934"),
            ("success", "#b8bb26"),
            ("accent", "#fe8019"),
            ("key", "#fabd2f"),
            ("top_bar", "#ebdbb2 on #3c3836"),
            ("top_bar_title", "#fabd2f on #3c3836"),
            ("top_bar_connected", "#b8bb26 on #3c3836"),
            ("tab", "#ebdbb2 on #504945"),
            ("tab_active", "#282828 on #fabd2f"),
            ("popup", "#ebdbb2 on #3c3836"),
            ("button", "#ebdbb2 on #504945"),
            ("badge_normal", "#282828 on #83a598"),
            ("badge_insert", "#282828 on #b8bb26"),
            ("keyword", "#fb4934"),
            ("type", "#fabd2f"),
            ("function", "#8ec07c"),
            ("string", "#b8bb26"),
            ("syntax_number", "#d3869b"),
            ("comment", "#928374"),
            ("parameter", "#fe8019"),
            ("quoted_identifier", "#83a598"),
            ("operator", "#ebdbb2"),
            ("chart_1", "#83a598"),
            ("chart_2", "#fabd2f"),
            ("chart_3", "#d3869b"),
            ("chart_4", "#b8bb26"),
            ("chart_5", "#8ec07c"),
            ("chart_6", "#fe8019"),
        ],
    ),
    (
        "dracula",
        false,
        &[
            ("border", "#6272a4"),
            ("border_focused", "#bd93f9"),
            ("dim", "#6272a4"),
            ("null", "#6272a4"),
            ("number", "#bd93f9"),
            ("boolean", "#bd93f9"),
            ("cursor_line", "#343746"),
            ("selection", "#44475a"),
            ("list_selected", "#282a36 on #bd93f9"),
            ("error", "#ff5555"),
            ("success", "#50fa7b"),
            ("accent", "#ffb86c"),
            ("key", "#8be9fd"),
            ("top_bar", "#f8f8f2 on #343746"),
            ("top_bar_title", "#ff79c6 on #343746"),
            ("top_bar_connected", "#50fa7b on #343746"),
            ("tab", "#f8f8f2 on #44475a"),
            ("tab_active", "#282a36 on #bd93f9"),
            ("popup", "#f8f8f2 on #343746"),
            ("button", "#f8f8f2 on #44475a"),
            ("badge_normal", "#282a36 on #8be9fd"),
            ("badge_insert", "#282a36 on #50fa7b"),
            ("keyword", "#ff79c6"),
            ("type", "#8be9fd"),
            ("function", "#50fa7b"),
            ("string", "#f1fa8c"),
            ("syntax_number", "#bd93f9"),
            ("comment", "#6272a4"),
            ("parameter", "#ffb86c"),
            ("quoted_identifier", "#8be9fd"),
            ("operator", "#ff79c6"),
            ("chart_1", "#8be9fd"),
            ("chart_2", "#ffb86c"),
            ("chart_3", "#ff79c6"),
            ("chart_4", "#50fa7b"),
            ("chart_5", "#bd93f9"),
            ("chart_6", "#f1fa8c"),
        ],
    ),
    (
        "solarized-light",
        true,
        &[
            ("border", "#93a1a1"),
            ("border_focused", "#268bd2"),
            ("dim", "#93a1a1"),
            ("null", "#93a1a1"),
            ("number", "#2aa198"),
            ("boolean", "#d33682"),
            ("cursor_line", "#eee8d5"),
            ("selection", "#e3dcc6"),
            ("list_selected", "#fdf6e3 on #268bd2"),
            ("error", "#dc322f"),
            ("success", "#859900"),
            ("accent", "#cb4b16"),
            ("key", "#268bd2"),
            ("top_bar", "#586e75 on #eee8d5"),
            ("top_bar_title", "#268bd2 on #eee8d5"),
            ("top_bar_connected", "#859900 on #eee8d5"),
            ("tab", "#586e75 on #e3dcc6"),
            ("tab_active", "#fdf6e3 on #268bd2"),
            ("popup", "#586e75 on #eee8d5"),
            ("button", "#586e75 on #e3dcc6"),
            ("badge_normal", "#fdf6e3 on #268bd2"),
            ("badge_insert", "#fdf6e3 on #859900"),
            ("keyword", "#859900"),
            ("type", "#b58900"),
            ("function", "#268bd2"),
            ("string", "#2aa198"),
            ("syntax_number", "#d33682"),
            ("comment", "#93a1a1"),
            ("parameter", "#cb4b16"),
            ("quoted_identifier", "#6c71c4"),
            ("operator", "#657b83"),
            ("chart_1", "#268bd2"),
            ("chart_2", "#cb4b16"),
            ("chart_3", "#d33682"),
            ("chart_4", "#5f7a00"),
            ("chart_5", "#2a8a82"),
            ("chart_6", "#6c71c4"),
        ],
    ),
];

/// Whether the terminal takes 24-bit colour.
fn truecolor() -> bool {
    std::env::var("COLORTERM")
        .is_ok_and(|v| matches!(v.to_ascii_lowercase().as_str(), "truecolor" | "24bit"))
}

/// The 256-colour entry nearest to an RGB colour.
fn nearest_256(r: u8, g: u8, b: u8) -> u8 {
    let level = |v: u8| -> (u8, u8) {
        // xterm cube levels: 0, 95, 135, 175, 215, 255.
        let steps = [0u8, 95, 135, 175, 215, 255];
        let (i, l) = steps
            .iter()
            .enumerate()
            .min_by_key(|(_, s)| (i16::from(**s) - i16::from(v)).unsigned_abs())
            .map_or((0, 0), |(i, s)| (i, *s));
        (i as u8, l)
    };
    let ((ri, rl), (gi, gl), (bi, bl)) = (level(r), level(g), level(b));
    let cube = 16 + 36 * ri + 6 * gi + bi;
    let dist = |a: (u8, u8, u8)| {
        let d = |x: u8, y: u8| (i32::from(x) - i32::from(y)).pow(2);
        d(a.0, r) + d(a.1, g) + d(a.2, b)
    };
    // The gray ramp (232–255) is often closer for grays.
    let avg = (u16::from(r) + u16::from(g) + u16::from(b)) / 3;
    let gi2 = ((avg.saturating_sub(8)) / 10).min(23) as u8;
    let gv = 8 + 10 * gi2;
    if dist((gv, gv, gv)) < dist((rl, gl, bl)) {
        232 + gi2
    } else {
        cube
    }
}

/// `#rrggbb`, `0`–`255`, a colour name (`red`, `darkgray`, `reset`).
fn parse_color(s: &str) -> Option<Color> {
    let s = s.trim();
    if let Some(hex) = s.strip_prefix('#') {
        if hex.len() != 6 {
            return None;
        }
        let n = u32::from_str_radix(hex, 16).ok()?;
        let (r, g, b) = ((n >> 16) as u8, (n >> 8) as u8, n as u8);
        return Some(if truecolor() {
            Color::Rgb(r, g, b)
        } else {
            Color::Indexed(nearest_256(r, g, b))
        });
    }
    if let Ok(n) = s.parse::<u8>() {
        return Some(Color::Indexed(n));
    }
    s.parse::<Color>().ok()
}

/// `colour` or `fg on bg`.
fn parse_pair(s: &str) -> Option<(Color, Option<Color>)> {
    match s.split_once(" on ") {
        Some((fg, bg)) => Some((parse_color(fg)?, Some(parse_color(bg)?))),
        None => Some((parse_color(s)?, None)),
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

    #[test]
    fn presets_and_overrides() {
        for (name, light, _) in PRESETS {
            let t = Theme::preset(name).expect(name);
            assert_eq!(t.light, *light);
        }
        let mut t = Theme::dark();
        assert!(
            t.apply([("keyword", "#c678dd"), ("tab_active", "16 on 117")])
                .is_empty()
        );
        assert_eq!(t.tab_active.bg, Some(Color::Indexed(117)));
        assert_eq!(t.tab_active.fg, Some(Color::Indexed(16)));
        let problems = t.apply([("keyword", "notacolour"), ("bogus", "red")]);
        assert_eq!(problems.len(), 2, "{problems:?}");
        assert_eq!(nearest_256(0x88, 0xc0, 0xd0), 110);
        assert_eq!(nearest_256(0x80, 0x80, 0x80), 244);
    }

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

    /// WCAG contrast of two `#rrggbb` colours.
    fn hex_contrast(a: &str, b: &str) -> f64 {
        let lum = |hex: &str| {
            let n = u32::from_str_radix(&hex[1..], 16).expect("hex");
            let lin = |c: u32| {
                let c = f64::from(c) / 255.0;
                if c <= 0.03928 {
                    c / 12.92
                } else {
                    ((c + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * lin(n >> 16) + 0.7152 * lin((n >> 8) & 255) + 0.0722 * lin(n & 255)
        };
        let (a, b) = (lum(a), lum(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    /// A chart's six colours stand out from the background they are
    /// drawn on (3:1, the least for graphics), in every theme: the dark
    /// one on a dark terminal, the light one on a white one, each preset
    /// on its own background.
    #[test]
    fn chart_colours_are_readable_in_every_theme() {
        for (name, t, background) in [("dark", Theme::dark(), 234), ("light", Theme::light(), 231)]
        {
            for (i, style) in t.chart.iter().enumerate() {
                let c = contrast(style.bg(Color::Indexed(background)));
                assert!(c >= 3.0, "{name} chart_{}: {c:.1}", i + 1);
            }
        }
        let backgrounds = [
            ("nord", "#2e3440"),
            ("gruvbox", "#282828"),
            ("dracula", "#282a36"),
            ("solarized-light", "#fdf6e3"),
        ];
        assert_eq!(backgrounds.len(), PRESETS.len(), "every preset");
        for (name, background) in backgrounds {
            let (_, _, colors) = PRESETS.iter().find(|p| p.0 == name).expect(name);
            for i in 1..=6 {
                let key = format!("chart_{i}");
                let (_, value) = colors
                    .iter()
                    .find(|(k, _)| *k == key)
                    .unwrap_or_else(|| panic!("{name} has no {key}"));
                let c = hex_contrast(value, background);
                assert!(c >= 3.0, "{name} {key}: {c:.1}");
            }
        }
        let mut t = Theme::dark();
        assert!(t.apply([("chart_3", "#123456")]).is_empty());
        assert_ne!(t.chart[2], Theme::dark().chart[2]);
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
