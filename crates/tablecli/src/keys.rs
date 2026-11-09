//! Key helpers shared by the app and its widgets.
//!
//! On macOS users expect ⌘ where other platforms use Ctrl. Terminals that
//! speak the kitty keyboard protocol (kitty, WezTerm, Ghostty, iTerm2 with
//! CSI u) report ⌘ as the Super modifier, so every "Ctrl" shortcut accepts
//! either. Some terminals keep certain ⌘ shortcuts for themselves (⌘Q, ⌘C,
//! ⌘V, sometimes ⌘↵); the Ctrl versions always work.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui_textarea::{CursorMove, TextArea};

/// Ctrl or ⌘ (Super) is held.
pub(crate) fn cmd(key: &KeyEvent) -> bool {
    key.modifiers
        .intersects(KeyModifiers::CONTROL | KeyModifiers::SUPER)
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
    fn super_counts_as_cmd() {
        assert!(cmd(&KeyEvent::new(KeyCode::Enter, KeyModifiers::SUPER)));
        assert!(cmd(&KeyEvent::new(KeyCode::Enter, KeyModifiers::CONTROL)));
        assert!(!cmd(&KeyEvent::new(KeyCode::Enter, KeyModifiers::ALT)));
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
