//! `--diff` as a user runs it: the real binary, with its configuration and
//! state in a temporary folder, on SQLite (and DuckDB) files it makes there.

#![cfg(feature = "sqlite")]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("tablecli-diff-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("config")).expect("temp dir");
    dir
}

/// `tablecli args…` run in `dir`, with config and state under it.
fn tablecli(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_tablecli"))
        .args(args)
        .current_dir(dir)
        .env("TABLECLI_CONFIG_DIR", dir.join("config"))
        .env("TABLECLI_STATE_DIR", dir.join("state"))
        .env_remove("TABLECLI_LOG")
        .env_remove("RUST_LOG")
        .output()
        .expect("tablecli runs")
}

fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

/// A string for TOML: the path with backslashes and quotes escaped.
fn toml_str(path: &Path) -> String {
    format!(
        "\"{}\"",
        path.display()
            .to_string()
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
    )
}

/// Saved connections `name` → SQLite file `dir/<name>.db`, each allowed to
/// create its file.
fn save_connections(dir: &Path, names: &[&str]) {
    let mut toml = String::from("version = 1\n");
    for name in names {
        toml.push_str(&format!(
            "[[connection]]\nid = \"{name}\"\nname = \"{name}\"\nadapter = \"sqlite\"\n\
             [connection.options]\npath = {}\ncreate = \"true\"\n",
            toml_str(&dir.join(format!("{name}.db")))
        ));
    }
    std::fs::write(dir.join("config").join("connections.toml"), toml).expect("connections.toml");
}

/// Runs `sql` on the saved connection `name` (creating its file).
fn make(dir: &Path, name: &str, sql: &str) {
    let out = tablecli(dir, &[name, "-e", sql]);
    assert!(out.status.success(), "{}", stderr(&out));
}

/// Two files that differ: the script on stdout, what differs on stderr,
/// and the exit status that says so (3). The same schema twice: a script
/// that says there is nothing to do, and 0. Read-only is accepted.
#[test]
fn two_sqlite_files_compared_headless() {
    let dir = temp_dir("files");
    save_connections(&dir, &["old", "new"]);
    make(
        &dir,
        "old",
        "create table users(id integer primary key, email text not null); \
         create table gone(id integer)",
    );
    make(
        &dir,
        "new",
        "create table users(id integer primary key, email text not null, name text); \
         create table audit(at text)",
    );
    let old = dir.join("old.db").display().to_string();

    let out = tablecli(&dir, &[&old, "--diff", "main", "new:main"]);
    assert_eq!(out.status.code(), Some(3), "{}", stderr(&out));
    let script = stdout(&out);
    for want in [
        "-- Turns \"main\" into \"main\" (SQLite)",
        "CREATE TABLE \"main\".\"audit\"",
        "ALTER TABLE \"main\".\"users\" ADD COLUMN \"name\" TEXT;",
        "-- DROP TABLE \"main\".\"gone\";",
    ] {
        assert!(script.contains(want), "{want:?} not in:\n{script}");
    }
    let err = stderr(&out);
    for want in [
        "main → new:main: 1 added, 1 removed, 1 changed, 0 alike",
        "  + audit",
        "  - gone",
        "  ~ users  +1",
        "Nothing has run",
    ] {
        assert!(err.contains(want), "{want:?} not in:\n{err}");
    }

    // One side: the left is the target's only schema. Read-only works.
    let out = tablecli(&dir, &[&old, "--read-only", "--diff", "new:main"]);
    assert_eq!(out.status.code(), Some(3), "{}", stderr(&out));
    assert!(stderr(&out).contains("main → new:main"), "{}", stderr(&out));

    // Alike.
    let out = tablecli(&dir, &[&old, "--read-only", "--diff", "main", "old:main"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert!(
        stdout(&out).contains("-- The two sides are alike: nothing to do."),
        "{}",
        stdout(&out)
    );
    assert!(
        stdout(&out).lines().all(|l| l.starts_with("--")),
        "only comments: {}",
        stdout(&out)
    );
    assert!(
        stderr(&out).contains("main and old:main are alike: 2 tables, no differences"),
        "{}",
        stderr(&out)
    );

    // Errors: 1, with a message, nothing on stdout.
    for (args, says) in [
        (
            vec!["--diff", "nowhere"],
            "No schema named nowhere; there are: main",
        ),
        (
            vec!["--diff", "nobody:main"],
            "no saved connection named nobody",
        ),
        (vec!["--diff", "a:b:c"], "One colon"),
    ] {
        let mut all = vec![old.as_str()];
        all.extend(args);
        let out = tablecli(&dir, &all);
        assert_eq!(out.status.code(), Some(1), "{all:?}: {}", stderr(&out));
        assert!(stderr(&out).contains(says), "{all:?}: {}", stderr(&out));
        assert!(stdout(&out).is_empty(), "{all:?}: {}", stdout(&out));
    }
    // A diff needs a target, and isn't -e.
    let out = tablecli(&dir, &["--diff", "main"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(
        stderr(&out).contains("--diff needs a target"),
        "{}",
        stderr(&out)
    );
    let out = tablecli(&dir, &[&old, "--diff", "main", "-e", "select 1"]);
    assert_eq!(out.status.code(), Some(2), "clap refuses both");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A folder of SQL files as a side: applied in name order to a database in
/// memory, compared, thrown away; the user's file is left byte for byte as
/// it was, and the folder too.
#[test]
fn a_folder_of_sql_files_against_a_sqlite_file() {
    let dir = temp_dir("folder");
    save_connections(&dir, &["app"]);
    make(
        &dir,
        "app",
        "create table users(id integer primary key, email text not null)",
    );
    let schema = dir.join("schema");
    std::fs::create_dir_all(&schema).expect("dir");
    std::fs::write(
        schema.join("01_users.sql"),
        "create table users(id integer primary key, email text not null);",
    )
    .expect("write");
    std::fs::write(
        schema.join("02_name.sql"),
        "alter table users add column name text;\ncreate table audit(at text);",
    )
    .expect("write");
    let app = dir.join("app.db");
    let before = std::fs::read(&app).expect("read");
    let app_path = app.display().to_string();

    let out = tablecli(&dir, &[&app_path, "--read-only", "--diff", "./schema/"]);
    assert_eq!(out.status.code(), Some(3), "{}", stderr(&out));
    let script = stdout(&out);
    for want in [
        "ALTER TABLE \"main\".\"users\" ADD COLUMN \"name\" TEXT;",
        "CREATE TABLE \"main\".\"audit\"",
    ] {
        assert!(script.contains(want), "{want:?} not in:\n{script}");
    }
    assert!(
        stderr(&out).contains("main → ./schema/: 1 added, 0 removed, 1 changed"),
        "{}",
        stderr(&out)
    );
    // One file alone: alike.
    let out = tablecli(&dir, &[&app_path, "--diff", "main", "schema/01_users.sql"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    // A statement that fails names its file.
    std::fs::write(schema.join("03_bad.sql"), "select 1;\ncreate tabel x(a);").expect("write");
    let out = tablecli(&dir, &[&app_path, "--diff", "./schema"]);
    assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
    assert!(
        stderr(&out).contains("03_bad.sql: statement 2 (line 2): "),
        "{}",
        stderr(&out)
    );
    assert_eq!(
        std::fs::read(&app).expect("read"),
        before,
        "the file is unchanged"
    );
    let names: Vec<_> = std::fs::read_dir(&schema)
        .expect("dir")
        .map(|e| e.expect("entry").file_name())
        .collect();
    assert_eq!(names.len(), 3, "nothing written in the folder: {names:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A DuckDB file's script names no database (DuckDB names the file's after
/// the file), so it runs on a copy of the file under another name: the
/// headless use, `tablecli app.duckdb --diff ./schema/` in CI and the
/// script run on another copy.
#[cfg(any(feature = "duckdb", feature = "duckdb-plugin"))]
#[test]
fn a_duckdb_files_script_runs_on_a_copy_of_another_name() {
    let dir = temp_dir("duckdb");
    let schema = dir.join("schema");
    std::fs::create_dir_all(&schema).expect("dir");
    std::fs::write(
        schema.join("01.sql"),
        "create table users(id integer primary key, email varchar, name varchar);\n\
         create table audit(id integer primary key, user_id integer references users(id));",
    )
    .expect("write");
    let app = dir.join("app.duckdb").display().to_string();
    // A checkpoint, so the file holds it all and a copy of it is whole.
    let out = tablecli(
        &dir,
        &[
            &app,
            "-e",
            "create table users(id integer primary key, email varchar); checkpoint",
        ],
    );
    assert!(out.status.success(), "{}", stderr(&out));
    let out = tablecli(&dir, &[&app, "--read-only", "--diff", "./schema/"]);
    assert_eq!(out.status.code(), Some(3), "{}", stderr(&out));
    let script = stdout(&out);
    for want in [
        "CREATE TABLE \"main\".\"audit\"",
        "REFERENCES \"main\".\"users\" (\"id\")",
        "ALTER TABLE \"main\".\"users\" ADD COLUMN \"name\" VARCHAR;",
    ] {
        assert!(script.contains(want), "{want:?} not in:\n{script}");
    }
    assert!(!script.contains("\"app\""), "the file's name: {script}");
    let copy = dir.join("copy.duckdb");
    std::fs::copy(dir.join("app.duckdb"), &copy).expect("copy");
    let copy = copy.display().to_string();
    let out = tablecli(&dir, &[&copy, &format!("--execute={script}")]);
    assert!(out.status.success(), "{}", stderr(&out));
    let out = tablecli(&dir, &[&copy, "--read-only", "--diff", "./schema/"]);
    assert_eq!(out.status.code(), Some(0), "alike now: {}", stderr(&out));
    let _ = std::fs::remove_dir_all(&dir);
}

/// SQL files against a server are refused before connecting, with a line
/// saying which databases they work with.
#[cfg(feature = "postgres")]
#[test]
fn sql_files_against_a_server_are_refused() {
    let dir = temp_dir("server");
    std::fs::create_dir_all(dir.join("schema")).expect("dir");
    std::fs::write(dir.join("schema").join("a.sql"), "create table t(a int);").expect("write");
    // Nothing listens there: the refusal comes before any connection.
    let out = tablecli(
        &dir,
        &["postgres://nobody@127.0.0.1:1/none", "--diff", "./schema/"],
    );
    assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
    assert_eq!(
        stderr(&out).trim(),
        "tablecli: SQL files as a side are supported for SQLite and DuckDB so far, not Postgres"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
