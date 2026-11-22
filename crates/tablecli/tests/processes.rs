//! What a connection's `before_connect` command started ends with
//! tablecli, however tablecli ends: quitting, a signal, a crash. Runs the
//! real binary in a pseudo-terminal from `python3`'s `pty` (skipped without
//! `python3`), as a job of its own the way a shell runs it, so that the
//! end of the terminal's session hangs nothing up: what is left is left
//! by tablecli.

#![cfg(all(unix, feature = "postgres"))]

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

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

/// Runs `argv[3:]` in a pseudo-terminal as a shell runs a job: the
/// session's leader stays, the job has a process group of its own and the
/// terminal. Once the file `argv[2]` has two lines (the command's two
/// processes started), ends the job as `argv[1]` says: `quit` (`Ctrl+Q`),
/// `term` (`SIGTERM` to tablecli alone, as `kill` sends it) or `crash`
/// (nothing: it crashes by itself). Prints the job's exit status, or
/// `started: no` / `ended: no`.
const DRIVER: &str = r#"
import fcntl, os, pty, select, signal, struct, sys, termios, time
action, pids, argv = sys.argv[1], sys.argv[2], sys.argv[3:]
pid, fd = pty.fork()
if pid == 0:
    fcntl.ioctl(0, termios.TIOCSWINSZ, struct.pack("HHHH", 30, 100, 0, 0))
    job = os.fork()
    if job == 0:
        os.setpgid(0, 0)
        os.execv(argv[0], argv)
    try:
        os.setpgid(job, job)
    except OSError:
        pass
    signal.signal(signal.SIGTTOU, signal.SIG_IGN)
    os.tcsetpgrp(0, job)
    os.write(1, b"JOBPID %d\n" % job)
    _, st = os.waitpid(job, 0)
    os.tcsetpgrp(0, os.getpgrp())
    os.write(1, b"\nJOBEXIT %d\n" % os.waitstatus_to_exitcode(st))
    time.sleep(10)
    os._exit(0)
out = b""
def pump(seconds, until=None):
    global out
    end = time.time() + seconds
    while time.time() < end:
        if until is not None and until(out):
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
    return until is not None and until(out)
def started(_):
    try:
        with open(pids) as f:
            return len(f.read().split()) >= 2
    except OSError:
        return False
def ended(o):
    return b"JOBEXIT " in o and o.split(b"JOBEXIT ")[1].count(b"\n") > 0
pump(10, lambda o: b"JOBPID " in o and o.split(b"JOBPID ")[1].count(b"\n") > 0)
job = int(out.split(b"JOBPID ")[1].split()[0])
if not pump(60, started):
    print("started: no")
    os.kill(job, signal.SIGKILL)
elif action == "quit":
    pump(0.5)
    os.write(fd, b"\x11")
elif action == "term":
    os.kill(job, signal.SIGTERM)
if pump(30, ended):
    print(out.split(b"JOBEXIT ")[1].split()[0].decode())
else:
    print("ended: no")
    os.kill(job, signal.SIGKILL)
os.kill(pid, signal.SIGKILL)
os.waitpid(pid, 0)
"#;

/// Whether process `pid` exists.
fn alive(pid: &str) -> bool {
    Command::new("kill")
        .args(["-0", pid])
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Runs the TUI on a saved connection whose `before_connect` is a pipeline
/// of two `sleep`s (each writes its process id first) and whose database
/// never answers, so tablecli waits for it; ends it as `action` says.
/// Returns the exit status, and the processes of the pipeline still
/// running a moment later (killed, so that nothing is left behind).
fn ended_by(action: &str, name: &str, args: &[&str]) -> Option<(String, Vec<String>)> {
    if !has_python() {
        eprintln!("python3 not found: skipping");
        return None;
    }
    let home = temp_dir(name);
    let pids = home.join("pids");
    let sleeper = format!("sh -c 'echo $$ >> {}; exec sleep 300'", pids.display());
    let config = home.join("config");
    std::fs::create_dir_all(&config).expect("config dir");
    // Port 1 on this machine: nothing answers there.
    std::fs::write(
        config.join("connections.toml"),
        format!(
            "version = 1\n[[connection]]\nid = \"b1\"\nname = \"waits\"\nadapter = \"postgres\"\n\
             [connection.options]\nhost = \"127.0.0.1\"\nport = \"1\"\nuser = \"app\"\n\
             before_connect = \"{sleeper} | {sleeper}\"\n"
        ),
    )
    .expect("connections");
    let out = Command::new("python3")
        .args(["-c", DRIVER, action])
        .arg(&pids)
        .arg(env!("CARGO_BIN_EXE_tablecli"))
        .args(["--theme", "dark"])
        .args(args)
        .arg("waits")
        .env("TABLECLI_CONFIG_DIR", &config)
        .env("TABLECLI_STATE_DIR", home.join("state"))
        .env("TERM", "xterm-256color")
        .env_remove("TABLECLI_LOG")
        .env_remove("RUST_LOG")
        .output()
        .expect("python3 runs");
    let status = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    let started: Vec<String> = std::fs::read_to_string(&pids)
        .unwrap_or_default()
        .split_whitespace()
        .map(str::to_owned)
        .collect();
    let deadline = Instant::now() + Duration::from_secs(3);
    while started.iter().any(|p| alive(p)) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    let left: Vec<String> = started.into_iter().filter(|p| alive(p)).collect();
    for pid in &left {
        let _ = Command::new("kill").args(["-KILL", pid]).status();
    }
    let _ = std::fs::remove_dir_all(&home);
    Some((status, left))
}

fn check(found: Option<(String, Vec<String>)>, status: &str) {
    let Some((got, left)) = found else { return };
    assert_eq!(got, status);
    assert!(left.is_empty(), "still running: {left:?}");
}

#[test]
fn quitting_stops_what_before_connect_started() {
    check(ended_by("quit", "processes-quit", &[]), "0");
}

#[test]
fn sigterm_stops_what_before_connect_started() {
    check(ended_by("term", "processes-term", &[]), "143");
}

/// A panic on the UI's thread: the panic hook stops the command, also in a
/// release build, where nothing is dropped after it.
#[test]
fn a_crash_stops_what_before_connect_started() {
    check(
        ended_by("crash", "processes-crash", &["--crash=main:1"]),
        "101",
    );
}

/// `--crash` still parses as before, and a wrong value is refused.
#[test]
fn crash_takes_a_value_only_after_an_equals_sign() {
    let home = temp_dir("processes-crash-flag");
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_tablecli"))
            .args(args)
            .env("TABLECLI_CONFIG_DIR", home.join("config"))
            .env("TABLECLI_STATE_DIR", home.join("state"))
            .stdin(Stdio::null())
            .output()
            .expect("tablecli runs")
    };
    let wrong = run(&["--crash=later"]);
    assert!(!wrong.status.success());
    assert!(String::from_utf8_lossy(&wrong.stderr).contains("--crash takes"));
    // The target after a bare `--crash` stays the target.
    let file = run(&["--crash", "missing.unknown"]);
    assert!(
        String::from_utf8_lossy(&file.stderr).contains("don't know how to open `missing.unknown`"),
        "{}",
        String::from_utf8_lossy(&file.stderr)
    );
    let _ = std::fs::remove_dir_all(&home);
}
