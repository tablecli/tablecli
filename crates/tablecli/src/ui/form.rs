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
    /// Message shown under the fields (errors, test results).
    pub(crate) message: Option<(bool, String)>,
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
            message: None,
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
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc => return FormAction::Cancel,
            KeyCode::Char('s') if ctrl => return FormAction::Save,
            KeyCode::Char('t') if ctrl => return FormAction::Test,
            KeyCode::Down | KeyCode::Tab => self.focus = (self.focus + 1) % self.rows(),
            KeyCode::Up | KeyCode::BackTab => {
                self.focus = (self.focus + self.rows() - 1) % self.rows();
            }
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
            KeyCode::Char(' ') if self.is_choice() => self.cycle(true),
            KeyCode::Char('u') if ctrl => {
                if let Some(text) = self.text_mut() {
                    text.clear();
                }
            }
            KeyCode::Backspace => {
                if let Some(text) = self.text_mut() {
                    text.pop();
                }
            }
            KeyCode::Char(c) if !ctrl => {
                if let Some(text) = self.text_mut() {
                    text.push(c);
                }
            }
            _ => {}
        }
        self.message = None;
        FormAction::None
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

    pub(crate) fn render(&self, frame: &mut Frame<'_>, theme: &Theme) {
        let area = frame.area();
        let label_w = 18usize;
        let height = (self.rows() as u16 + 7).min(area.height.saturating_sub(2));
        let width = 72.min(area.width.saturating_sub(4));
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
                Span::styled("◂ ", theme.dim),
                Span::raw(self.adapter().info().name),
                Span::styled(" ▸", theme.dim),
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
                        Span::styled("◂ ", theme.dim),
                        Span::raw(label.to_owned()),
                        Span::styled(" ▸", theme.dim),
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
        if let Some(help) = self.focused_help() {
            lines.push(Line::styled(format!("  {help}"), theme.dim));
        } else {
            lines.push(Line::raw(""));
        }
        match &self.message {
            Some((true, m)) => lines.push(Line::styled(format!("  {m}"), theme.success)),
            Some((false, m)) => lines.push(Line::styled(format!("  {m}"), theme.error)),
            None => lines.push(Line::raw("")),
        }
        let title = if self.editing.is_some() {
            " Edit connection "
        } else {
            " New connection "
        };
        frame.render_widget(Clear, rect);
        frame.render_widget(
            Paragraph::new(lines).block(
                Block::bordered()
                    .border_type(BorderType::Rounded)
                    .border_style(theme.border_focused)
                    .title(title)
                    .title_bottom(Line::from(vec![
                        Span::styled(" ^S", theme.key),
                        Span::styled(" save  ", theme.dim),
                        Span::styled("^T", theme.key),
                        Span::styled(" test  ", theme.dim),
                        Span::styled("←→", theme.key),
                        Span::styled(" choose  ", theme.dim),
                        Span::styled("Esc", theme.key),
                        Span::styled(" cancel ", theme.dim),
                    ])),
            ),
            rect,
        );
    }

    fn focused_help(&self) -> Option<&'static str> {
        match self.focus {
            0 if self.editing.is_some() => {
                Some("The database type of a saved connection can't be changed")
            }
            0 => Some("Choose the database type with ← →"),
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

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyEventKind, KeyEventState};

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
        let adapters = crate::registry::ADAPTERS;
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
        assert_eq!(form.on_key(key(KeyCode::Enter)), FormAction::Save);
    }

    #[test]
    fn keeps_saved_secrets_unless_retyped() {
        let adapters = crate::registry::ADAPTERS;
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
