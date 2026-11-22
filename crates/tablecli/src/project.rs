//! Project files: a `.tablecli/` folder in a repository, found by walking up
//! from the current directory, holds what a team shares through git:
//!
//! - `.tablecli/connections.toml`: connections, in the same format as the
//!   user's own file (passwords never go there: each person's keychain, a
//!   `password_command`, or `${env:NAME}`).
//! - `.tablecli/queries/*.sql`: saved queries, one file each, named after
//!   the file. `:save` writes here when a project is open.
//!
//! Project connections are listed under "Saved › this project". The form's
//! Folder field decides where a connection is saved: "this project" writes
//! the project's file, anything else the user's own.
//!
//! **Trust** (ADR 0017): a project's connections can run shell commands
//! (`password_command`, `before_connect`) and read environment variables
//! (`${env:NAME}`), and a cloned repository is not the user's own file. Its
//! connections are used only once the user trusted that folder with that
//! exact `connections.toml` (recorded in `state.db`); a changed file is
//! untrusted again. Untrusted, they are listed but never resolved by name,
//! connected to or edited; choosing one shows what the file would run and
//! asks. Saved queries are only text for the editor and need no trust.

use std::path::{Path, PathBuf};

use tablecli_store::{Profile, Profiles, SavedQuery, StateDb};

/// The folder name.
pub(crate) const DIR: &str = ".tablecli";

const FILE_NAME: &str = "connections.toml";

/// An open project.
#[derive(Debug)]
pub(crate) struct Project {
    /// The `.tablecli` folder (canonical).
    pub(crate) dir: PathBuf,
    pub(crate) profiles: Profiles,
    /// The `connections.toml` the profiles were read from (`None`: no file).
    content: Option<String>,
    /// The user trusts this folder with this content (or it has no
    /// connections, so nothing to trust).
    pub(crate) trusted: bool,
}

/// The user's home directory: `HOME`, else (Windows) `USERPROFILE`.
fn home_dir() -> Option<PathBuf> {
    ["HOME", "USERPROFILE"]
        .iter()
        .filter_map(std::env::var_os)
        .find(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// The nearest `.tablecli` folder from `start` upwards, stopping at the
/// home directory (the user's own config isn't a project).
pub(crate) fn find(start: &Path) -> Option<PathBuf> {
    find_below(start, home_dir().as_deref())
}

fn find_below(start: &Path, home: Option<&Path>) -> Option<PathBuf> {
    // Compared canonically, so `~/x/..` or a link to home stops too.
    let home = home.map(|h| h.canonicalize().unwrap_or_else(|_| h.to_owned()));
    let start = start.canonicalize().unwrap_or_else(|_| start.to_owned());
    for dir in start.ancestors() {
        if home.as_deref() == Some(dir) {
            return None;
        }
        let candidate = dir.join(DIR);
        if candidate.is_dir() {
            return Some(candidate);
        }
    }
    None
}

/// Opens the project at `dir` (its connections file may be missing), and
/// finds out whether the user trusts it, from `state`.
pub(crate) fn open(dir: PathBuf, state: Option<&StateDb>) -> Result<Project, String> {
    let dir = dir
        .canonicalize()
        .map_err(|e| format!("{}: {e}", dir.display()))?;
    let path = dir.join(FILE_NAME);
    // Read once: the text checked for trust is the text parsed.
    let content = match std::fs::read_to_string(&path) {
        Ok(text) => Some(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    let profiles = Profiles::from_text(&dir, content.as_deref()).map_err(|e| e.to_string())?;
    let mut project = Project {
        dir,
        profiles,
        content,
        trusted: false,
    };
    project.trusted = project.profiles.list().is_empty()
        || state.is_some_and(|db| {
            db.project_trusted(&project.key(), project.content.as_deref().unwrap_or(""))
                .unwrap_or(false)
        });
    Ok(project)
}

impl Project {
    /// How trust is recorded: the folder's canonical path.
    fn key(&self) -> String {
        self.dir.display().to_string()
    }

    /// The folder holding `.tablecli` (the repository).
    pub(crate) fn root(&self) -> &Path {
        self.dir.parent().unwrap_or(&self.dir)
    }

    /// The project's connections as they are opened, by the TUI and by
    /// `-e`/`-f` alike: a relative file `path` (SQLite, DuckDB) is relative
    /// to the project's root, wherever in it tablecli was started.
    pub(crate) fn connections(&self) -> Vec<Profile> {
        let root = self.root();
        self.profiles
            .list()
            .iter()
            .cloned()
            .map(|mut p| {
                // Not `:memory:`, a URL or a Windows drive.
                if let Some(path) = p.options.get_mut("path")
                    && Path::new(path.as_str()).is_relative()
                    && !path.contains(':')
                {
                    *path = root.join(&*path).display().to_string();
                }
                p
            })
            .collect()
    }

    /// The user trusts the project as it is now: recorded in `state` (when
    /// there is one; otherwise for this run only).
    pub(crate) fn trust(&mut self, state: Option<&StateDb>) -> Result<(), String> {
        self.trusted = true;
        match state {
            Some(db) => db
                .trust_project(&self.key(), self.content.as_deref().unwrap_or(""))
                .map_err(|e| e.to_string()),
            None => Ok(()),
        }
    }

    /// tablecli just wrote the project's file from its profiles: a trusted
    /// project stays trusted with the new content, an untrusted one stays
    /// untrusted (writing a connection into it doesn't vouch for the rest).
    pub(crate) fn wrote(&mut self, state: Option<&StateDb>) -> Result<(), String> {
        self.content = Some(self.profiles.text().map_err(|e| e.to_string())?);
        if self.trusted {
            self.trust(state)?;
        }
        Ok(())
    }

    /// Whether `profile_id` is one of the project's connections, which may
    /// not be used yet because the project isn't trusted.
    pub(crate) fn blocks(&self, profile_id: &str) -> bool {
        !self.trusted && self.profiles.get(profile_id).is_some()
    }

    /// The error for using a connection of an untrusted project by name.
    pub(crate) fn untrusted_error(&self, name: &str) -> String {
        format!(
            "\"{name}\" is a connection of the project in {}, which isn't trusted: \
             its connections.toml is new or changed since you trusted it, and could run \
             commands on this machine. Review {}, then run again with --trust-project \
             (or open tablecli there and choose the connection)",
            self.root().display(),
            self.dir.join(FILE_NAME).display()
        )
    }

    /// What trusting the project allows: the commands its connections would
    /// run and the environment variables they would read, for the dialog.
    pub(crate) fn review(&self) -> String {
        let mut commands = Vec::new();
        let mut env = std::collections::BTreeSet::new();
        for p in self.profiles.list() {
            if let Some(cmd) = p
                .password_command
                .as_deref()
                .filter(|c| !c.trim().is_empty())
            {
                commands.push(format!("{}, password command: {}", p.name, shown(cmd)));
            }
            if let Some(cmd) = p
                .options
                .get(crate::tunnel::BEFORE_OPTION)
                .filter(|c| !c.trim().is_empty())
            {
                commands.push(format!("{}, before connecting: {}", p.name, shown(cmd)));
            }
            if let Some(dest) = p
                .options
                .get(crate::tunnel::SSH_OPTION)
                .filter(|c| !c.trim().is_empty())
            {
                commands.push(format!("{}, ssh to: {}", p.name, shown(dest)));
            }
            for v in p.options.values() {
                env.extend(crate::connections::env_names(v));
            }
        }
        let mut text = format!(
            "Trust the project in {}?\n\n\
             Its .tablecli/connections.toml isn't trusted yet (it is new,\n\
             or changed since you trusted it). Trusting it lets its {} \
             connection{}\n",
            shown(&self.root().display().to_string()),
            self.profiles.list().len(),
            if self.profiles.list().len() == 1 {
                ""
            } else {
                "s"
            },
        );
        if commands.is_empty() {
            text.push_str("connect; they run no commands.\n");
        } else {
            text.push_str("run these commands on this machine:\n");
            for c in &commands {
                for (i, chunk) in wrap(c, 72).iter().enumerate() {
                    text.push_str(if i == 0 { "  • " } else { "      " });
                    text.push_str(chunk);
                    text.push('\n');
                }
            }
        }
        if !env.is_empty() {
            let names: Vec<&str> = env.iter().map(String::as_str).collect();
            text.push_str("and read these environment variables:\n");
            for chunk in wrap(&names.join(", "), 72) {
                text.push_str("  ");
                text.push_str(&chunk);
                text.push('\n');
            }
        }
        text.push_str(
            "\nTrust it only if you trust where it came from.\n\
             If the file changes, tablecli asks again.",
        );
        text
    }
}

/// Text from a project file, safe to show: control characters escaped, so
/// nothing can hide part of a command on screen.
fn shown(text: &str) -> String {
    text.chars()
        .flat_map(|c| {
            if c.is_control() {
                c.escape_default().collect::<Vec<_>>()
            } else {
                vec![c]
            }
        })
        .collect()
}

/// `text` cut into lines of at most `width` characters (never dropped).
fn wrap(text: &str, width: usize) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    chars
        .chunks(width.max(1))
        .map(|c| c.iter().collect())
        .collect()
}

fn queries_dir(dir: &Path) -> PathBuf {
    dir.join("queries")
}

/// A query name as a file name: no path separators or leading dots.
fn file_name(name: &str) -> Result<String, String> {
    let clean: String = name
        .trim()
        .chars()
        .map(|c| {
            if matches!(c, '/' | '\\' | ':') {
                '-'
            } else {
                c
            }
        })
        .collect();
    let clean = clean.trim_start_matches('.').trim().to_owned();
    if clean.is_empty() {
        return Err("Name it: :save monthly report".into());
    }
    Ok(format!("{clean}.sql"))
}

/// The project's saved queries matching `filter` (name or SQL), by name.
pub(crate) fn queries(dir: &Path, filter: &str) -> Vec<SavedQuery> {
    let needle = filter.to_lowercase();
    let Ok(entries) = std::fs::read_dir(queries_dir(dir)) else {
        return Vec::new();
    };
    let mut out: Vec<SavedQuery> = entries
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "sql"))
        .filter_map(|e| {
            let path = e.path();
            let name = path.file_stem()?.to_string_lossy().into_owned();
            let sql = std::fs::read_to_string(&path).ok()?;
            let saved_at = e
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_secs());
            Some(SavedQuery {
                name,
                sql: sql.trim_end().to_owned(),
                adapter: None,
                connection: Some("project".into()),
                saved_at,
            })
        })
        .filter(|q| {
            needle.is_empty()
                || q.name.to_lowercase().contains(&needle)
                || q.sql.to_lowercase().contains(&needle)
        })
        .collect();
    out.sort_by_key(|q| q.name.to_lowercase());
    out
}

/// Writes `sql` as `queries/<name>.sql` (replacing it).
///
/// A project comes from a repository, and saving needs no trust, so the
/// write never follows a link the repository put there: a `queries` folder
/// that leads outside the project (`dir`) is refused, and the
/// file is written as a new temporary file renamed over `<name>.sql`,
/// which replaces a link of that name instead of writing to its target. A
/// crash leaves the old query or the new one, never half of one.
pub(crate) fn save_query(dir: &Path, name: &str, sql: &str) -> Result<PathBuf, String> {
    let file = file_name(name)?;
    let qdir = queries_dir(dir);
    match std::fs::symlink_metadata(&qdir) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            std::fs::create_dir(&qdir).map_err(|e| format!("{}: {e}", qdir.display()))?;
        }
        Err(e) => return Err(format!("{}: {e}", qdir.display())),
        Ok(_) => {}
    }
    // Through any link, `queries` must be a folder inside the project.
    let real = qdir.canonicalize().map_err(|e| {
        format!(
            "{} is a link that leads nowhere ({e}); queries are saved only inside the project",
            qdir.display()
        )
    })?;
    let project = dir
        .canonicalize()
        .map_err(|e| format!("{}: {e}", dir.display()))?;
    if !real.starts_with(&project) {
        return Err(format!(
            "{} leads outside the project (to {}); queries are saved only inside the project",
            qdir.display(),
            real.display()
        ));
    }
    if !real.is_dir() {
        return Err(format!("{} is not a folder", qdir.display()));
    }
    let path = qdir.join(&file);
    write_new_then_rename(&real, &file, format!("{}\n", sql.trim_end()).as_bytes())
        .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(path)
}

/// Writes `bytes` to `<dir>/<file>` through a new temporary file in `dir`
/// renamed into place: a link at `<file>` is replaced, not followed.
fn write_new_then_rename(dir: &Path, file: &str, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    // A name nobody can have planted a link at: `create_new` refuses an
    // existing entry (a link included) instead of following it. Not
    // `*.sql`, so the list never shows it.
    let tmp = dir.join(format!(
        ".{file}.{}.{}.tmp",
        std::process::id(),
        tablecli_store::new_profile_id()
    ));
    let result = (|| {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        std::fs::rename(&tmp, dir.join(file))
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// Removes `queries/<name>.sql`; `false` if there is no such file. A link
/// of that name is removed itself; what it points to is left alone.
pub(crate) fn delete_query(dir: &Path, name: &str) -> Result<bool, String> {
    let path = queries_dir(dir).join(file_name(name)?);
    match std::fs::remove_file(path) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_walk_up_stops_at_home() {
        let root = std::env::temp_dir().join(format!(
            "tablecli-project-home-{}-{}",
            std::process::id(),
            tablecli_store::new_profile_id()
        ));
        let home = root.join("home");
        let nested = home.join("code").join("app");
        std::fs::create_dir_all(&nested).expect("dirs");
        // Above home, and in home itself: not projects.
        std::fs::create_dir_all(root.join(DIR)).expect("above");
        std::fs::create_dir_all(home.join(DIR)).expect("home");
        assert_eq!(find_below(&nested, Some(&home)), None);
        std::fs::create_dir_all(home.join("code").join(DIR)).expect("project");
        assert_eq!(
            find_below(&nested, Some(&home)),
            Some(
                home.join("code")
                    .join(DIR)
                    .canonicalize()
                    .expect("canonical")
            )
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The trust dialog lists every command and environment variable, with
    /// control characters escaped so nothing hides on screen; a project
    /// trusted for one content isn't for another; an untrusted project
    /// stays untrusted when tablecli writes to it.
    #[test]
    fn trust_is_per_content_and_the_review_shows_everything() {
        let root = std::env::temp_dir().join(format!(
            "tablecli-project-trust-{}-{}",
            std::process::id(),
            tablecli_store::new_profile_id()
        ));
        let dir = root.join(DIR);
        std::fs::create_dir_all(&dir).expect("dir");
        let text = "version = 1\n[[connection]]\nid = \"a\"\nname = \"one\"\nadapter = \"postgres\"\n\
                    password_command = \"pass show db\\rinnocent\"\n[connection.options]\n\
                    host = \"${env:DB_HOST}\"\nuser = \"${USER}\"\nbefore_connect = \"kubectl port-forward {port}\"\n\
                    ssh = \"bastion\"\n";
        std::fs::write(dir.join("connections.toml"), text).expect("toml");
        let state = tablecli_store::StateDb::in_memory().expect("db");
        let mut p = open(dir.clone(), Some(&state)).expect("open");
        assert!(!p.trusted && p.blocks("a") && !p.blocks("other"));
        let review = p.review();
        for want in [
            "one, password command: pass show db\\rinnocent",
            "one, before connecting: kubectl port-forward {port}",
            "one, ssh to: bastion",
            "DB_HOST, USER",
        ] {
            assert!(review.contains(want), "{want} in:\n{review}");
        }
        assert!(!review.contains('\r'));
        p.trust(Some(&state)).expect("trust");
        assert!(!p.blocks("a"));
        assert!(open(dir.clone(), Some(&state)).expect("reopen").trusted);
        std::fs::write(dir.join("connections.toml"), format!("{text}\n")).expect("change");
        let mut changed = open(dir.clone(), Some(&state)).expect("reopen");
        assert!(!changed.trusted, "changed since trusted");
        changed.wrote(Some(&state)).expect("written");
        assert!(!changed.trusted, "tablecli writing doesn't vouch for it");
        // No connections: nothing to trust.
        std::fs::write(dir.join("connections.toml"), "version = 1\n").expect("empty");
        assert!(open(dir.clone(), None).expect("open").trusted);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn finds_the_folder_and_keeps_queries_as_files() {
        let root = std::env::temp_dir().join(format!(
            "tablecli-project-{}-{}",
            std::process::id(),
            tablecli_store::new_profile_id()
        ));
        let nested = root.join("src").join("deep");
        std::fs::create_dir_all(&nested).expect("dirs");
        assert_eq!(find(&nested), None);
        let dir = root.join(DIR);
        std::fs::create_dir_all(&dir).expect("project");
        assert_eq!(find(&nested), Some(dir.canonicalize().expect("canonical")));

        let path = save_query(&dir, "monthly/report", "select 1\n\n").expect("save");
        assert!(path.ends_with("queries/monthly-report.sql"));
        save_query(&dir, "a ping", "select 'pong'").expect("save");
        let names: Vec<String> = queries(&dir, "").into_iter().map(|q| q.name).collect();
        assert_eq!(names, ["a ping", "monthly-report"]);
        assert_eq!(queries(&dir, "pong").len(), 1);
        assert!(delete_query(&dir, "a ping").expect("delete"));
        assert!(!delete_query(&dir, "a ping").expect("gone"));
        assert!(save_query(&dir, "..", "x").is_err());

        std::fs::write(
            dir.join("connections.toml"),
            "version = 1\n[[connection]]\nid = \"p1\"\nname = \"team db\"\nadapter = \"sqlite\"\n[connection.options]\npath = \"team.db\"\n",
        )
        .expect("toml");
        let project = open(dir, None).expect("open");
        assert_eq!(project.profiles.list()[0].name, "team db");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A fresh temporary folder (not created), unique to this test run.
    #[cfg(unix)]
    fn temp_root(what: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "tablecli-project-{what}-{}-{}",
            std::process::id(),
            tablecli_store::new_profile_id()
        ))
    }

    /// A repository can ship `queries/name.sql` as a link to a file outside
    /// it: saving over that query replaces the link, and the file it
    /// pointed to is left as it was. Deleting removes the link only.
    #[cfg(unix)]
    #[test]
    fn saving_over_a_linked_query_replaces_the_link() {
        use std::os::unix::fs::symlink;
        let root = temp_root("link-file");
        let dir = root.join("repo").join(DIR);
        let outside = root.join("outside");
        std::fs::create_dir_all(dir.join("queries")).expect("dirs");
        std::fs::create_dir_all(&outside).expect("outside");
        let target = outside.join("victim.txt");
        std::fs::write(&target, "precious\n").expect("target");
        let link = dir.join("queries").join("report.sql");
        symlink(&target, &link).expect("link");
        // Reading through the link still shows its file.
        assert_eq!(queries(&dir, "")[0].sql, "precious");

        save_query(&dir, "report", "select 1").expect("save");
        assert_eq!(
            std::fs::read_to_string(&target).expect("target"),
            "precious\n",
            "the link's target is unchanged"
        );
        let meta = std::fs::symlink_metadata(&link).expect("meta");
        assert!(meta.file_type().is_file(), "the link was replaced");
        assert_eq!(std::fs::read_to_string(&link).expect("saved"), "select 1\n");

        // Delete removes a link, not what it points to.
        let other = dir.join("queries").join("other.sql");
        symlink(&target, &other).expect("link");
        assert!(delete_query(&dir, "other").expect("delete"));
        assert!(std::fs::symlink_metadata(&other).is_err(), "link gone");
        assert_eq!(
            std::fs::read_to_string(&target).expect("kept"),
            "precious\n"
        );

        // A dangling link and a link to a directory are replaced too.
        symlink(
            outside.join("missing.sql"),
            dir.join("queries").join("gone.sql"),
        )
        .expect("link");
        save_query(&dir, "gone", "select 2").expect("save over a dangling link");
        assert!(
            !outside.join("missing.sql").exists(),
            "nothing created there"
        );
        symlink(&outside, dir.join("queries").join("folder.sql")).expect("link");
        save_query(&dir, "folder", "select 3").expect("save over a link to a folder");
        assert_eq!(
            std::fs::read_dir(&outside).expect("outside").count(),
            1,
            "nothing written into the linked folder"
        );
        // An ordinary file is replaced as before; a folder of that name
        // makes the save fail and stays.
        save_query(&dir, "report", "select 4").expect("save over a file");
        assert_eq!(std::fs::read_to_string(&link).expect("saved"), "select 4\n");
        std::fs::create_dir(dir.join("queries").join("odd.sql")).expect("folder");
        assert!(save_query(&dir, "odd", "select 5").is_err());
        assert!(dir.join("queries").join("odd.sql").is_dir());
        // No temporary file is left behind.
        let left: Vec<String> = std::fs::read_dir(dir.join("queries"))
            .expect("queries")
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| !n.ends_with(".sql"))
            .collect();
        assert!(left.is_empty(), "{left:?}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A `queries` folder that is a link out of the project is refused,
    /// saying why; one that stays inside the project is fine.
    #[cfg(unix)]
    #[test]
    fn a_queries_folder_leading_outside_the_project_is_refused() {
        use std::os::unix::fs::symlink;
        let root = temp_root("link-dir");
        let dir = root.join("repo").join(DIR);
        let outside = root.join("outside");
        std::fs::create_dir_all(&dir).expect("dirs");
        std::fs::create_dir_all(&outside).expect("outside");
        std::fs::write(outside.join("report.sql"), "precious\n").expect("target");
        symlink(&outside, dir.join("queries")).expect("link");

        let err = save_query(&dir, "report", "select 1").expect_err("refused");
        assert!(err.contains("outside the project"), "{err}");
        assert_eq!(
            std::fs::read_to_string(outside.join("report.sql")).expect("target"),
            "precious\n"
        );
        assert!(save_query(&dir, "new", "select 1").is_err());
        assert!(!outside.join("new.sql").exists());

        // A dangling `queries` link isn't followed (no folder created there).
        std::fs::remove_file(dir.join("queries")).expect("unlink");
        symlink(root.join("nowhere"), dir.join("queries")).expect("link");
        assert!(save_query(&dir, "new", "select 1").is_err());
        assert!(!root.join("nowhere").exists());

        // A link to a folder inside the project is fine.
        std::fs::remove_file(dir.join("queries")).expect("unlink");
        std::fs::create_dir_all(dir.join("shared")).expect("inside");
        symlink(dir.join("shared"), dir.join("queries")).expect("link");
        save_query(&dir, "ok", "select 1").expect("inside the project");
        assert!(dir.join("shared").join("ok.sql").is_file());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// `.tablecli` itself a link: the project is the folder it leads to
    /// (that is what is opened, trusted and listed), and saving writes
    /// into that folder's own `queries`.
    #[cfg(unix)]
    #[test]
    fn a_linked_project_folder_saves_into_its_own_queries() {
        use std::os::unix::fs::symlink;
        let root = temp_root("link-project");
        let repo = root.join("repo");
        let real = root.join("shared").join(DIR);
        std::fs::create_dir_all(&repo).expect("repo");
        std::fs::create_dir_all(&real).expect("real");
        symlink(&real, repo.join(DIR)).expect("link");
        let project = open(repo.join(DIR), None).expect("open");
        assert_eq!(project.dir, real.canonicalize().expect("canonical"));
        let path = save_query(&project.dir, "q", "select 1").expect("save");
        assert_eq!(path, project.dir.join("queries").join("q.sql"));
        assert!(real.join("queries").join("q.sql").is_file());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// In the app: project connections are listed under "this project" and
    /// can't be edited there; `:save` writes a file; `L` lists files too.
    #[test]
    fn project_connections_and_queries_in_the_app() {
        let root = std::env::temp_dir().join(format!(
            "tablecli-project-app-{}-{}",
            std::process::id(),
            tablecli_store::new_profile_id()
        ));
        let dir = root.join(DIR);
        std::fs::create_dir_all(&dir).expect("dir");
        std::fs::write(
            dir.join("connections.toml"),
            "version = 1\n[[connection]]\nid = \"proj1\"\nname = \"team db\"\nadapter = \"sqlite\"\n[connection.options]\npath = \"team.db\"\n",
        )
        .expect("toml");
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = crate::app::App::new(
            tx,
            None,
            None,
            std::sync::Arc::new(tablecli_store::MemoryStore::default()),
        );
        app.state = Some(tablecli_store::StateDb::in_memory().expect("db"));
        let mut project = open(dir.clone(), app.state.as_ref()).expect("open");
        assert!(!project.trusted, "new: not trusted");
        project.trust(app.state.as_ref()).expect("trust");
        app.project = Some(project);
        app.init_connections(None);
        let rows = app.connection_rows(None);
        assert_eq!(rows[0].label, "team db");
        assert_eq!(rows[0].folder.as_deref(), Some("this project"));
        let id = app
            .sessions
            .iter()
            .position(|s| s.label == "team db")
            .expect("session");
        // Editing it saves back to the project's file.
        app.open_edit_form_for(id);
        let form = app.form.as_mut().expect("a form");
        form.set_name("team db (renamed)");
        app.save_form();
        let text = std::fs::read_to_string(dir.join("connections.toml")).expect("file");
        assert!(text.contains("team db (renamed)"), "{text}");
        assert!(
            !text.contains("this project"),
            "the folder isn't written: {text}"
        );
        // What tablecli writes itself stays trusted.
        assert!(
            open(dir.clone(), app.state.as_ref())
                .expect("reopen")
                .trusted
        );
        app.dismiss_overlays();
        app.tabs[0].editor.set_text("select 42");
        app.run_command(":save answer");
        assert!(dir.join("queries").join("answer.sql").exists());
        app.open_saved();
        let Some(crate::app::Overlay::Saved { items, .. }) = &app.overlay else {
            panic!("saved list");
        };
        assert_eq!(items[0].name, "answer");
        let _ = std::fs::remove_dir_all(&root);
    }
}
