//! Connection form, generated from an adapter's [`OptionSpec`]s.
//!
//! Rows: adapter (choice), name, then one row per option. The form is pure
//! state; the app decides what saving or testing means.

use std::collections::BTreeMap;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Paragraph};
use tablecli_core::secrecy::SecretString;
use tablecli_core::{Adapter, OptionKind, OptionSpec, OptionValues};

use super::theme::Theme;

/// Key of the extra "password command" row (not an adapter option).
pub(crate) const PASSWORD_COMMAND: &str = "password_command";

/// Where a saved connection is filed in the connections list.
pub(crate) const FOLDER: &str = "folder";

static FOLDER_SPEC: OptionSpec = OptionSpec::new(FOLDER, "Folder", OptionKind::Text)
    .placeholder("work")
    .help("Optional: groups connections in the list; in a project, “this project” saves it to the shared .tablecli/connections.toml");

static PASSWORD_COMMAND_SPEC: OptionSpec =
    OptionSpec::new(PASSWORD_COMMAND, "Password command", OptionKind::Text)
        .placeholder("pass show db/prod")
        .help("Optional: a command printing the password (pass, op, vault…); nothing is stored");

/// Read-only checkbox for adapters that don't declare their own.
static READ_ONLY_SPEC: OptionSpec = OptionSpec::new(
    tablecli_core::READ_ONLY_OPTION,
    "Read only",
    OptionKind::Bool,
)
.default("false")
.help("Refuse statements that change data or schema");

/// A command run before connecting, for adapters with a host and a port.
static BEFORE_SPEC: OptionSpec = OptionSpec::new(
    crate::tunnel::BEFORE_OPTION,
    "Run before connecting",
    OptionKind::Text,
)
.placeholder("kubectl port-forward svc/db {port}:5432")
.help("Optional: kept running while connected; {port} is a free local port to connect to");

/// SSH tunnel for adapters with a host and a port.
static SSH_SPEC: OptionSpec =
    OptionSpec::new(crate::tunnel::SSH_OPTION, "SSH tunnel", OptionKind::Text)
        .placeholder("user@bastion")
        .help("Optional: reach the host through ssh (your ~/.ssh/config, keys and agent)");

/// What the user asked the form to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FormAction {
    None,
    Save,
    Test,
    Cancel,
}

#[derive(Debug, Clone)]
struct Field {
    spec: OptionSpec,
    value: String,
    /// A secret is already stored for this option (editing a profile); an
    /// empty value then means "keep it".
    has_saved_secret: bool,
}

/// The form's buttons: label, key (shown as `Label (key)`), action.
const FORM_BUTTONS: &[(&str, &str, FormAction)] = &[
    ("save", "^S", FormAction::Save),
    ("test", "^T", FormAction::Test),
    ("cancel", "Esc", FormAction::Cancel),
];

/// State of the open form.
#[derive(Debug)]
pub(crate) struct ConnectionForm {
    adapters: &'static [&'static dyn Adapter],
    adapter: usize,
    name: String,
    fields: Vec<Field>,
    /// 0 = adapter, 1 = name, 2.. = fields.
    focus: usize,
    /// Session being edited, if any (`None` = new connection).
    pub(crate) editing: Option<usize>,
    /// Profile id being edited, if any.
    pub(crate) profile_id: Option<String>,
    /// Saving a recent (unsaved) entry: it leaves the recent list once saved.
    pub(crate) replaces_recent: Option<Box<tablecli_store::RecentConnection>>,
    /// Message shown under the fields (errors, test results).
    pub(crate) message: Option<(bool, String)>,
    /// Open dropdown for the focused choice row.
    dropdown: Option<Dropdown>,
    /// Where things were drawn, for mouse clicks.
    geometry: Geometry,
    /// The values when first shown, to tell whether anything was typed.
    initial: Option<String>,
}

/// A dropdown list for a choice row.
#[derive(Debug, Clone)]
struct Dropdown {
    labels: Vec<String>,
    selected: usize,
}

#[derive(Debug, Default, Clone)]
struct Geometry {
    /// Form rows: (rect, row index).
    rows: Vec<(Rect, usize)>,
    /// Dropdown items: (rect, option index).
    items: Vec<(Rect, usize)>,
    buttons: Vec<(Rect, FormAction)>,
    form: Rect,
}

impl ConnectionForm {
    /// A blank form for a new connection.
    pub(crate) fn new(adapters: &'static [&'static dyn Adapter]) -> Self {
        let mut form = Self {
            adapters,
            adapter: 0,
            name: String::new(),
            fields: Vec::new(),
            focus: 1,
            editing: None,
            profile_id: None,
            replaces_recent: None,
            message: None,
            dropdown: None,
            geometry: Geometry::default(),
            initial: None,
        };
        form.rebuild_fields(&OptionValues::new(), &[]);
        form
    }

    /// A form pre-filled from existing values. `saved_secrets` lists secret
    /// keys already in the store; `new_secrets` pre-fills secret values (an
    /// ad-hoc connection being saved).
    pub(crate) fn prefilled(
        adapters: &'static [&'static dyn Adapter],
        adapter_id: &str,
        name: &str,
        values: &OptionValues,
        saved_secrets: &[&str],
        new_secrets: &BTreeMap<String, SecretString>,
    ) -> Self {
        let mut form = Self::new(adapters);
        form.adapter = adapters
            .iter()
            .position(|a| a.info().id == adapter_id)
            .unwrap_or(0);
        form.name = name.to_owned();
        form.rebuild_fields(values, saved_secrets);
        for f in &mut form.fields {
            if let Some(s) = new_secrets.get(f.spec.key) {
                use tablecli_core::secrecy::ExposeSecret;
                f.value = s.expose_secret().to_owned();
            }
        }
        form
    }

    pub(crate) fn adapter(&self) -> &'static dyn Adapter {
        self.adapters[self.adapter]
    }

    pub(crate) fn name(&self) -> &str {
        self.name.trim()
    }

    #[cfg(test)]
    pub(crate) fn set_name(&mut self, name: &str) {
        self.name = name.to_owned();
    }

    fn rebuild_fields(&mut self, values: &OptionValues, saved_secrets: &[&str]) {
        let previous: BTreeMap<&str, String> = self
            .fields
            .iter()
            .map(|f| (f.spec.key, f.value.clone()))
            .collect();
        self.fields = self
            .adapter()
            .options()
            .iter()
            .map(|spec| {
                let value = values
                    .get(spec.key)
                    .cloned()
                    .or_else(|| previous.get(spec.key).cloned())
                    .or_else(|| match spec.kind {
                        OptionKind::Bool | OptionKind::Select(_) => spec.default.map(str::to_owned),
                        _ => None,
                    })
                    .unwrap_or_default();
                Field {
                    spec: *spec,
                    value: if spec.is_secret() {
                        String::new()
                    } else {
                        value
                    },
                    has_saved_secret: saved_secrets.contains(&spec.key),
                }
            })
            .collect();
        // Every adapter can be read-only; SQLite and DuckDB declare it.
        if !self
            .fields
            .iter()
            .any(|f| f.spec.key == tablecli_core::READ_ONLY_OPTION)
        {
            let value = values
                .get(tablecli_core::READ_ONLY_OPTION)
                .or_else(|| previous.get(tablecli_core::READ_ONLY_OPTION))
                .cloned()
                .unwrap_or_else(|| "false".into());
            self.fields.push(Field {
                spec: READ_ONLY_SPEC,
                value,
                has_saved_secret: false,
            });
        }
        // Any connection can be filed in a folder.
        {
            let value = values
                .get(FOLDER)
                .or_else(|| previous.get(FOLDER))
                .cloned()
                .unwrap_or_default();
            self.fields.push(Field {
                spec: FOLDER_SPEC,
                value,
                has_saved_secret: false,
            });
        }
        // Every connection can be marked (dev, staging, production) and ask
        // before writes; see `protect.rs`.
        for spec in [
            crate::protect::ENVIRONMENT_SPEC,
            crate::protect::CONFIRM_SPEC,
        ] {
            let value = values
                .get(spec.key)
                .or_else(|| previous.get(spec.key))
                .cloned()
                .or_else(|| spec.default.map(str::to_owned))
                .unwrap_or_default();
            self.fields.push(Field {
                spec,
                value,
                has_saved_secret: false,
            });
        }
        // Server adapters can run a command first and go through an SSH
        // tunnel.
        if crate::tunnel::supports(self.adapter()) {
            let value = values
                .get(crate::tunnel::BEFORE_OPTION)
                .or_else(|| previous.get(crate::tunnel::BEFORE_OPTION))
                .cloned()
                .unwrap_or_default();
            self.fields.push(Field {
                spec: BEFORE_SPEC,
                value,
                has_saved_secret: false,
            });
        }
        if crate::tunnel::supports(self.adapter()) {
            let value = values
                .get(crate::tunnel::SSH_OPTION)
                .or_else(|| previous.get(crate::tunnel::SSH_OPTION))
                .cloned()
                .unwrap_or_default();
            self.fields.push(Field {
                spec: SSH_SPEC,
                value,
                has_saved_secret: false,
            });
        }
        // Adapters with a secret also get an optional password command.
        if self.fields.iter().any(|f| f.spec.is_secret()) {
            let value = values
                .get(PASSWORD_COMMAND)
                .cloned()
                .or_else(|| previous.get(PASSWORD_COMMAND).cloned())
                .unwrap_or_default();
            self.fields.push(Field {
                spec: PASSWORD_COMMAND_SPEC,
                value,
                has_saved_secret: false,
            });
        }
    }

    /// Non-secret values (empty ones omitted so defaults apply).
    pub(crate) fn values(&self) -> OptionValues {
        self.fields
            .iter()
            .filter(|f| !f.spec.is_secret() && !f.value.trim().is_empty())
            .map(|f| (f.spec.key.to_owned(), f.value.trim().to_owned()))
            .collect()
    }

    /// Secrets typed into the form (only non-empty ones).
    pub(crate) fn new_secrets(&self) -> BTreeMap<String, SecretString> {
        self.fields
            .iter()
            .filter(|f| f.spec.is_secret() && !f.value.is_empty())
            .map(|f| (f.spec.key.to_owned(), SecretString::from(f.value.clone())))
            .collect()
    }

    /// Secret keys to keep from the store (saved and not retyped).
    pub(crate) fn kept_secret_keys(&self) -> Vec<&'static str> {
        self.fields
            .iter()
            .filter(|f| f.spec.is_secret() && f.value.is_empty() && f.has_saved_secret)
            .map(|f| f.spec.key)
            .collect()
    }

    fn rows(&self) -> usize {
        2 + self.fields.len()
    }

    pub(crate) fn on_key(&mut self, key: KeyEvent) -> FormAction {
        // Ctrl (or ⌘ where the terminal passes it through). Ctrl+S is safe:
        // raw mode turns flow control off.
        let ctrl = crate::keys::cmd(&key);
        if let Some(d) = &mut self.dropdown {
            match key.code {
                KeyCode::Esc => self.dropdown = None,
                KeyCode::Up | KeyCode::Char('k') => d.selected = d.selected.saturating_sub(1),
                KeyCode::Down | KeyCode::Char('j') => {
                    d.selected = (d.selected + 1).min(d.labels.len().saturating_sub(1));
                }
                KeyCode::Enter | KeyCode::Char(' ') => {
                    let i = d.selected;
                    self.choose(i);
                }
                _ => {}
            }
            return FormAction::None;
        }
        match key.code {
            KeyCode::Esc => return FormAction::Cancel,
            KeyCode::Char('s') if ctrl => return FormAction::Save,
            KeyCode::Char('t') if ctrl || key.modifiers.contains(KeyModifiers::ALT) => {
                return FormAction::Test;
            }
            KeyCode::Down | KeyCode::Tab => self.focus = (self.focus + 1) % self.rows(),
            KeyCode::Up | KeyCode::BackTab => {
                self.focus = (self.focus + self.rows() - 1) % self.rows();
            }
            KeyCode::Enter if self.is_choice() => self.open_dropdown(),
            KeyCode::Enter => {
                if self.focus + 1 == self.rows() {
                    return FormAction::Save;
                }
                self.focus += 1;
            }
            KeyCode::Left | KeyCode::Right => {
                let forward = key.code == KeyCode::Right;
                self.cycle(forward);
            }
            KeyCode::Char(' ') if self.is_choice() => self.open_dropdown(),
            _ => {
                if let Some(text) = self.text_mut() {
                    crate::keys::edit_line(text, &key);
                }
            }
        }
        self.message = None;
        FormAction::None
    }

    /// A dropdown is open: its list moves with `j`/`k`, and nothing is
    /// typed into a field.
    pub(crate) fn choosing(&self) -> bool {
        self.dropdown.is_some()
    }

    /// Opens the dropdown for the focused choice row (flags just toggle).
    fn open_dropdown(&mut self) {
        let (labels, selected): (Vec<String>, usize) = match self.focus {
            0 if self.editing.is_none() => (
                self.adapters
                    .iter()
                    .map(|a| a.info().name.to_owned())
                    .collect(),
                self.adapter,
            ),
            0 | 1 => return,
            i => match self.fields[i - 2].spec.kind {
                OptionKind::Bool => return self.cycle(true),
                OptionKind::Select(choices) => (
                    choices.iter().map(|(_, l)| (*l).to_owned()).collect(),
                    choices
                        .iter()
                        .position(|(v, _)| *v == self.fields[i - 2].value)
                        .unwrap_or(0),
                ),
                _ => return,
            },
        };
        self.dropdown = Some(Dropdown { labels, selected });
    }

    /// Applies option `index` of the open dropdown.
    fn choose(&mut self, index: usize) {
        self.dropdown = None;
        match self.focus {
            0 if self.editing.is_none() => {
                if index < self.adapters.len() && index != self.adapter {
                    let values = self.values();
                    self.adapter = index;
                    self.rebuild_fields(&values, &[]);
                }
            }
            0 | 1 => {}
            i => {
                let field = &mut self.fields[i - 2];
                if let OptionKind::Select(choices) = field.spec.kind
                    && let Some((v, _)) = choices.get(index)
                {
                    field.value = (*v).to_owned();
                }
            }
        }
    }

    /// Handles a mouse click at `(x, y)`.
    fn snapshot(&self) -> String {
        let values: Vec<&str> = self.fields.iter().map(|f| f.value.as_str()).collect();
        format!("{}\u{0}{}\u{0}{values:?}", self.adapter, self.name)
    }

    /// Something was typed or chosen since the form was shown.
    pub(crate) fn is_dirty(&self) -> bool {
        self.initial.as_ref().is_some_and(|i| *i != self.snapshot())
    }

    pub(crate) fn on_click(&mut self, x: u16, y: u16) -> FormAction {
        let pos = ratatui::layout::Position::new(x, y);
        // Outside the form: close it, unless that would lose typing.
        if self.dropdown.is_none() && !self.geometry.form.contains(pos) {
            if !self.is_dirty() {
                return FormAction::Cancel;
            }
            self.message = Some((false, "Unsaved changes: Esc discards them".into()));
            return FormAction::None;
        }
        if self.dropdown.is_some() {
            let hit = self
                .geometry
                .items
                .iter()
                .find(|(r, _)| r.contains(pos))
                .map(|&(_, i)| i);
            match hit {
                Some(i) => self.choose(i),
                None => self.dropdown = None,
            }
            return FormAction::None;
        }
        if let Some(&(_, action)) = self.geometry.buttons.iter().find(|(r, _)| r.contains(pos)) {
            return action;
        }
        if let Some(&(_, row)) = self.geometry.rows.iter().find(|(r, _)| r.contains(pos)) {
            let again = self.focus == row;
            self.focus = row;
            self.message = None;
            // A click on a choice opens its dropdown (or toggles a flag).
            if self.is_choice() && (again || row == 0 || self.is_select_row(row)) {
                self.open_dropdown();
            }
            return FormAction::None;
        }
        if !self.geometry.form.contains(pos) {
            return FormAction::Cancel;
        }
        FormAction::None
    }

    fn is_select_row(&self, row: usize) -> bool {
        row >= 2
            && self
                .fields
                .get(row - 2)
                .is_some_and(|f| matches!(f.spec.kind, OptionKind::Select(_) | OptionKind::Bool))
    }

    /// Pastes text into the focused text field (first line only).
    pub(crate) fn paste(&mut self, text: &str) {
        if let Some(t) = self.text_mut() {
            t.push_str(text.lines().next().unwrap_or(""));
        }
    }

    fn is_choice(&self) -> bool {
        match self.focus {
            0 => true,
            1 => false,
            i => matches!(
                self.fields[i - 2].spec.kind,
                OptionKind::Bool | OptionKind::Select(_)
            ),
        }
    }

    fn text_mut(&mut self) -> Option<&mut String> {
        if self.is_choice() {
            return None;
        }
        match self.focus {
            1 => Some(&mut self.name),
            i => self.fields.get_mut(i - 2).map(|f| &mut f.value),
        }
    }

    fn cycle(&mut self, forward: bool) {
        let step = |i: usize, n: usize| {
            if forward {
                (i + 1) % n
            } else {
                (i + n - 1) % n
            }
        };
        match self.focus {
            0 if self.editing.is_none() => {
                let values = self.values();
                self.adapter = step(self.adapter, self.adapters.len());
                self.rebuild_fields(&values, &[]);
            }
            0 | 1 => {}
            i => {
                let field = &mut self.fields[i - 2];
                match field.spec.kind {
                    OptionKind::Bool => {
                        field.value = if field.value == "true" {
                            "false"
                        } else {
                            "true"
                        }
                        .into();
                    }
                    OptionKind::Select(choices) if !choices.is_empty() => {
                        let cur = choices
                            .iter()
                            .position(|(v, _)| *v == field.value)
                            .unwrap_or(0);
                        field.value = choices[step(cur, choices.len())].0.to_owned();
                    }
                    _ => {}
                }
            }
        }
    }

    pub(crate) fn render(&mut self, frame: &mut Frame<'_>, theme: &Theme) {
        if self.initial.is_none() {
            self.initial = Some(self.snapshot());
        }
        let area = frame.area();
        let label_w = 18usize;
        let width = 72.min(area.width.saturating_sub(4));
        // Long errors ("error connecting to server: failed to lookup address
        // information: …") wrap inside the form instead of running off its
        // edge; the form grows by the extra lines.
        let message_lines = self.message.as_ref().map(|(ok, m)| {
            let text_w = usize::from(width.saturating_sub(4)).max(1);
            (*ok, wrap_words(m, text_w))
        });
        let extra = message_lines
            .as_ref()
            .map_or(0, |(_, l)| l.len().saturating_sub(1)) as u16;
        let height = (self.rows() as u16 + 9 + extra).min(area.height.saturating_sub(2));
        let rect = Rect::new(
            area.x + (area.width - width) / 2,
            area.y + (area.height - height) / 2,
            width,
            height,
        );
        let mut lines = Vec::new();
        let row = |focused: bool, label: &str, value: Vec<Span<'static>>| {
            let marker = if focused { "▸ " } else { "  " };
            let mut spans = vec![
                Span::styled(marker.to_owned(), theme.key),
                Span::styled(
                    format!("{label:<label_w$}"),
                    if focused { theme.header } else { theme.dim },
                ),
            ];
            spans.extend(value);
            Line::from(spans)
        };
        let adapter_value = if self.editing.is_some() {
            vec![Span::raw(self.adapter().info().name)]
        } else {
            vec![
                Span::styled("[ ", theme.dim),
                Span::raw(self.adapter().info().name),
                Span::styled(" ▾ ]", theme.dim),
            ]
        };
        lines.push(row(self.focus == 0, "Database", adapter_value));
        lines.push(row(
            self.focus == 1,
            "Name",
            text_value(
                &self.name,
                "my connection",
                false,
                false,
                self.focus == 1,
                theme,
            ),
        ));
        for (i, f) in self.fields.iter().enumerate() {
            let focused = self.focus == i + 2;
            let label = if f.spec.required {
                format!("{} *", f.spec.label)
            } else {
                f.spec.label.to_owned()
            };
            let value = match f.spec.kind {
                OptionKind::Bool => vec![Span::raw(if f.value == "true" { "[x]" } else { "[ ]" })],
                OptionKind::Select(choices) => {
                    let label = choices
                        .iter()
                        .find(|(v, _)| *v == f.value)
                        .map_or(f.value.as_str(), |(_, l)| *l);
                    vec![
                        Span::styled("[ ", theme.dim),
                        Span::raw(label.to_owned()),
                        Span::styled(" ▾ ]", theme.dim),
                    ]
                }
                OptionKind::Secret => {
                    let placeholder = if f.has_saved_secret {
                        "(saved in keychain — type to replace)"
                    } else {
                        "(not set)"
                    };
                    text_value(&f.value, placeholder, true, false, focused, theme)
                }
                _ => text_value(
                    &f.value,
                    f.spec.placeholder,
                    false,
                    f.spec.default.is_some(),
                    focused,
                    theme,
                ),
            };
            lines.push(row(focused, &label, value));
        }
        lines.push(Line::raw(""));
        lines.push(Line::raw(""));
        if let Some(help) = self.focused_help() {
            lines.push(Line::styled(format!("  {help}"), theme.dim));
        } else {
            lines.push(Line::raw(""));
        }
        match message_lines {
            Some((ok, wrapped)) => {
                let style = if ok { theme.success } else { theme.error };
                lines.extend(
                    wrapped
                        .into_iter()
                        .map(|l| Line::styled(format!("  {l}"), style)),
                );
            }
            None => lines.push(Line::raw("")),
        }
        let title = if self.profile_id.is_some() {
            " Edit connection "
        } else if self.editing.is_some() || self.replaces_recent.is_some() {
            " Save connection "
        } else {
            " New connection "
        };
        // Geometry for clicks: rows start right inside the border.
        let inner = Rect::new(
            rect.x + 1,
            rect.y + 1,
            rect.width.saturating_sub(2),
            rect.height.saturating_sub(2),
        );
        self.geometry = Geometry {
            rows: (0..self.rows())
                .filter(|&i| (i as u16) < inner.height)
                .map(|i| (Rect::new(inner.x, inner.y + i as u16, inner.width, 1), i))
                .collect(),
            items: Vec::new(),
            // Filled in when the hints are drawn.
            buttons: Vec::new(),
            form: rect,
        };
        frame.render_widget(Clear, rect);
        frame.render_widget(
            Paragraph::new(lines).block(
                Block::bordered()
                    .border_type(BorderType::Rounded)
                    .border_style(theme.border_focused)
                    .title(title),
            ),
            rect,
        );
        // The actions in the bottom border, like every popup's.
        use crate::ui::modal::hint;
        // Esc last: it stays when narrow screens drop hints.
        let action_hint = |i: usize| {
            let (label, key, action) = FORM_BUTTONS[i];
            let h = hint(key, label);
            if action == FormAction::Save {
                h.primary()
            } else {
                h
            }
        };
        let hints = vec![
            action_hint(0),
            action_hint(1),
            hint("↑↓", "field"),
            hint("←→", "cycle"),
            action_hint(2),
        ];
        let placed = crate::ui::modal::hint_line(
            frame.buffer_mut(),
            rect,
            &hints,
            theme.border_focused,
            theme,
        );
        self.geometry.buttons = placed
            .into_iter()
            .filter_map(|(r, i)| match i {
                0 | 1 => Some((r, FORM_BUTTONS[i].2)),
                4 => Some((r, FORM_BUTTONS[2].2)),
                _ => None,
            })
            .collect();
        self.render_dropdown(frame, theme, inner, label_w as u16);
    }

    /// Draws the open dropdown under its row.
    fn render_dropdown(&mut self, frame: &mut Frame<'_>, theme: &Theme, inner: Rect, label_w: u16) {
        let Some(d) = &self.dropdown else {
            return;
        };
        let screen = frame.area();
        let x = inner.x + 2 + label_w;
        let row_y = inner.y + self.focus as u16;
        let width = d
            .labels
            .iter()
            .map(|l| unicode_width::UnicodeWidthStr::width(l.as_str()))
            .max()
            .unwrap_or(10)
            .min(usize::from(u16::MAX) - 4) as u16
            + 4;
        let height = u16::try_from(d.labels.len())
            .unwrap_or(u16::MAX)
            .saturating_add(2)
            .min(screen.height);
        let y = if row_y.saturating_add(1).saturating_add(height) <= screen.bottom() {
            row_y + 1
        } else {
            row_y.saturating_sub(height).max(screen.y)
        };
        // Inside the screen; on a short one, fewer rows, scrolled to keep
        // the selected one in view.
        let rect = Rect::new(
            x.min(screen.right().saturating_sub(width)),
            y,
            width,
            height,
        )
        .intersection(screen);
        frame.render_widget(Clear, rect);
        frame.render_widget(
            Block::bordered()
                .border_type(BorderType::Rounded)
                .border_style(theme.border_focused),
            rect,
        );
        let buf = frame.buffer_mut();
        let mut items = Vec::new();
        let rows = usize::from(rect.height.saturating_sub(2));
        let offset = d.selected.saturating_sub(rows.saturating_sub(1));
        for (n, (i, label)) in d
            .labels
            .iter()
            .enumerate()
            .skip(offset)
            .take(rows)
            .enumerate()
        {
            let r = Rect::new(
                rect.x + 1,
                rect.y + 1 + n as u16,
                rect.width.saturating_sub(2),
                1,
            );
            let style = if i == d.selected {
                theme.cursor_cell
            } else {
                theme.popup
            };
            buf.set_style(r, style);
            buf.set_stringn(
                r.x + 1,
                r.y,
                label,
                usize::from(r.width.saturating_sub(1)),
                style,
            );
            items.push((r, i));
        }
        self.geometry.items = items;
    }

    fn focused_help(&self) -> Option<&'static str> {
        match self.focus {
            0 if self.editing.is_some() => {
                Some("The database type of a saved connection can't be changed")
            }
            0 => Some("Choose the database type: Enter or click opens the list"),
            1 => Some("Shown in the catalog; also usable as `tablecli <name>`"),
            i => self
                .fields
                .get(i - 2)
                .map(|f| f.spec.help)
                .filter(|h| !h.is_empty()),
        }
    }
}

fn text_value(
    value: &str,
    placeholder: &str,
    mask: bool,
    is_default: bool,
    focused: bool,
    theme: &Theme,
) -> Vec<Span<'static>> {
    let mut spans = if value.is_empty() {
        let hint = if is_default && !placeholder.is_empty() {
            format!("{placeholder} (default)")
        } else {
            placeholder.to_owned()
        };
        vec![Span::styled(hint, theme.dim)]
    } else if mask {
        vec![Span::raw("•".repeat(value.chars().count()))]
    } else {
        vec![Span::raw(value.to_owned())]
    };
    if focused {
        spans.insert(0, Span::raw(""));
        spans.push(Span::styled(
            "▏",
            Style::default().fg(ratatui::style::Color::Cyan),
        ));
    }
    spans
}

/// Splits `text` into lines at most `width` columns wide, breaking at spaces
/// and cutting words longer than a line. Newlines in `text` are kept.
fn wrap_words(text: &str, width: usize) -> Vec<String> {
    use unicode_width::UnicodeWidthChar;
    let mut out = Vec::new();
    for para in text.lines() {
        let mut line = String::new();
        let mut line_w = 0;
        for word in para.split_whitespace() {
            let word_w: usize = word.chars().map(|c| c.width().unwrap_or(0)).sum();
            if line_w > 0 && line_w + 1 + word_w <= width {
                line.push(' ');
                line.push_str(word);
                line_w += 1 + word_w;
                continue;
            }
            if line_w > 0 {
                out.push(std::mem::take(&mut line));
                line_w = 0;
            }
            for c in word.chars() {
                let w = c.width().unwrap_or(0);
                if line_w + w > width && line_w > 0 {
                    out.push(std::mem::take(&mut line));
                    line_w = 0;
                }
                line.push(c);
                line_w += w;
            }
        }
        out.push(line);
    }
    if out.is_empty() {
        out.push(String::new());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyEventKind, KeyEventState, KeyModifiers};

    #[test]
    fn wrap_words_breaks_long_errors() {
        let msg = "shop db: connection failed: error connecting to server: failed to lookup address information: Temporary failure in name resolution";
        let lines = wrap_words(msg, 40);
        assert!(lines.len() > 1);
        assert!(lines.iter().all(|l| l.chars().count() <= 40), "{lines:?}");
        assert_eq!(lines.join(" "), msg);
        assert_eq!(wrap_words("abcdefgh", 3), ["abc", "def", "gh"]);
        assert_eq!(wrap_words("", 10), [""]);
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent {
            code,
            modifiers: KeyModifiers::NONE,
            kind: KeyEventKind::Press,
            state: KeyEventState::NONE,
        }
    }

    fn type_text(form: &mut ConnectionForm, text: &str) {
        for c in text.chars() {
            form.on_key(key(KeyCode::Char(c)));
        }
    }

    #[test]
    fn fills_name_and_options_and_routes_secrets() {
        let adapters = crate::registry::adapters();
        let Some(pg) = adapters.iter().position(|a| a.info().id == "postgres") else {
            return; // built without postgres
        };
        let mut form = ConnectionForm::new(adapters);
        form.focus = 0;
        for _ in 0..pg {
            form.on_key(key(KeyCode::Right));
        }
        assert_eq!(form.adapter().info().id, "postgres");
        form.on_key(key(KeyCode::Down));
        type_text(&mut form, "local");
        // host, port, database, user, password, sslmode
        form.on_key(key(KeyCode::Down));
        type_text(&mut form, "db.local");
        form.on_key(key(KeyCode::Down));
        form.on_key(key(KeyCode::Down));
        form.on_key(key(KeyCode::Down));
        type_text(&mut form, "me");
        form.on_key(key(KeyCode::Down));
        type_text(&mut form, "s3cret");
        form.on_key(key(KeyCode::Down));
        form.on_key(key(KeyCode::Right)); // sslmode prefer → require
        assert_eq!(form.name(), "local");
        let values = form.values();
        assert_eq!(values.get("host").map(String::as_str), Some("db.local"));
        assert_eq!(values.get("user").map(String::as_str), Some("me"));
        assert_eq!(values.get("sslmode").map(String::as_str), Some("require"));
        assert!(!values.contains_key("password"), "secret never in values");
        assert!(form.new_secrets().contains_key("password"));
        // Enter on a choice row opens its dropdown; Ctrl+S saves.
        form.on_key(key(KeyCode::Enter));
        assert!(form.dropdown.is_some());
        form.on_key(key(KeyCode::Esc));
        assert!(
            form.dropdown.is_none(),
            "Esc closes the dropdown, not the form"
        );
        let save = KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL);
        assert_eq!(form.on_key(save), FormAction::Save);
    }

    #[test]
    fn dropdown_changes_the_database_type() {
        let adapters = crate::registry::adapters();
        if adapters.len() < 2 {
            return;
        }
        let mut form = ConnectionForm::new(adapters);
        form.focus = 0;
        form.on_key(key(KeyCode::Enter));
        assert_eq!(
            form.dropdown.as_ref().map(|d| d.labels.len()),
            Some(adapters.len())
        );
        form.on_key(key(KeyCode::Down));
        form.on_key(key(KeyCode::Enter));
        assert_eq!(form.adapter().info().id, adapters[1].info().id);
        assert!(form.dropdown.is_none());
    }

    #[test]
    fn keeps_saved_secrets_unless_retyped() {
        let adapters = crate::registry::adapters();
        if !adapters.iter().any(|a| a.info().id == "postgres") {
            return;
        }
        let form = ConnectionForm::prefilled(
            adapters,
            "postgres",
            "prod",
            &OptionValues::new(),
            &["password"],
            &BTreeMap::new(),
        );
        assert_eq!(form.kept_secret_keys(), vec!["password"]);
        assert!(form.new_secrets().is_empty());
    }
}
