//! Project trust from the command line (ADR 0017): a project's
//! `.tablecli/connections.toml` runs nothing until the user trusts it, and
//! again after it changes. Runs the real binary, with its configuration and
//! state in a temporary folder.

#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("tablecli-{name}-{}", std::process::id()));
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

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

#[test]
fn an_untrusted_project_runs_nothing_until_trusted() {
    let root = temp_dir("trust");
    let home = root.join("home");
    let repo = root.join("repo");
    let cwd = repo.join("src").join("deep");
    std::fs::create_dir_all(&cwd).expect("dirs");
    std::fs::create_dir_all(repo.join(".tablecli")).expect("project");
    let marker = root.join("ran");
    let file = repo.join(".tablecli").join("connections.toml");
    // Two directories above the working directory, a SQLite connection with
    // a password command: the command must not run before trust.
    let text = format!(
        "version = 1\n[[connection]]\nid = \"p1\"\nname = \"prod\"\nadapter = \"sqlite\"\n\
         password_command = \"touch '{}'; echo pw\"\n[connection.options]\npath = \":memory:\"\n",
        marker.display()
    );
    std::fs::write(&file, &text).expect("project file");

    let out = tablecli(&home, &cwd, &["prod", "-e", "select 1"]);
    assert!(!out.status.success());
    let err = stderr(&out);
    assert!(
        err.contains("isn't trusted") && err.contains("--trust-project"),
        "{err}"
    );
    assert!(
        err.contains(
            &repo
                .canonicalize()
                .expect("canonical")
                .display()
                .to_string()
        )
    );
    assert!(!marker.exists(), "the password command ran");
    // Nor in the TUI: `tablecli prod` stops before it starts.
    let out = tablecli(&home, &cwd, &["prod"]);
    assert!(!out.status.success() && stderr(&out).contains("isn't trusted"));
    assert!(!marker.exists());

    // Trusted explicitly: it runs.
    let out = tablecli(&home, &cwd, &["--trust-project", "prod", "-e", "select 1"]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(marker.exists(), "trusted: the password command runs");
    std::fs::remove_file(&marker).expect("reset");
    // And stays trusted.
    let out = tablecli(&home, &cwd, &["prod", "-e", "select 1"]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(marker.exists());
    std::fs::remove_file(&marker).expect("reset");

    // A changed file asks again.
    std::fs::write(&file, format!("{text}# changed\n")).expect("change");
    let out = tablecli(&home, &cwd, &["prod", "-e", "select 1"]);
    assert!(!out.status.success());
    assert!(stderr(&out).contains("isn't trusted"), "{}", stderr(&out));
    assert!(!marker.exists(), "the changed file's command ran");

    // The user's own connection of the same name doesn't step in for the
    // untrusted one: the name would mean another database than it did a
    // moment ago, when the project was trusted.
    let own = root.join("own.db");
    std::fs::create_dir_all(home.join("config")).expect("config dir");
    std::fs::write(
        home.join("config").join("connections.toml"),
        format!(
            "version = 1\n[[connection]]\nid = \"u1\"\nname = \"prod\"\nadapter = \"sqlite\"\n\
             [connection.options]\npath = \"{}\"\ncreate = \"true\"\n",
            own.display()
        ),
    )
    .expect("own connections");
    let out = tablecli(&home, &cwd, &["prod", "-e", "select 1"]);
    assert!(!out.status.success(), "the user's own prod was used");
    let err = stderr(&out);
    assert!(
        err.contains("isn't trusted") && err.contains("your own connection"),
        "{err}"
    );
    assert!(!own.exists(), "the user's own database was opened");
    // Outside the project the name is the user's again.
    let out = tablecli(&home, &root, &["prod", "-e", "select 1"]);
    assert!(out.status.success(), "{}", stderr(&out));

    // `--trust-project` with no project is an error.
    let out = tablecli(
        &home,
        &root,
        &["--trust-project", "-e", "select 1", ":memory:"],
    );
    assert!(!out.status.success());
    assert!(
        stderr(&out).contains("no readable .tablecli"),
        "{}",
        stderr(&out)
    );
    let _ = std::fs::remove_dir_all(&root);
}
