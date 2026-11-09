//! Query editor pane, built on `ratatui-textarea`.

use ratatui::style::Style;
use ratatui_textarea::{Input, TextArea};
use tablecli_core::{Dialect, split_statements, statement_at};

use super::theme::Theme;

#[derive(Debug)]
pub(crate) struct Editor {
    pub(crate) textarea: TextArea<'static>,
}

impl Editor {
    pub(crate) fn new(theme: &Theme) -> Self {
        let mut textarea = TextArea::default();
        textarea.set_placeholder_text(
            "Write SQL here — Ctrl+Enter / F5 runs the statement under the cursor",
        );
        textarea.set_placeholder_style(theme.dim);
        textarea.set_line_number_style(theme.dim);
        textarea.set_cursor_line_style(Style::default());
        textarea.set_selection_style(theme.selection);
        textarea.set_tab_length(4);
        textarea.set_hard_tab_indent(false);
        Self { textarea }
    }

    pub(crate) fn input(&mut self, input: impl Into<Input>) -> bool {
        self.textarea.input(input)
    }

    pub(crate) fn text(&self) -> String {
        self.textarea.lines().join("\n")
    }

    /// Replaces the whole buffer.
    #[cfg_attr(not(test), allow(dead_code))] // used by catalog actions (plan 04) Done as an edit (select all + insert) so the
    /// widget keeps its configuration and the change can be undone.
    pub(crate) fn set_text(&mut self, text: &str) {
        self.textarea.select_all();
        self.textarea.cut();
        self.textarea.insert_str(text);
    }

    /// Inserts text at the cursor.
    pub(crate) fn insert(&mut self, text: &str) {
        self.textarea.insert_str(text);
    }

    /// The statements to run: every statement in the selection, or the one
    /// under the cursor.
    pub(crate) fn statements_to_run(&self, dialect: Dialect) -> Vec<String> {
        let text = self.text();
        if let Some(((r1, c1), (r2, c2))) = self.textarea.selection_range() {
            let start = byte_offset(&text, r1, c1);
            let end = byte_offset(&text, r2, c2);
            let selected = &text[start..end];
            return split_statements(selected, dialect)
                .iter()
                .map(|s| s.text(selected).to_owned())
                .collect();
        }
        let cursor = self.textarea.cursor();
        let offset = byte_offset(&text, cursor.0, cursor.1);
        statement_at(&text, dialect, offset)
            .map(|s| vec![s.text(&text).to_owned()])
            .unwrap_or_default()
    }

    /// All statements in the buffer.
    pub(crate) fn all_statements(&self, dialect: Dialect) -> Vec<String> {
        let text = self.text();
        split_statements(&text, dialect)
            .iter()
            .map(|s| s.text(&text).to_owned())
            .collect()
    }
}

/// Byte offset in `text` (lines joined by `\n`) of a `(row, char column)`
/// position.
fn byte_offset(text: &str, row: usize, col: usize) -> usize {
    let mut offset = 0;
    for (i, line) in text.split('\n').enumerate() {
        if i == row {
            return offset + line.char_indices().nth(col).map_or(line.len(), |(b, _)| b);
        }
        offset += line.len() + 1;
    }
    text.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui_textarea::CursorMove;

    #[test]
    fn byte_offsets_handle_multibyte() {
        let text = "é1\nab";
        assert_eq!(byte_offset(text, 0, 1), 2);
        assert_eq!(byte_offset(text, 1, 0), 4);
        assert_eq!(byte_offset(text, 1, 9), 6);
        assert_eq!(byte_offset(text, 5, 0), text.len());
    }

    #[test]
    fn runs_statement_under_cursor_or_selection() {
        let mut e = Editor::new(&Theme::default());
        e.set_text("select 1;\nselect 2;\nselect 3;");
        e.textarea.move_cursor(CursorMove::Jump(1, 3));
        assert_eq!(e.statements_to_run(Dialect::Ansi), vec!["select 2"]);

        e.textarea.move_cursor(CursorMove::Jump(0, 0));
        e.textarea.start_selection();
        e.textarea.move_cursor(CursorMove::Jump(1, 9));
        assert_eq!(
            e.statements_to_run(Dialect::Ansi),
            vec!["select 1", "select 2"]
        );
        assert_eq!(e.all_statements(Dialect::Ansi).len(), 3);
    }
}
