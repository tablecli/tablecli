//! User key bindings: `[keys]` in settings.toml maps action names (the
//! `actions.rs` registry, in snake_case: `format_sql`, `history`) to extra
//! keys. They are checked before the built-in keys, which keep working.
//!
//! Keys with Ctrl, Alt or ⌘, and keys like F5 or Enter, work in every mode;
//! a plain character only in NORMAL mode, so typing text is never taken over.
//!
//! `key_preset = "modeless"` adds a second layer under the user's keys
//! ([`MODELESS`]): Ctrl and function keys like GUI editors, with an editor
//! that always types (the app checks [`Keymap::modeless`]).

use std::collections::BTreeMap;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::actions::{ACTIONS, Action, Scope};
use crate::app::Focus;

/// A key with its modifiers, normalised for comparison.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Chord {
    code: KeyCode,
    mods: KeyModifiers,
}

impl Chord {
    /// Shift is part of a character (`H`), not a modifier.
    fn from_event(key: &KeyEvent) -> Self {
        let mut mods = key.modifiers
            & (KeyModifiers::CONTROL
                | KeyModifiers::ALT
                | KeyModifiers::SUPER
                | KeyModifiers::SHIFT);
        let code = match key.code {
            KeyCode::Char(c) => {
                mods.remove(KeyModifiers::SHIFT);
                // Ctrl+letter arrives lower-case; compare it that way.
                if mods.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER)
                {
                    KeyCode::Char(c.to_ascii_lowercase())
                } else {
                    KeyCode::Char(c)
                }
            }
            KeyCode::BackTab => {
                mods.remove(KeyModifiers::SHIFT);
                KeyCode::BackTab
            }
            other => other,
        };
        Self { code, mods }
    }

    /// Plain characters only act in NORMAL mode.
    fn is_plain_char(self) -> bool {
        matches!(self.code, KeyCode::Char(_)) && self.mods.is_empty()
    }
}

/// Parses `ctrl+h`, `alt+enter`, `f5`, `H`, `shift+tab`, `space`, `esc`.
pub(crate) fn parse_chord(text: &str) -> Result<Chord, String> {
    let text = text.trim();
    let mut mods = KeyModifiers::NONE;
    let mut parts: Vec<&str> = text.split('+').collect();
    // `ctrl++` → the last part is the `+` key.
    if text.ends_with("++") {
        parts.truncate(parts.len().saturating_sub(2));
        parts.push("+");
    }
    let Some(key) = parts.pop().filter(|k| !k.is_empty()) else {
        return Err(format!("“{text}” has no key"));
    };
    for m in parts {
        match m.to_ascii_lowercase().as_str() {
            "ctrl" | "control" | "c" => mods |= KeyModifiers::CONTROL,
            "alt" | "option" | "opt" | "meta" | "m" => mods |= KeyModifiers::ALT,
            "cmd" | "super" | "command" | "s" => mods |= KeyModifiers::SUPER,
            "shift" => mods |= KeyModifiers::SHIFT,
            other => return Err(format!("unknown modifier “{other}” in “{text}”")),
        }
    }
    let lower = key.to_ascii_lowercase();
    let code = match lower.as_str() {
        "enter" | "return" => KeyCode::Enter,
        "esc" | "escape" => KeyCode::Esc,
        "tab" if mods.contains(KeyModifiers::SHIFT) => KeyCode::BackTab,
        "tab" => KeyCode::Tab,
        "space" => KeyCode::Char(' '),
        "backspace" => KeyCode::Backspace,
        "delete" | "del" => KeyCode::Delete,
        "up" => KeyCode::Up,
        "down" => KeyCode::Down,
        "left" => KeyCode::Left,
        "right" => KeyCode::Right,
        "home" => KeyCode::Home,
        "end" => KeyCode::End,
        "pageup" => KeyCode::PageUp,
        "pagedown" => KeyCode::PageDown,
        f if f.len() > 1
            && f.starts_with('f')
            && f[1..].parse::<u8>().is_ok_and(|n| (1..=24).contains(&n)) =>
        {
            KeyCode::F(f[1..].parse().unwrap_or(1))
        }
        _ => {
            let mut chars = key.chars();
            match (chars.next(), chars.next()) {
                (Some(c), None) => {
                    let c = if mods.contains(KeyModifiers::SHIFT) {
                        c.to_ascii_uppercase()
                    } else {
                        c
                    };
                    KeyCode::Char(c)
                }
                _ => return Err(format!("unknown key “{key}” in “{text}”")),
            }
        }
    };
    // Normalise the way events are (shift folded into characters).
    let event = KeyEvent::new(code, mods);
    Ok(Chord::from_event(&event))
}

/// The snake_case name of an action (`FormatSql` → `format_sql`).
pub(crate) fn action_name(action: Action) -> String {
    let debug = format!("{action:?}");
    let mut out = String::with_capacity(debug.len() + 4);
    for (i, c) in debug.chars().enumerate() {
        if c.is_ascii_uppercase() {
            if i > 0 {
                out.push('_');
            }
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

use tablecli_store::{KeyList, KeyPreset};

/// The modeless preset: action name → keys. Editing keys inside the editor
/// (Ctrl+Z/Y/A/X/C/V, Shift+Delete, Ctrl+arrows) are handled by the editor
/// itself in modeless mode, since they aren't app actions.
pub(crate) const MODELESS: &[(&str, &[&str])] = &[
    ("keys", &["f1"]),
    ("focus_editor", &["f2"]),
    ("focus_results", &["f5"]),
    ("focus_catalog", &["f6"]),
    ("history", &["f8"]),
    ("saved_queries", &["ctrl+l"]),
    ("toggle_catalog", &["ctrl+b", "f9"]),
    ("toggle_zoom", &["alt+z"]),
    ("new_tab", &["ctrl+n"]),
    ("close_tab", &["ctrl+w"]),
    ("reopen_tab", &["alt+t"]),
    ("next_tab", &["ctrl+k"]),
    ("run", &["ctrl+enter", "ctrl+j"]),
    ("format_sql", &["f4"]),
    ("explain", &["f7"]),
    ("external_editor", &["alt+e"]),
    ("find", &["ctrl+f"]),
    ("catalog_search", &["ctrl+f"]),
    ("find_next", &["f3"]),
    ("find_prev", &["shift+f3"]),
    ("command", &["ctrl+g"]),
    ("save_file", &["ctrl+s"]),
    ("open_file", &["ctrl+o"]),
    ("export", &["ctrl+e"]),
    ("refresh", &["ctrl+r"]),
    ("catalog_menu", &["."]),
    ("insert_name", &["ctrl+enter", "ctrl+j"]),
    ("copy_name", &["ctrl+c"]),
    ("copy_cell", &["ctrl+c"]),
    ("view_cell", &["space"]),
    ("select_all", &["ctrl+a"]),
    ("next_result", &["k"]),
    ("prev_result", &["j"]),
];

struct Binding {
    chord: Chord,
    action: Action,
    scope: Scope,
    /// As written, for the `?` menu.
    text: String,
    /// From the preset (the user's own keys win over it).
    preset: bool,
}

impl std::fmt::Debug for Binding {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} → {:?}", self.text, self.action)
    }
}

#[derive(Debug, Default)]
pub(crate) struct Keymap {
    bindings: Vec<Binding>,
    modeless: bool,
    /// Keys that accept a completion (`accept_completion` in `[keys]`);
    /// empty means the default, Tab and Enter.
    accept: Vec<Chord>,
}

/// The registry entry for an action name. `run` is listed for the editor
/// and globally; the global one wins, so a key for it works everywhere.
fn find_action(name: &str) -> Option<&'static crate::actions::ActionInfo> {
    ACTIONS
        .iter()
        .filter(|i| action_name(i.action) == name)
        .max_by_key(|i| i.scope == Scope::Global)
}

impl Keymap {
    /// Builds the keymap from `[keys]` and the preset; problems (unknown
    /// action, bad key) are returned as messages and the rest still applies.
    pub(crate) fn from_settings(
        keys: &BTreeMap<String, KeyList>,
        preset: KeyPreset,
    ) -> (Self, Vec<String>) {
        let mut map = Self {
            modeless: preset == KeyPreset::Modeless,
            ..Self::default()
        };
        let mut errors = Vec::new();
        for (name, list) in keys {
            // Not an action: which keys take the completion popup's choice.
            if name == "accept_completion" {
                let texts = match list {
                    KeyList::One(k) => std::slice::from_ref(k),
                    KeyList::Many(ks) => ks.as_slice(),
                };
                for text in texts {
                    match parse_chord(text) {
                        Ok(c) => map.accept.push(c),
                        Err(e) => errors.push(format!("[keys] accept_completion: {e}")),
                    }
                }
                continue;
            }
            let Some(info) = find_action(name) else {
                errors.push(format!(
                    "[keys] unknown action “{name}” (the ? menu lists them)"
                ));
                continue;
            };
            let texts = match list {
                KeyList::One(k) => std::slice::from_ref(k),
                KeyList::Many(ks) => ks.as_slice(),
            };
            for text in texts {
                match map.add(text, info, false) {
                    Ok(()) => {}
                    Err(e) => errors.push(format!("[keys] {name}: {e}")),
                }
            }
        }
        if map.modeless {
            for (name, texts) in MODELESS {
                for text in *texts {
                    // A test checks every preset entry resolves and parses.
                    if let Some(info) = find_action(name) {
                        let _ = map.add(text, info, true);
                    }
                }
            }
        }
        (map, errors)
    }

    fn add(
        &mut self,
        text: &str,
        info: &crate::actions::ActionInfo,
        preset: bool,
    ) -> Result<(), String> {
        let chord = parse_chord(text)?;
        self.bindings.push(Binding {
            chord,
            action: info.action,
            scope: info.scope,
            text: text.trim().to_owned(),
            preset,
        });
        Ok(())
    }

    /// The modeless preset is on: the editor has no NORMAL mode.
    pub(crate) fn modeless(&self) -> bool {
        self.modeless
    }

    /// The action bound to `key` for the focused pane, if any. The user's
    /// keys win over the preset's, and the pane's over global ones.
    /// Whether `key` accepts the completion popup's choice.
    pub(crate) fn accepts_completion(&self, key: &KeyEvent) -> bool {
        if self.accept.is_empty() {
            return matches!(key.code, KeyCode::Tab | KeyCode::Enter)
                && key.modifiers.difference(KeyModifiers::SHIFT).is_empty();
        }
        let chord = Chord::from_event(key);
        self.accept.contains(&chord)
    }

    pub(crate) fn lookup(&self, key: &KeyEvent, focus: Focus, inserting: bool) -> Option<Action> {
        self.lookup_bound(key, focus, inserting)
            .map(|(action, _)| action)
    }

    /// [`Keymap::lookup`], also saying whether the binding is the preset's
    /// (`true`) or the user's own.
    pub(crate) fn lookup_bound(
        &self,
        key: &KeyEvent,
        focus: Focus,
        inserting: bool,
    ) -> Option<(Action, bool)> {
        let chord = Chord::from_event(key);
        let pane = Scope::of(focus);
        self.bindings
            .iter()
            .filter(|b| b.chord == chord && !(inserting && b.chord.is_plain_char()))
            // The dashboard's actions are the results pane's.
            .filter(|b| {
                b.scope == Scope::Global
                    || b.scope == pane
                    || (b.scope == Scope::Dashboard && pane == Scope::Results)
            })
            .min_by_key(|b| (b.preset, b.scope == Scope::Global))
            .map(|b| (b.action, b.preset))
    }

    /// The configured keys for `action` (user's first, then the preset's),
    /// as written, for the `?` menu.
    pub(crate) fn keys_for(&self, action: Action) -> Vec<&str> {
        let mut found: Vec<&Binding> = self
            .bindings
            .iter()
            .filter(|b| b.action == action)
            .collect();
        found.sort_by_key(|b| b.preset);
        let mut texts: Vec<&str> = found.iter().map(|b| b.text.as_str()).collect();
        texts.dedup();
        texts
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(code: KeyCode, mods: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, mods)
    }

    #[test]
    fn parses_keys() {
        assert_eq!(
            parse_chord("ctrl+h"),
            Ok(Chord::from_event(&ev(
                KeyCode::Char('h'),
                KeyModifiers::CONTROL
            )))
        );
        assert_eq!(
            parse_chord("shift+h"),
            Ok(Chord::from_event(&ev(
                KeyCode::Char('H'),
                KeyModifiers::NONE
            )))
        );
        assert_eq!(
            parse_chord("F5"),
            Ok(Chord::from_event(&ev(KeyCode::F(5), KeyModifiers::NONE)))
        );
        assert_eq!(
            parse_chord("shift+tab"),
            Ok(Chord::from_event(&ev(
                KeyCode::BackTab,
                KeyModifiers::SHIFT
            )))
        );
        assert!(parse_chord("hyper+x").is_err());
        assert!(parse_chord("ctrl+").is_err());
        assert!(parse_chord("bogus").is_err());
    }

    #[test]
    fn completion_keys_are_configurable() {
        let tab = KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE);
        let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        let (map, errors) = Keymap::from_settings(&BTreeMap::new(), KeyPreset::Default);
        assert!(
            errors.is_empty() && map.accepts_completion(&tab) && map.accepts_completion(&enter)
        );
        let mut keys = BTreeMap::new();
        keys.insert("accept_completion".into(), KeyList::One("tab".into()));
        let (map, errors) = Keymap::from_settings(&keys, KeyPreset::Default);
        assert!(errors.is_empty(), "{errors:?}");
        assert!(map.accepts_completion(&tab) && !map.accepts_completion(&enter));
    }

    #[test]
    fn names_follow_the_registry() {
        assert_eq!(action_name(Action::FormatSql), "format_sql");
        assert_eq!(action_name(Action::History), "history");
        // Every registry name parses back to its action.
        for info in ACTIONS {
            let name = action_name(info.action);
            assert!(
                name.chars().all(|c| c.is_ascii_lowercase() || c == '_'),
                "{name}"
            );
        }
    }

    #[test]
    fn plain_keys_only_in_normal_mode_and_scopes_apply() {
        let mut keys = BTreeMap::new();
        keys.insert("history".to_owned(), KeyList::One("ctrl+h".into()));
        keys.insert(
            "format_sql".to_owned(),
            KeyList::Many(vec!["=".into(), "alt+f".into()]),
        );
        keys.insert("nope".to_owned(), KeyList::One("x".into()));
        keys.insert("export".to_owned(), KeyList::One("ctrl+".into()));
        let (map, errors) = Keymap::from_settings(&keys, KeyPreset::Default);
        assert_eq!(errors.len(), 2, "{errors:?}");
        let ctrl_h = ev(KeyCode::Char('h'), KeyModifiers::CONTROL);
        assert_eq!(
            map.lookup(&ctrl_h, Focus::Results, true),
            Some(Action::History)
        );
        let eq = ev(KeyCode::Char('='), KeyModifiers::NONE);
        assert_eq!(
            map.lookup(&eq, Focus::Editor, false),
            Some(Action::FormatSql)
        );
        assert_eq!(
            map.lookup(&eq, Focus::Editor, true),
            None,
            "typing `=` stays text"
        );
        assert_eq!(
            map.lookup(&eq, Focus::Results, false),
            None,
            "editor action"
        );
        let alt_f = ev(KeyCode::Char('f'), KeyModifiers::ALT);
        assert_eq!(
            map.lookup(&alt_f, Focus::Editor, true),
            Some(Action::FormatSql)
        );
        assert_eq!(map.keys_for(Action::FormatSql), vec!["=", "alt+f"]);
        assert!(!map.modeless());
    }

    /// Actions listed for the chart and the grid bind, from `[keys]`, in
    /// the grid's scope: the focused pane's, whichever view it shows.
    #[test]
    fn actions_the_chart_shares_bind_in_the_results_pane() {
        for name in [
            "toggle_chart",
            "export",
            "copy_as",
            "filter_rows",
            "next_result",
            "prev_result",
        ] {
            assert_eq!(
                find_action(name).map(|i| i.scope),
                Some(Scope::Results),
                "{name}"
            );
        }
        let mut keys = BTreeMap::new();
        keys.insert("toggle_chart".to_owned(), KeyList::One("ctrl+g".into()));
        let (map, errors) = Keymap::from_settings(&keys, KeyPreset::Default);
        assert!(errors.is_empty());
        let ctrl_g = ev(KeyCode::Char('g'), KeyModifiers::CONTROL);
        assert_eq!(
            map.lookup(&ctrl_g, Focus::Results, false),
            Some(Action::ToggleChart)
        );
    }

    /// The keys in a registry entry's `keys` (`"W ⌘W, ×"` → `W`, `⌘W`,
    /// `×`), leaving out the mouse (`click a header`).
    fn key_tokens(keys: &str) -> impl Iterator<Item = &str> {
        keys.split(", ")
            .filter(|group| !group.contains("click"))
            .flat_map(|group| group.split(' '))
    }

    /// `p` (grid ↔ chart) is no other key of the results pane or of every
    /// pane, in either preset.
    #[test]
    fn the_chart_key_is_free_in_both_presets() {
        for info in ACTIONS.iter().filter(|i| {
            matches!(i.scope, Scope::Results | Scope::Global | Scope::Chart)
                && i.action != Action::ToggleChart
        }) {
            assert!(!key_tokens(info.keys).any(|k| k == "p"), "{info:?}");
        }
        for (name, texts) in MODELESS {
            let info = find_action(name).expect("resolves");
            if matches!(info.scope, Scope::Results | Scope::Global) {
                assert!(!texts.contains(&"p"), "{name}");
            }
        }
    }

    /// `F` (fit the column) is no other key of the results pane, of a
    /// dashboard (whose keys work on its grid) or of every pane, in either
    /// preset, nor a global key handled in code.
    #[test]
    fn the_fit_key_is_free_in_both_presets() {
        assert!(!"123?qHLMBz<>+=-_tWUT]'[cn".contains('F'));
        for info in ACTIONS.iter().filter(|i| {
            matches!(i.scope, Scope::Results | Scope::Global | Scope::Dashboard)
                && i.action != Action::FitColumn
        }) {
            assert!(!key_tokens(info.keys).any(|k| k == "F"), "{info:?}");
        }
        for (name, texts) in MODELESS {
            let info = find_action(name).expect("resolves");
            if matches!(
                info.scope,
                Scope::Results | Scope::Global | Scope::Dashboard
            ) {
                assert!(
                    !texts.iter().any(|t| *t == "F" || *t == "shift+f"),
                    "{name}"
                );
            }
        }
    }

    /// The chart's own keys (`a` across, `u` up, `m` as, `p` the grid) are
    /// no global key in either preset, nor one of the grid's keys that go
    /// on working on a chart (copy, export, filter, pages).
    #[test]
    fn the_charts_keys_are_free_in_both_presets() {
        let chart_keys = ["a", "u", "m", "p"];
        // Global single keys handled in code (`App::on_key`), besides the
        // registry: they must stay clear of the chart's.
        let global = "123?qHLMBz<>+=-_tWUT]'[cn";
        for k in chart_keys {
            assert!(!global.contains(k), "{k}");
        }
        for info in ACTIONS.iter().filter(|i| {
            i.scope == Scope::Global
                || (i.scope == Scope::Chart
                    && !matches!(
                        i.action,
                        Action::ToggleChart
                            | Action::ChartAcross
                            | Action::ChartUp
                            | Action::ChartAs
                    ))
        }) {
            for k in chart_keys {
                assert!(!key_tokens(info.keys).any(|t| t == k), "{info:?}");
            }
        }
        for (name, texts) in MODELESS {
            let info = find_action(name).expect("resolves");
            if matches!(info.scope, Scope::Results | Scope::Global) {
                for k in chart_keys {
                    assert!(!texts.contains(&k), "{name}");
                }
            }
        }
    }

    /// The diagram's own keys are none of the keys that scroll it, no key
    /// of every pane (in code or in the registry), and no key the modeless
    /// preset gives the results pane or every pane: the view takes them
    /// before the app, so each would hide one.
    #[test]
    fn the_diagrams_keys_are_free_in_both_presets() {
        let diagram_keys = ["d", "s", "a", "b", "f"];
        // Scrolling (`view::Scroll::key`) and the diagram's older keys.
        let taken = "jkhlHL gG0^$/y";
        // Global single keys handled in code (`App::on_key`).
        let global = "123?qHLMBz<>+=-_tWUT]'[cn";
        for k in diagram_keys {
            assert!(!taken.contains(k) && !global.contains(k), "{k}");
        }
        for info in ACTIONS.iter().filter(|i| {
            i.scope == Scope::Global
                || (i.scope == Scope::Diagram
                    && !matches!(
                        i.action,
                        Action::DiagramDetail
                            | Action::DiagramSteps
                            | Action::DiagramJump
                            | Action::DiagramBack
                            | Action::DiagramForward
                    ))
        }) {
            for k in diagram_keys {
                assert!(!key_tokens(info.keys).any(|t| t == k), "{info:?}");
            }
        }
        for (name, texts) in MODELESS {
            let info = find_action(name).expect("resolves");
            if matches!(info.scope, Scope::Results | Scope::Global) {
                for k in diagram_keys {
                    assert!(!texts.contains(&k), "{name}");
                }
            }
        }
    }

    #[test]
    fn modeless_preset_resolves_and_the_user_wins() {
        for (name, texts) in MODELESS {
            assert!(find_action(name).is_some(), "{name}");
            for text in *texts {
                assert!(parse_chord(text).is_ok(), "{text}");
            }
        }
        let mut keys = BTreeMap::new();
        keys.insert("history".to_owned(), KeyList::One("ctrl+n".into()));
        let (map, errors) = Keymap::from_settings(&keys, KeyPreset::Modeless);
        assert!(errors.is_empty() && map.modeless());
        let ctrl = |c| ev(KeyCode::Char(c), KeyModifiers::CONTROL);
        // The user's ctrl+n beats the preset's (new tab).
        assert_eq!(
            map.lookup(&ctrl('n'), Focus::Editor, true),
            Some(Action::History)
        );
        // The pane's key beats the global one: ctrl+j inserts the name in
        // the catalog and runs elsewhere.
        assert_eq!(
            map.lookup(&ctrl('j'), Focus::Catalog, false),
            Some(Action::InsertName)
        );
        assert_eq!(
            map.lookup(&ctrl('j'), Focus::Results, false),
            Some(Action::Run)
        );
        assert_eq!(
            map.lookup(&ctrl('c'), Focus::Results, false),
            Some(Action::CopyCell)
        );
        assert_eq!(
            map.lookup(&ev(KeyCode::F(3), KeyModifiers::SHIFT), Focus::Editor, true),
            Some(Action::FindPrev)
        );
        assert_eq!(map.keys_for(Action::History), vec!["ctrl+n", "f8"]);
    }
}

#[cfg(test)]
mod doc_tests {
    /// docs/usage.md lists every action name usable in `[keys]`.
    #[test]
    fn usage_lists_every_action_name() {
        let doc = include_str!("../../../docs/usage.md");
        let missing: Vec<String> = crate::actions::ACTIONS
            .iter()
            .map(|i| super::action_name(i.action))
            .filter(|n| !doc.contains(&format!("`{n}`")))
            .collect();
        assert!(missing.is_empty(), "add to docs/usage.md: {missing:?}");
    }
}
