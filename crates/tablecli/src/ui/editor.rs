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
    /// Private, so that every change to the text goes through
    /// [`Editor::textarea_mut`] or a method here, which count it.
    textarea: TextArea<'static>,
    /// Counts changes that may have touched the text: the highlighting is
    /// made again when it moves, and only then.
    revision: u64,
    highlight: Highlight,
    /// The statements' noun the placeholder names ("Write SQL here").
    placeholder_for: &'static str,
}

/// The editor's text when it is empty: what is written there, and how
/// it runs.
fn placeholder(noun: &str) -> String {
    format!(
        "Write {noun} here — {} runs the statement under the cursor · Esc for commands",
        crate::actions::run_key_long()
    )
}

/// The tokens of the buffer's first lines, kept with the revision and
/// dialect they were made for. Their colours are the theme's at each frame,
/// so a change of theme needs no new tokens.
#[derive(Debug, Default)]
struct Highlight {
    revision: u64,
    dialect: Option<Dialect>,
    /// Lines `0..rows` are covered.
    rows: usize,
    /// Byte offset where each covered line starts in the lines joined by
    /// `\n`.
    line_start: Vec<usize>,
    /// The tokens that get a colour (identifiers, punctuation and
    /// whitespace don't), in order.
    tokens: Vec<(std::ops::Range<usize>, TokenKind)>,
    /// How many times the buffer was tokenised.
    passes: u64,
}

impl Editor {
    pub(crate) fn new(theme: &Theme) -> Self {
        let mut textarea = TextArea::default();
        let noun = Dialect::Ansi.statements_noun();
        textarea.set_placeholder_text(placeholder(noun));
        textarea.set_cursor_line_style(Style::default());
        textarea.set_tab_length(4);
        textarea.set_hard_tab_indent(false);
        let mut editor = Self {
            textarea,
            revision: 0,
            highlight: Highlight::default(),
            placeholder_for: noun,
        };
        editor.apply_theme(theme);
        editor
    }

    /// Names the statements of `dialect` in the placeholder ("Write
    /// MongoDB statements here").
    pub(crate) fn set_dialect(&mut self, dialect: Dialect) {
        let noun = dialect.statements_noun();
        if noun != self.placeholder_for {
            self.textarea.set_placeholder_text(placeholder(noun));
            self.placeholder_for = noun;
        }
    }

    /// Applies the theme's editor styles (also when the theme changes).
    pub(crate) fn apply_theme(&mut self, theme: &Theme) {
        self.textarea.set_placeholder_style(theme.dim);
        self.textarea.set_line_number_style(theme.dim);
        self.textarea.set_selection_style(theme.selection);
    }

    pub(crate) fn input(&mut self, input: impl Into<Input>) -> bool {
        let changed = self.textarea.input(input);
        if changed {
            self.revision += 1;
        }
        changed
    }

    /// The widget, to read.
    pub(crate) fn textarea(&self) -> &TextArea<'static> {
        &self.textarea
    }

    /// The widget, to change: counts as a change of the text, so the
    /// highlighting is made again on the next frame. What leaves the text
    /// alone has its own method ([`Editor::move_cursor`] and the ones after
    /// it), so moving about a big buffer costs nothing.
    pub(crate) fn textarea_mut(&mut self) -> &mut TextArea<'static> {
        self.revision += 1;
        &mut self.textarea
    }

    pub(crate) fn move_cursor(&mut self, m: ratatui_textarea::CursorMove) {
        self.textarea.move_cursor(m);
    }

    pub(crate) fn start_selection(&mut self) {
        self.textarea.start_selection();
    }

    pub(crate) fn cancel_selection(&mut self) {
        self.textarea.cancel_selection();
    }

    pub(crate) fn scroll(&mut self, rows: i16) {
        self.textarea.scroll((rows, 0));
    }

    /// Runs `f` on the widget; when it returns `true` (it handled a key)
    /// that counts as a change of the text.
    pub(crate) fn edit_if(&mut self, f: impl FnOnce(&mut TextArea<'static>) -> bool) -> bool {
        let handled = f(&mut self.textarea);
        if handled {
            self.revision += 1;
        }
        handled
    }

    pub(crate) fn set_tab_length(&mut self, len: u8) {
        self.textarea.set_tab_length(len);
    }

    /// The border and cursor style, set before each frame.
    pub(crate) fn set_frame(
        &mut self,
        block: ratatui::widgets::Block<'static>,
        cursor_style: Style,
    ) {
        self.textarea.set_block(block);
        self.textarea.set_cursor_style(cursor_style);
    }

    pub(crate) fn text(&self) -> String {
        self.textarea.lines().join("\n")
    }

    /// Replaces the whole buffer.
    #[cfg_attr(not(test), allow(dead_code))] // used by query history (plan 09) Done as an edit (select all + insert) so the
    /// widget keeps its configuration and the change can be undone.
    pub(crate) fn set_text(&mut self, text: &str) {
        self.revision += 1;
        self.textarea.select_all();
        self.textarea.cut();
        self.textarea.insert_str(text);
    }

    /// Moves the cursor to `(row, col)` (char columns), or as near as
    /// [`goto`] gets.
    fn jump(&mut self, row: usize, col: usize) {
        goto(&mut self.textarea, row, col);
    }

    /// Selects from `(row, col)` to `(end_row, end_col)`. False, with
    /// nothing selected, when either end is out of the widget's reach
    /// (see [`goto`]): an edit of the selection would hit the wrong text.
    fn select(&mut self, row: usize, col: usize, end_row: usize, end_col: usize) -> bool {
        let before = self.textarea.cursor();
        self.textarea.cancel_selection();
        let start = goto(&mut self.textarea, row, col);
        self.textarea.start_selection();
        let end = goto(&mut self.textarea, end_row, end_col);
        if !(start && end) {
            self.textarea.cancel_selection();
            goto(&mut self.textarea, before.0, before.1);
        }
        start && end
    }

    /// Finds `query` (literal, ASCII case-insensitive) after the cursor, or
    /// before the selection when `forward` is false, wrapping around, and
    /// selects the match. Returns whether there was one, or why a match
    /// can't be selected.
    pub(crate) fn find(&mut self, query: &str, forward: bool) -> Result<bool, String> {
        let needle: Vec<char> = query.chars().map(|c| c.to_ascii_lowercase()).collect();
        if needle.is_empty() {
            return Ok(false);
        }
        let mut matches = Vec::new();
        for (row, line) in self.textarea.lines().iter().enumerate() {
            let hay: Vec<char> = line.chars().map(|c| c.to_ascii_lowercase()).collect();
            if hay.len() >= needle.len() {
                for col in 0..=hay.len() - needle.len() {
                    if hay[col..col + needle.len()] == needle[..] {
                        matches.push((row, col));
                    }
                }
            }
        }
        let cursor = self.textarea.cursor();
        let here = (cursor.0, cursor.1);
        let start = self.textarea.selection_range().map_or(here, |(a, _)| a);
        let found = if forward {
            matches
                .iter()
                .find(|&&m| m >= here && m != start)
                .or_else(|| matches.first())
        } else {
            matches
                .iter()
                .rev()
                .find(|&&m| m < start)
                .or_else(|| matches.last())
        };
        let Some(&(row, col)) = found else {
            return Ok(false);
        };
        if self.select(row, col, row, col + needle.len()) {
            Ok(true)
        } else {
            Err(format!(
                "The match on line {} is past column 65,535, which the editor can't select",
                row + 1
            ))
        }
    }

    /// Moves the cursor to the start of 1-based line `line` (clamped).
    pub(crate) fn go_to_line(&mut self, line: usize) {
        self.textarea.cancel_selection();
        let last = self.textarea.lines().len().saturating_sub(1);
        self.jump(line.saturating_sub(1).min(last), 0);
    }

    /// Lines the selection touches (a selection ending at column 0 doesn't
    /// take that line), or the cursor line.
    fn touched_lines(&self) -> (usize, usize) {
        match self.textarea.selection_range() {
            Some(((r0, _), (r1, c1))) => (r0, if c1 == 0 && r1 > r0 { r1 - 1 } else { r1 }),
            None => {
                let c = self.textarea.cursor();
                (c.0, c.0)
            }
        }
    }

    /// Replaces lines `r0..=r1` with `f` applied to them (undone in two
    /// steps: the widget records the deletion and the insertion), and
    /// keeps them selected when `reselect` (so Tab can be repeated).
    fn edit_lines(
        &mut self,
        (r0, r1): (usize, usize),
        reselect: bool,
        f: impl Fn(&[String]) -> Vec<String>,
    ) {
        let old: Vec<String> = self.textarea.lines()[r0..=r1].to_vec();
        let new = f(&old);
        if new == old {
            return;
        }
        let cursor = self.textarea.cursor();
        let last_len = old[old.len() - 1].chars().count();
        // Line starts and ends are always in reach; never replace anything
        // else.
        if !self.select(r0, 0, r1, last_len) {
            return;
        }
        self.revision += 1;
        self.textarea.insert_str(new.join("\n"));
        if reselect {
            let end = new[new.len() - 1].chars().count();
            self.select(r0, 0, r1, end);
        } else {
            let len = self.textarea.lines()[cursor.0].chars().count();
            self.jump(cursor.0, cursor.1.min(len));
        }
    }

    /// Formats the selected lines, or the whole buffer, as one edit (undone
    /// in two steps, like other line edits). Returns whether anything
    /// changed.
    pub(crate) fn format(&mut self, dialect: Dialect) -> bool {
        let (r0, r1) = if self.textarea.selection_range().is_some() {
            self.touched_lines()
        } else {
            (0, self.textarea.lines().len().saturating_sub(1))
        };
        let old = self.textarea.lines()[r0..=r1].join("\n");
        if old.trim().is_empty() {
            return false;
        }
        let new = tablecli_core::format_sql(&old, dialect);
        if new == old {
            return false;
        }
        let last_len = self.textarea.lines()[r1].chars().count();
        if !self.select(r0, 0, r1, last_len) {
            return false;
        }
        self.revision += 1;
        self.textarea.insert_str(&new);
        self.jump(r0, 0);
        true
    }

    /// Comments the touched lines out with `-- `, or uncomments them if
    /// they all are.
    pub(crate) fn toggle_comment(&mut self) {
        let range = self.touched_lines();
        let reselect = self.textarea.selection_range().is_some();
        self.edit_lines(range, reselect, |lines| {
            let lead = |l: &str| l.chars().take_while(|c| c.is_whitespace()).count();
            let code: Vec<&String> = lines.iter().filter(|l| !l.trim().is_empty()).collect();
            if code.is_empty() {
                return lines.to_vec();
            }
            let commented = code.iter().all(|l| l.trim_start().starts_with("--"));
            let indent = code.iter().map(|l| lead(l)).min().unwrap_or(0);
            lines
                .iter()
                .map(|l| {
                    if l.trim().is_empty() {
                        return l.clone();
                    }
                    if commented {
                        let n = lead(l);
                        let rest: String = l.chars().skip(n).collect();
                        let rest = rest
                            .strip_prefix("-- ")
                            .or_else(|| rest.strip_prefix("--"))
                            .unwrap_or(&rest);
                        format!("{}{rest}", l.chars().take(n).collect::<String>())
                    } else {
                        let head: String = l.chars().take(indent).collect();
                        let tail: String = l.chars().skip(indent).collect();
                        format!("{head}-- {tail}")
                    }
                })
                .collect()
        });
    }

    /// Indents (or dedents) the selected lines by one tab stop.
    pub(crate) fn indent_lines(&mut self, dedent: bool) {
        let range = self.touched_lines();
        let width = usize::from(self.textarea.tab_length()).max(1);
        self.edit_lines(range, true, |lines| {
            lines
                .iter()
                .map(|l| {
                    if dedent {
                        let n = l.chars().take(width).take_while(|&c| c == ' ').count();
                        let n = if n == 0 && l.starts_with('\t') { 1 } else { n };
                        l.chars().skip(n).collect()
                    } else if l.is_empty() {
                        l.clone()
                    } else {
                        format!("{}{l}", " ".repeat(width))
                    }
                })
                .collect()
        });
    }

    /// Whether text is selected (multi-line edits apply to it).
    pub(crate) fn has_selection(&self) -> bool {
        self.textarea.selection_range().is_some()
    }

    /// Inserts text at the cursor.
    pub(crate) fn insert(&mut self, text: &str) {
        self.revision += 1;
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

    /// The text position (row, column in characters) at screen cell
    /// (`x`, `y`) inside `inner`: past a line's end is its end, below the
    /// last line is the last line.
    pub(crate) fn position_at(&self, inner: Rect, x: u16, y: u16) -> Option<(usize, usize)> {
        use unicode_width::UnicodeWidthChar;
        if !inner.contains(ratatui::layout::Position::new(x, y)) {
            return None;
        }
        let (top, left) = self.textarea.scroll_offset();
        let lines = self.textarea.lines();
        let row = (usize::from(top) + usize::from(y - inner.y)).min(lines.len().saturating_sub(1));
        let line = lines.get(row)?;
        let gutter = inner.x + self.textarea.line_number_width();
        let target = usize::from(left) + usize::from(x.saturating_sub(gutter));
        let mut width = 0;
        let mut col = 0;
        for c in line.chars() {
            let w = c.width().unwrap_or(0);
            // A click on a character's right half lands after it.
            if width + w.div_ceil(2) > target {
                break;
            }
            width += w;
            col += 1;
        }
        Some((row, col))
    }

    /// Moves the cursor to (`row`, `col`), or as near as [`goto`] gets.
    pub(crate) fn jump_to(&mut self, row: usize, col: usize) {
        goto(&mut self.textarea, row, col);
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
    ///
    /// The buffer is tokenised again only when its text or the dialect has
    /// changed, or when it scrolls past what was tokenised, and then only
    /// down to the last visible line (the lexer needs what comes before a
    /// line, not what comes after).
    pub(crate) fn highlight(
        &mut self,
        inner: Rect,
        buf: &mut Buffer,
        dialect: Dialect,
        syntax: &Syntax,
    ) {
        if inner.width == 0 || inner.height == 0 || self.textarea.is_empty() {
            return;
        }
        let (top, left) = self.textarea.scroll_offset();
        let (top, left) = (top as usize, left as usize);
        let lines = self.textarea.lines();
        let bottom = (top + inner.height as usize).min(lines.len());
        let h = &mut self.highlight;
        let current = h.revision == self.revision && h.dialect == Some(dialect);
        if !current || h.rows < bottom {
            // Scrolling on past what was tokenised takes twice as many
            // lines each time, so scrolling through the buffer tokenises
            // it a few times, not once per line.
            let ahead = if current { h.rows * 2 } else { 0 };
            let rows = (bottom.max(ahead) + inner.height as usize).min(lines.len());
            h.tokenise(lines, rows, dialect);
            h.revision = self.revision;
            h.dialect = Some(dialect);
        }
        let gutter = self.textarea.line_number_width();
        let x0 = inner.x + gutter;
        let width = inner.width.saturating_sub(gutter) as usize;
        let tab = usize::from(self.textarea.tab_length()).max(1);
        let Some(&first) = h.line_start.get(top) else {
            return;
        };
        // The first token that ends past the first visible byte.
        let mut tok = h.tokens.partition_point(|(range, _)| range.end <= first);
        for (screen_row, row) in (top..bottom).enumerate() {
            let y = inner.y + screen_row as u16;
            let base = h.line_start[row];
            let mut col = 0usize;
            for (byte, ch) in lines[row].char_indices() {
                let pos = base + byte;
                while tok < h.tokens.len() && h.tokens[tok].0.end <= pos {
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
                if let Some((range, kind)) = h.tokens.get(tok)
                    && range.start <= pos
                    && col >= left
                    && let Some(style) = style_for(*kind, syntax)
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

    /// How many times the buffer has been tokenised for highlighting.
    #[cfg(test)]
    pub(crate) fn highlight_passes(&self) -> u64 {
        self.highlight.passes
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

/// Moves `t`'s cursor to (`row`, `col`), clamped to the text, keeping a
/// selection being made. The widget's `CursorMove::Jump` takes 16-bit
/// positions; past them, a row is reached with `Down` (cheap), a line's
/// end with `End`, a column of a short line on such a row with `Forward`,
/// and a column past 65,535 inside a line not at all (a move by one
/// character scans the line, so this many on a long line would take
/// seconds). Returns whether the
/// cursor got there exactly; when not, it is on that row, as near as it
/// could get.
pub(crate) fn goto(t: &mut TextArea<'_>, row: usize, col: usize) -> bool {
    use ratatui_textarea::CursorMove;
    let max = usize::from(u16::MAX);
    let row = row.min(t.lines().len().saturating_sub(1));
    let len = t.lines().get(row).map_or(0, |l| l.chars().count());
    let col = col.min(len);
    let to_u16 = |n: usize| u16::try_from(n.min(max)).unwrap_or(u16::MAX);
    if row <= max {
        t.move_cursor(CursorMove::Jump(to_u16(row), to_u16(col)));
    } else {
        t.move_cursor(CursorMove::Jump(u16::MAX, 0));
        // From column 0, `Down` stays at column 0.
        for _ in max..row {
            t.move_cursor(CursorMove::Down);
        }
    }
    // Out of reach past column 65,535: the line's end, the nearest place
    // that is (and not column 65,535, where the widget's own 16-bit sums
    // overflow when it draws).
    if col == len || col > max {
        t.move_cursor(CursorMove::End);
    } else if row > max && col.saturating_mul(len) <= 1_000_000 {
        for _ in 0..col {
            t.move_cursor(CursorMove::Forward);
        }
    }
    t.cursor() == (row, col)
}

/// `text` coloured as SQL, line by line, like the editor colours it (for
/// definitions shown read-only).
pub(crate) fn sql_text(
    text: &str,
    dialect: Dialect,
    syntax: &Syntax,
) -> ratatui::text::Text<'static> {
    use ratatui::text::{Line, Span};
    let mut lines: Vec<Line<'static>> = vec![Line::default()];
    for token in tokenize(text, dialect) {
        let piece = &text[token.range.clone()];
        let style = style_for(token.kind, syntax).unwrap_or_default();
        // A token can span lines (comments, strings, whitespace).
        for (n, part) in piece.split('\n').enumerate() {
            if n > 0 {
                lines.push(Line::default());
            }
            if !part.is_empty()
                && let Some(line) = lines.last_mut()
            {
                line.spans.push(Span::styled(part.to_owned(), style));
            }
        }
    }
    ratatui::text::Text::from(lines)
}

impl Highlight {
    /// Tokenises `lines[..rows]`, and as much after them as tells the last
    /// word's colour (whether a `(` follows it, perhaps on a later line).
    fn tokenise(&mut self, lines: &[String], rows: usize, dialect: Dialect) {
        self.line_start.clear();
        let mut text = String::new();
        for line in &lines[..rows] {
            if !self.line_start.is_empty() {
                text.push('\n');
            }
            self.line_start.push(text.len());
            text.push_str(line);
        }
        for line in &lines[rows..] {
            text.push('\n');
            match line.find(|c: char| !c.is_ascii_whitespace()) {
                Some(at) => {
                    let next = line[at..].chars().next().map_or(0, char::len_utf8);
                    text.push_str(&line[..at + next]);
                    break;
                }
                None => text.push_str(line),
            }
        }
        self.tokens = tokenize(&text, dialect)
            .into_iter()
            .filter(|t| coloured(t.kind))
            .map(|t| (t.range, t.kind))
            .collect();
        self.rows = rows;
        self.passes += 1;
    }
}

/// Whether a token of this kind gets a colour, in any theme.
fn coloured(kind: TokenKind) -> bool {
    !matches!(
        kind,
        TokenKind::Identifier | TokenKind::Punctuation | TokenKind::Whitespace
    )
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

    fn editor(text: &str) -> Editor {
        let mut e = Editor::new(&Theme::default());
        e.set_text(text);
        e
    }

    fn selected(e: &Editor) -> Option<String> {
        let ((r0, c0), (r1, c1)) = e.textarea.selection_range()?;
        assert_eq!(r0, r1, "single-line match");
        Some(
            e.textarea.lines()[r0]
                .chars()
                .skip(c0)
                .take(c1 - c0)
                .collect(),
        )
    }

    #[test]
    fn find_selects_matches_forward_backward_and_wraps() {
        let mut e = editor("select id\nFROM users\nwhere id = 1");
        e.go_to_line(1);
        assert_eq!(e.find("ID", true), Ok(true));
        assert_eq!(selected(&e).as_deref(), Some("id"));
        assert_eq!(e.textarea.cursor().0, 0);
        assert_eq!(e.find("id", true), Ok(true));
        assert_eq!(e.textarea.cursor().0, 2, "next match");
        assert_eq!(e.find("id", true), Ok(true));
        assert_eq!(e.textarea.cursor().0, 0, "wrapped to the first");
        assert_eq!(e.find("id", false), Ok(true));
        assert_eq!(e.textarea.cursor().0, 2, "backward wraps to the last");
        assert_eq!(e.find("from", true), Ok(true));
        assert_eq!(selected(&e).as_deref(), Some("FROM"));
        assert_eq!(e.find("nope", true), Ok(false));
        assert_eq!(e.find("", true), Ok(false));
    }

    /// A line longer than a 16-bit column, as a dump's `INSERT` is.
    fn long_line() -> String {
        format!("select '{}' as x, 'TAIL' as z", "c".repeat(70_000))
    }

    /// 70,010 short lines.
    fn many_lines() -> Vec<String> {
        (0..70_010).map(|i| format!("select {i};")).collect()
    }

    #[test]
    fn comment_indent_and_format_a_line_past_column_65535() {
        let long = long_line();
        let mut e = editor(&long);
        e.toggle_comment();
        assert!(e.text() == format!("-- {long}"), "commented, not doubled");
        e.toggle_comment();
        assert!(e.text() == long);
        e.indent_lines(false);
        assert!(e.text() == format!("    {long}"));
        e.indent_lines(true);
        assert!(e.text() == long);
        // Two lines, the long one last: the selection ends past 65,535.
        let mut e = editor(&format!("select 1;\n{long}"));
        e.select(0, 0, 1, 1);
        e.toggle_comment();
        assert!(e.text() == format!("-- select 1;\n-- {long}"));
        let mut e = editor(&long);
        assert!(e.format(Dialect::Sqlite));
        assert!(e.text() == tablecli_core::format_sql(&long, Dialect::Sqlite));
    }

    #[test]
    fn comment_indent_format_find_and_go_to_line_past_row_65535() {
        let lines = many_lines();
        let mut e = editor(&lines.join("\n"));
        e.go_to_line(70_001);
        assert_eq!(e.textarea.cursor().0, 70_000);
        e.toggle_comment();
        let mut want = lines.clone();
        want[70_000] = format!("-- {}", lines[70_000]);
        assert!(e.text() == want.join("\n"), "line 70,001 commented");
        e.select(70_002, 0, 70_003, 2);
        e.indent_lines(false);
        want[70_002] = format!("    {}", lines[70_002]);
        want[70_003] = format!("    {}", lines[70_003]);
        assert!(
            e.text() == want.join("\n"),
            "lines 70,003 and 70,004 indented"
        );
        e.select(70_005, 0, 70_005, 3);
        assert!(e.format(Dialect::Sqlite));
        want[70_005] = tablecli_core::format_sql(&lines[70_005], Dialect::Sqlite);
        assert!(e.text() == want.join("\n"), "line 70,006 formatted");
        e.go_to_line(1);
        assert_eq!(e.find("select 70007;", true), Ok(true));
        assert_eq!(e.textarea.cursor().0, 70_007);
        assert_eq!(selected(&e).as_deref(), Some("select 70007;"));
        assert_eq!(e.find("70008;", true), Ok(true));
        assert_eq!(selected(&e).as_deref(), Some("70008;"));
    }

    #[test]
    fn a_match_past_column_65535_is_refused_and_the_text_kept() {
        let long = long_line();
        let mut e = editor(&long);
        e.go_to_line(1);
        let found = e.find("TAIL", true);
        assert!(
            matches!(&found, Err(m) if m.contains("65,535")),
            "{found:?}"
        );
        assert!(!e.has_selection());
        assert!(e.text() == long);
        // One the editor can reach is still found.
        assert_eq!(e.find("select", true), Ok(true));
        assert_eq!(selected(&e).as_deref(), Some("select"));
    }

    #[test]
    fn go_to_line_clamps() {
        let mut e = editor("a\nb\nc");
        e.go_to_line(2);
        assert_eq!(e.textarea.cursor().0, 1);
        e.go_to_line(99);
        assert_eq!(e.textarea.cursor().0, 2);
        e.go_to_line(0);
        assert_eq!(e.textarea.cursor().0, 0);
    }

    #[test]
    fn toggle_comment_on_line_and_selection_and_undo() {
        let mut e = editor("select 1;\n  select 2;\n\n  select 3;");
        e.go_to_line(1);
        e.toggle_comment();
        assert_eq!(e.text(), "-- select 1;\n  select 2;\n\n  select 3;");
        e.toggle_comment();
        assert_eq!(e.text(), "select 1;\n  select 2;\n\n  select 3;");
        // Lines 2–4: same indentation for the comment, blank lines kept.
        e.select(1, 0, 3, 3);
        e.toggle_comment();
        assert_eq!(e.text(), "select 1;\n  -- select 2;\n\n  -- select 3;");
        assert!(
            e.has_selection(),
            "still selected, so it can be toggled back"
        );
        e.toggle_comment();
        assert_eq!(e.text(), "select 1;\n  select 2;\n\n  select 3;");
        // The widget records "delete selection" and "insert" separately.
        e.textarea.undo();
        e.textarea.undo();
        assert_eq!(e.text(), "select 1;\n  -- select 2;\n\n  -- select 3;");
    }

    #[test]
    fn indent_and_dedent_selected_lines() {
        let mut e = editor("a\n  b\n\nc");
        e.select(0, 0, 3, 1);
        e.indent_lines(false);
        assert_eq!(e.text(), "    a\n      b\n\n    c");
        e.indent_lines(true);
        e.indent_lines(true);
        assert_eq!(e.text(), "a\nb\n\nc");
        // A selection ending at column 0 leaves that line alone.
        e.select(0, 0, 1, 0);
        e.indent_lines(false);
        assert_eq!(e.text(), "    a\nb\n\nc");
    }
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

    /// Renders `e` into a fresh buffer of `area` and highlights it.
    fn frame(e: &mut Editor, area: Rect, dialect: Dialect) -> Buffer {
        use ratatui::widgets::Widget;
        let mut buf = Buffer::empty(area);
        (&e.textarea).render(area, &mut buf);
        let syntax = Theme::default().syntax;
        e.highlight(area, &mut buf, dialect, &syntax);
        buf
    }

    #[test]
    fn highlight_tokenises_when_the_text_changes_not_every_frame() {
        use ratatui::style::Color;
        let theme = Theme::default();
        let mut e = Editor::new(&theme);
        e.set_text("select 1\nfrom t");
        let area = Rect::new(0, 0, 30, 4);
        let gutter = e.textarea.line_number_width();
        for _ in 0..100 {
            frame(&mut e, area, Dialect::Ansi);
        }
        assert_eq!(e.highlight_passes(), 1, "unchanged frames reuse the tokens");
        // Moving about changes nothing.
        e.move_cursor(CursorMove::Bottom);
        e.start_selection();
        e.move_cursor(CursorMove::Top);
        e.cancel_selection();
        e.scroll(1);
        e.scroll(-1);
        frame(&mut e, area, Dialect::Ansi);
        assert_eq!(e.highlight_passes(), 1);
        // An edit is picked up on the next frame: `1` becomes `'1'`.
        e.move_cursor(CursorMove::Jump(0, 7));
        e.input(Input {
            key: ratatui_textarea::Key::Char('\''),
            ..Input::default()
        });
        e.move_cursor(CursorMove::End);
        e.input(Input {
            key: ratatui_textarea::Key::Char('\''),
            ..Input::default()
        });
        let buf = frame(&mut e, area, Dialect::Ansi);
        assert_eq!(e.highlight_passes(), 2);
        assert_eq!(buf[(gutter + 8, 0)].fg, Color::Green, "'1' is a string now");
        // So is one through the widget, and a change of dialect.
        e.textarea_mut().undo();
        e.textarea_mut().undo();
        let buf = frame(&mut e, area, Dialect::Ansi);
        assert_eq!(e.highlight_passes(), 3);
        assert_eq!(buf[(gutter + 8, 0)].fg, Color::Reset, "undone: `1` again");
        frame(&mut e, area, Dialect::MySql);
        assert_eq!(e.highlight_passes(), 4);
        // A key that changes nothing (a move) doesn't count.
        e.input(Input {
            key: ratatui_textarea::Key::Left,
            ..Input::default()
        });
        frame(&mut e, area, Dialect::MySql);
        assert_eq!(e.highlight_passes(), 4);
    }

    #[test]
    fn highlight_follows_a_change_of_theme_without_tokenising() {
        use ratatui::style::Color;
        use ratatui::widgets::Widget;
        let theme = Theme::default();
        let mut e = Editor::new(&theme);
        e.set_text("select 1");
        let area = Rect::new(0, 0, 30, 2);
        let gutter = e.textarea.line_number_width();
        let paint = |e: &mut Editor, syntax: &Syntax| {
            let mut buf = Buffer::empty(area);
            (&e.textarea).render(area, &mut buf);
            e.highlight(area, &mut buf, Dialect::Ansi, syntax);
            buf[(gutter, 0)].fg
        };
        assert_eq!(paint(&mut e, &theme.syntax), Color::Magenta);
        // Another theme's colours are on the next frame, from the same
        // tokens.
        let mut other = theme.syntax.clone();
        other.keyword = Style::default().fg(Color::Red);
        assert_eq!(paint(&mut e, &other), Color::Red);
        assert_eq!(e.highlight_passes(), 1);
    }

    #[test]
    fn highlight_tokenises_only_down_to_what_is_visible() {
        use ratatui::style::Color;
        let theme = Theme::default();
        let mut e = Editor::new(&theme);
        // A comment opened above the view, and a function whose `(` is on a
        // line below it.
        let mut text = String::from("/* a\nb\nc */ select\n");
        text.push_str(&"x\n".repeat(10_000));
        text.push_str("count");
        text.push_str(&"\n".repeat(10));
        text.push_str("  (1)");
        e.set_text(&text);
        e.move_cursor(CursorMove::Top);
        let area = Rect::new(0, 0, 30, 3);
        frame(&mut e, area, Dialect::Ansi);
        assert!(e.highlight.rows <= 6, "{} rows tokenised", e.highlight.rows);
        assert!(e.highlight.line_start.len() <= 6);

        // Scrolled so that `c */ select` is the top line.
        e.move_cursor(CursorMove::Jump(2, 0));
        e.scroll(2);
        let buf = frame(&mut e, area, Dialect::Ansi);
        let gutter = e.textarea.line_number_width();
        assert_eq!(e.textarea.scroll_offset().0, 2);
        assert_eq!(buf[(gutter, 0)].symbol(), "c");
        assert_eq!(buf[(gutter, 0)].fg, Color::DarkGray, "inside the comment");
        assert_eq!(buf[(gutter + 5, 0)].fg, Color::Magenta, "select");

        // `count` on the last visible line, its `(` ten lines further.
        let count_row = 10_003;
        e.move_cursor(CursorMove::Jump(count_row as u16, 0));
        let buf = frame(&mut e, area, Dialect::Ansi);
        let (top, _) = e.textarea.scroll_offset();
        let y = (count_row - top as usize) as u16;
        assert_eq!(buf[(gutter, y)].symbol(), "c");
        assert_eq!(
            buf[(gutter, y)].fg,
            theme.syntax.function.fg.unwrap_or(Color::Reset),
            "a function, though the `(` isn't visible"
        );
        assert!(e.highlight_passes() <= 3, "{}", e.highlight_passes());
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
