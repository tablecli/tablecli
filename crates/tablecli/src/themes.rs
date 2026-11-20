//! The theme picker: `:theme` lists the built-in themes and previews the
//! highlighted one live; Enter keeps it for the session, Esc goes back.
//! `:theme nord` switches directly.

use crossterm::event::{KeyCode, KeyEvent};

use crate::app::{App, Outcome, Overlay};
use crate::ui::theme::{PRESETS, Theme};

/// Names offered: the two base themes, then the presets.
pub(crate) fn names() -> Vec<&'static str> {
    ["dark", "light"]
        .into_iter()
        .chain(PRESETS.iter().map(|p| p.0))
        .collect()
}

fn theme_named(name: &str) -> Option<Theme> {
    match name {
        "dark" => Some(Theme::dark()),
        "light" => Some(Theme::light()),
        other => Theme::preset(other),
    }
}

impl App {
    /// `:theme [name]`.
    pub(crate) fn theme_command(&mut self, name: Option<&str>) {
        match name {
            Some(n) => match theme_named(&n.to_ascii_lowercase()) {
                Some(t) => {
                    self.set_theme(t);
                    self.status = Some(kept(n));
                }
                None => {
                    self.status = Some(Outcome::Error(format!(
                        "Unknown theme “{n}” ({})",
                        names().join(", ")
                    )));
                }
            },
            None => {
                self.push_overlay(Overlay::Themes {
                    selected: 0,
                    before: Box::new(self.theme.clone()),
                });
                self.preview_theme();
            }
        }
    }

    fn preview_theme(&mut self) {
        let Some(Overlay::Themes { selected, .. }) = &self.overlay else {
            return;
        };
        if let Some(t) = names().get(*selected).and_then(|n| theme_named(n)) {
            self.set_theme(t);
        }
    }

    pub(crate) fn on_themes_key(&mut self, key: KeyEvent) {
        let Some(Overlay::Themes { selected, before }) = &mut self.overlay else {
            return;
        };
        let last = names().len() - 1;
        match key.code {
            KeyCode::Esc => {
                let before = (**before).clone();
                self.close_overlay();
                self.set_theme(before);
            }
            KeyCode::Enter => {
                let name = names()[*selected];
                self.close_overlay();
                self.status = Some(kept(name));
            }
            KeyCode::Down | KeyCode::Char('j') => {
                *selected = (*selected + 1).min(last);
                self.preview_theme();
            }
            KeyCode::Up | KeyCode::Char('k') => {
                *selected = selected.saturating_sub(1);
                self.preview_theme();
            }
            _ => {}
        }
    }
}

fn kept(name: &str) -> Outcome {
    Outcome::Info(format!(
        "Theme {name} for this session; theme = \"{name}\" in settings.toml keeps it"
    ))
}

#[cfg(test)]
mod tests {
    use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};

    use crate::app::{App, Overlay};

    #[test]
    fn picker_previews_and_esc_restores() {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            tx,
            None,
            None,
            std::sync::Arc::new(tablecli_store::MemoryStore::default()),
        );
        app.dismiss_overlays();
        let original = format!("{:?}", app.theme.syntax.keyword);
        app.run_command(":theme");
        assert!(matches!(app.overlay, Some(Overlay::Themes { .. })));
        let key =
            |app: &mut App, code| app.on_event(Event::Key(KeyEvent::new(code, KeyModifiers::NONE)));
        key(&mut app, KeyCode::Down);
        key(&mut app, KeyCode::Down);
        assert_ne!(
            format!("{:?}", app.theme.syntax.keyword),
            original,
            "nord preview"
        );
        key(&mut app, KeyCode::Esc);
        assert_eq!(format!("{:?}", app.theme.syntax.keyword), original);
        app.run_command(":theme gruvbox");
        assert!(app.overlay.is_none());
        assert_ne!(format!("{:?}", app.theme.syntax.keyword), original);
    }

    #[test]
    fn tab_width_applies_to_every_editor() {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            tx,
            None,
            None,
            std::sync::Arc::new(tablecli_store::MemoryStore::default()),
        );
        app.set_tab_width(2);
        app.new_tab(None);
        assert!(
            app.tabs
                .iter()
                .all(|t| t.editor.textarea().tab_length() == 2)
        );
    }
}
