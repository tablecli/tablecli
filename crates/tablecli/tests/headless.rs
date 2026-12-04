//! Headless mode (`-e`, `-f`) as a user runs it: the real binary, with its
//! configuration and state in a temporary folder.

#![cfg(feature = "sqlite")]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("tablecli-headless-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    dir
}

/// `tablecli args…` run in `cwd`, with config and state under `home`.
fn tablecli(home: &Path, cwd: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_tablecli"))
        .args(args)
        .current_dir(cwd)
        .env("TABLECLI_CONFIG_DIR", home.join("config"))
        .env("TABLECLI_STATE_DIR", home.join("state"))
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

/// A SQLite file with a table `t` holding one row, `(value)`, made through
/// a saved connection that may create it.
fn sqlite_file(path: &Path, value: i64) {
    let home = path.with_extension("home");
    std::fs::create_dir_all(home.join("config")).expect("config dir");
    std::fs::write(
        home.join("config").join("connections.toml"),
        format!(
            "version = 1\n[[connection]]\nid = \"mk\"\nname = \"mk\"\nadapter = \"sqlite\"\n\
             [connection.options]\npath = {}\ncreate = \"true\"\n",
            toml_str(path)
        ),
    )
    .expect("connections.toml");
    let cwd = path.parent().expect("a folder");
    let out = tablecli(
        &home,
        cwd,
        &[
            "mk",
            "-e",
            &format!("create table t(a integer); insert into t values ({value})"),
        ],
    );
    assert!(out.status.success(), "{}", stderr(&out));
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

/// A saved connection whose Read only box is ticked is read-only with -e
/// too: tablecli refuses the write, not the database (a temporary table
/// would be allowed by a read-only SQLite file).
#[test]
fn a_saved_read_only_connection_refuses_writes() {
    let root = temp_dir("saved-ro");
    let home = root.join("home");
    std::fs::create_dir_all(home.join("config")).expect("config dir");
    let db = root.join("s.db");
    sqlite_file(&db, 1);
    std::fs::write(
        home.join("config").join("connections.toml"),
        format!(
            "version = 1\n[[connection]]\nid = \"c1\"\nname = \"ro\"\nadapter = \"sqlite\"\n\
             [connection.options]\npath = {}\nread_only = \"true\"\n",
            toml_str(&db)
        ),
    )
    .expect("connections.toml");

    let out = tablecli(
        &home,
        &root,
        &[
            "ro",
            "--format",
            "csv",
            "-e",
            "create temp table z(a); insert into z values (1); select * from z",
        ],
    );
    assert_eq!(out.status.code(), Some(1), "{}", stdout(&out));
    assert_eq!(
        stderr(&out),
        "tablecli: not run: read-only connection: CREATE isn't allowed\n"
    );
    assert_eq!(stdout(&out), "");
    // Reads still run.
    let out = tablecli(
        &home,
        &root,
        &["ro", "--format", "csv", "-e", "select a from t"],
    );
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(stdout(&out), "a\n1\n");
    let _ = std::fs::remove_dir_all(&root);
}

/// `--read-only` with a data file: the view tablecli creates to open it
/// isn't the user's statement and isn't checked.
#[cfg(feature = "duckdb-plugin")]
#[test]
fn read_only_opens_a_data_file() {
    let root = temp_dir("ro-csv");
    let home = root.join("home");
    std::fs::write(root.join("s.csv"), "a,b\n1,x\n2,y\n").expect("csv");
    let out = tablecli(
        &home,
        &root,
        &[
            "--read-only",
            "s.csv",
            "--format",
            "csv",
            "-e",
            "select * from s",
        ],
    );
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(stdout(&out), "a,b\n1,x\n2,y\n");
    // The user's own writes are still refused.
    let out = tablecli(
        &home,
        &root,
        &["--read-only", "s.csv", "-e", "create table c as select 1"],
    );
    assert_eq!(out.status.code(), Some(1));
    assert!(
        stderr(&out).contains("CREATE isn't allowed"),
        "{}",
        stderr(&out)
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// A `-f` file that starts with a UTF-8 byte-order mark (as some editors
/// on Windows write it) runs, also under `--read-only`.
#[test]
fn a_byte_order_mark_is_dropped() {
    let root = temp_dir("bom");
    let home = root.join("home");
    let db = root.join("s.db");
    sqlite_file(&db, 1);
    std::fs::write(root.join("q.sql"), "\u{feff}SELECT a FROM t;\n").expect("sql file");
    let db_arg = db.to_str().expect("a UTF-8 path");
    for read_only in [false, true] {
        let mut args = vec![db_arg, "--format", "csv", "-f", "q.sql"];
        if read_only {
            args.insert(0, "--read-only");
        }
        let out = tablecli(&home, &root, &args);
        assert!(out.status.success(), "{args:?}: {}", stderr(&out));
        assert_eq!(stdout(&out), "a\n1\n", "{args:?}");
    }
    let _ = std::fs::remove_dir_all(&root);
}

/// The table format writes no control character from a column name to the
/// terminal (an escape sequence could recolour it, or worse), as it
/// already did for cells.
#[test]
fn control_characters_in_column_names_are_escaped() {
    let root = temp_dir("ctl");
    let home = root.join("home");
    let out = tablecli(
        &home,
        &root,
        &[
            "sqlite::memory:",
            "--format",
            "table",
            "-e",
            "select 'x' || char(27) || '[31mRED' as \"a\u{1b}[31mRED\tb\u{7}\"",
        ],
    );
    assert!(out.status.success(), "{}", stderr(&out));
    let text = stdout(&out);
    assert!(
        !text.chars().any(|c| c.is_control() && c != '\n'),
        "{text:?}"
    );
    assert!(text.starts_with("a\\x1b[31mRED b\\x07"), "{text:?}");
    assert!(text.contains("x\\x1b[31mRED"), "{text:?}");
    let _ = std::fs::remove_dir_all(&root);
}

/// A trusted project's connection with a relative SQLite path opens the
/// project's file with -e, as in the TUI, also from a subfolder that has a
/// file of the same name.
#[test]
fn a_project_path_is_relative_to_the_project() {
    let root = temp_dir("project-path");
    let home = root.join("home");
    let repo = root.join("repo");
    let sub = repo.join("sub");
    std::fs::create_dir_all(&sub).expect("dirs");
    sqlite_file(&repo.join("data.db"), 1);
    // The decoy, where the working directory would find it.
    sqlite_file(&sub.join("data.db"), 2);
    std::fs::create_dir_all(repo.join(".tablecli")).expect("project");
    std::fs::write(
        repo.join(".tablecli").join("connections.toml"),
        "version = 1\n[[connection]]\nid = \"p1\"\nname = \"data\"\nadapter = \"sqlite\"\n\
         [connection.options]\npath = \"data.db\"\n",
    )
    .expect("project file");
    let out = tablecli(
        &home,
        &sub,
        &[
            "--trust-project",
            "data",
            "--format",
            "csv",
            "-e",
            "select a from t",
        ],
    );
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(stdout(&out), "a\n1\n");
    let _ = std::fs::remove_dir_all(&root);
}

/// `tablecli args…` with `input` on its standard input (a pipe), or
/// nothing there at all (`None`: as a launcher without a terminal gives).
fn tablecli_with_stdin(home: &Path, cwd: &Path, args: &[&str], input: Option<&str>) -> Output {
    use std::io::Write;
    use std::process::Stdio;
    let mut child = Command::new(env!("CARGO_BIN_EXE_tablecli"))
        .args(args)
        .current_dir(cwd)
        .env("TABLECLI_CONFIG_DIR", home.join("config"))
        .env("TABLECLI_STATE_DIR", home.join("state"))
        .env_remove("TABLECLI_LOG")
        .env_remove("RUST_LOG")
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("tablecli runs");
    if let Some(text) = input {
        // Dropped at the end of the statement: the pipe is closed.
        child
            .stdin
            .take()
            .expect("a pipe")
            .write_all(text.as_bytes())
            .expect("stdin is read");
    }
    child.wait_with_output().expect("tablecli ends")
}

/// SQL piped in runs, as it does in other database consoles: without
/// `-e` or `-f`, with `-f -`, and with `--format`. Before, the interface
/// started on a pipe it could read no key from and sat on an empty screen.
#[test]
fn sql_piped_in_runs() {
    let root = temp_dir("piped");
    let home = root.join("home");
    let db = root.join("s.db");
    sqlite_file(&db, 7);
    let db_arg = db.to_str().expect("a UTF-8 path");
    for args in [
        vec![db_arg],
        vec![db_arg, "-f", "-"],
        vec![db_arg, "-e", "-"],
    ] {
        let out = tablecli_with_stdin(&home, &root, &args, Some("select a from t;\n"));
        assert!(out.status.success(), "{args:?}: {}", stderr(&out));
        assert_eq!(stdout(&out), "a\n7\n", "{args:?}");
    }
    // Several statements, and a format, as with a file.
    let out = tablecli_with_stdin(
        &home,
        &root,
        &[db_arg, "--format", "jsonl"],
        Some("select a from t; select a + 1 as b from t"),
    );
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(stdout(&out), "{\"a\":7}\n{\"b\":8}\n");
    // A statement that fails is a failure, said on standard error.
    let out = tablecli_with_stdin(&home, &root, &[db_arg], Some("select * from nope"));
    assert!(!out.status.success());
    assert!(stderr(&out).contains("nope"), "{}", stderr(&out));
    // Read-only holds for what is piped in.
    let out = tablecli_with_stdin(
        &home,
        &root,
        &["--read-only", db_arg],
        Some("delete from t"),
    );
    assert!(!out.status.success());
    assert!(stderr(&out).contains("read-only"), "{}", stderr(&out));
    let out = tablecli_with_stdin(&home, &root, &[db_arg], Some("select a from t"));
    assert_eq!(stdout(&out), "a\n7\n", "the row is still there");
    let _ = std::fs::remove_dir_all(&root);
}

/// Without a terminal on standard input there is no interface to start:
/// tablecli says what it needs and ends, where it used to hang.
#[test]
fn without_a_terminal_tablecli_says_so_and_ends() {
    let root = temp_dir("no-terminal");
    let home = root.join("home");
    let db = root.join("s.db");
    sqlite_file(&db, 1);
    let db_arg = db.to_str().expect("a UTF-8 path");
    // SQL, and nowhere to run it.
    let out = tablecli_with_stdin(&home, &root, &[], Some("select 0"));
    assert!(!out.status.success());
    assert!(stderr(&out).contains("needs a target"), "{}", stderr(&out));
    assert_eq!(stdout(&out), "");
    // Nothing on standard input, in a script: nothing to run, and nothing
    // said (an empty pipe is not an error).
    for input in [None, Some(""), Some("  \n")] {
        let out = tablecli_with_stdin(&home, &root, &[db_arg], input);
        assert!(out.status.success(), "{input:?}: {}", stderr(&out));
        assert_eq!(stdout(&out), "", "{input:?}");
        assert_eq!(stderr(&out), "", "{input:?}");
    }
    // The password and the SQL can't both come from standard input.
    let out = tablecli_with_stdin(
        &home,
        &root,
        &[db_arg, "--password-stdin", "-f", "-"],
        Some("secret\nselect 1"),
    );
    assert!(!out.status.success());
    assert!(stderr(&out).contains("both read stdin"), "{}", stderr(&out));
    let _ = std::fs::remove_dir_all(&root);
}
