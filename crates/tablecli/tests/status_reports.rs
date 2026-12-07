//! Status reports (OSC 7501) as the real binary writes them to its
//! terminal: `idle` at start, `working` for a statement running past two
//! seconds, `idle` again when it is cancelled, and `clear` however tablecli
//! leaves (a signal, a panic); nothing with `status_reports = false`. The
//! TUI runs in a pseudo-terminal from `python3`'s `pty` (skipped without
//! `python3`), with its configuration and state in a temporary folder.

#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::Command;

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

/// Runs `argv[n:]` (after the steps) in a pseudo-terminal, answering the
/// terminal's queries, and follows the steps given before `--`:
/// `wait=TEXT` reads until TEXT is written after what the previous wait
/// found (60 s at most, else it gives up), `write=TEXT` types it, `term`
/// sends `SIGTERM`. Then waits for the
/// process (killing it after 30 s) and prints its exit status on the first
/// line and everything it wrote after.
const PTY_DRIVER: &str = r#"
import os, pty, select, signal, struct, sys, termios, fcntl, time
split = sys.argv.index("--")
steps, argv = sys.argv[1:split], sys.argv[split + 1:]
pid, fd = pty.fork()
if pid == 0:
    fcntl.ioctl(0, termios.TIOCSWINSZ, struct.pack("HHHH", 30, 100, 0, 0))
    os.execv(argv[0], argv)
out = b""
# Where the last wait matched: a wait looks after it.
mark = 0
def pump(seconds, until=None):
    global out, mark
    end = time.time() + seconds
    while time.time() < end:
        if until is not None and until in out[mark:]:
            mark = out.index(until, mark) + len(until)
            return True
        r, _, _ = select.select([fd], [], [], 0.05)
        if not r:
            continue
        try:
            chunk = os.read(fd, 65536)
        except OSError:
            return False
        if not chunk:
            return False
        out += chunk
        if b"\x1b[6n" in chunk:
            os.write(fd, b"\x1b[1;1R")
        if b"\x1b[c" in chunk or b"\x1b[0c" in chunk:
            os.write(fd, b"\x1b[?62c")
    if until is not None and until in out[mark:]:
        mark = out.index(until, mark) + len(until)
        return True
    return False
for step in steps:
    if step.startswith("wait="):
        if not pump(60, step[5:].encode()):
            sys.stdout.buffer.write(b"gave up waiting for %r\n" % step[5:].encode() + out)
            os.kill(pid, signal.SIGKILL)
            sys.exit(0)
    elif step.startswith("write="):
        os.write(fd, step[6:].encode())
        pump(0.2)
    elif step == "term":
        os.kill(pid, signal.SIGTERM)
end = time.time() + 30
while True:
    pump(0.05)
    done, status = os.waitpid(pid, os.WNOHANG)
    if done:
        break
    if time.time() > end:
        os.kill(pid, signal.SIGKILL)
        _, status = os.waitpid(pid, 0)
        break
pump(0.2)
sys.stdout.buffer.write(b"%d\n" % os.waitstatus_to_exitcode(status) + out)
"#;

const IDLE: &str = "\x1b]7501;state=idle:app=tablecli\x1b\\";
const WORKING: &str = "\x1b]7501;state=working:app=tablecli:msg=";
const CLEAR: &str = "\x1b]7501;state=clear:app=tablecli\x1b\\";

/// Runs the TUI on an empty SQLite file under `home`, following `steps`;
/// `None` without `python3`, else the exit status and what it wrote.
fn tui(home: &Path, steps: &[&str], args: &[&str]) -> Option<(String, String)> {
    tui_with_term(home, steps, args, "xterm-256color")
}

/// [`tui`] with `TERM` set to `term`.
fn tui_with_term(
    home: &Path,
    steps: &[&str],
    args: &[&str],
    term: &str,
) -> Option<(String, String)> {
    if !has_python() {
        eprintln!("python3 not found: skipping");
        return None;
    }
    let db = home.join("app.db");
    std::fs::write(&db, b"").expect("database file");
    let out = Command::new("python3")
        .args(["-c", PTY_DRIVER])
        .args(steps)
        .arg("--")
        .arg(env!("CARGO_BIN_EXE_tablecli"))
        .args(["--theme", "dark"])
        .args(args)
        .arg(&db)
        .env("TABLECLI_CONFIG_DIR", home.join("config"))
        .env("TABLECLI_STATE_DIR", home.join("state"))
        .env("TERM", term)
        .env_remove("TABLECLI_LOG")
        .env_remove("RUST_LOG")
        .output()
        .expect("python3 runs");
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let (status, written) = text.split_once('\n').unwrap_or((&text, ""));
    Some((status.to_owned(), written.to_owned()))
}

/// The status reports in `written`, in order, each up to its terminator.
fn reports(written: &str) -> Vec<&str> {
    written
        .match_indices("\x1b]7501;")
        .map(|(i, _)| {
            let rest = &written[i..];
            &rest[..rest.find("\x1b\\").map_or(rest.len(), |e| e + 2)]
        })
        .collect()
}

#[test]
fn a_slow_statement_reports_working_and_a_signal_clears() {
    let home = temp_dir("status-slow");
    // Counts for ever, until cancelled.
    let slow = "with recursive c(x) as (select 1 union all select x + 1 from c) \
                select count(*) from c";
    let steps = [
        "wait=Editor",
        // The mark the status bar shows once connected.
        "wait=\u{25cf}",
        &format!("write={slow}"),
        // F5 runs it; two seconds later it is reported.
        "write=\x1b[15~",
        &format!("wait={WORKING}"),
        // Ctrl+C cancels: a cancelled run is `idle`, not an error.
        "write=\x03",
        &format!("wait={IDLE}"),
        "term",
    ];
    let Some((status, written)) = tui(&home, &steps, &[]) else {
        return;
    };
    assert_eq!(status, "143", "{written:?}");
    let reports = reports(&written);
    assert_eq!(reports.first(), Some(&IDLE), "{reports:?}");
    let working = reports
        .iter()
        .position(|r| r.starts_with(WORKING))
        .expect("working");
    // The message names the tab, not the statement: "Query 1: running".
    assert_eq!(
        reports[working],
        format!("{WORKING}UXVlcnkgMTogcnVubmluZw==\x1b\\")
    );
    assert_eq!(reports.last(), Some(&CLEAR), "{reports:?}");
    assert!(
        reports[working + 1..].contains(&IDLE),
        "idle after the cancel: {reports:?}"
    );
    assert!(
        !reports.iter().any(|r| r.contains("state=error")),
        "{reports:?}"
    );
    // Once, however many ways out there are.
    assert_eq!(written.matches(CLEAR).count(), 1, "{written:?}");
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn a_panic_clears_too() {
    let home = temp_dir("status-panic");
    let Some((status, written)) = tui(&home, &["wait=Editor"], &["--crash=main:1"]) else {
        return;
    };
    assert_ne!(status, "0", "{written:?}");
    let reports = reports(&written);
    assert_eq!(reports, [IDLE, CLEAR], "{written:?}");
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn status_reports_false_writes_none() {
    let home = temp_dir("status-off");
    let config = home.join("config");
    std::fs::create_dir_all(&config).expect("config dir");
    std::fs::write(config.join("settings.toml"), "status_reports = false\n").expect("settings");
    let Some((status, written)) = tui(&home, &["wait=Editor", "term"], &[]) else {
        return;
    };
    assert_eq!(status, "143", "{written:?}");
    assert!(!written.contains("\x1b]7501;"), "{written:?}");
    let _ = std::fs::remove_dir_all(&home);
}

/// A terminal that does not read escape sequences (`TERM=dumb`) is sent
/// none, the setting on.
#[test]
fn a_dumb_terminal_gets_no_reports() {
    let home = temp_dir("status-dumb");
    let Some((status, written)) = tui_with_term(&home, &["wait=Editor", "term"], &[], "dumb")
    else {
        return;
    };
    assert_eq!(status, "143", "{written:?}");
    assert!(!written.contains("\x1b]7501;"), "{written:?}");
    let _ = std::fs::remove_dir_all(&home);
}
