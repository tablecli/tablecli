//! The command palette (`:` anywhere outside text input): one place to
//! find and run everything. Typing filters the `:` commands below and
//! every action of the keys menu; `Enter` runs the selection (a command
//! that needs an argument is filled in for you to complete), `Tab`
//! completes it, and a full line such as `save monthly report` or `12`
//! runs as typed.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::actions::{ACTIONS, Action, ActionInfo};
use crate::app::{App, Overlay};

/// A `:` command, as the palette lists it.
pub(crate) struct CommandInfo {
    pub(crate) name: &'static str,
    /// Argument syntax shown after the name (`file`, `[analyze]`).
    pub(crate) args: &'static str,
    /// The argument is required: Enter fills the name in to complete.
    pub(crate) needs_arg: bool,
    pub(crate) label: &'static str,
}

const fn c(
    name: &'static str,
    args: &'static str,
    needs_arg: bool,
    label: &'static str,
) -> CommandInfo {
    CommandInfo {
        name,
        args,
        needs_arg,
        label,
    }
}

/// Every `:` command (`files.rs` parses them; a test checks they agree).
pub(crate) static COMMANDS: &[CommandInfo] = &[
    c(
        "w",
        "[file]",
        false,
        "Save the editor to its file (or this one)",
    ),
    c("w!", "file", true, "Save to a file, replacing it"),
    c("e", "file", true, "Open a file in a new tab"),
    c("save", "name", true, "Save the query (Saved queries, L)"),
    c("fmt", "", false, "Format the SQL (selection or buffer)"),
    c(
        "explain",
        "[analyze]",
        false,
        "Show the statement's plan (analyze runs it)",
    ),
    c(
        "compare",
        "[tab] [by col, …]",
        false,
        "Compare two result sets in a new tab",
    ),
    c(
        "diff",
        "[left] right",
        true,
        "Compare two schemas (public, or connection:schema): their tables side by side, and a script",
    ),
    c(
        "erd",
        "[table[+] …]",
        false,
        "Diagram (ERD) of the tables and relationships of the selected database (or of some tables; + adds those a step around, ++ two)",
    ),
    c(
        "col",
        "name",
        true,
        "Jump to a column of the result by name",
    ),
    c(
        "import",
        "file [table]",
        true,
        "Import a CSV or JSON file into a table",
    ),
    c(
        "attach",
        "file [as name]",
        true,
        "Attach another SQLite or DuckDB file",
    ),
    c("commit", "", false, "Commit the open transaction"),
    c("rollback", "", false, "Roll back the open transaction"),
    c("theme", "[name]", false, "Pick a colour theme"),
    c("reopen", "", false, "Reopen the last closed tab"),
    c("tabs", "", false, "List every tab, go to one"),
    c(
        "chart",
        "",
        false,
        "Draw the result as a chart (one with a number column)",
    ),
    c("grid", "", false, "Back to the grid from a chart"),
    c(
        "dashboard",
        "",
        false,
        "The connection's dashboard: sessions, locks, activity",
    ),
    c("suspend", "", false, "Back to the shell (fg returns)"),
];

/// One suggestion.
#[derive(Clone, Copy)]
pub(crate) enum Item {
    Command(&'static CommandInfo),
    Action(&'static ActionInfo),
}

impl Item {
    /// The left column: `:name args`, or an action's keys.
    pub(crate) fn key(&self) -> String {
        match self {
            Self::Command(c) if c.args.is_empty() => format!(":{}", c.name),
            Self::Command(c) => format!(":{} {}", c.name, c.args),
            Self::Action(a) => crate::ui::menu_list::key_label(a.keys),
        }
    }

    pub(crate) fn label(&self) -> &'static str {
        match self {
            Self::Command(c) => c.label,
            Self::Action(a) => a.label,
        }
    }

    pub(crate) fn section(&self) -> &'static str {
        match self {
            Self::Command(_) => "Commands",
            Self::Action(a) => a.scope.title(),
        }
    }
}

/// Actions the palette offers: not opening it again, nor the ones whose
/// only key is a `:` command (`:commit`), listed as commands already.
fn palette_actions() -> impl Iterator<Item = &'static ActionInfo> {
    ACTIONS
        .iter()
        .filter(|a| !matches!(a.action, Action::Command | Action::Keys) && !a.keys.starts_with(':'))
}

/// The suggestions for `text`: commands, then actions, matching the first
/// word (fuzzy) by name or description; best matches first while typing.
pub(crate) fn suggestions(text: &str) -> Vec<Item> {
    let word = text.split_whitespace().next().unwrap_or("");
    // A line number, or arguments typed: no list to choose from.
    if word.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        return Vec::new();
    }
    let all = COMMANDS
        .iter()
        .map(Item::Command)
        .chain(palette_actions().map(Item::Action));
    if word.is_empty() {
        return all.collect();
    }
    let is_command = COMMANDS.iter().any(|c| c.name == word);
    if text.contains(' ') && is_command {
        // Only the command being completed.
        return COMMANDS
            .iter()
            .filter(|c| c.name == word)
            .map(Item::Command)
            .collect();
    }
    let mut scored: Vec<(i64, usize, Item)> = all
        .enumerate()
        .filter_map(|(i, item)| {
            let name = match item {
                Item::Command(c) => c.name,
                Item::Action(_) => "",
            };
            let query = text.trim();
            let by_name = crate::fuzzy::score(query, name).map(|s| s + 1000);
            // Typing the start of a description ("new tab") beats a match
            // in the middle of another ("open a file in a new tab").
            let label = item.label().to_lowercase();
            let starts = label.starts_with(&text.trim().to_lowercase());
            let by_label =
                crate::fuzzy::score(query, item.label()).map(|s| if starts { s + 500 } else { s });
            by_name.max(by_label).map(|s| (s, i, item))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    scored.into_iter().map(|(_, _, item)| item).collect()
}

impl App {
    /// `:` — the palette, empty.
    pub(crate) fn open_palette(&mut self) {
        self.push_overlay(Overlay::Command {
            text: String::new(),
            selected: 0,
        });
    }

    /// The palette prefilled (`:w `, `:e `).
    pub(crate) fn open_palette_with(&mut self, text: &str) {
        self.push_overlay(Overlay::Command {
            text: text.to_owned(),
            selected: 0,
        });
    }

    pub(crate) fn on_palette_key(&mut self, key: KeyEvent) {
        let Some(Overlay::Command { text, selected }) = &mut self.overlay else {
            return;
        };
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let items = suggestions(text);
        let last = items.len().saturating_sub(1);
        match key.code {
            KeyCode::Esc => self.close_overlay(),
            KeyCode::Down => *selected = (*selected + 1).min(last),
            KeyCode::Char('n') if ctrl => *selected = (*selected + 1).min(last),
            KeyCode::Up => *selected = selected.saturating_sub(1),
            KeyCode::Char('p') if ctrl => *selected = selected.saturating_sub(1),
            KeyCode::PageDown => *selected = (*selected + 10).min(last),
            KeyCode::PageUp => *selected = selected.saturating_sub(10),
            KeyCode::Tab => {
                if let Some(Item::Command(c)) = items.get(*selected) {
                    *text = format!("{}{}", c.name, if c.args.is_empty() { "" } else { " " });
                    *selected = 0;
                }
            }
            KeyCode::Enter => {
                let typed = text.trim().to_owned();
                let exact = COMMANDS
                    .iter()
                    .any(|c| typed == c.name || typed.split_whitespace().next() == Some(c.name));
                let pick = items.get(*selected).copied();
                // As typed: arguments, a line number, or a known command.
                let first_is_command = typed
                    .split_whitespace()
                    .next()
                    .is_some_and(|w| COMMANDS.iter().any(|c| c.name == w));
                if (typed.contains(' ') && first_is_command)
                    || typed.chars().next().is_some_and(|c| c.is_ascii_digit())
                    || (exact && !matches!(pick, Some(Item::Command(c)) if c.name != typed))
                {
                    self.close_overlay();
                    self.run_command(&typed);
                    return;
                }
                match pick {
                    Some(Item::Command(c)) if c.needs_arg => {
                        *text = format!("{} ", c.name);
                        *selected = 0;
                    }
                    Some(Item::Command(c)) => {
                        self.close_overlay();
                        self.run_command(c.name);
                    }
                    Some(Item::Action(a)) => {
                        self.dismiss_overlays();
                        self.perform(a.action);
                    }
                    None if typed.is_empty() => self.close_overlay(),
                    None => {
                        self.close_overlay();
                        self.run_command(&typed);
                    }
                }
            }
            _ => {
                if crate::keys::edit_line(text, &key) {
                    *selected = 0;
                }
            }
        }
    }

    /// A click on suggestion `i`: as if selected and Enter pressed.
    pub(crate) fn click_palette(&mut self, i: usize) {
        if let Some(Overlay::Command { selected, .. }) = &mut self.overlay {
            *selected = i;
        }
        self.on_palette_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every listed command parses (with a sample argument when needed).
    #[test]
    fn commands_agree_with_the_parser() {
        for c in COMMANDS {
            let line = if c.needs_arg {
                format!("{} sample", c.name)
            } else {
                c.name.to_owned()
            };
            assert!(
                crate::files::parse_command(&line).is_ok(),
                ":{line} doesn't parse"
            );
        }
    }

    #[test]
    fn suggestions_filter_by_name_and_description() {
        let first = |t: &str| suggestions(t).first().map(|i| i.key());
        assert_eq!(first("erd").as_deref(), Some(":erd [table[+] …]"));
        assert_eq!(first("comp").as_deref(), Some(":compare [tab] [by col, …]"));
        assert!(
            suggestions("history")
                .iter()
                .any(|i| matches!(i, Item::Action(a) if a.action == Action::History))
        );
        assert!(suggestions("12").is_empty(), "a line number");
        assert_eq!(
            suggestions("save x").len(),
            1,
            "the command being completed"
        );
        assert!(suggestions("").len() > COMMANDS.len());
        let commits = suggestions("commit")
            .iter()
            .filter(|i| i.label().to_lowercase().contains("commit the"))
            .count();
        assert_eq!(commits, 1, ":commit once, not also as an action");
    }

    #[test]
    fn palette_runs_commands_actions_and_fills_arguments() {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            tx,
            None,
            None,
            std::sync::Arc::new(tablecli_store::MemoryStore::default()),
        );
        app.dismiss_overlays();
        let key = |app: &mut App, code| app.on_palette_key(KeyEvent::new(code, KeyModifiers::NONE));
        let typed = |app: &mut App, s: &str| {
            for ch in s.chars() {
                key(app, KeyCode::Char(ch));
            }
        };
        // An action by its description.
        app.open_palette();
        typed(&mut app, "new tab");
        key(&mut app, KeyCode::Enter);
        assert_eq!(app.tabs.len(), 2, "opened a tab");
        assert!(app.overlay.is_none());
        // A command that needs an argument is filled in, then runs.
        app.open_palette();
        typed(&mut app, "sav");
        key(&mut app, KeyCode::Enter);
        assert!(matches!(&app.overlay, Some(Overlay::Command { text, .. }) if text == "save "));
        // Tab completes.
        app.dismiss_overlays();
        app.open_palette();
        typed(&mut app, "reop");
        key(&mut app, KeyCode::Tab);
        assert!(matches!(&app.overlay, Some(Overlay::Command { text, .. }) if text == "reopen"));
        key(&mut app, KeyCode::Enter);
        assert!(app.overlay.is_none());
        assert_eq!(app.tabs.len(), 2, "reopen ran (nothing was closed)");
    }
}
