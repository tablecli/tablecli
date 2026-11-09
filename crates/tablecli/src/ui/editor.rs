//! Query editor pane, built on `ratatui-textarea`.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui_textarea::{Input, TextArea};
use tablecli_core::{Dialect, TokenKind, split_statements, statement_at, tokenize};
use unicode_width::UnicodeWidthChar;

use super::theme::{Syntax, Theme};

#[derive(Debug)]
pub(crate) struct Editor {
    pub(crate) textarea: TextArea<'static>,
}

impl Editor {
    pub(crate) fn new(theme: &Theme) -> Self {
        let mut textarea = TextArea::default();
        textarea.set_placeholder_text(if cfg!(target_os = "macos") {
            "Write SQL here — ⌘⏎ runs the statement under the cursor · Esc for commands"
        } else {
            "Write SQL here — Ctrl+Enter runs the statement under the cursor · Esc for commands"
        });
        textarea.set_cursor_line_style(Style::default());
        textarea.set_tab_length(4);
        textarea.set_hard_tab_indent(false);
        let mut editor = Self { textarea };
        editor.apply_theme(theme);
        editor
    }

    /// Applies the theme's editor styles (also when the theme changes).
    pub(crate) fn apply_theme(&mut self, theme: &Theme) {
        self.textarea.set_placeholder_style(theme.dim);
        self.textarea.set_line_number_style(theme.dim);
        self.textarea.set_selection_style(theme.selection);
    }

    pub(crate) fn input(&mut self, input: impl Into<Input>) -> bool {
        self.textarea.input(input)
    }

    pub(crate) fn text(&self) -> String {
        self.textarea.lines().join("\n")
    }

    /// Replaces the whole buffer.
    #[cfg_attr(not(test), allow(dead_code))] // used by query history (plan 09) Done as an edit (select all + insert) so the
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

    /// Byte offset of the cursor in [`Editor::text`].
    pub(crate) fn cursor_offset(&self) -> usize {
        let ratatui_textarea::DataCursor(row, col) = self.textarea.cursor();
        byte_offset(&self.text(), row, col)
    }

    /// Screen position of the cursor inside `inner` (the text area within the
    /// border), if visible.
    pub(crate) fn cursor_screen(&self, inner: Rect) -> Option<(u16, u16)> {
        use unicode_width::UnicodeWidthStr;
        let ratatui_textarea::DataCursor(row, col) = self.textarea.cursor();
        let (top, left) = self.textarea.scroll_offset();
        let line = self.textarea.lines().get(row)?;
        let before: String = line.chars().take(col).collect();
        let x = before.width() as i64 - i64::from(left);
        let y = row as i64 - i64::from(top);
        if x < 0 || y < 0 || y >= i64::from(inner.height) {
            return None;
        }
        Some((
            inner.x + self.textarea.line_number_width() + x as u16,
            inner.y + y as u16,
        ))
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

    /// Recolours the visible text in `inner` (the textarea's area inside its
    /// border, already rendered) with SQL syntax colours. Only foreground
    /// colours and modifiers are patched, so the cursor, cursor line and
    /// selection styling drawn by the textarea stay intact.
    pub(crate) fn highlight(
        &self,
        inner: Rect,
        buf: &mut Buffer,
        dialect: Dialect,
        syntax: &Syntax,
    ) {
        let lines = self.textarea.lines();
        if inner.width == 0 || inner.height == 0 || self.textarea.is_empty() {
            return;
        }
        let text = lines.join("\n");
        let tokens = tokenize(&text, dialect);
        let (top, left) = self.textarea.scroll_offset();
        let (top, left) = (top as usize, left as usize);
        let gutter = self.textarea.line_number_width();
        let x0 = inner.x + gutter;
        let width = inner.width.saturating_sub(gutter) as usize;
        let tab = usize::from(self.textarea.tab_length()).max(1);

        // Byte offset where each line starts in `text`.
        let mut line_start = Vec::with_capacity(lines.len());
        let mut offset = 0;
        for line in lines {
            line_start.push(offset);
            offset += line.len() + 1;
        }

        let mut tok = 0;
        for (screen_row, row) in (top..lines.len()).take(inner.height as usize).enumerate() {
            let y = inner.y + screen_row as u16;
            let base = line_start[row];
            let mut col = 0usize;
            for (byte, ch) in lines[row].char_indices() {
                let pos = base + byte;
                while tok < tokens.len() && tokens[tok].range.end <= pos {
                    tok += 1;
                }
                let w = if ch == '\t' {
                    tab - col % tab
                } else {
                    ch.width().unwrap_or(0)
                };
                if col >= left + width {
                    break;
                }
                if let Some(style) = tokens.get(tok).and_then(|t| style_for(t.kind, syntax))
                    && col >= left
                {
                    for dx in 0..w.max(1) {
                        let x = x0 as usize + col - left + dx;
                        if x < (inner.x + inner.width) as usize {
                            let cell = &mut buf[(x as u16, y)];
                            cell.set_style(Style {
                                fg: style.fg,
                                add_modifier: style.add_modifier,
                                ..Style::default()
                            });
                        }
                    }
                }
                col += w;
            }
        }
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

fn style_for(kind: TokenKind, s: &Syntax) -> Option<Style> {
    Some(match kind {
        TokenKind::Keyword => s.keyword,
        TokenKind::Type => s.type_name,
        TokenKind::Function => s.function,
        TokenKind::String => s.string,
        TokenKind::Number => s.number,
        TokenKind::Comment => s.comment,
        TokenKind::Parameter => s.parameter,
        TokenKind::QuotedIdentifier => s.quoted_identifier,
        TokenKind::Operator => s.operator,
        TokenKind::Identifier | TokenKind::Punctuation | TokenKind::Whitespace => return None,
    })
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
    fn highlight_colours_visible_tokens() {
        use ratatui::style::Color;
        use ratatui::widgets::Widget;
        let theme = Theme::default();
        let mut e = Editor::new(&theme);
        e.set_text("select 'x' -- c");
        let area = Rect::new(0, 0, 30, 3);
        let mut buf = Buffer::empty(area);
        (&e.textarea).render(area, &mut buf);
        e.highlight(area, &mut buf, Dialect::Ansi, &theme.syntax);
        let gutter = e.textarea.line_number_width();
        let fg = |col: u16| buf[(gutter + col, 0)].fg;
        assert_eq!(fg(0), Color::Magenta); // s(elect)
        assert_eq!(fg(7), Color::Green); // 'x'
        assert_eq!(fg(11), Color::DarkGray); // -- c
        assert_eq!(fg(6), Color::Reset); // whitespace untouched
    }

    #[test]
    fn highlight_follows_vertical_scroll() {
        use ratatui::style::Color;
        use ratatui::widgets::Widget;
        let theme = Theme::default();
        let mut e = Editor::new(&theme);
        e.set_text("-- one\nx\ny\nz\nselect 1");
        let area = Rect::new(0, 0, 30, 3);
        let mut buf = Buffer::empty(area);
        (&e.textarea).render(area, &mut buf);
        e.highlight(area, &mut buf, Dialect::Ansi, &theme.syntax);
        let gutter = e.textarea.line_number_width();
        assert_eq!(buf[(gutter, 2)].symbol(), "s", "last row shows `select 1`");
        assert_eq!(buf[(gutter, 2)].fg, Color::Magenta);
    }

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
