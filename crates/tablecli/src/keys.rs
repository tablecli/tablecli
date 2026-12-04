//! Key helpers shared by the app and its widgets.
//!
//! Shell editing keys (`Ctrl+W/U/A/E/K/B/F/T/J`) are never taken over.
//! macOS terminals keep most ⌘ keys for their own menus, Terminal.app never
//! sends ⌘, and multiplexers drop it; where it does arrive (kitty, WezTerm,
//! Ghostty report it as Super), ⌘ shortcuts work. Every action also has a
//! NORMAL-mode key, and keys a line editor doesn't use (`Ctrl+S`, `Ctrl+O`)
//! work everywhere.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui_textarea::{CursorMove, TextArea};

/// Ctrl or ⌘ (Super) is held.
pub(crate) fn cmd(key: &KeyEvent) -> bool {
    key.modifiers
        .intersects(KeyModifiers::CONTROL | KeyModifiers::SUPER)
}

/// ⌘ (Super) is held. App-level shortcuts that would collide with terminal
/// editing keys (`Ctrl+W`, `Ctrl+T`, …) use ⌘ only.
pub(crate) fn super_key(key: &KeyEvent) -> bool {
    key.modifiers.contains(KeyModifiers::SUPER)
}

/// A character typed with AltGr, as the character alone.
///
/// The Windows console reports AltGr as Ctrl and Alt both held, so `@`,
/// `{`, `[`, `\` or `€` on most European keyboards arrive as chords: the
/// editor would not type them, and `[` would not be the command it is.
/// With both held, a character that is not an ASCII letter or digit can
/// only have come from AltGr (Ctrl+Alt with a letter or digit stays the
/// chord it is).
pub(crate) fn altgr(mut key: KeyEvent) -> KeyEvent {
    let both = KeyModifiers::CONTROL | KeyModifiers::ALT;
    if let KeyCode::Char(c) = key.code
        && key.modifiers.contains(both)
        && !c.is_ascii_alphanumeric()
    {
        key.modifiers -= both;
    }
    key
}

/// Readline-style editing for single-line inputs (filters, form fields,
/// rename): typing, `Backspace`/`Ctrl+H`, `Ctrl+W` delete word, `Ctrl+U`
/// clear. Returns whether the key was consumed.
pub(crate) fn edit_line(text: &mut String, key: &KeyEvent) -> bool {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    match key.code {
        KeyCode::Backspace => {
            text.pop();
        }
        KeyCode::Char('h') if ctrl => {
            text.pop();
        }
        KeyCode::Char('w') if ctrl => {
            let trimmed = text.trim_end_matches(char::is_whitespace).len();
            text.truncate(trimmed);
            let word_start = text
                .char_indices()
                .rev()
                .find(|(_, c)| c.is_whitespace())
                .map_or(0, |(i, c)| i + c.len_utf8());
            text.truncate(word_start);
        }
        KeyCode::Char('u') if ctrl => text.clear(),
        KeyCode::Char(c) if !ctrl && !super_key(key) => text.push(c),
        _ => return false,
    }
    true
}

/// Readline fixes for the editor: `Ctrl+U` deletes to the line start (the
/// widget would undo), `Ctrl+Z` undoes, `Ctrl+Shift+Z` redoes.
pub(crate) fn readline_edit(textarea: &mut TextArea<'_>, key: &KeyEvent) -> bool {
    if !key.modifiers.contains(KeyModifiers::CONTROL) {
        return false;
    }
    let shift = key.modifiers.contains(KeyModifiers::SHIFT);
    match key.code {
        KeyCode::Char('u') => {
            textarea.delete_line_by_head();
        }
        KeyCode::Char('z' | 'Z') if shift => {
            textarea.redo();
        }
        KeyCode::Char('Z') => {
            textarea.redo();
        }
        KeyCode::Char('z') => {
            textarea.undo();
        }
        _ => return false,
    }
    true
}

/// Applies macOS-style ⌘ editing shortcuts to a text area. Returns `false`
/// when the key is not a ⌘ shortcut (the caller then passes it on).
pub(crate) fn mac_edit(textarea: &mut TextArea<'_>, key: &KeyEvent) -> bool {
    if !key.modifiers.contains(KeyModifiers::SUPER) {
        return false;
    }
    let shift = key.modifiers.contains(KeyModifiers::SHIFT);
    match key.code {
        KeyCode::Char('a') => textarea.select_all(),
        KeyCode::Char('z') if shift => {
            textarea.redo();
        }
        KeyCode::Char('Z') => {
            textarea.redo();
        }
        KeyCode::Char('z') => {
            textarea.undo();
        }
        KeyCode::Char('x') => {
            textarea.cut();
        }
        KeyCode::Char('c') => textarea.copy(),
        KeyCode::Char('v') => {
            textarea.paste();
        }
        KeyCode::Left => textarea.move_cursor(CursorMove::Head),
        KeyCode::Right => textarea.move_cursor(CursorMove::End),
        KeyCode::Up => textarea.move_cursor(CursorMove::Top),
        KeyCode::Down => textarea.move_cursor(CursorMove::Bottom),
        KeyCode::Backspace => {
            textarea.delete_line_by_head();
        }
        _ => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_character_typed_with_altgr_is_the_character_alone() {
        let altgr_held = KeyModifiers::CONTROL | KeyModifiers::ALT;
        for c in ['@', '{', '}', '[', ']', '\\', '|', '~', '€', 'ą'] {
            let key = altgr(KeyEvent::new(KeyCode::Char(c), altgr_held));
            assert_eq!(key.modifiers, KeyModifiers::NONE, "{c}");
            assert_eq!(key.code, KeyCode::Char(c));
        }
        // Shift stays (AltGr+Shift reaches a third character on some keys).
        let key = altgr(KeyEvent::new(
            KeyCode::Char('?'),
            altgr_held | KeyModifiers::SHIFT,
        ));
        assert_eq!(key.modifiers, KeyModifiers::SHIFT);
        // A real chord is left as it is.
        for (c, m) in [
            ('c', altgr_held),
            ('7', altgr_held),
            ('[', KeyModifiers::CONTROL),
            ('[', KeyModifiers::ALT),
            ('c', KeyModifiers::CONTROL),
        ] {
            assert_eq!(
                altgr(KeyEvent::new(KeyCode::Char(c), m)).modifiers,
                m,
                "{c}"
            );
        }
        let enter = KeyEvent::new(KeyCode::Enter, altgr_held);
        assert_eq!(altgr(enter).modifiers, altgr_held);
    }

    #[test]
    fn super_counts_as_cmd() {
        assert!(cmd(&KeyEvent::new(KeyCode::Enter, KeyModifiers::SUPER)));
        assert!(cmd(&KeyEvent::new(KeyCode::Enter, KeyModifiers::CONTROL)));
        assert!(!cmd(&KeyEvent::new(KeyCode::Enter, KeyModifiers::ALT)));
    }

    #[test]
    fn line_editing_is_readline_like() {
        let mut s = "select  some words ".to_owned();
        let ctrl = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL);
        assert!(edit_line(&mut s, &ctrl('w')));
        assert_eq!(s, "select  some ");
        assert!(edit_line(&mut s, &ctrl('w')));
        assert_eq!(s, "select  ");
        assert!(edit_line(&mut s, &ctrl('u')));
        assert_eq!(s, "");
        assert!(edit_line(
            &mut s,
            &KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE)
        ));
        assert_eq!(s, "x");
        assert!(!edit_line(
            &mut s,
            &KeyEvent::new(KeyCode::Char('t'), KeyModifiers::SUPER)
        ));
    }

    #[test]
    fn ctrl_u_deletes_to_line_start_in_the_editor() {
        let mut t = TextArea::new(vec!["select 1".into()]);
        t.move_cursor(CursorMove::End);
        assert!(readline_edit(
            &mut t,
            &KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL)
        ));
        assert_eq!(t.lines(), [""]);
        assert!(readline_edit(
            &mut t,
            &KeyEvent::new(KeyCode::Char('z'), KeyModifiers::CONTROL)
        ));
        assert_eq!(t.lines(), ["select 1"]);
    }

    #[test]
    fn mac_editing_shortcuts() {
        let mut t = TextArea::new(vec!["hello".into(), "world".into()]);
        t.move_cursor(CursorMove::Bottom);
        t.move_cursor(CursorMove::End);
        assert!(mac_edit(
            &mut t,
            &KeyEvent::new(KeyCode::Backspace, KeyModifiers::SUPER)
        ));
        assert_eq!(t.lines(), ["hello", ""]);
        assert!(mac_edit(
            &mut t,
            &KeyEvent::new(KeyCode::Char('z'), KeyModifiers::SUPER)
        ));
        assert_eq!(t.lines(), ["hello", "world"]);
        assert!(mac_edit(
            &mut t,
            &KeyEvent::new(KeyCode::Up, KeyModifiers::SUPER)
        ));
        assert_eq!(t.cursor().0, 0);
        assert!(!mac_edit(
            &mut t,
            &KeyEvent::new(KeyCode::Char('z'), KeyModifiers::CONTROL)
        ));
    }
}
