//! `SIGTERM` ends tablecli the way quitting does: the TUI saves its tabs and
//! restores the terminal, headless mode cancels the running statement, SSH
//! tunnels are closed, and the exit status is 128 + 15. Runs the real binary
//! (the TUI in a pseudo-terminal from `python3`'s `pty`; skipped without
//! `python3`), with its configuration and state in a temporary folder.

#![cfg(unix)]

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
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

/// The binary, with config and state under `home`.
fn tablecli(home: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_tablecli"));
    cmd.env("TABLECLI_CONFIG_DIR", home.join("config"))
        .env("TABLECLI_STATE_DIR", home.join("state"))
        .env_remove("TABLECLI_LOG")
        .env_remove("RUST_LOG");
    cmd
}

fn output(cmd: &mut Command) -> Output {
    cmd.output().expect("tablecli runs")
}

fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

fn send(pid: u32, signal: &str) {
    let status = Command::new("kill")
        .args([&format!("-{signal}"), &pid.to_string()])
        .status()
        .expect("kill runs");
    assert!(status.success(), "kill -{signal} {pid}");
}

/// Waits for `child` to exit, at most `limit` (killing it then).
fn wait(child: &mut Child, limit: Duration) -> Option<std::process::ExitStatus> {
    let start = Instant::now();
    while start.elapsed() < limit {
        if let Ok(Some(status)) = child.try_wait() {
            return Some(status);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = child.kill();
    let _ = child.wait();
    None
}

/// Whether process `pid` exists.
fn alive(pid: &str) -> bool {
    Command::new("kill")
        .args(["-0", pid])
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Runs a command in a pseudo-terminal, answering the terminal's queries;
/// types `argv[2]` once the editor is on screen, then `Esc`, and once both
/// are handled (the status bar says `NORMAL`) either sends `SIGTERM`
/// (`argv[1]` is `term`) or closes the terminal (`close`, as closing its
/// window does); `close-at-once` closes it right after typing, while
/// tablecli is still busy with the keys; `editor` opens the external editor
/// (`v`) and then sends `SIGTERM`; `run` waits until the status bar shows a
/// connection, runs what was typed (`F5`), and sends `SIGTERM`. With
/// `PTY_GO` set, the signal waits until the file it names exists; with
/// `PTY_BACK` set as well, it then waits until tablecli has drawn its
/// screen again after the external editor. Waits are for those events, with
/// deadlines that a loaded machine stays well within. Prints the exit
/// status on the first line, then what the command wrote after the signal.
const PTY_DRIVER: &str = r#"
import fcntl, os, pty, select, signal, struct, sys, termios, time
action, typed = sys.argv[1], sys.argv[2].encode()
pid, fd = pty.fork()
if pid == 0:
    fcntl.ioctl(0, termios.TIOCSWINSZ, struct.pack("HHHH", 30, 100, 0, 0))
    os.execv(sys.argv[3], sys.argv[3:])
out = b""
def give_up(why):
    sys.stdout.buffer.write(why + b"\n" + out)
    os.kill(pid, signal.SIGKILL)
    sys.exit(0)
# Reads for `seconds`, or until `until` is written after offset `since`.
def pump(seconds, until=None, since=0):
    global out
    if until is not None and until in out[since:]:
        return True
    end = time.time() + seconds
    while time.time() < end:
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
        if until is not None and until in out[since:]:
            return True
    return None
if pump(60, b"Editor") is not True:
    give_up(b"not drawn")
# The mark the status bar shows before the name of a connection in use.
if action == "run" and pump(60, "\u25cf".encode()) is not True:
    give_up(b"not connected")
pump(1)
typing = len(out)
# In pieces, reading in between: the terminal's input buffer is small, and
# tablecli stops reading keys while its own output is not read.
for i in range(0, len(typed), 256):
    os.write(fd, typed[i:i + 256])
    pump(0.01)
if action == "run":
    pump(0.3)
    os.write(fd, b"\x1b[15~")
elif action != "close-at-once":
    # Keys are handled in order: once the `Esc` after the text has left
    # INSERT mode, every key typed before it has been handled too.
    os.write(fd, b"\x1b")
    if pump(60, b"NORMAL", typing) is not True:
        give_up(b"keys not handled")
editing = len(out)
if action == "editor":
    os.write(fd, b"v")
if "PTY_GO" in os.environ:
    end = time.time() + 90
    while not os.path.exists(os.environ["PTY_GO"]) and time.time() < end:
        pump(0.1)
if "PTY_BACK" in os.environ and pump(60, b"NORMAL", editing) is not True:
    give_up(b"not drawn again after the editor")
start = len(out)
if not action.startswith("close"):
    os.kill(pid, signal.SIGTERM)
    pump(20)
else:
    os.close(fd)
# Still there half a minute later: killed, so that the test fails on the
# exit status and does not wait for ever.
end = time.time() + 30
while True:
    done, status = os.waitpid(pid, os.WNOHANG)
    if done:
        break
    if time.time() > end:
        os.kill(pid, signal.SIGKILL)
        _, status = os.waitpid(pid, 0)
        break
    time.sleep(0.05)
# With `PTY_MODE` set, a second line says how the terminal was left.
mode = b""
if "PTY_MODE" in os.environ:
    try:
        flags = termios.tcgetattr(fd)[3]
        line = flags & termios.ICANON and flags & termios.ECHO
        mode = b"line mode\n" if line else b"raw mode\n"
    except (OSError, termios.error):
        mode = b"unknown mode\n"
# With `PTY_ASKED` set, a line says how often the terminal was asked
# whether it reports keys with the kitty protocol.
asked = b""
if "PTY_ASKED" in os.environ:
    asked = b"asked %d\n" % out.count(b"\x1b[?u")
sys.stdout.buffer.write(b"%d\n" % os.waitstatus_to_exitcode(status) + mode + asked + out[start:])
"#;

/// The TUI in a pseudo-terminal (see [`PTY_DRIVER`]), its configuration and
/// state under `home`; what it opens is still to be added.
fn tui(action: &str, typed: &str, home: &Path) -> Command {
    let mut cmd = Command::new("python3");
    cmd.args([
        "-c",
        PTY_DRIVER,
        action,
        typed,
        env!("CARGO_BIN_EXE_tablecli"),
    ])
    .args(["--theme", "dark"])
    .env("TABLECLI_CONFIG_DIR", home.join("config"))
    .env("TABLECLI_STATE_DIR", home.join("state"))
    .env("TERM", "xterm-256color")
    .env_remove("TABLECLI_LOG")
    .env_remove("RUST_LOG");
    cmd
}

/// Runs the TUI on a SQLite file in a pseudo-terminal (see [`PTY_DRIVER`]);
/// returns the exit status, what it wrote at the end, and the tabs saved.
fn tui_ended_by(
    action: &str,
    name: &str,
    typed: &str,
    env: &[(&str, &Path)],
) -> Option<(String, String, String)> {
    if !has_python() {
        eprintln!("python3 not found: skipping");
        return None;
    }
    let home = temp_dir(name);
    // An empty file is an empty SQLite database.
    let db = home.join("app.db");
    std::fs::write(&db, b"").expect("database file");
    let mut cmd = tui(action, typed, &home);
    cmd.arg(&db);
    for (key, value) in env {
        cmd.env(key, value);
    }
    let out = output(&mut cmd);
    let text = stdout(&out);
    let (status, written) = text.split_once('\n').unwrap_or((&text, ""));
    let state = home.join("state").join("state.db");
    let saved =
        output(
            tablecli(&home)
                .arg(&state)
                .args(["--format", "csv", "-e", "select sql from tabs"]),
        );
    assert!(saved.status.success(), "{}", stderr(&saved));
    Some((status.to_owned(), written.to_owned(), stdout(&saved)))
}

#[test]
fn sigterm_in_the_tui_saves_tabs_and_restores_the_terminal() {
    let typed = "select 'typed just before the signal'";
    let Some((status, written, saved)) = tui_ended_by("term", "signal-tui", typed, &[]) else {
        return;
    };
    assert_eq!(status, "143", "exit status 128 + SIGTERM: {written:?}");
    // What it wrote after the signal leaves the alternate screen and turns
    // mouse reporting off.
    assert!(written.contains("\x1b[?1049l"), "{written:?}");
    assert!(written.contains("\x1b[?1000l"), "{written:?}");
    // The tab typed into less than two seconds before is saved.
    assert!(saved.contains(typed), "{saved}");
}

#[test]
fn a_closed_terminal_saves_tabs_and_ends_with_sighup() {
    let typed = "select 'typed just before the window closed'";
    let Some((status, written, saved)) = tui_ended_by("close", "signal-closed", typed, &[]) else {
        return;
    };
    // Not a panic writing to the dead terminal, nor a read error.
    assert_eq!(status, "129", "exit status 128 + SIGHUP: {written:?}");
    assert!(saved.contains(typed), "{saved}");
}

/// The terminal closed while tablecli is still busy with keys typed just
/// before: drawing the next frame fails before any read does. It still ends
/// with `SIGHUP`; it used to end with an error (status 1) when the signal
/// came after the failed write.
#[test]
fn a_terminal_closed_while_tablecli_draws_ends_with_sighup() {
    // Enough keys to keep it drawing for a while after the terminal closed.
    let typed = "select 1; ".repeat(400);
    let Some((status, written, _)) =
        tui_ended_by("close-at-once", "signal-closed-drawing", &typed, &[])
    else {
        return;
    };
    assert_eq!(status, "129", "exit status 128 + SIGHUP: {written:?}");
}

#[test]
fn a_ctrl_c_meant_for_the_external_editor_does_not_end_tablecli() {
    // An editor that leaves `Ctrl+C` to the terminal: the `SIGINT` goes to
    // the whole process group, tablecli included.
    let dir = temp_dir("signal-editor-bin");
    let editor = dir.join("editor");
    let ran = dir.join("ran");
    // `ran` is written after the signal is sent; the `SIGTERM` waits for it
    // and for tablecli's screen to be back.
    let script = format!(
        "#!/bin/sh\nkill -INT $PPID\ntouch '{}'\nexit 0\n",
        ran.display()
    );
    tablecli_testdb::write_executable(&editor, &script);
    let one = Path::new("1");
    let env = [
        ("VISUAL", editor.as_path()),
        ("EDITOR", editor.as_path()),
        ("PTY_GO", ran.as_path()),
        ("PTY_BACK", one),
    ];
    let Some((status, written, _)) = tui_ended_by("editor", "signal-editor", "select 1", &env)
    else {
        return;
    };
    assert!(ran.exists(), "the editor ran");
    // Still running after the editor: ended by the SIGTERM that followed.
    assert_eq!(status, "143", "{written:?}");
}

/// The terminal is asked once, at start, whether it reports keys with the
/// kitty protocol, and not again on the way back from the editor: a
/// terminal that never answers made tablecli wait two seconds there, with
/// the terminal read outside the event loop meanwhile.
#[test]
fn back_from_the_editor_the_terminal_is_not_asked_again() {
    let dir = temp_dir("signal-editor-asked-bin");
    let editor = dir.join("editor");
    let ran = dir.join("ran");
    let script = format!("#!/bin/sh\ntouch '{}'\nexit 0\n", ran.display());
    tablecli_testdb::write_executable(&editor, &script);
    let one = Path::new("1");
    let env = [
        ("VISUAL", editor.as_path()),
        ("EDITOR", editor.as_path()),
        ("PTY_GO", ran.as_path()),
        ("PTY_BACK", one),
        ("PTY_ASKED", one),
    ];
    let Some((status, written, _)) =
        tui_ended_by("editor", "signal-editor-asked", "select 1", &env)
    else {
        return;
    };
    assert!(ran.exists(), "the editor ran");
    assert_eq!(status, "143", "{written:?}");
    assert!(written.starts_with("asked 1\n"), "{written:?}");
}

#[test]
fn sigterm_cancels_a_headless_statement() {
    let home = temp_dir("signal-headless");
    let db = home.join("app.db");
    std::fs::write(&db, b"").expect("database file");
    // Rows for ever, until interrupted; the first one on stdout says the
    // statement runs.
    let mut child = tablecli(&home)
        .arg(&db)
        .args([
            "--format",
            "csv",
            "-e",
            "with recursive c(x) as (select 1 union all select x + 1 from c) select x from c",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("tablecli runs");
    let mut out = child.stdout.take().expect("stdout");
    let (tx, rx) = std::sync::mpsc::channel();
    // Reads (and drops) everything, so tablecli never waits on a full pipe.
    std::thread::spawn(move || {
        let mut buf = [0u8; 65536];
        let mut said = false;
        while let Ok(n) = out.read(&mut buf) {
            if n == 0 {
                break;
            }
            if !said {
                said = true;
                let _ = tx.send(());
            }
        }
    });
    rx.recv_timeout(Duration::from_secs(60))
        .expect("the statement started");
    send(child.id(), "TERM");
    let status = wait(&mut child, Duration::from_secs(30)).expect("ends after SIGTERM");
    let mut err = String::new();
    if let Some(mut pipe) = child.stderr.take() {
        let _ = pipe.read_to_string(&mut err);
    }
    assert_eq!(status.code(), Some(143), "{err}");
    assert!(err.contains("stopped by SIGTERM"), "{err}");
}

/// A stand-in for `ssh -N -L 127.0.0.1:LOCAL:HOST:PORT … dest`: forwards
/// the port itself, and writes its process id and each connection to the
/// file in `FAKE_SSH_LOG`. With `FAKE_SSH_NEVER_OPENS` set it writes its
/// process id and forwards nothing, like an `ssh` still logging in.
const FAKE_SSH: &str = r#"#!/usr/bin/env python3
import os, signal, socket, sys, threading, time
# In the tests' pseudo-terminal tablecli leads the session, and the end of a
# session's leader hangs up everything in it. From a shell it does not.
signal.signal(signal.SIGHUP, signal.SIG_IGN)
args = sys.argv[1:]
bind, local, rest = args[args.index("-L") + 1].split(":", 2)
host, port = rest.rsplit(":", 1)
log = os.environ["FAKE_SSH_LOG"]
def note(line):
    with open(log, "a") as f:
        f.write(line + "\n")
if os.environ.get("FAKE_SSH_NEVER_OPENS"):
    note("pid %d" % os.getpid())
    time.sleep(300)
    sys.exit(1)
srv = socket.socket()
srv.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
srv.bind((bind, int(local)))
srv.listen(16)
note("pid %d" % os.getpid())
def pipe(a, b):
    try:
        while True:
            data = a.recv(65536)
            if not data:
                break
            b.sendall(data)
    except OSError:
        pass
    for s in (a, b):
        try:
            s.shutdown(socket.SHUT_RDWR)
        except OSError:
            pass
while True:
    c, _ = srv.accept()
    u = socket.create_connection((host.strip("[]"), int(port)))
    note("connection")
    threading.Thread(target=pipe, args=(c, u), daemon=True).start()
    threading.Thread(target=pipe, args=(u, c), daemon=True).start()
"#;

/// An editor that doesn't end when asked is killed, and can't put the
/// terminal back: tablecli does, so the shell isn't left in the editor's
/// mode (no echo, the alternate screen).
#[test]
fn an_editor_killed_by_force_does_not_leave_its_terminal_mode() {
    let dir = temp_dir("signal-deaf-editor-bin");
    let editor = dir.join("editor");
    let said = dir.join("said");
    // Ignores `SIGTERM` (as does the `sleep` it becomes), in raw mode on
    // the alternate screen.
    let script = format!(
        "#!/bin/sh\ntrap '' TERM\nstty raw -echo\nprintf '\\033[?1049h'\n\
         echo \"$$ $1\" > '{}'\nexec sleep 120\n",
        said.display()
    );
    tablecli_testdb::write_executable(&editor, &script);
    let one = Path::new("1");
    // The signal waits until the editor has written `said`, its last step
    // before it sleeps.
    let env = [
        ("VISUAL", editor.as_path()),
        ("EDITOR", editor.as_path()),
        ("PTY_MODE", one),
        ("PTY_GO", said.as_path()),
    ];
    let Some((status, written, _)) = tui_ended_by("editor", "signal-deaf-editor", "select 1", &env)
    else {
        return;
    };
    let said = std::fs::read_to_string(&said).expect("the editor ran");
    let (pid, _) = said.trim().split_once(' ').expect("pid and file");
    let editor_gone = !alive(pid);
    if !editor_gone {
        let _ = Command::new("kill").args(["-KILL", pid]).status();
    }
    assert_eq!(status, "143", "{written:?}");
    assert!(editor_gone, "the editor is still running");
    let (mode, written) = written.split_once('\n').unwrap_or((&written, ""));
    assert_eq!(mode, "line mode", "{written:?}");
    assert!(written.contains("\x1b[?1049l"), "{written:?}");
}

/// Puts the stand-in for `ssh` under `home`; returns a `PATH` that finds it
/// first, and the file it logs to (to be passed in `FAKE_SSH_LOG`).
fn fake_ssh(home: &Path) -> (String, PathBuf) {
    let bin = home.join("bin");
    std::fs::create_dir_all(&bin).expect("bin dir");
    let ssh = bin.join("ssh");
    tablecli_testdb::write_executable(&ssh, FAKE_SSH);
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    (path, home.join("ssh.log"))
}

/// Waits until the server at `url` answers: a container can take a while
/// to accept connections.
async fn accepts_connections(home: &Path, url: &str) {
    let deadline = Instant::now() + tablecli_testdb::SERVER_WAIT;
    loop {
        let ok = output(tablecli(home).arg(url).args(["-e", "select 1"]));
        if ok.status.success() {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "no answer in {} s: {}",
            tablecli_testdb::SERVER_WAIT.as_secs(),
            stderr(&ok)
        );
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

/// The first value a statement returns, asked of the server directly.
fn value(home: &Path, url: &str, sql: &str) -> String {
    let o = output(tablecli(home).arg(url).args(["--format", "csv", "-e", sql]));
    assert!(o.status.success(), "{}", stderr(&o));
    stdout(&o)
        .lines()
        .nth(1)
        .unwrap_or_default()
        .trim()
        .to_owned()
}

/// A signal while the external editor has the terminal ends the editor and
/// then tablecli, at once; it used to wait until the editor was closed.
#[test]
fn sigterm_in_the_external_editor_ends_both() {
    // An editor that stays open: it says which process it is and which
    // file it was given, then waits.
    let dir = temp_dir("signal-in-editor-bin");
    let editor = dir.join("editor");
    let said = dir.join("said");
    let script = format!(
        "#!/bin/sh\necho \"$$ $1\" > '{}'\nexec sleep 120\n",
        said.display()
    );
    tablecli_testdb::write_executable(&editor, &script);
    // The signal waits until the editor runs.
    let env = [
        ("VISUAL", editor.as_path()),
        ("EDITOR", editor.as_path()),
        ("PTY_GO", said.as_path()),
    ];
    let typed = "select 'typed before the editor'";
    let Some((status, written, saved)) = tui_ended_by("editor", "signal-in-editor", typed, &env)
    else {
        return;
    };
    // Since the editor started (and the signal was sent right after): far
    // less than the two minutes it would wait.
    let editor_ran = std::fs::metadata(&said)
        .and_then(|m| m.modified())
        .expect("the editor ran")
        .elapsed()
        .unwrap_or_default();
    let said = std::fs::read_to_string(&said).expect("the editor ran");
    let (pid, file) = said.trim().split_once(' ').expect("pid and file");
    let editor_gone = !alive(pid);
    if !editor_gone {
        let _ = Command::new("kill").args(["-KILL", pid]).status();
    }
    assert_eq!(status, "143", "{written:?}");
    assert!(
        editor_ran < Duration::from_secs(60),
        "waited for the editor: {editor_ran:?}"
    );
    assert!(editor_gone, "the editor is still running");
    assert!(!Path::new(file).exists(), "the temporary file is left");
    assert!(saved.contains(typed), "{saved}");
}

/// A shell with job control in a pseudo-terminal: runs the command, sends
/// it to the background the way a user does (`Esc`, `Ctrl+Z`), then `kill
/// %1`, which signals the stopped job and continues it. With `JOB_BG` set
/// the job is continued in the background first (`bg`). With `JOB_FG` set
/// it is brought back (`fg`) and sent `SIGTERM` directly, and what follows
/// the process id starts with `drawn again` if the screen was. Each step
/// waits for what shows it is done (the shell's prompt, tablecli's screen),
/// with deadlines that a loaded machine stays well within. Prints the job's
/// process id, then what the shell said after the `kill`.
const JOB_DRIVER: &str = r#"
import fcntl, os, pty, re, select, signal, struct, sys, termios, time
pid, fd = pty.fork()
if pid == 0:
    fcntl.ioctl(0, termios.TIOCSWINSZ, struct.pack("HHHH", 30, 100, 0, 0))
    os.environ["PS1"] = "ready> "
    os.execvp("bash", ["bash", "--norc", "--noprofile", "-i"])
out = b""
# Reads for `seconds`, or until `until` is written after offset `since`.
def pump(seconds, until=None, since=0):
    global out
    end = time.time() + seconds
    while time.time() < end:
        r, _, _ = select.select([fd], [], [], 0.05)
        if not r:
            continue
        try:
            chunk = os.read(fd, 65536)
        except OSError:
            return False
        out += chunk
        if b"\x1b[6n" in chunk:
            os.write(fd, b"\x1b[1;1R")
        if b"\x1b[c" in chunk or b"\x1b[0c" in chunk:
            os.write(fd, b"\x1b[?62c")
        if until is not None and until in out[since:]:
            return True
    return None
PROMPT = b"ready> "
# Types a command line and waits for the shell's next prompt.
def shell(line):
    mark = len(out)
    os.write(fd, line + b"\r")
    return pump(60, PROMPT, mark)
pump(60, PROMPT)
os.write(fd, (" ".join("'%s'" % a for a in sys.argv[1:]) + "\r").encode())
if pump(60, b"Editor") is not True:
    sys.stdout.buffer.write(b"not drawn\n" + out)
    sys.exit(0)
pump(1)
mark = len(out)
os.write(fd, b"select 'typed before Ctrl+Z'")
# Keys are handled in order: once the `Esc` after the text has left INSERT
# mode, the text has been handled too.
os.write(fd, b"\x1b")
pump(60, b"NORMAL", mark)
# Stopped: the shell's prompt is back.
mark = len(out)
os.write(fd, b"\x1a")
pump(60, PROMPT, mark)
start = len(out)
shell(b"jobs -l")
job = re.search(rb"\[1\]\+?\s+(\d+)", out[start:])
if os.environ.get("JOB_FG"):
    # Back to the foreground: the screen is drawn again, and the job is
    # ended by a signal sent to it directly, the shell being behind it.
    start = len(out)
    os.write(fd, b"fg\r")
    drawn = pump(60, b"\x1b[?1049h", start) is True
    start = len(out)
    if job:
        os.kill(int(job.group(1)), signal.SIGTERM)
    # The job has ended once the shell prompts again.
    pump(60, PROMPT, start)
    sys.stdout.buffer.write((job.group(1) if job else b"?") + b"\n")
    sys.stdout.buffer.write((b"drawn again " if drawn else b"") + out[start:])
    os.write(fd, b"exit\r")
    sys.exit(0)
if os.environ.get("JOB_BG"):
    shell(b"bg")
start = len(out)
shell(b"kill %1")
# The shell reports the job's end at a prompt once it has noticed it: ask
# until it has, or the deadline passes.
end = time.time() + 60
while time.time() < end:
    shell(b"jobs -l")
    if re.search(rb"Exit|Terminated|Done|Killed", out[start:]):
        break
    pump(0.2)
sys.stdout.buffer.write((job.group(1) if job else b"?") + b"\n" + out[start:])
os.write(fd, b"exit\r")
"#;

/// After `Ctrl+Z` the job is stopped; `kill %1` must end it. Taking the
/// terminal back first, from the background, stopped it again for good.
#[test]
fn a_kill_after_ctrl_z_ends_the_stopped_job() {
    killed_after_ctrl_z("signal-stopped", false);
}

/// The same with the job continued in the background first: it must not
/// touch the terminal there (that stops it, and no later `kill` gets
/// through), and the `kill` ends it.
#[test]
fn a_kill_after_ctrl_z_and_bg_ends_the_job() {
    killed_after_ctrl_z("signal-background", true);
}

/// `fg` after `Ctrl+Z` takes the terminal back and draws again; the tab
/// is still there, and a signal then ends tablecli as it does anywhere.
#[test]
fn fg_after_ctrl_z_takes_the_terminal_back() {
    let Some((pid, said, saved)) = after_ctrl_z("signal-foreground", "JOB_FG") else {
        return;
    };
    assert!(said.starts_with("drawn again"), "{said:?}");
    assert!(!alive(&pid), "still there after SIGTERM: {said:?}");
    assert!(said.contains("\x1b[?1049l"), "{said:?}");
    assert!(saved.contains("typed before Ctrl+Z"), "{saved}");
}

fn killed_after_ctrl_z(name: &str, bg: bool) {
    let Some((pid, said, saved)) = after_ctrl_z(name, if bg { "JOB_BG" } else { "JOB_PLAIN" })
    else {
        return;
    };
    let gone = !alive(&pid);
    if !gone {
        let _ = Command::new("kill").args(["-KILL", &pid]).status();
    }
    assert!(gone, "still there after `kill %1`: {said:?}");
    assert!(said.contains("Exit 143"), "{said:?}");
    // The tab typed before `Ctrl+Z` is saved.
    assert!(saved.contains("typed before Ctrl+Z"), "{saved}");
}

/// Runs tablecli under a shell with job control (see [`JOB_DRIVER`]) with
/// `step` set; returns the job's process id, what was written at the end,
/// and the tabs saved. `None` without `python3` or `bash`.
fn after_ctrl_z(name: &str, step: &str) -> Option<(String, String, String)> {
    let has_bash = Command::new("bash")
        .args(["--norc", "-c", "exit 0"])
        .output()
        .is_ok_and(|o| o.status.success());
    if !has_python() || !has_bash {
        eprintln!("python3 or bash not found: skipping");
        return None;
    }
    let home = temp_dir(name);
    let db = home.join("app.db");
    std::fs::write(&db, b"").expect("database file");
    let mut cmd = Command::new("python3");
    cmd.args(["-c", JOB_DRIVER, env!("CARGO_BIN_EXE_tablecli")])
        .args(["--theme", "dark"])
        .arg(&db)
        .env("TABLECLI_CONFIG_DIR", home.join("config"))
        .env("TABLECLI_STATE_DIR", home.join("state"))
        .env("TERM", "xterm-256color")
        .env(step, "1")
        .env_remove("TABLECLI_LOG")
        .env_remove("RUST_LOG");
    let out = output(&mut cmd);
    let text = stdout(&out);
    let (pid, said) = text.split_once('\n').unwrap_or((&text, ""));
    assert!(
        pid.chars().all(|c| c.is_ascii_digit()) && !pid.is_empty(),
        "the job never stopped: {text:?}"
    );
    let state = home.join("state").join("state.db");
    let saved =
        output(
            tablecli(&home)
                .arg(&state)
                .args(["--format", "csv", "-e", "select sql from tabs"]),
        );
    Some((pid.to_owned(), said.to_owned(), stdout(&saved)))
}

/// A run whose output nobody reads waits in a write and never gets to the
/// signal itself: it is ended all the same, a little later.
#[test]
fn sigterm_ends_a_headless_run_that_waits_on_a_full_pipe() {
    let home = temp_dir("signal-full-pipe");
    let db = home.join("app.db");
    std::fs::write(&db, b"").expect("database file");
    let mut child = tablecli(&home)
        .arg(&db)
        .args([
            "--format",
            "csv",
            "-e",
            "with recursive c(x) as (select 1 union all select x + 1 from c) select x from c",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("tablecli runs");
    // The pipe is kept open and never read. Its first bytes say the
    // statement runs; a moment later the pipe is full.
    let mut out = child.stdout.take().expect("stdout");
    let mut first = [0u8; 1];
    out.read_exact(&mut first).expect("the statement started");
    std::thread::sleep(Duration::from_millis(500));
    let sent = Instant::now();
    send(child.id(), "TERM");
    let status = wait(&mut child, Duration::from_secs(30)).expect("ends after SIGTERM");
    let mut err = String::new();
    if let Some(mut pipe) = child.stderr.take() {
        let _ = pipe.read_to_string(&mut err);
    }
    assert_eq!(status.code(), Some(143), "{err}");
    assert!(err.contains("stopped by SIGTERM"), "{err}");
    assert!(
        sent.elapsed() < Duration::from_secs(15),
        "{:?}",
        sent.elapsed()
    );
    drop(out);
}

#[tokio::test(flavor = "multi_thread")]
async fn sigterm_cancels_the_statement_and_closes_the_tunnel() {
    if !has_python() {
        eprintln!("python3 not found: skipping");
        return;
    }
    let Some(pg) = tablecli_testdb::postgres().await else {
        return;
    };
    let home = temp_dir("signal-tunnel");
    let (path, log) = fake_ssh(&home);
    let url = pg.url.clone();
    accepts_connections(&home, &url).await;

    let sleep = "select pg_sleep(120)";
    let mut child = tablecli(&home)
        .args(["--ssh", "someone@bastion", &url, "-e", sleep])
        .env("PATH", &path)
        .env("FAKE_SSH_LOG", &log)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("tablecli runs");
    let read_log = || std::fs::read_to_string(&log).unwrap_or_default();
    let deadline = Instant::now() + Duration::from_secs(30);
    while !read_log().contains("connection") {
        assert!(
            Instant::now() < deadline,
            "never connected through the tunnel"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    // The statement is running on the server.
    let running = format!(
        "select count(*) from pg_stat_activity where query = '{sleep}' and state = 'active'"
    );
    let count = || value(&home, &url, &running);
    let deadline = Instant::now() + Duration::from_secs(30);
    while count() != "1" {
        assert!(Instant::now() < deadline, "the statement never ran");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let ssh_pid = read_log()
        .lines()
        .find_map(|l| l.strip_prefix("pid ").map(str::to_owned))
        .expect("the fake ssh wrote its pid");
    assert!(alive(&ssh_pid));

    send(child.id(), "TERM");
    let status = wait(&mut child, Duration::from_secs(60)).expect("ends after SIGTERM");
    let mut err = String::new();
    if let Some(mut pipe) = child.stderr.take() {
        let _ = pipe.read_to_string(&mut err);
    }
    assert_eq!(status.code(), Some(143), "{err}");
    // The tunnel's process is gone, and the statement stopped on the server.
    let deadline = Instant::now() + Duration::from_secs(10);
    while alive(&ssh_pid) {
        assert!(
            Instant::now() < deadline,
            "the tunnel's process is still running"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let deadline = Instant::now() + Duration::from_secs(10);
    while count() != "0" {
        assert!(Instant::now() < deadline, "the statement still runs");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// The TUI ended by a signal while a statement still runs on a session
/// that goes through a tunnel: the tunnel's process is stopped. The session
/// holds the tunnel and nothing waits for the statement, so the process
/// would otherwise be left behind.
#[tokio::test(flavor = "multi_thread")]
async fn sigterm_in_the_tui_closes_the_tunnel_of_a_running_statement() {
    if !has_python() {
        eprintln!("python3 not found: skipping");
        return;
    }
    let Some(pg) = tablecli_testdb::postgres().await else {
        return;
    };
    let home = temp_dir("signal-tui-tunnel");
    let (path, log) = fake_ssh(&home);
    let url = pg.url.clone();
    accepts_connections(&home, &url).await;

    // Not the text of the other test's statement: both may run on one server.
    let sleep = "select pg_sleep(61)";
    let go = home.join("go");
    let child = tui("run", sleep, &home)
        .args(["--ssh", "someone@bastion", &url])
        .env("PATH", &path)
        .env("FAKE_SSH_LOG", &log)
        .env("PTY_GO", &go)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("python3 runs");
    // The statement is running on the server. It runs inside a cursor, for
    // the row limit, so what the server shows is the fetch, asleep.
    let running = "select count(*) from pg_stat_activity where query like 'FETCH%' \
                   and wait_event = 'PgSleep' and state = 'active'";
    let deadline = Instant::now() + Duration::from_secs(80);
    while value(&home, &url, running) != "1" && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let ran = value(&home, &url, running) == "1";
    let ssh_pid = std::fs::read_to_string(&log)
        .unwrap_or_default()
        .lines()
        .find_map(|l| l.strip_prefix("pid ").map(str::to_owned));
    let tunnel_up = ssh_pid.as_deref().is_some_and(alive);

    // Now the signal: the driver sends it when this file is there.
    std::fs::write(&go, b"").expect("go file");
    let out = child.wait_with_output().expect("the driver ends");
    let text = stdout(&out);
    let (status, written) = text.split_once('\n').unwrap_or((&text, ""));
    assert!(ran, "the statement never ran: {text:?}");
    assert!(tunnel_up, "no tunnel while the statement ran");
    assert_eq!(status, "143", "{written:?}");
    assert!(
        ended(&ssh_pid.expect("checked above")),
        "the tunnel's process is still running"
    );
}

/// The TUI ended by a signal while `ssh` is still opening the tunnel. The
/// thread that waits for the forward holds the process and is not waited
/// for at exit, so only stopping every tunnel on the way out ends it.
#[test]
fn sigterm_in_the_tui_stops_a_tunnel_that_is_still_opening() {
    if !has_python() {
        eprintln!("python3 not found: skipping");
        return;
    }
    let home = temp_dir("signal-tui-opening");
    let (path, log) = fake_ssh(&home);
    let go = home.join("go");
    // No server is needed: the tunnel never opens, so nothing connects.
    let child = tui("term", "select 1", &home)
        .args(["--ssh", "someone@bastion"])
        .arg("postgres://someone@db.invalid:5432/app")
        .env("PATH", &path)
        .env("FAKE_SSH_LOG", &log)
        .env("FAKE_SSH_NEVER_OPENS", "1")
        .env("PTY_GO", &go)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("python3 runs");
    let pid = || {
        std::fs::read_to_string(&log)
            .unwrap_or_default()
            .lines()
            .find_map(|l| l.strip_prefix("pid ").map(str::to_owned))
    };
    let deadline = Instant::now() + Duration::from_secs(60);
    while pid().is_none() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
    }
    let ssh_pid = pid();
    let started = Instant::now();
    std::fs::write(&go, b"").expect("go file");
    let out = child.wait_with_output().expect("the driver ends");
    let text = stdout(&out);
    let (status, written) = text.split_once('\n').unwrap_or((&text, ""));
    let ssh_pid = ssh_pid.unwrap_or_else(|| panic!("ssh was never started: {text:?}"));
    let gone = ended(&ssh_pid);
    assert_eq!(status, "143", "{written:?}");
    // At once, not when the wait for the forward gives up.
    assert!(
        started.elapsed() < Duration::from_secs(15),
        "waited for the tunnel: {:?}",
        started.elapsed()
    );
    assert!(gone, "ssh is still running");
}

/// Whether the process is gone within ten seconds; it is killed if not, so
/// that a failing test leaves nothing behind.
fn ended(pid: &str) -> bool {
    let deadline = Instant::now() + Duration::from_secs(10);
    while alive(pid) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
    }
    let gone = !alive(pid);
    if !gone {
        let _ = Command::new("kill").args(["-KILL", pid]).status();
    }
    gone
}
