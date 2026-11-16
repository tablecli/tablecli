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

use std::path::{Path, PathBuf};

use tablecli_store::{Profiles, SavedQuery};

/// The folder name.
pub(crate) const DIR: &str = ".tablecli";

/// An open project.
#[derive(Debug)]
pub(crate) struct Project {
    /// The `.tablecli` folder.
    pub(crate) dir: PathBuf,
    pub(crate) profiles: Profiles,
}

/// The nearest `.tablecli` folder from `start` upwards, stopping at the
/// home directory (the user's own config isn't a project).
pub(crate) fn find(start: &Path) -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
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

/// Opens the project at `dir` (its connections file may be missing).
pub(crate) fn open(dir: PathBuf) -> Result<Project, String> {
    let profiles = Profiles::load(&dir).map_err(|e| e.to_string())?;
    Ok(Project { dir, profiles })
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
pub(crate) fn save_query(dir: &Path, name: &str, sql: &str) -> Result<PathBuf, String> {
    let qdir = queries_dir(dir);
    std::fs::create_dir_all(&qdir).map_err(|e| e.to_string())?;
    let path = qdir.join(file_name(name)?);
    std::fs::write(&path, format!("{}\n", sql.trim_end())).map_err(|e| e.to_string())?;
    Ok(path)
}

/// Removes `queries/<name>.sql`; `false` if there is no such file.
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
        assert_eq!(find(&nested).as_deref(), Some(dir.as_path()));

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
        let project = open(dir).expect("open");
        assert_eq!(project.profiles.list()[0].name, "team db");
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
        app.project = Some(open(dir.clone()).expect("open"));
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
