//! `.sql` files and the external editor: the `:` command prompt (`:12`,
//! `:w [file]`, `:w! file`, `:e file`) and `v` (edit the buffer in
//! `$VISUAL`/`$EDITOR`).

use std::path::{Path, PathBuf};

use crate::app::{App, Focus, Outcome, Overlay};

/// Files larger than this are not opened in the editor.
const MAX_OPEN_BYTES: u64 = 10 * 1024 * 1024;

/// A parsed `:` command.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Command {
    GoToLine(usize),
    /// Save to the tab's file, or to `path`; `force` overwrites.
    Write {
        path: Option<String>,
        force: bool,
    },
    Edit(String),
    Format,
    Commit,
    Rollback,
    /// `:attach path [as] name`.
    Attach {
        path: String,
        name: String,
    },
    /// `:save name`.
    Save(String),
    /// `:explain [analyze]`.
    Explain {
        analyze: bool,
    },
    /// `:reopen`: the last closed tab.
    Reopen,
    /// `:tabs`: every tab, to pick one.
    Tabs,
    /// `:dashboard`: the connection's dashboard.
    Dashboard,
    /// `:compare [tab] [by col, …]` (`compare.rs`).
    Compare {
        tab: Option<usize>,
        key: Vec<String>,
    },
    /// `:erd [name[+] …]`: the selected database's tables and foreign
    /// keys, all of them or only the named ones (`+`: and the tables one step around, `++` two).
    Diagram(Vec<tablecli_core::erd::Pick>),
    /// `:diff [left] right`: two schemas compared (`schema_diff.rs`);
    /// without `left`, the schema in view.
    SchemaDiff {
        left: Option<crate::schema_diff::Side>,
        right: crate::schema_diff::Side,
    },
    /// `:suspend`: back to the shell until `fg`.
    Suspend,
    /// `:theme [name]`: pick or set the colour theme.
    Theme(Option<String>),
    /// `:col name`: jump to a result column.
    Column(String),
    /// `:import file [table]`.
    Import {
        file: String,
        table: Option<String>,
    },
    /// `:chart` (true) or `:grid`: how the shown result set is drawn.
    Chart(bool),
}

pub(crate) fn parse_command(text: &str) -> Result<Command, String> {
    let text = text.trim().trim_start_matches(':').trim();
    if let Ok(n) = text.parse::<usize>() {
        return Ok(Command::GoToLine(n));
    }
    let (cmd, arg) = match text.split_once(char::is_whitespace) {
        Some((c, a)) => (c, Some(a.trim().to_owned()).filter(|a| !a.is_empty())),
        None => (text, None),
    };
    match cmd {
        "w" | "write" => Ok(Command::Write {
            path: arg,
            force: false,
        }),
        "w!" | "write!" => Ok(Command::Write {
            path: arg,
            force: true,
        }),
        "fmt" | "format" => Ok(Command::Format),
        "commit" => Ok(Command::Commit),
        "attach" => {
            let arg = arg.ok_or("Which file? :attach other.db as other")?;
            let words: Vec<&str> = arg.split_whitespace().collect();
            match words.as_slice() {
                [path, "as" | "AS", name] | [path, name] => Ok(Command::Attach {
                    path: (*path).to_owned(),
                    name: (*name).to_owned(),
                }),
                [path] => {
                    // Named after the file.
                    let stem = std::path::Path::new(path)
                        .file_stem()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "other".into());
                    Ok(Command::Attach {
                        path: (*path).to_owned(),
                        name: stem,
                    })
                }
                _ => Err(":attach other.db as other".into()),
            }
        }
        "save" => arg
            .map(Command::Save)
            .ok_or_else(|| "Name it: :save monthly report".to_owned()),
        "explain" => match arg.as_deref() {
            None => Ok(Command::Explain { analyze: false }),
            Some(a) if a.eq_ignore_ascii_case("analyze") => Ok(Command::Explain { analyze: true }),
            Some(_) => Err(":explain or :explain analyze".into()),
        },
        "import" => {
            let arg = arg.ok_or("Which file? e.g. :import sales.csv [table]")?;
            // The last word is the table (`orders`, `sales.orders`) unless
            // it ends in a data file's extension: then it is the end of a
            // file name with a space (`:import my data.csv`).
            let (file, table) = match arg.rsplit_once(char::is_whitespace) {
                Some((f, t)) if !t.contains(['/', '\\']) && !crate::import::is_data_file(t) => {
                    (f.trim().to_owned(), Some(t.to_owned()))
                }
                _ => (arg, None),
            };
            Ok(Command::Import { file, table })
        }
        "theme" => Ok(Command::Theme(arg)),
        "reopen" => Ok(Command::Reopen),
        "chart" | "plot" => Ok(Command::Chart(true)),
        "grid" => Ok(Command::Chart(false)),
        "tabs" => Ok(Command::Tabs),
        "dashboard" => Ok(Command::Dashboard),
        "erd" | "diagram" => Ok(Command::Diagram(tablecli_core::erd::Pick::parse(
            arg.as_deref().unwrap_or_default(),
        ))),
        "diff" => {
            let (left, right) =
                crate::schema_diff::parse_sides(arg.as_deref().unwrap_or_default())?;
            Ok(Command::SchemaDiff { left, right })
        }
        "compare" => {
            let arg = arg.unwrap_or_default();
            let (tab, key) = match arg
                .split_once("by ")
                .or_else(|| arg.strip_prefix("by").map(|k| ("", k)))
            {
                Some((t, k)) => (t.trim().to_owned(), k.to_owned()),
                None => (arg.trim().to_owned(), String::new()),
            };
            let tab = if tab.is_empty() {
                None
            } else {
                Some(
                    tab.parse::<usize>()
                        .map_err(|_| ":compare [tab number] [by col, …]".to_owned())?,
                )
            };
            let key = key
                .split(',')
                .map(|k| k.trim().to_owned())
                .filter(|k| !k.is_empty())
                .collect();
            Ok(Command::Compare { tab, key })
        }
        "suspend" | "stop" => Ok(Command::Suspend),
        "col" | "column" => arg
            .map(Command::Column)
            .ok_or_else(|| "Which column? e.g. :col created_at".to_owned()),
        "rollback" => Ok(Command::Rollback),
        "e" | "edit" | "o" | "open" => arg
            .map(Command::Edit)
            .ok_or_else(|| "Which file? e.g. :e query.sql".to_owned()),
        "" => Err("Type a line number, :w [file], :e file or :fmt".into()),
        other => Err(format!(
            "Unknown command “{other}”: use a line number, :w [file], :e file or :fmt"
        )),
    }
}

/// `~/…` to the home directory.
pub(crate) fn expand_home(path: &str) -> PathBuf {
    match path.strip_prefix("~/") {
        Some(rest) => std::env::var_os("HOME").map_or_else(
            || PathBuf::from(path),
            |home| PathBuf::from(home).join(rest),
        ),
        None => PathBuf::from(path),
    }
}

fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

impl App {
    /// Runs a `:` command typed in the prompt.
    pub(crate) fn run_command(&mut self, text: &str) {
        match parse_command(text) {
            Ok(Command::GoToLine(n)) => self.tabs[self.tab].editor.go_to_line(n),
            Ok(Command::Write { path, force }) => self.write_file(path.as_deref(), force),
            Ok(Command::Edit(path)) => self.open_file(&path),
            Ok(Command::Format) => self.format_sql(),
            Ok(Command::Commit) => self.end_transaction(true),
            Ok(Command::Rollback) => self.end_transaction(false),
            Ok(Command::Import { file, table }) => self.start_import(&file, table),
            Ok(Command::Explain { analyze }) => self.explain(analyze),
            Ok(Command::Save(name)) => self.save_query(&name),
            Ok(Command::Theme(name)) => self.theme_command(name.as_deref()),
            Ok(Command::Reopen) => self.reopen_tab(),
            Ok(Command::Tabs) => self.open_tab_list(),
            Ok(Command::Chart(on)) => self.show_chart(on),
            Ok(Command::Dashboard) => self.open_dashboard(),
            Ok(Command::Diagram(picks)) => self.open_diagram(picks),
            Ok(Command::Compare { tab, key }) => self.compare(tab, key),
            Ok(Command::SchemaDiff { left, right }) => self.open_schema_diff(left, right),
            Ok(Command::Suspend) => self.suspend = cfg!(unix),
            Ok(Command::Column(name)) => {
                if self.jump_to_column(&name) {
                    self.set_focus(crate::app::Focus::Results);
                }
            }
            Ok(Command::Attach { path, name }) => self.attach(&path, &name),
            Err(e) => self.status = Some(Outcome::Error(e)),
        }
    }

    /// `:attach`: a second SQLite (or DuckDB) file on the active connection.
    pub(crate) fn attach(&mut self, path: &str, name: &str) {
        let Some(session) = self.session() else {
            self.status = Some(Outcome::Error("Not connected".into()));
            return;
        };
        let dialect = session.adapter.info().dialect;
        if !matches!(
            dialect,
            tablecli_core::Dialect::Sqlite | tablecli_core::Dialect::DuckDb
        ) {
            self.status = Some(Outcome::Error(
                ":attach is for SQLite and DuckDB connections".into(),
            ));
            return;
        }
        let file = expand_home(path);
        if !file.exists() {
            self.status = Some(Outcome::Error(format!("{} doesn't exist", file.display())));
            return;
        }
        let literal = match tablecli_core::quote_literal(dialect, &file.display().to_string()) {
            Ok(literal) => literal,
            Err(e) => {
                self.status = Some(Outcome::Error(e.to_string()));
                return;
            }
        };
        self.run(vec![format!(
            "ATTACH DATABASE {literal} AS {}",
            dialect.quote_ident(name)
        )]);
    }

    /// Saves the editor to `path`, or to the tab's file. Never overwrites
    /// another existing file without `force`.
    pub(crate) fn write_file(&mut self, path: Option<&str>, force: bool) {
        let tab = &self.tabs[self.tab];
        let Some(target) = path.map(expand_home).or_else(|| tab.file.clone()) else {
            self.status = Some(Outcome::Error(
                "This tab has no file yet: :w name.sql".into(),
            ));
            return;
        };
        let own = tab.file.as_deref() == Some(target.as_path());
        if target.exists() && !own && !force {
            self.status = Some(Outcome::Error(format!(
                "{} exists: :w! {} overwrites it",
                target.display(),
                target.display()
            )));
            return;
        }
        let mut text = tab.editor.text();
        if !text.ends_with('\n') {
            text.push('\n');
        }
        match std::fs::write(&target, text) {
            Ok(()) => {
                let tab = &mut self.tabs[self.tab];
                tab.name = file_name(&target);
                self.status = Some(Outcome::Info(format!("Saved {}", target.display())));
                tab.file = Some(target);
            }
            Err(e) => {
                self.status = Some(Outcome::Error(format!(
                    "Couldn't save {}: {e}",
                    target.display()
                )));
            }
        }
    }

    /// Opens `path` in a new tab named after it (the current tab is kept,
    /// so nothing unsaved is lost).
    pub(crate) fn open_file(&mut self, path: &str) {
        let path = expand_home(path);
        let read = std::fs::metadata(&path).and_then(|m| {
            if m.len() > MAX_OPEN_BYTES {
                Err(std::io::Error::other("larger than 10 MB"))
            } else {
                std::fs::read(&path)
            }
        });
        let text = match read.map(String::from_utf8) {
            Ok(Ok(text)) => text,
            Ok(Err(_)) => {
                self.status = Some(Outcome::Error(format!(
                    "{} isn't UTF-8 text",
                    path.display()
                )));
                return;
            }
            Err(e) => {
                self.status = Some(Outcome::Error(format!(
                    "Couldn't open {}: {e}",
                    path.display()
                )));
                return;
            }
        };
        let i = self.new_tab(Some(file_name(&path)));
        let tab = &mut self.tabs[i];
        tab.editor
            .set_text(text.strip_suffix('\n').unwrap_or(&text));
        tab.editor.go_to_line(1);
        tab.file = Some(path.clone());
        self.set_focus(Focus::Editor);
        self.insert = false;
        self.status = Some(match self.draw_text_diagram(i) {
            crate::erd::TextDiagram::NotOne => Outcome::Info(format!("Opened {}", path.display())),
            crate::erd::TextDiagram::Drawn => Outcome::Info(format!(
                "Opened {}, drawn below: / finds a table",
                path.display()
            )),
            crate::erd::TextDiagram::Invalid(e) => Outcome::Error(format!(
                "Opened {}; the diagram has an error: {e}",
                path.display()
            )),
        });
    }

    /// `v`: asks the main loop to run the external editor on the buffer.
    pub(crate) fn request_external_edit(&mut self) {
        self.external_edit = true;
    }

    /// Puts the external editor's result into the buffer (one undoable
    /// edit), or reports why it failed.
    /// What `$EDITOR` edits: the cell being edited (`e`, then `Ctrl+E`), or
    /// the query editor.
    pub(crate) fn external_text(&self) -> String {
        match &self.overlay {
            Some(Overlay::EditCell { text, .. }) => text.clone(),
            _ => self.tabs[self.tab].editor.text(),
        }
    }

    pub(crate) fn finish_external_edit(&mut self, result: Result<String, String>) {
        if let Some(Overlay::EditCell { text, null, .. }) = &mut self.overlay {
            match result {
                // Enter then keeps it, as for a typed value.
                Ok(new) => {
                    *text = new.strip_suffix('\n').unwrap_or(&new).to_owned();
                    *null = false;
                    self.status = Some(Outcome::Info(
                        "Edited in the external editor: Enter keeps it".into(),
                    ));
                }
                Err(e) => self.status = Some(Outcome::Error(e)),
            }
            return;
        }
        match result {
            Ok(text) => {
                let text = text.strip_suffix('\n').unwrap_or(&text);
                if text != self.tabs[self.tab].editor.text() {
                    self.tabs[self.tab].editor.set_text(text);
                    self.status = Some(Outcome::Info("Updated from the external editor".into()));
                }
            }
            Err(e) => self.status = Some(Outcome::Error(e)),
        }
    }
}

/// The editor to run: `$VISUAL`, `$EDITOR`, else `vi` (`notepad` on Windows).
pub(crate) fn editor_command() -> String {
    std::env::var("VISUAL")
        .ok()
        .filter(|e| !e.trim().is_empty())
        .or_else(|| {
            std::env::var("EDITOR")
                .ok()
                .filter(|e| !e.trim().is_empty())
        })
        .unwrap_or_else(|| {
            if cfg!(windows) {
                "notepad".into()
            } else {
                "vi".into()
            }
        })
}

/// Writes the editor's temporary file: a new file (never one already at
/// that path), readable by the user only, since it holds the query.
fn write_temp(path: &Path, contents: &str) -> std::io::Result<()> {
    use std::io::Write as _;
    tablecli_store::private::create_new_private_file(path)?.write_all(contents.as_bytes())
}

/// The external editor running on a temporary copy of a text. The file
/// is removed when this is dropped.
pub(crate) struct ExternalEdit {
    editor: String,
    path: std::path::PathBuf,
    child: std::process::Child,
}

impl ExternalEdit {
    /// Starts `editor` on a temporary copy of `text`. The terminal must be
    /// out of TUI mode.
    pub(crate) fn start(editor: &str, text: &str) -> Result<Self, String> {
        let path = std::env::temp_dir().join(format!(
            "tablecli-{}-{}.sql",
            std::process::id(),
            tablecli_store::new_profile_id()
        ));
        // End with a newline, as editors expect; it is stripped on the way
        // back.
        let mut contents = text.to_owned();
        if !contents.ends_with('\n') {
            contents.push('\n');
        }
        write_temp(&path, &contents)
            .map_err(|e| format!("Couldn't write a temporary file: {e}"))?;
        // Through the shell, so `code --wait` and similar values work.
        #[cfg(unix)]
        let child = crate::shell::command(&editor_line(editor))
            .arg("tablecli")
            .arg(&path)
            .spawn();
        #[cfg(windows)]
        let child = crate::shell::command(&format!("{editor} \"{}\"", path.display())).spawn();
        match child {
            Ok(child) => Ok(Self {
                editor: editor.to_owned(),
                path,
                child,
            }),
            Err(e) => {
                let _ = std::fs::remove_file(&path);
                Err(format!("Couldn't start {editor}: {e}"))
            }
        }
    }

    /// The edited text once the editor has exited, `None` while it runs.
    pub(crate) fn poll(&mut self) -> Option<Result<String, String>> {
        match self.child.try_wait() {
            Ok(None) => None,
            Ok(Some(status)) => Some(self.read(status)),
            Err(e) => {
                // Not left running unwatched.
                let _ = self.child.kill();
                Some(Err(format!("Couldn't wait for {}: {e}", self.editor)))
            }
        }
    }

    /// Waits for the editor to exit and returns the edited text.
    #[cfg(test)]
    pub(crate) fn wait(mut self) -> Result<String, String> {
        match self.child.wait() {
            Ok(status) => self.read(status),
            Err(e) => Err(format!("Couldn't wait for {}: {e}", self.editor)),
        }
    }

    fn read(&self, status: std::process::ExitStatus) -> Result<String, String> {
        if status.success() {
            std::fs::read_to_string(&self.path)
                .map_err(|e| format!("Couldn't read the edited file: {e}"))
        } else {
            Err(format!(
                "{} exited with {status}; the buffer is unchanged",
                self.editor
            ))
        }
    }

    /// Ends the editor because tablecli is ending: asks first (`SIGTERM`,
    /// so that it can put the terminal back), and kills it if it is still
    /// there two seconds later. What a wrapper script started without
    /// `exec` isn't reached. Returns whether it had to be killed: it has
    /// then left the terminal as it had it.
    pub(crate) fn stop(mut self) -> bool {
        #[cfg(unix)]
        {
            let _ = std::process::Command::new("kill")
                .args(["-TERM", &self.child.id().to_string()])
                .status();
            let asked = std::time::Instant::now();
            while asked.elapsed() < std::time::Duration::from_secs(2) {
                if !matches!(self.child.try_wait(), Ok(None)) {
                    return false;
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        true
    }
}

impl Drop for ExternalEdit {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// The shell line that runs `editor` on the file given as `$1`.
///
/// For a plain command the shell is told to become the editor (`exec`), so
/// that the process tablecli holds, and ends when it is itself told to
/// end, is the editor. Without it, a shell that doesn't do this by itself
/// stays in between (`dash`, which is `sh` on Debian and Ubuntu): the
/// signal reached that shell, and the editor kept running, with the
/// terminal in its mode. A value that needs the shell (a variable set in
/// front, several commands) runs as written, as before.
#[cfg(unix)]
fn editor_line(editor: &str) -> String {
    let needs_the_shell = editor.contains([';', '&', '|', '(', ')', '{', '}', '\n'])
        || editor
            .split_whitespace()
            .next()
            .is_none_or(|word| word.contains('='));
    if needs_the_shell {
        format!("{editor} \"$1\"")
    } else {
        format!("exec {editor} \"$1\"")
    }
}

/// Runs `editor` on a temporary copy of `text` and returns the edited text.
/// The terminal must be out of TUI mode.
#[cfg(test)]
pub(crate) fn run_external_editor(editor: &str, text: &str) -> Result<String, String> {
    ExternalEdit::start(editor, text)?.wait()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `:import file [table]`: the last word is the table unless it is a
    /// data file's name.
    #[test]
    fn import_command_names_the_table() {
        let import = |file: &str, table: Option<&str>| {
            Ok(Command::Import {
                file: file.into(),
                table: table.map(Into::into),
            })
        };
        assert_eq!(
            parse_command(":import data.csv sales.orders"),
            import("data.csv", Some("sales.orders"))
        );
        assert_eq!(
            parse_command(":import data.csv orders"),
            import("data.csv", Some("orders"))
        );
        assert_eq!(
            parse_command(":import my data.csv"),
            import("my data.csv", None),
            "a file name with a space"
        );
        assert_eq!(
            parse_command(":import ~/my exports/q1 sales.JSONL main.sales"),
            import("~/my exports/q1 sales.JSONL", Some("main.sales"))
        );
        assert_eq!(parse_command(":import data.csv"), import("data.csv", None));
        assert_eq!(
            parse_command(":import ~/data/v1.2/rows.tsv"),
            import("~/data/v1.2/rows.tsv", None)
        );
    }

    #[test]
    fn parses_commands() {
        assert_eq!(
            parse_command(":import ~/data/sales.csv"),
            Ok(Command::Import {
                file: "~/data/sales.csv".into(),
                table: None
            })
        );
        assert_eq!(
            parse_command("import sales.csv orders"),
            Ok(Command::Import {
                file: "sales.csv".into(),
                table: Some("orders".into())
            })
        );
        assert_eq!(parse_command("12"), Ok(Command::GoToLine(12)));
        assert_eq!(parse_command(":3"), Ok(Command::GoToLine(3)));
        assert_eq!(
            parse_command("w"),
            Ok(Command::Write {
                path: None,
                force: false
            })
        );
        assert_eq!(
            parse_command("w! out/a b.sql"),
            Ok(Command::Write {
                path: Some("out/a b.sql".into()),
                force: true
            })
        );
        assert_eq!(parse_command("e q.sql"), Ok(Command::Edit("q.sql".into())));
        assert_eq!(parse_command("fmt"), Ok(Command::Format));
        assert_eq!(parse_command(":commit"), Ok(Command::Commit));
        assert!(parse_command("e").is_err());
        assert!(parse_command("x").is_err());
        assert!(parse_command("").is_err());
    }

    fn app() -> App {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        App::new(
            tx,
            None,
            None,
            std::sync::Arc::new(tablecli_store::MemoryStore::default()),
        )
    }

    #[test]
    fn save_open_and_refuse_to_overwrite() {
        let dir = std::env::temp_dir().join(format!(
            "tablecli-files-{}-{}",
            std::process::id(),
            tablecli_store::new_profile_id()
        ));
        std::fs::create_dir_all(&dir).expect("dir");
        let file = dir.join("q.sql");
        let mut a = app();
        a.tabs[0].editor.set_text("select 1;");
        // No file yet.
        a.run_command("w");
        assert!(matches!(&a.status, Some(Outcome::Error(m)) if m.contains(":w name.sql")));
        a.run_command(&format!("w {}", file.display()));
        assert_eq!(
            std::fs::read_to_string(&file).expect("saved"),
            "select 1;\n"
        );
        assert_eq!(a.tabs[0].name, "q.sql");
        // `:w` now saves to the tab's file, overwriting it.
        a.tabs[0].editor.set_text("select 2;");
        a.run_command("w");
        assert_eq!(
            std::fs::read_to_string(&file).expect("saved"),
            "select 2;\n"
        );
        // Another tab can't overwrite it without `!`.
        a.new_tab(None);
        a.tabs[1].editor.set_text("select 3;");
        a.run_command(&format!("w {}", file.display()));
        assert!(matches!(&a.status, Some(Outcome::Error(m)) if m.contains(":w!")));
        assert_eq!(std::fs::read_to_string(&file).expect("kept"), "select 2;\n");
        a.run_command(&format!("w! {}", file.display()));
        assert_eq!(
            std::fs::read_to_string(&file).expect("forced"),
            "select 3;\n"
        );
        // `:e` opens in a new tab.
        let tabs = a.tabs.len();
        a.run_command(&format!("e {}", file.display()));
        assert_eq!(a.tabs.len(), tabs + 1);
        assert_eq!(a.tabs[a.tab].editor.text(), "select 3;");
        assert_eq!(a.tabs[a.tab].file.as_deref(), Some(file.as_path()));
        a.run_command(&format!("e {}", dir.join("missing.sql").display()));
        assert!(matches!(&a.status, Some(Outcome::Error(m)) if m.contains("Couldn't open")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// On Windows the file's path is quoted in the line `cmd` runs, and
    /// the quotes must reach `cmd` as quotes: this "editor" is `cmd`'s own
    /// `echo`, redirected into the file it is given.
    #[cfg(windows)]
    #[test]
    fn the_editor_gets_the_quoted_path_on_windows() {
        let edited = run_external_editor("echo edited>", "x").expect("the editor ran");
        assert_eq!(edited.trim_end(), "edited");
    }

    /// A plain editor command replaces the shell that starts it; one that
    /// needs the shell is left as written.
    #[cfg(unix)]
    #[test]
    fn the_shell_becomes_the_editor_when_it_can() {
        for plain in [
            "vi",
            "code --wait",
            "'/opt/my editor/ed' -f",
            "$HOME/bin/ed",
            "env A=1 vi",
        ] {
            assert_eq!(editor_line(plain), format!("exec {plain} \"$1\""));
        }
        for shell in ["A=1 vi", "cd /tmp && vi", "vi; true", "(vi)", "a | b", ""] {
            assert_eq!(editor_line(shell), format!("{shell} \"$1\""));
        }
        // The process that is started is the editor itself: it reports the
        // process it is and the one tablecli started, which are the same.
        let script =
            std::env::temp_dir().join(format!("tablecli-ed-pid-{}.sh", std::process::id()));
        tablecli_testdb::write_executable(&script, "#!/bin/sh\necho $$ > \"$1\"\n");
        let edit = ExternalEdit::start(&script.display().to_string(), "x").expect("start");
        let started = edit.child.id();
        assert_eq!(edit.wait().as_deref(), Ok(format!("{started}\n").as_str()));
        let _ = std::fs::remove_file(&script);
    }

    #[cfg(unix)]
    #[test]
    fn external_editor_round_trip() {
        // An "editor" that appends a line and saves, like a user would.
        let script = std::env::temp_dir().join(format!("tablecli-ed-{}.sh", std::process::id()));
        std::fs::write(&script, "printf 'where 1 = 1\\n' >> \"$1\"\n").expect("script");
        let editor = format!("sh {}", script.display());
        assert_eq!(
            run_external_editor(&editor, "select 1").as_deref(),
            Ok("select 1\nwhere 1 = 1\n")
        );
        // The editor gets a file only the user can read: this one writes
        // the file's mode into it (GNU `stat`, else BSD `stat`; in the
        // other order GNU's takes `-f` for "the file system" and prints
        // that before failing).
        std::fs::write(
            &script,
            "m=$(stat -c %a \"$1\" 2>/dev/null || stat -f %Lp \"$1\"); echo \"$m\" > \"$1\"\n",
        )
        .expect("script");
        assert_eq!(run_external_editor(&editor, "x").as_deref(), Ok("600\n"));
        // A failing editor leaves the buffer alone and says so.
        let err = run_external_editor("false", "x").expect_err("fails");
        assert!(err.contains("unchanged"), "{err}");
        let _ = std::fs::remove_file(&script);

        // The app takes the result as one edit.
        let mut a = app();
        a.tabs[0].editor.set_text("select 1");
        a.finish_external_edit(Ok("select 2\n".into()));
        assert_eq!(a.tabs[0].editor.text(), "select 2");
        a.finish_external_edit(Err("vi exited".into()));
        assert_eq!(a.tabs[0].editor.text(), "select 2");
        assert!(matches!(&a.status, Some(Outcome::Error(_))));
    }
}
