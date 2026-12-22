//! `tablecli --connections` as a script runs it: the real binary, with its
//! configuration and state in a temporary folder.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "tablecli-connections-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    dir
}

/// `tablecli args…` with config and state under `home`.
fn tablecli(home: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_tablecli"))
        .args(args)
        .current_dir(home)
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

/// Three connections, as `connections.toml` holds them: a name with a
/// space, quotes and a comma, one without an environment, and options
/// that must never be printed.
const FIXTURE: &str = r#"# tablecli saved connections. Secrets are stored in the OS keychain, not here.

version = 1

[[connection]]
id = "0001"
name = "local pg"
adapter = "postgres"
password_command = "pass show NOT-PRINTED-COMMAND"

[connection.options]
environment = "prod"
host = "not-printed-host.example.invalid"
user = "not-printed-user"

[[connection]]
id = "0002"
name = 'say "hi", ok'
adapter = "sqlite"

[connection.options]
path = "/not-printed-path/app.db"

[[connection]]
id = "0003"
name = "reports"
adapter = "mysql"

[connection.options]
environment = "dev"
"#;

/// A home whose config holds `toml` as `connections.toml`.
fn home_with(name: &str, toml: &str) -> PathBuf {
    let home = temp_dir(name);
    std::fs::create_dir_all(home.join("config")).expect("config dir");
    std::fs::write(home.join("config").join("connections.toml"), toml).expect("fixture");
    home
}

/// Runs `--connections` with `extra` and returns stdout, checking it
/// succeeded, wrote nothing to stderr and printed no other option.
fn list(home: &Path, extra: &[&str]) -> String {
    let mut args = vec!["--connections"];
    args.extend_from_slice(extra);
    let out = tablecli(home, &args);
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(stderr(&out), "");
    let text = stdout(&out);
    for secret in ["NOT-PRINTED", "not-printed", "pass show", "0001"] {
        assert!(!text.contains(secret), "{secret} in {text}");
    }
    text
}

#[test]
fn table_by_default() {
    let home = home_with("table", FIXTURE);
    let expected = "local pg      postgres  prod\n\
                    say \"hi\", ok  sqlite\n\
                    reports       mysql     dev\n";
    assert_eq!(list(&home, &[]), expected);
    assert_eq!(list(&home, &["--format", "table"]), expected);
    // Nothing created: no state, no log.
    assert!(!home.join("state").exists());
}

#[test]
fn csv_and_tsv_have_a_header() {
    let home = home_with("csv", FIXTURE);
    assert_eq!(
        list(&home, &["--format", "csv"]),
        "name,adapter,environment\n\
         local pg,postgres,prod\n\
         \"say \"\"hi\"\", ok\",sqlite,\n\
         reports,mysql,dev\n"
    );
    assert_eq!(
        list(&home, &["--format", "tsv"]),
        "name\tadapter\tenvironment\n\
         local pg\tpostgres\tprod\n\
         say \"hi\", ok\tsqlite\t\n\
         reports\tmysql\tdev\n"
    );
}

#[test]
fn json_and_json_lines() {
    let home = home_with("json", FIXTURE);
    let expected = serde_json::json!([
        {"name": "local pg", "adapter": "postgres", "environment": "prod"},
        {"name": "say \"hi\", ok", "adapter": "sqlite", "environment": null},
        {"name": "reports", "adapter": "mysql", "environment": "dev"},
    ]);
    let json: serde_json::Value =
        serde_json::from_str(&list(&home, &["--format", "json"])).expect("valid JSON");
    assert_eq!(json, expected);
    let lines: Vec<serde_json::Value> = list(&home, &["--format", "jsonl"])
        .lines()
        .map(|l| serde_json::from_str(l).expect("one JSON object per line"))
        .collect();
    assert_eq!(serde_json::Value::Array(lines), expected);
}

#[test]
fn no_saved_connections() {
    // No connections.toml at all, and not even a config folder.
    let home = temp_dir("empty");
    assert_eq!(list(&home, &[]), "");
    assert_eq!(list(&home, &["--format", "jsonl"]), "");
    assert_eq!(list(&home, &["--format", "json"]).trim(), "[]");
    assert_eq!(
        list(&home, &["--format", "csv"]),
        "name,adapter,environment\n"
    );
    assert_eq!(
        list(&home, &["--format", "tsv"]),
        "name\tadapter\tenvironment\n"
    );
    assert!(!home.join("config").exists());
    assert!(!home.join("state").exists());
}

#[test]
fn a_file_that_does_not_parse_is_an_error() {
    let home = home_with("broken", "version = 1\n[[connection]\nname = \"x\"\n");
    let out = tablecli(&home, &["--connections", "--format", "json"]);
    assert!(!out.status.success());
    assert_eq!(stdout(&out), "");
    assert!(
        stderr(&out).contains("connections.toml"),
        "{}",
        stderr(&out)
    );
}

#[test]
fn conflicts_with_opening_something() {
    let home = home_with("conflicts", FIXTURE);
    for args in [
        &["--connections", "local pg"][..],
        &["--connections", "-e", "select 1"],
        &["--connections", "-f", "run.sql"],
        &["--connections", "--demo"],
    ] {
        let out = tablecli(&home, args);
        assert!(!out.status.success(), "{args:?}");
        assert_eq!(stdout(&out), "", "{args:?}");
        assert!(
            stderr(&out).contains("cannot be used with"),
            "{args:?}: {}",
            stderr(&out)
        );
    }
}
