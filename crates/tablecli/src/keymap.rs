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
//!
//! The four movements (`move_left`, `move_down`, `move_up`, `move_right`)
//! are not actions: the panes and lists match `h j k l` in their own code.
//! A key bound to one is translated, where keys arrive, into the built-in
//! key it stands for ([`Keymap::translate`]), so every place that moves
//! with `j` moves with it, counts and operators included. Where letters
//! are text ([`KeyContext::Literal`]) nothing is translated.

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

/// A movement that `[keys]` can give other keys: the built-in `h j k l`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Move {
    Left,
    Down,
    Up,
    Right,
}

impl Move {
    pub(crate) const ALL: [Self; 4] = [Self::Left, Self::Down, Self::Up, Self::Right];

    /// Its name in `[keys]`.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Left => "move_left",
            Self::Down => "move_down",
            Self::Up => "move_up",
            Self::Right => "move_right",
        }
    }

    /// The built-in key, where letters are commands.
    pub(crate) fn letter(self) -> char {
        match self {
            Self::Left => 'h',
            Self::Down => 'j',
            Self::Up => 'k',
            Self::Right => 'l',
        }
    }

    /// The arrow, which moves where a letter would be typed.
    pub(crate) fn arrow(self) -> KeyCode {
        match self {
            Self::Left => KeyCode::Left,
            Self::Down => KeyCode::Down,
            Self::Up => KeyCode::Up,
            Self::Right => KeyCode::Right,
        }
    }

    /// Its entry in the `?` menu.
    pub(crate) fn action(self) -> Action {
        match self {
            Self::Left => Action::MoveLeft,
            Self::Down => Action::MoveDown,
            Self::Up => Action::MoveUp,
            Self::Right => Action::MoveRight,
        }
    }

    fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|m| m.name() == name)
    }

    pub(crate) fn from_action(action: Action) -> Option<Self> {
        Self::ALL.into_iter().find(|m| m.action() == action)
    }
}

/// What the keys pressed mean where they arrive, which decides whether a
/// movement key of `[keys]` is translated ([`Keymap::translate`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum KeyContext {
    /// Letters are commands (a pane in NORMAL mode, a list): a movement
    /// key becomes its letter, `h j k l`.
    Commands,
    /// The editor typing (INSERT, or always in the modeless preset): a
    /// plain character is text; a movement key with Ctrl, Alt or ⌘, or a
    /// key like F7, becomes its arrow.
    Typing,
    /// Keys mean themselves: a one-line text box, a yes/no question, a
    /// list whose letters pick an entry. Nothing is translated, as
    /// `[keys]` doesn't act there either.
    Literal,
}

/// A key bound to a movement in `[keys]`.
#[derive(Debug)]
struct MoveBinding {
    chord: Chord,
    to: Move,
    /// As written, for the `?` menu.
    text: String,
}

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
    /// Keys the user gave the movements (`move_down = "n"`).
    moves: Vec<MoveBinding>,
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
            // Not an action either: a key that stands for `h j k l`.
            if let Some(to) = Move::from_name(name) {
                let texts = match list {
                    KeyList::One(k) => std::slice::from_ref(k),
                    KeyList::Many(ks) => ks.as_slice(),
                };
                for text in texts {
                    if let Err(e) = map.add_move(text, to) {
                        errors.push(format!("[keys] {name}: {e}"));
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
        // A key both moves and runs one of the user's actions: the action
        // keeps it where it works (its pane), the movement everywhere else.
        for m in &map.moves {
            for b in map.bindings.iter().filter(|b| b.chord == m.chord) {
                let action = action_name(b.action);
                let where_ = match b.scope {
                    Scope::Global => "everywhere".to_owned(),
                    scope => format!("in the {} pane", scope.title().to_lowercase()),
                };
                errors.push(format!(
                    "[keys] “{}” is bound to {} and to {action}: {action} wins {where_}",
                    m.text,
                    m.to.name(),
                ));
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

    /// Gives movement `to` the key `text`. Arrows always move, so they
    /// can't be given; nor can Ctrl+C, which cancels a running statement
    /// whatever it is bound to; nor a key another movement has.
    fn add_move(&mut self, text: &str, to: Move) -> Result<(), String> {
        let chord = parse_chord(text)?;
        if matches!(
            chord.code,
            KeyCode::Up | KeyCode::Down | KeyCode::Left | KeyCode::Right
        ) {
            return Err(format!(
                "“{}”: the arrows always move, and can't be given",
                text.trim()
            ));
        }
        if chord.code == KeyCode::Char('c') && chord.mods == KeyModifiers::CONTROL {
            return Err("ctrl+c cancels a running statement and can't move".into());
        }
        if let Some(other) = self.moves.iter().find(|m| m.chord == chord) {
            return Err(format!("“{}” is already {}", text.trim(), other.to.name()));
        }
        self.moves.push(MoveBinding {
            chord,
            to,
            text: text.trim().to_owned(),
        });
        Ok(())
    }

    /// The built-in key that `key` stands for, when the user bound it to a
    /// movement and `context` lets it move: `h j k l` where letters are
    /// commands, the arrow in the typing editor for a key with Ctrl, Alt
    /// or ⌘ or a key like F7 (a plain character there is text). `None`:
    /// the key is not a movement here and goes on as it is.
    ///
    /// `actions_in` is the focused pane when the user's own action keys
    /// act on this key (no dialog open): an action bound to the same key
    /// in that pane wins over the movement (the conflict was reported at
    /// start).
    pub(crate) fn translate(
        &self,
        key: &KeyEvent,
        context: KeyContext,
        actions_in: Option<Focus>,
    ) -> Option<KeyEvent> {
        if self.moves.is_empty() || context == KeyContext::Literal {
            return None;
        }
        let chord = Chord::from_event(key);
        let to = self.moves.iter().find(|m| m.chord == chord)?.to;
        let typing = context == KeyContext::Typing;
        if typing && chord.is_plain_char() {
            return None;
        }
        if let Some(focus) = actions_in
            && matches!(self.lookup_bound(key, focus, typing), Some((_, false)))
        {
            return None;
        }
        Some(if typing {
            KeyEvent::new(to.arrow(), KeyModifiers::NONE)
        } else {
            KeyEvent::new(KeyCode::Char(to.letter()), KeyModifiers::NONE)
        })
    }

    /// The user's own first key for `action` (not the preset's), as
    /// written, for the hint bar.
    pub(crate) fn user_key(&self, action: Action) -> Option<&str> {
        self.bindings
            .iter()
            .find(|b| b.action == action && !b.preset)
            .map(|b| b.text.as_str())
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
        if let Some(to) = Move::from_action(action) {
            return self
                .moves
                .iter()
                .filter(|m| m.to == to)
                .map(|m| m.text.as_str())
                .collect();
        }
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

    fn keys(entries: &[(&str, &[&str])]) -> BTreeMap<String, KeyList> {
        entries
            .iter()
            .map(|(name, texts)| {
                let list = match texts {
                    [one] => KeyList::One((*one).to_owned()),
                    many => KeyList::Many(many.iter().map(|t| (*t).to_owned()).collect()),
                };
                ((*name).to_owned(), list)
            })
            .collect()
    }

    fn plain(c: char) -> KeyEvent {
        ev(KeyCode::Char(c), KeyModifiers::NONE)
    }

    /// The Colemak-DH layout's home row: `m n e i` for `h j k l`.
    fn colemak() -> Keymap {
        let (map, errors) = Keymap::from_settings(
            &keys(&[
                ("move_left", &["m"]),
                ("move_down", &["n", "ctrl+n"]),
                ("move_up", &["e"]),
                ("move_right", &["i", "f7"]),
            ]),
            KeyPreset::Default,
        );
        assert!(errors.is_empty(), "{errors:?}");
        map
    }

    #[test]
    fn movement_keys_parse_and_are_listed() {
        let map = colemak();
        assert_eq!(map.keys_for(Action::MoveDown), vec!["n", "ctrl+n"]);
        assert_eq!(map.keys_for(Action::MoveLeft), vec!["m"]);
        // Not actions: nothing to look up.
        assert_eq!(map.lookup(&plain('n'), Focus::Catalog, false), None);
        for m in Move::ALL {
            assert_eq!(Move::from_name(m.name()), Some(m));
            assert_eq!(action_name(m.action()), m.name(), "the ? menu's name");
        }
    }

    #[test]
    fn movement_keys_that_cannot_be_given_are_reported() {
        let (map, errors) = Keymap::from_settings(
            &keys(&[
                ("move_down", &["n", "down", "ctrl+c", "ctrl+"]),
                ("move_up", &["n", "e"]),
            ]),
            KeyPreset::Default,
        );
        assert_eq!(errors.len(), 4, "{errors:?}");
        assert!(errors.iter().any(|e| e.contains("arrows")), "{errors:?}");
        assert!(errors.iter().any(|e| e.contains("ctrl+c")), "{errors:?}");
        assert!(
            errors.iter().any(|e| e.contains("already move_down")),
            "{errors:?}"
        );
        // The rest applies.
        assert_eq!(map.keys_for(Action::MoveDown), vec!["n"]);
        assert_eq!(map.keys_for(Action::MoveUp), vec!["e"]);
    }

    #[test]
    fn movement_keys_become_the_built_in_key_where_letters_are_commands() {
        let map = colemak();
        let to = |key: KeyEvent, context| map.translate(&key, context, None);
        for (c, letter) in [('m', 'h'), ('n', 'j'), ('e', 'k'), ('i', 'l')] {
            assert_eq!(to(plain(c), KeyContext::Commands), Some(plain(letter)));
        }
        let ctrl_n = ev(KeyCode::Char('n'), KeyModifiers::CONTROL);
        assert_eq!(to(ctrl_n, KeyContext::Commands), Some(plain('j')));
        // Shift is part of the character: `N` is not `n`.
        assert_eq!(to(plain('N'), KeyContext::Commands), None);
        // Keys no movement has, the built-in ones included, go on as they are.
        assert_eq!(to(plain('j'), KeyContext::Commands), None);
        assert_eq!(to(plain('x'), KeyContext::Commands), None);
    }

    #[test]
    fn movement_keys_are_text_where_text_is_typed() {
        let map = colemak();
        let to = |key: KeyEvent, context| map.translate(&key, context, None);
        let ctrl_n = ev(KeyCode::Char('n'), KeyModifiers::CONTROL);
        let f7 = ev(KeyCode::F(7), KeyModifiers::NONE);
        // The typing editor: plain characters are text; a chord or a
        // function key moves, as its arrow.
        assert_eq!(to(plain('n'), KeyContext::Typing), None);
        assert_eq!(
            to(ctrl_n, KeyContext::Typing),
            Some(ev(KeyCode::Down, KeyModifiers::NONE))
        );
        assert_eq!(
            to(f7, KeyContext::Typing),
            Some(ev(KeyCode::Right, KeyModifiers::NONE))
        );
        // Text boxes and questions: nothing at all (Ctrl+N keeps its
        // meaning in the lists filtered by a box).
        for key in [plain('n'), ctrl_n, f7] {
            assert_eq!(to(key, KeyContext::Literal), None, "{key:?}");
        }
        // Without movement keys, nothing either.
        let (none, _) = Keymap::from_settings(&BTreeMap::new(), KeyPreset::Default);
        assert_eq!(
            none.translate(&plain('j'), KeyContext::Commands, None),
            None
        );
    }

    /// `move_down = "n"` with `start_typing = "j"`: `n` moves, `j` types.
    /// A key bound to both a movement and an action is reported; the
    /// action keeps it in its pane.
    #[test]
    fn actions_and_movements_together_and_their_conflicts() {
        let (map, errors) = Keymap::from_settings(
            &keys(&[("move_down", &["n"]), ("start_typing", &["j"])]),
            KeyPreset::Default,
        );
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(
            map.translate(&plain('n'), KeyContext::Commands, Some(Focus::Editor)),
            Some(plain('j'))
        );
        assert_eq!(
            map.translate(&plain('j'), KeyContext::Commands, Some(Focus::Editor)),
            None
        );
        assert_eq!(
            map.lookup(&plain('j'), Focus::Editor, false),
            Some(Action::StartTyping)
        );

        let (map, errors) = Keymap::from_settings(
            &keys(&[
                ("move_down", &["n"]),
                ("find_next", &["n"]),
                ("move_up", &["ctrl+e"]),
                ("history", &["ctrl+e"]),
            ]),
            KeyPreset::Default,
        );
        assert_eq!(errors.len(), 2, "{errors:?}");
        assert!(
            errors
                .iter()
                .any(|e| e.contains("move_down and to find_next")
                    && e.contains("find_next wins in the editor pane")),
            "{errors:?}"
        );
        assert!(
            errors.iter().any(|e| e.contains("history wins everywhere")),
            "{errors:?}"
        );
        // `n`: find_next in the editor, a movement in the other panes and
        // in a list (where actions don't act).
        let n = plain('n');
        assert_eq!(
            map.translate(&n, KeyContext::Commands, Some(Focus::Editor)),
            None
        );
        assert_eq!(
            map.translate(&n, KeyContext::Commands, Some(Focus::Catalog)),
            Some(plain('j'))
        );
        assert_eq!(
            map.translate(&n, KeyContext::Commands, None),
            Some(plain('j'))
        );
        let ctrl_e = ev(KeyCode::Char('e'), KeyModifiers::CONTROL);
        assert_eq!(
            map.translate(&ctrl_e, KeyContext::Typing, Some(Focus::Editor)),
            None
        );
    }

    /// The preset's keys don't count as conflicts: a movement wins over
    /// them (the modeless preset gives `j`/`k` to the result sets).
    #[test]
    fn movements_win_over_the_preset() {
        let (map, errors) =
            Keymap::from_settings(&keys(&[("move_down", &["ctrl+k"])]), KeyPreset::Modeless);
        assert!(errors.is_empty(), "{errors:?}");
        let ctrl_k = ev(KeyCode::Char('k'), KeyModifiers::CONTROL);
        assert_eq!(
            map.translate(&ctrl_k, KeyContext::Typing, Some(Focus::Editor)),
            Some(ev(KeyCode::Down, KeyModifiers::NONE))
        );
    }

    #[test]
    fn the_hint_shows_the_users_own_key() {
        let (map, _) = Keymap::from_settings(
            &keys(&[("start_typing", &["j"]), ("history", &["ctrl+h"])]),
            KeyPreset::Modeless,
        );
        assert_eq!(map.user_key(Action::StartTyping), Some("j"));
        // The preset's keys are not the user's own.
        assert_eq!(map.user_key(Action::FormatSql), None);
        assert_eq!(map.user_key(Action::History), Some("ctrl+h"));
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
