//! Vim editing in the editor's NORMAL mode, on top of tablecli's own keys
//! (which keep their meaning: `r` runs, `R` runs all, `v` opens `$EDITOR`,
//! `X` explains, `F` formats, `#` comments, `/` finds):
//!
//! - counts: `4j`, `d2w`, `12j` (a count starts with 4–9, since `1` `2` `3`
//!   switch panes; any digit continues one or follows an operator)
//! - operators `d` and `y` with motions `h j k l w b e 0 $ g G`, and `dd`
//!   `yy` for whole lines (`c` stays tablecli's connections key: `C` changes
//!   to the end of the line, `d` then `i` the rest)
//! - `x` `D` `C` `p` `P` `A` `I` `O` `e`
//! - `V`: select whole lines (`j`/`k` extend); then `d`/`x`, `y`, `c`, `>`,
//!   `<`, or `r` to run just those lines

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui_textarea::{CursorMove, TextArea};

use crate::app::App;

/// Keys typed so far toward a command.
#[derive(Debug, Default)]
pub(crate) struct Vim {
    count: Option<usize>,
    /// `d`, `c` or `y` waiting for a motion, with the count typed before it.
    op: Option<(char, usize)>,
    /// `V` is on: the line it started on, and the line the cursor is on.
    visual: Option<(usize, usize)>,
    /// The yank holds whole lines (`dd`, `yy`, `V` then `y`).
    linewise: bool,
}

impl Vim {
    /// Whether anything is pending, so other keys must come here first.
    fn busy(&self) -> bool {
        self.count.is_some() || self.op.is_some() || self.visual.is_some()
    }

    fn reset(&mut self) {
        self.count = None;
        self.op = None;
    }
}

fn motion(code: KeyCode) -> Option<(CursorMove, bool)> {
    // (move, line-wise)
    Some(match code {
        KeyCode::Char('h') | KeyCode::Left => (CursorMove::Back, false),
        KeyCode::Char('l') | KeyCode::Right => (CursorMove::Forward, false),
        KeyCode::Char('j') | KeyCode::Down => (CursorMove::Down, true),
        KeyCode::Char('k') | KeyCode::Up => (CursorMove::Up, true),
        KeyCode::Char('w') => (CursorMove::WordForward, false),
        KeyCode::Char('b') => (CursorMove::WordBack, false),
        KeyCode::Char('e') => (CursorMove::WordEnd, false),
        KeyCode::Char('0') | KeyCode::Home => (CursorMove::Head, false),
        KeyCode::Char('$') | KeyCode::End => (CursorMove::End, false),
        KeyCode::Char('g') => (CursorMove::Top, true),
        KeyCode::Char('G') => (CursorMove::Bottom, true),
        _ => return None,
    })
}

/// Line starts and ends, which line operations select, are always reached
/// exactly (see [`crate::ui::editor::goto`]).
fn jump(t: &mut TextArea<'_>, row: usize, col: usize) {
    crate::ui::editor::goto(t, row, col);
}

fn line_len(t: &TextArea<'_>, row: usize) -> usize {
    t.lines().get(row).map_or(0, |l| l.chars().count())
}

/// Selects lines `r0..=r1` for cutting or copying whole lines: with the
/// line break after them, or before them for the last lines.
fn select_lines(t: &mut TextArea<'_>, r0: usize, r1: usize) {
    t.cancel_selection();
    let last = t.lines().len().saturating_sub(1);
    if r1 < last {
        jump(t, r0, 0);
        t.start_selection();
        jump(t, r1 + 1, 0);
    } else if r0 > 0 {
        jump(t, r0 - 1, line_len(t, r0 - 1));
        t.start_selection();
        jump(t, r1, line_len(t, r1));
    } else {
        jump(t, r0, 0);
        t.start_selection();
        jump(t, r1, line_len(t, r1));
    }
}

impl App {
    /// Vim keys in NORMAL mode; `false` leaves the key to tablecli's own.
    pub(crate) fn vim_key(&mut self, key: KeyEvent) -> bool {
        if key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            return false;
        }
        let code = key.code;
        // A count: 4–9 start one (1–3 switch panes, 0 is a motion), any
        // digit continues one or follows an operator (`d2w`, `12j`).
        let continues = self.vim.count.is_some() || self.vim.op.is_some();
        if let KeyCode::Char(c @ '0'..='9') = code
            && (continues && (c != '0' || self.vim.count.is_some()) || ('4'..='9').contains(&c))
        {
            let d = c as usize - '0' as usize;
            self.vim.count = Some(self.vim.count.unwrap_or(0).saturating_mul(10) + d);
            return true;
        }
        let count = self.vim.count.take().unwrap_or(1).max(1);
        if self.vim.visual.is_some() {
            return self.visual_key(code, count);
        }
        if let Some((op, before)) = self.vim.op.take() {
            let count = count * before;
            self.vim.reset();
            if KeyCode::Char(op) == code {
                // dd, cc, yy: whole lines.
                let row = self.tabs[self.tab].editor.textarea().cursor().0;
                let last = self.tabs[self.tab]
                    .editor
                    .textarea()
                    .lines()
                    .len()
                    .saturating_sub(1);
                self.line_op(op, row, (row + count - 1).min(last));
            } else if let Some((mv, linewise)) = motion(code) {
                self.motion_op(op, mv, linewise, count);
            }
            // Anything else cancels the operator.
            return true;
        }
        let e = &mut self.tabs[self.tab].editor;
        match code {
            KeyCode::Char(op @ ('d' | 'y')) => {
                self.vim.op = Some((op, count));
                true
            }
            KeyCode::Char('x') => {
                let t = e.textarea_mut();
                for _ in 0..count {
                    t.delete_next_char();
                }
                true
            }
            KeyCode::Char('D') => {
                e.textarea_mut().delete_line_by_end();
                true
            }
            KeyCode::Char('C') => {
                e.textarea_mut().delete_line_by_end();
                self.insert = true;
                true
            }
            KeyCode::Char('A') => {
                e.move_cursor(CursorMove::End);
                self.insert = true;
                true
            }
            KeyCode::Char('I') => {
                e.move_cursor(CursorMove::Head);
                self.insert = true;
                true
            }
            KeyCode::Char('O') => {
                let t = e.textarea_mut();
                t.move_cursor(CursorMove::Head);
                t.insert_newline();
                t.move_cursor(CursorMove::Up);
                self.insert = true;
                true
            }
            KeyCode::Char(p @ ('p' | 'P')) => {
                let t = e.textarea_mut();
                let text = t.yank_text();
                for _ in 0..count {
                    if self.vim.linewise {
                        let body = text.strip_suffix('\n').unwrap_or(&text);
                        if p == 'p' {
                            t.move_cursor(CursorMove::End);
                            t.insert_newline();
                        } else {
                            t.move_cursor(CursorMove::Head);
                            t.insert_newline();
                            t.move_cursor(CursorMove::Up);
                        }
                        t.insert_str(body);
                        t.move_cursor(CursorMove::Head);
                    } else {
                        if p == 'p' {
                            t.move_cursor(CursorMove::Forward);
                        }
                        t.insert_str(&text);
                    }
                }
                true
            }
            KeyCode::Char('V') => {
                let row = e.textarea().cursor().0;
                self.vim.visual = Some((row, row));
                self.select_visual();
                true
            }
            // Motions with a count (`3j`); a single one is tablecli's.
            other if count > 1 => match motion(other) {
                Some((mv, _)) => {
                    for _ in 0..count {
                        e.move_cursor(mv);
                    }
                    true
                }
                None => false,
            },
            KeyCode::Char('e') => {
                e.move_cursor(CursorMove::WordEnd);
                true
            }
            _ => false,
        }
    }

    /// Whether NORMAL keys must go to vim first (a count, an operator or
    /// `V` in progress).
    pub(crate) fn vim_busy(&self) -> bool {
        self.vim.busy()
    }

    /// `op` over lines `r0..=r1`.
    fn line_op(&mut self, op: char, r0: usize, r1: usize) {
        let t = self.tabs[self.tab].editor.textarea_mut();
        if op == 'c' {
            // Keep one empty line to type on.
            t.cancel_selection();
            jump(t, r0, 0);
            t.start_selection();
            jump(t, r1, line_len(t, r1));
            t.cut();
            self.vim.linewise = false;
            self.insert = true;
            return;
        }
        select_lines(t, r0, r1);
        if op == 'y' {
            t.copy();
            t.cancel_selection();
            jump(t, r0, 0);
        } else {
            t.cut();
            let r = r0.min(t.lines().len().saturating_sub(1));
            jump(t, r, 0);
        }
        // The yank as whole lines, ending with a line break.
        let mut text = t.yank_text();
        if let Some(stripped) = text.strip_prefix('\n') {
            text = format!("{stripped}\n");
        } else if !text.ends_with('\n') {
            text.push('\n');
        }
        t.set_yank_text(text);
        self.vim.linewise = true;
    }

    /// `op` from the cursor to where `mv` (×`count`) goes.
    fn motion_op(&mut self, op: char, mv: CursorMove, linewise: bool, count: usize) {
        let t = self.tabs[self.tab].editor.textarea_mut();
        let start = t.cursor();
        if linewise {
            let mut probe = t.clone();
            for _ in 0..count {
                probe.move_cursor(mv);
            }
            let end = probe.cursor().0;
            self.line_op(op, start.0.min(end), start.0.max(end));
            return;
        }
        t.cancel_selection();
        t.start_selection();
        for _ in 0..count {
            t.move_cursor(mv);
        }
        // `e` includes the character it lands on.
        if matches!(mv, CursorMove::WordEnd) {
            t.move_cursor(CursorMove::Forward);
        }
        // `dw` on a line's last word stops at its end, as in vim.
        if matches!(mv, CursorMove::WordForward) && t.cursor().0 > start.0 {
            jump(t, start.0, line_len(t, start.0));
        }
        match op {
            'y' => {
                t.copy();
                t.cancel_selection();
                jump(t, start.0, start.1);
            }
            'c' => {
                t.cut();
                self.insert = true;
            }
            _ => {
                t.cut();
            }
        }
        self.vim.linewise = false;
    }

    /// Selects the lines of the `V` selection.
    fn select_visual(&mut self) {
        let Some((anchor, row)) = self.vim.visual else {
            return;
        };
        let e = &mut self.tabs[self.tab].editor;
        e.cancel_selection();
        let (r0, r1) = (anchor.min(row), anchor.max(row));
        e.jump_to(r0, 0);
        e.start_selection();
        e.jump_to(r1, line_len(e.textarea(), r1));
    }

    fn visual_key(&mut self, code: KeyCode, count: usize) -> bool {
        let Some((anchor, row)) = self.vim.visual else {
            return false;
        };
        let last = self.tabs[self.tab]
            .editor
            .textarea()
            .lines()
            .len()
            .saturating_sub(1);
        let (r0, r1) = (anchor.min(row), anchor.max(row));
        match code {
            KeyCode::Char('j') | KeyCode::Down => {
                self.vim.visual = Some((anchor, (row + count).min(last)));
                self.select_visual();
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.vim.visual = Some((anchor, row.saturating_sub(count)));
                self.select_visual();
            }
            KeyCode::Char('G') => {
                self.vim.visual = Some((anchor, last));
                self.select_visual();
            }
            KeyCode::Char('g') => {
                self.vim.visual = Some((anchor, 0));
                self.select_visual();
            }
            KeyCode::Char(op @ ('d' | 'x' | 'y' | 'c')) => {
                self.vim.visual = None;
                self.line_op(if op == 'x' { 'd' } else { op }, r0, r1);
            }
            KeyCode::Char(c @ ('>' | '<')) => {
                self.vim.visual = None;
                self.tabs[self.tab].editor.indent_lines(c == '<');
                self.tabs[self.tab].editor.cancel_selection();
            }
            // Run the selected lines; the selection stays.
            KeyCode::Char('r') => {
                self.vim.visual = None;
                self.run_selection();
            }
            KeyCode::Esc | KeyCode::Char('V') => {
                self.vim.visual = None;
                self.tabs[self.tab].editor.cancel_selection();
            }
            _ => {}
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};

    use crate::app::App;

    fn app(text: &str) -> App {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            tx,
            None,
            None,
            std::sync::Arc::new(tablecli_store::MemoryStore::default()),
        );
        app.dismiss_overlays();
        app.tabs[0].editor.set_text(text);
        app.on_event(Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)));
        app.tabs[0]
            .editor
            .move_cursor(ratatui_textarea::CursorMove::Top);
        app
    }

    fn keys(app: &mut App, keys: &str) {
        for c in keys.chars() {
            let code = if c == '\u{1b}' {
                KeyCode::Esc
            } else {
                KeyCode::Char(c)
            };
            app.on_event(Event::Key(KeyEvent::new(code, KeyModifiers::NONE)));
        }
    }

    fn text(app: &App) -> String {
        app.tabs[0].editor.text()
    }

    #[test]
    fn operators_counts_and_lines() {
        let mut a = app("one\ntwo\nthree\nfour");
        keys(&mut a, "dd");
        assert_eq!(text(&a), "two\nthree\nfour");
        keys(&mut a, "p");
        assert_eq!(text(&a), "two\none\nthree\nfour", "p puts the line below");
        keys(&mut a, "gyyP");
        assert_eq!(text(&a), "two\ntwo\none\nthree\nfour");
        keys(&mut a, "d2d");
        assert_eq!(text(&a), "one\nthree\nfour");
        keys(&mut a, "Gdd");
        assert_eq!(text(&a), "one\nthree", "the last line");
        keys(&mut a, "gdw");
        assert_eq!(text(&a), "\nthree");
        keys(&mut a, "jxxx");
        assert_eq!(text(&a), "\nee");
        keys(&mut a, "Chello\u{1b}");
        assert_eq!(text(&a), "\nhello");
        assert!(!a.is_inserting());
    }

    #[test]
    fn line_operations_past_row_65535_and_column_65535() {
        let lines: Vec<String> = (0..70_010).map(|i| format!("l{i}")).collect();
        let mut a = app(&lines.join("\n"));
        keys(&mut a, "Gdd");
        assert!(text(&a) == lines[..70_009].join("\n"), "the last line");
        a.tabs[0].editor.go_to_line(70_001);
        keys(&mut a, "Vjd");
        let mut want = lines[..70_009].to_vec();
        want.drain(70_000..70_002);
        assert!(text(&a) == want.join("\n"), "lines 70,001 and 70,002");
        a.tabs[0].editor.go_to_line(70_001);
        keys(&mut a, "yyP");
        want.insert(70_000, want[70_000].clone());
        assert!(text(&a) == want.join("\n"), "copied and put");
        // A line past column 65,535, deleted whole, first and last.
        let long = "c".repeat(70_000);
        let mut a = app(&format!("a\n{long}\nb"));
        keys(&mut a, "jdd");
        assert!(text(&a) == "a\nb");
        let mut a = app(&format!("a\n{long}"));
        keys(&mut a, "Gdd");
        assert!(text(&a) == "a");
        let mut a = app(&format!("a\n{long}x\nb"));
        keys(&mut a, "jVd");
        assert!(text(&a) == "a\nb");
    }

    #[test]
    fn visual_lines() {
        let mut a = app("a\nb\nc\nd");
        keys(&mut a, "jVjd");
        assert_eq!(text(&a), "a\nd");
        keys(&mut a, "gVjy");
        keys(&mut a, "GP");
        assert_eq!(text(&a), "a\na\nd\nd");
        // Existing keys keep working: `j` alone moves, `D` deletes to the end.
        keys(&mut a, "gD");
        assert_eq!(text(&a), "\na\nd\nd");
    }
}
