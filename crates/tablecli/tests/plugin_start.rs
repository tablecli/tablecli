//! A plugin is started to learn which adapters it serves only when its
//! executable is new or has changed: the answer is kept in the state
//! directory between starts. Runs the real binary with a plugin that counts
//! how often it is started (a shell script in front of the Python
//! reference plugin).

#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("tablecli-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    dir
}

fn has_python() -> bool {
    Command::new("python3")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

/// `tablecli --adapters` with plugins from `plugins` and state in `state`.
fn adapters(plugins: &Path, state: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_tablecli"))
        .arg("--adapters")
        .env("TABLECLI_PLUGIN_PATH", plugins)
        .env("TABLECLI_CONFIG_DIR", state.join("config"))
        .env("TABLECLI_STATE_DIR", state)
        .env_remove("TABLECLI_LOG")
        .output()
        .expect("tablecli runs")
}

#[test]
fn a_plugin_is_started_once_until_its_file_changes() {
    if !has_python() {
        eprintln!("python3 not found: skipping");
        return;
    }
    let root = temp_dir("plugin-start");
    let plugins = root.join("plugins");
    let state = root.join("state");
    std::fs::create_dir_all(&plugins).expect("plugins dir");
    let starts = root.join("starts");
    let reference =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/plugins/tablecli-csv");
    let script = plugins.join("tablecli-counted");
    let body = format!(
        "#!/bin/sh\necho started >> '{}'\nexec python3 '{}' \"$@\"\n",
        starts.display(),
        reference.display()
    );
    std::fs::write(&script, &body).expect("script");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    let count = || {
        std::fs::read_to_string(&starts)
            .map(|s| s.lines().count())
            .unwrap_or(0)
    };
    let lists_csv = |o: &Output| {
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        let out = String::from_utf8_lossy(&o.stdout);
        assert!(
            out.lines().any(|l| l.starts_with("csv")),
            "the plugin's adapter is listed: {out}"
        );
    };

    // First start: the plugin is asked.
    lists_csv(&adapters(&plugins, &state));
    assert_eq!(count(), 1);
    // Later starts: its adapter is there, and it wasn't started.
    lists_csv(&adapters(&plugins, &state));
    lists_csv(&adapters(&plugins, &state));
    assert_eq!(count(), 1, "started again though nothing changed");
    // The kept answers are the user's only.
    let kept = state.join("plugins.json");
    let mode = std::fs::metadata(&kept).expect("kept").permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);

    // A changed file is asked again, once.
    std::fs::write(&script, format!("{body}# changed\n")).expect("change");
    lists_csv(&adapters(&plugins, &state));
    assert_eq!(count(), 2, "a changed plugin wasn't asked again");
    lists_csv(&adapters(&plugins, &state));
    assert_eq!(count(), 2);

    // A damaged file of kept answers is ignored and replaced.
    std::fs::write(&kept, "not json").expect("damage");
    lists_csv(&adapters(&plugins, &state));
    assert_eq!(count(), 3);
    lists_csv(&adapters(&plugins, &state));
    assert_eq!(count(), 3);

    // A removed plugin is gone at the next start.
    std::fs::remove_file(&script).expect("remove");
    let o = adapters(&plugins, &state);
    assert!(o.status.success());
    assert!(
        !String::from_utf8_lossy(&o.stdout)
            .lines()
            .any(|l| l.starts_with("csv"))
    );
    let _ = std::fs::remove_dir_all(&root);
}
