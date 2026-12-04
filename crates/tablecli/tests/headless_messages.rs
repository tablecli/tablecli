//! Headless mode passes the server's messages on to stderr, one per line,
//! severity first; stdout stays the result. The real binary against a
//! real Postgres (`tablecli-testdb`; skipped without one), with its
//! configuration and state in a temporary folder.

#![cfg(feature = "postgres")]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, Instant};

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("tablecli-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    dir
}

fn tablecli(home: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_tablecli"))
        .args(args)
        .env("TABLECLI_CONFIG_DIR", home.join("config"))
        .env("TABLECLI_STATE_DIR", home.join("state"))
        .env_remove("TABLECLI_LOG")
        .env_remove("RUST_LOG")
        .output()
        .expect("tablecli runs")
}

#[tokio::test(flavor = "multi_thread")]
async fn messages_go_to_stderr_and_the_rows_to_stdout() {
    let Some(pg) = tablecli_testdb::postgres().await else {
        return;
    };
    let home = temp_dir("headless-messages");
    // The server may still be starting.
    let deadline = Instant::now() + tablecli_testdb::SERVER_WAIT;
    while !tablecli(&home, &[&pg.url, "-e", "select 1"])
        .status
        .success()
    {
        assert!(
            Instant::now() < deadline,
            "the server did not answer in {} s",
            tablecli_testdb::SERVER_WAIT.as_secs()
        );
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    let sql = "DO $$ BEGIN RAISE NOTICE 'first %', 1; RAISE WARNING 'then'; END $$; \
               SELECT 42 AS answer; \
               DO $$ BEGIN FOR i IN 1..1001 LOOP RAISE NOTICE 'n %', i; END LOOP; END $$";
    let out = tablecli(&home, &[&pg.url, "--format", "csv", "-e", sql]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stderr}");
    assert_eq!(stdout.trim(), "answer\n42", "the result only: {stdout}");
    let lines: Vec<&str> = stderr.lines().collect();
    assert_eq!(
        &lines[..2],
        ["NOTICE: first 1", "WARNING: then"],
        "{stderr}"
    );
    assert_eq!(
        lines.iter().filter(|l| l.starts_with("NOTICE: n ")).count(),
        1000
    );
    assert!(
        stderr.contains("tablecli: 1 more message not kept ("),
        "{stderr}"
    );
    let _ = std::fs::remove_dir_all(&home);
}
