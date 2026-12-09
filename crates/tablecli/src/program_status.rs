//! Status reports to the terminal: the Program Status Protocol (OSC 7501,
//! revision 0.4), which a terminal or multiplexer reads to show what the
//! program in a pane is doing. A report is
//! `ESC ] 7501 ; state=…:app=tablecli:msg=<base64> ESC \`; a terminal that
//! does not know the sequence ignores it, so reports are written without
//! asking the terminal first (no `?` query, nothing read back).
//!
//! The pure parts are here and need no terminal: [`Report`] encodes a
//! report, [`one_line`] makes a message one line of text within the
//! limits, and [`Tracker`] decides what to report from what the app tells
//! it and a clock. Where the bytes go is the caller's: the TUI writes them
//! between frames (`main.rs`), a run without the TUI to standard error.

use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

/// The program's name in every report (`[A-Za-z0-9_.+-]{1,32}`).
pub(crate) const APP: &str = "tablecli";

/// The most bytes a message may hold, decoded.
pub(crate) const MAX_MESSAGE: usize = 2048;

/// How long a statement the user ran must have been running before
/// `working` is reported: one that answers at once reports nothing.
pub(crate) const WORKING_AFTER: Duration = Duration::from_secs(2);

/// What a report says the program is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum State {
    Idle,
    Working,
    Done,
    Error,
    Blocked(Kind),
    /// Removes the record: the program leaves.
    Clear,
}

/// What a `blocked` program waits for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// A confirmation.
    Permission,
    /// A password.
    Auth,
}

/// One report: a state and, but for `idle` and `clear`, a message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Report {
    pub(crate) state: State,
    /// One line of text within the limits ([`one_line`]).
    pub(crate) msg: Option<String>,
}

impl Report {
    /// A report whose message is made one line within the limits.
    pub(crate) fn new(state: State, msg: Option<&str>) -> Self {
        Self {
            state,
            msg: msg.map(one_line).filter(|m| !m.is_empty()),
        }
    }

    /// The escape sequence, terminated by `ESC \`. `app` is in every
    /// report: each one replaces the record whole.
    pub(crate) fn encode(&self) -> String {
        let (state, kind) = match self.state {
            State::Idle => ("idle", None),
            State::Working => ("working", None),
            State::Done => ("done", None),
            State::Error => ("error", None),
            State::Blocked(Kind::Permission) => ("blocked", Some("permission")),
            State::Blocked(Kind::Auth) => ("blocked", Some("auth")),
            State::Clear => ("clear", None),
        };
        let mut out = format!("\x1b]7501;state={state}");
        if let Some(kind) = kind {
            out.push_str(":kind=");
            out.push_str(kind);
        }
        out.push_str(":app=");
        out.push_str(APP);
        if let Some(msg) = &self.msg {
            out.push_str(":msg=");
            out.push_str(&crate::terminal::base64(msg.as_bytes()));
        }
        out.push_str("\x1b\\");
        out
    }
}

/// `text` as one line a report may carry: control characters (newlines and
/// tabs included) and line separators become spaces, runs of spaces one,
/// and the result is cut on a character boundary to [`MAX_MESSAGE`] bytes
/// (ending in `…` when cut). A terminal discards a report whose message
/// holds a control character, so none is left.
pub(crate) fn one_line(text: &str) -> String {
    let mut out = String::with_capacity(text.len().min(MAX_MESSAGE));
    for word in text
        .split(|c: char| c.is_control() || c.is_whitespace())
        .filter(|w| !w.is_empty())
    {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
        if out.len() > MAX_MESSAGE {
            break;
        }
    }
    if out.len() > MAX_MESSAGE {
        const MORE: &str = "…";
        let mut end = MAX_MESSAGE - MORE.len();
        while !out.is_char_boundary(end) {
            end -= 1;
        }
        out.truncate(end);
        out.push_str(MORE);
    }
    out
}

/// How a statement of a run ended well, for the `done` message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ended {
    /// A result set of this many rows.
    Rows(u64),
    /// No result set; the driver counted the rows written.
    Affected(u64),
    /// No result set and no count.
    Ok,
}

/// A run of statements the user started in a tab.
#[derive(Debug)]
struct Run {
    tab: u64,
    name: String,
    started: Instant,
    /// Running for [`WORKING_AFTER`] already, as last seen.
    long: bool,
    /// A `working` report was written while it ran: its end is reported.
    announced: bool,
    /// The user cancelled it: its end is `idle`, not an error.
    cancelled: bool,
    /// A statement failed. Its error's text is not kept: some servers
    /// quote the statement in it, and the terminal shows the message
    /// outside the pane.
    failed: bool,
    /// The last statement that ended well.
    last: Option<Ended>,
}

/// Decides what to report: told when runs start and end, when a key or a
/// click comes, and asked with the time and whether a prompt is open.
/// Only runs the user started are told to it, so what tablecli does by
/// itself (the catalog, counts, the dashboard) reports nothing.
///
/// - `working` once a run has been running for [`WORKING_AFTER`];
/// - `done` or `error` when a run ends (the tab and the time, never the
///   database's text), only if `working` was reported while it ran;
///   `idle` instead when the user cancelled it;
/// - `idle` at start and at the first input after `done` or `error`;
/// - `blocked` while a prompt a run waits for is open, over all else.
#[derive(Debug, Default)]
pub(crate) struct Tracker {
    runs: Vec<Run>,
    /// A `done` or `error` the user has not seen yet.
    outcome: Option<Report>,
    /// The last report handed out, so that one is handed out only when
    /// the state or its message changes.
    written: Option<Report>,
}

impl Tracker {
    /// A run started in tab `tab`, named `name`.
    pub(crate) fn started(&mut self, tab: u64, name: &str, now: Instant) {
        self.runs.retain(|r| r.tab != tab);
        self.runs.push(Run {
            tab,
            name: name.to_owned(),
            started: now,
            long: false,
            announced: false,
            cancelled: false,
            failed: false,
            last: None,
        });
    }

    /// A statement of tab `tab`'s run ended: how, or `None` when it failed.
    pub(crate) fn statement_done(&mut self, tab: u64, ended: Option<Ended>) {
        let Some(run) = self.runs.iter_mut().find(|r| r.tab == tab) else {
            return;
        };
        match ended {
            Some(ended) => run.last = Some(ended),
            None => run.failed = true,
        }
    }

    /// The user cancelled tab `tab`'s run.
    pub(crate) fn cancelled(&mut self, tab: u64) {
        if let Some(run) = self.runs.iter_mut().find(|r| r.tab == tab) {
            run.cancelled = true;
        }
    }

    /// Tab `tab`'s run ended.
    pub(crate) fn finished(&mut self, tab: u64, now: Instant) {
        let Some(i) = self.runs.iter().position(|r| r.tab == tab) else {
            return;
        };
        let run = self.runs.remove(i);
        if !run.announced {
            return;
        }
        if run.cancelled {
            // A cancelled program reports `idle`: the user did it.
            self.outcome = None;
            return;
        }
        let took = crate::app::fmt_duration(now.saturating_duration_since(run.started));
        self.outcome = Some(match run.failed {
            true => Report::new(
                State::Error,
                Some(&format!("{}: failed after {took}", run.name)),
            ),
            false => {
                let what = match run.last {
                    Some(Ended::Rows(n)) => format!("{n} row{}", plural(n)),
                    Some(Ended::Affected(n)) => format!("{n} row{} affected", plural(n)),
                    Some(Ended::Ok) | None => "done".to_owned(),
                };
                Report::new(
                    State::Done,
                    Some(&format!("{}: {what} in {took}", run.name)),
                )
            }
        });
    }

    /// Forgets the runs of tabs for which `running` is false (a tab closed
    /// while it ran, whose end never comes): they report nothing more.
    pub(crate) fn retain(&mut self, running: impl Fn(u64) -> bool) {
        self.runs.retain(|r| running(r.tab));
    }

    /// A key or a click: a `done` or `error` reported is seen.
    pub(crate) fn input(&mut self) {
        if self.written.as_ref() == self.outcome.as_ref() {
            self.outcome = None;
        }
    }

    /// Hands out the current state again at the next [`Tracker::report`]
    /// (back from the shell or the external editor, where the terminal may
    /// have dropped the record).
    pub(crate) fn resend(&mut self) {
        self.written = None;
    }

    /// When a run will have been running for [`WORKING_AFTER`], for the
    /// caller to ask again then.
    pub(crate) fn due(&self) -> Option<Instant> {
        self.runs
            .iter()
            .filter(|r| !r.long)
            .map(|r| r.started + WORKING_AFTER)
            .min()
    }

    /// What to report at `now`, with `blocked` open (what it waits for and
    /// the message), or `None` when the last report still holds.
    pub(crate) fn report(&mut self, now: Instant, blocked: Option<(Kind, &str)>) -> Option<Report> {
        for run in &mut self.runs {
            if now.saturating_duration_since(run.started) >= WORKING_AFTER {
                run.long = true;
            }
        }
        let wanted = if let Some((kind, msg)) = blocked {
            Report::new(State::Blocked(kind), Some(msg))
        } else if let Some(first) = self.runs.iter().find(|r| r.long) {
            let more = self.runs.iter().filter(|r| r.long).count() - 1;
            let msg = match more {
                0 => format!("{}: running", first.name),
                n => format!(
                    "{}: running (and {n} more tab{})",
                    first.name,
                    plural(n as u64)
                ),
            };
            for run in self.runs.iter_mut().filter(|r| r.long) {
                run.announced = true;
            }
            Report::new(State::Working, Some(&msg))
        } else if let Some(outcome) = &self.outcome {
            outcome.clone()
        } else {
            Report::new(State::Idle, None)
        };
        if self.written.as_ref() == Some(&wanted) {
            return None;
        }
        self.written = Some(wanted.clone());
        Some(wanted)
    }
}

fn plural(n: u64) -> &'static str {
    if n == 1 { "" } else { "s" }
}

/// Whether reports are written: `setting` (`status_reports`) and a
/// terminal that reads escape sequences. With `TERM` unset, empty or
/// `dumb` (an Emacs shell buffer, a log capturer on a pseudo-terminal)
/// nothing is written: such a terminal would show the sequence.
pub(crate) fn reports_on(setting: bool) -> bool {
    reports_on_with(setting, std::env::var_os("TERM").as_deref())
}

/// [`reports_on`] with `TERM` given.
fn reports_on_with(setting: bool, term: Option<&std::ffi::OsStr>) -> bool {
    setting && term.is_some_and(|t| !t.is_empty() && t != "dumb")
}

/// Reports are on in the TUI: [`clear_at_exit`] writes `clear`.
static ENABLED: AtomicBool = AtomicBool::new(false);

/// Turns on the `clear` written when the TUI leaves.
pub(crate) fn enable() {
    ENABLED.store(true, Ordering::SeqCst);
}

/// Writes `clear` to the terminal (standard error, where the TUI draws),
/// once, if reports are on: tablecli leaves, however it leaves (quitting,
/// a signal, an error, a panic), and nothing must stay in the pane. Not
/// from the background (stopped with `Ctrl+Z`, then killed): the terminal
/// is the shell's then, and writing to it could stop tablecli.
pub(crate) fn clear_at_exit() {
    if !ENABLED.swap(false, Ordering::SeqCst) || crate::terminal::in_foreground() == Some(false) {
        return;
    }
    write_stderr(&Report::new(State::Clear, None));
}

/// Writes `report` to standard error. Failures are ignored: a terminal
/// gone is found elsewhere, and a report is never worth an error.
fn write_stderr(report: &Report) {
    let mut err = std::io::stderr();
    let _ = err.write_all(report.encode().as_bytes());
    let _ = err.flush();
}

/// A run without the TUI that reports (see [`Headless`]): what it runs and
/// whether `working` was written. Held while a report is written, so that
/// `working` (from the timer) and the end (from the main thread) come out
/// in order, and the end only after a `working`.
struct HeadlessRun {
    /// What runs, for the messages: the file's name, or what the
    /// statements given with `-e` or on standard input are called (`SQL`,
    /// `MongoDB statements`; `None` says `SQL`).
    file: Option<String>,
    started: Instant,
    /// `working` was written.
    announced: bool,
    /// The end was reported (or found not worth reporting): nothing more.
    ended: bool,
}

/// The run without the TUI, when it reports.
static HEADLESS: Mutex<Option<HeadlessRun>> = Mutex::new(None);

/// What a run without the TUI is called in its messages.
fn what(file: Option<&str>) -> &str {
    file.unwrap_or("SQL")
}

/// The `working` report of a run without the TUI.
fn headless_working(file: Option<&str>) -> Report {
    Report::new(State::Working, Some(&format!("Running {}", what(file))))
}

/// The report a run without the TUI ends with, after `took`: nothing
/// unless `working` was `announced` (a quick run, failing or not, leaves
/// nothing behind); `done`; `error` with the time, never the database's
/// text (some servers quote the statement in it); for a signal `idle`
/// when it is `SIGINT` (the user's `Ctrl+C`: a program the user
/// interrupts reports `idle`), `error` otherwise.
fn headless_end(
    announced: bool,
    file: Option<&str>,
    took: Duration,
    result: Result<(), &crate::headless::Stopped>,
) -> Option<Report> {
    use crate::headless::Stopped;
    if !announced {
        return None;
    }
    let what = what(file);
    let took = crate::app::fmt_duration(took);
    Some(match result {
        Ok(()) => Report::new(State::Done, Some(&format!("Ran {what} in {took}"))),
        Err(Stopped::Error(_)) => {
            Report::new(State::Error, Some(&format!("{what} failed after {took}")))
        }
        Err(Stopped::Signal(2)) => Report::new(State::Idle, Some("Stopped by SIGINT")),
        Err(Stopped::Signal(n)) => Report::new(
            State::Error,
            Some(&format!("Stopped by {}", crate::signals::name(*n))),
        ),
    })
}

/// The reports of a run without the TUI (`-e`, `-f`, SQL piped in), with
/// the TUI's two-second rule: `working` once the run has lasted
/// [`WORKING_AFTER`] (written by a timer thread), and `done` or `error`
/// right before it leaves, as the protocol asks of a program that exits
/// when it finishes, only if `working` was written. They go to standard
/// error when it is a terminal ([`reports_on`] too) and nowhere otherwise,
/// so that nothing lands in a file or a pipe.
pub(crate) struct Headless;

impl Headless {
    /// Starts reporting when `on` (`status_reports` and `TERM`,
    /// [`reports_on`]) and standard error is a terminal.
    pub(crate) fn start(on: bool, file: Option<String>) -> Self {
        use std::io::IsTerminal;
        if !on || !std::io::stderr().is_terminal() {
            return Self;
        }
        let started = Instant::now();
        *HEADLESS.lock().unwrap_or_else(PoisonError::into_inner) = Some(HeadlessRun {
            file,
            started,
            announced: false,
            ended: false,
        });
        // Ends with the process, if the run ends first.
        let _ = std::thread::Builder::new()
            .name("status-report".into())
            .spawn(move || {
                std::thread::sleep(WORKING_AFTER);
                let mut run = HEADLESS.lock().unwrap_or_else(PoisonError::into_inner);
                if let Some(run) = run.as_mut().filter(|r| !r.ended) {
                    write_stderr(&headless_working(run.file.as_deref()));
                    run.announced = true;
                }
            });
        Self
    }

    /// Reports how the run ended, right before tablecli leaves.
    pub(crate) fn finish(&self, result: Result<(), &crate::headless::Stopped>) {
        let mut run = HEADLESS.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(run) = run.as_mut().filter(|r| !r.ended) {
            run.ended = true;
            let took = run.started.elapsed();
            if let Some(report) = headless_end(run.announced, run.file.as_deref(), took, result) {
                write_stderr(&report);
            }
        }
    }
}

/// A run without the TUI ends by force after signal `number` (it could not
/// end itself in time): reported as the signal ending it would be. Never
/// waits for the lock: this is the thread that ends a stuck process, and
/// the lock may be held by a write the terminal does not take; then the
/// report is skipped.
pub(crate) fn headless_killed(number: i32) {
    let Ok(mut run) = HEADLESS.try_lock() else {
        return;
    };
    if let Some(run) = run.as_mut().filter(|r| !r.ended) {
        run.ended = true;
        let stopped = crate::headless::Stopped::Signal(number);
        let took = run.started.elapsed();
        if let Some(report) = headless_end(run.announced, run.file.as_deref(), took, Err(&stopped))
        {
            write_stderr(&report);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_run_without_the_tui_says_what_runs_and_how_it_ended() {
        use crate::headless::Stopped;
        let took = Duration::from_millis(1500);
        let file = Some("migrate.sql");
        assert_eq!(
            headless_working(file),
            Report::new(State::Working, Some("Running migrate.sql"))
        );
        assert_eq!(
            headless_working(None),
            Report::new(State::Working, Some("Running SQL"))
        );
        // Without a `working` before it, nothing, however it ended.
        assert_eq!(headless_end(false, file, took, Ok(())), None);
        let failed = Stopped::Error("near \"hunter2\": syntax error".into());
        assert_eq!(headless_end(false, file, took, Err(&failed)), None);
        assert_eq!(
            headless_end(false, None, took, Err(&Stopped::Signal(15))),
            None
        );
        assert_eq!(
            headless_end(false, None, took, Err(&Stopped::Signal(2))),
            None
        );
        // After one.
        assert_eq!(
            headless_end(true, file, took, Ok(())),
            Some(Report::new(State::Done, Some("Ran migrate.sql in 1.50 s")))
        );
        assert_eq!(
            headless_end(true, file, took, Err(&failed)),
            Some(Report::new(
                State::Error,
                Some("migrate.sql failed after 1.50 s")
            ))
        );
        assert_eq!(
            headless_end(true, None, took, Err(&failed)),
            Some(Report::new(State::Error, Some("SQL failed after 1.50 s")))
        );
        assert_eq!(
            headless_end(true, None, took, Err(&Stopped::Signal(2))).map(|r| r.state),
            Some(State::Idle)
        );
        assert_eq!(
            headless_end(true, None, took, Err(&Stopped::Signal(15))),
            Some(Report::new(State::Error, Some("Stopped by SIGTERM")))
        );
    }

    /// The message of an encoded report, decoded.
    pub(super) fn decoded(sequence: &str) -> Option<String> {
        let body = sequence
            .strip_prefix("\x1b]7501;")?
            .strip_suffix("\x1b\\")?;
        let msg = body.split(':').find_map(|p| p.strip_prefix("msg="))?;
        Some(String::from_utf8(decode64(msg)).expect("UTF-8"))
    }

    fn decode64(s: &str) -> Vec<u8> {
        const TABLE: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut bits = 0u32;
        let mut n = 0;
        let mut out = Vec::new();
        for c in s.bytes().filter(|&c| c != b'=') {
            let v = TABLE.iter().position(|&t| t == c).expect("base64") as u32;
            bits = (bits << 6) | v;
            n += 6;
            if n >= 8 {
                n -= 8;
                out.push((bits >> n) as u8);
            }
        }
        out
    }

    #[test]
    fn reports_encode_as_the_protocol_says() {
        assert_eq!(
            Report::new(State::Idle, None).encode(),
            "\x1b]7501;state=idle:app=tablecli\x1b\\"
        );
        assert_eq!(
            Report::new(State::Clear, None).encode(),
            "\x1b]7501;state=clear:app=tablecli\x1b\\"
        );
        assert_eq!(
            Report::new(State::Working, Some("Query 1: running")).encode(),
            "\x1b]7501;state=working:app=tablecli:msg=UXVlcnkgMTogcnVubmluZw==\x1b\\"
        );
        assert_eq!(
            Report::new(State::Blocked(Kind::Auth), Some("x")).encode(),
            "\x1b]7501;state=blocked:kind=auth:app=tablecli:msg=eA==\x1b\\"
        );
        assert!(
            Report::new(State::Blocked(Kind::Permission), Some("x"))
                .encode()
                .starts_with("\x1b]7501;state=blocked:kind=permission:app=tablecli:msg=")
        );
        // Values hold only the protocol's characters, and the app's name
        // its own.
        let sequence = Report::new(State::Error, Some("é: ; = ✓")).encode();
        let body = &sequence[7..sequence.len() - 2];
        for pair in body.split(':') {
            let (key, value) = pair.split_once('=').expect("key=value");
            assert!(key.bytes().all(|b| b.is_ascii_lowercase()), "{key}");
            assert!(
                value
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_.,+/=-".contains(&b)),
                "{value}"
            );
        }
        assert_eq!(decoded(&sequence).as_deref(), Some("é: ; = ✓"));
        assert!(APP.len() <= 32 && APP.bytes().all(|b| b.is_ascii_alphanumeric()));
    }

    #[test]
    fn messages_are_one_line_without_control_characters() {
        assert_eq!(one_line("a\nb\r\nc\td\x1b[31m e\u{7}"), "a b c d [31m e");
        assert_eq!(one_line("  spaced \u{2028} out  "), "spaced out");
        assert_eq!(one_line("\u{85}\u{9b}x"), "x");
        let report = Report::new(State::Error, Some("line one\nline two\u{0}"));
        let msg = decoded(&report.encode()).expect("message");
        assert!(!msg.chars().any(char::is_control), "{msg:?}");
        // An empty message is no message.
        assert_eq!(Report::new(State::Done, Some("\n\t")).msg, None);
    }

    #[test]
    fn a_long_message_is_cut_on_a_character_boundary() {
        // Three bytes a character: 2048 isn't a boundary.
        let long = "€".repeat(1000);
        let cut = one_line(&long);
        assert!(cut.len() <= MAX_MESSAGE, "{}", cut.len());
        assert!(cut.len() > MAX_MESSAGE - 6);
        assert!(cut.ends_with('…'));
        assert!(cut.trim_end_matches('…').chars().all(|c| c == '€'));
        let msg = decoded(&Report::new(State::Error, Some(&long)).encode()).expect("message");
        assert!(msg.len() <= MAX_MESSAGE);
        // Exactly at the limit: kept whole.
        let exact = "a".repeat(MAX_MESSAGE);
        assert_eq!(one_line(&exact), exact);
        assert_eq!(one_line(&format!("{exact}b")).len(), MAX_MESSAGE);
    }

    fn state(r: Option<Report>) -> Option<State> {
        r.map(|r| r.state)
    }

    #[test]
    fn reports_need_the_setting_and_a_terminal_that_reads_them() {
        use std::ffi::OsStr;
        let xterm = Some(OsStr::new("xterm-256color"));
        assert!(reports_on_with(true, xterm));
        assert!(!reports_on_with(false, xterm));
        assert!(!reports_on_with(true, None));
        assert!(!reports_on_with(true, Some(OsStr::new(""))));
        assert!(!reports_on_with(true, Some(OsStr::new("dumb"))));
    }

    #[test]
    fn idle_at_start_then_only_changes() {
        let t0 = Instant::now();
        let mut t = Tracker::default();
        assert_eq!(state(t.report(t0, None)), Some(State::Idle));
        assert_eq!(t.report(t0, None), None, "nothing changed");
        t.input();
        assert_eq!(t.report(t0, None), None);
    }

    #[test]
    fn working_only_after_two_seconds() {
        let t0 = Instant::now();
        let mut t = Tracker::default();
        t.report(t0, None);
        t.started(1, "Query 1", t0);
        assert_eq!(t.due(), Some(t0 + WORKING_AFTER));
        assert_eq!(t.report(t0 + Duration::from_millis(1999), None), None);
        let r = t.report(t0 + WORKING_AFTER, None).expect("working");
        assert_eq!(r.state, State::Working);
        assert_eq!(r.msg.as_deref(), Some("Query 1: running"));
        assert_eq!(t.due(), None);
        assert_eq!(t.report(t0 + Duration::from_secs(5), None), None);
        t.statement_done(1, Some(Ended::Rows(1234)));
        t.finished(1, t0 + Duration::from_millis(3500));
        let r = t.report(t0 + Duration::from_secs(4), None).expect("done");
        assert_eq!(r.state, State::Done);
        assert_eq!(r.msg.as_deref(), Some("Query 1: 1234 rows in 3.50 s"));
        // Seen at the next key.
        assert_eq!(t.report(t0 + Duration::from_secs(9), None), None);
        t.input();
        assert_eq!(
            state(t.report(t0 + Duration::from_secs(9), None)),
            Some(State::Idle)
        );
    }

    #[test]
    fn a_quick_run_reports_nothing() {
        let t0 = Instant::now();
        let mut t = Tracker::default();
        t.report(t0, None);
        t.started(1, "Query 1", t0);
        t.statement_done(1, None);
        t.finished(1, t0 + Duration::from_millis(1500));
        assert_eq!(t.report(t0 + Duration::from_secs(3), None), None);
    }

    #[test]
    fn errors_say_the_tab_and_time_and_cancels_go_back_to_idle() {
        let t0 = Instant::now();
        let later = t0 + Duration::from_secs(3);
        let mut t = Tracker::default();
        t.report(t0, None);
        t.started(1, "Query 1", t0);
        t.report(later, None);
        t.statement_done(1, Some(Ended::Affected(2)));
        t.statement_done(1, None);
        t.finished(1, later);
        let r = t.report(later, None).expect("error");
        assert_eq!(r.state, State::Error);
        assert_eq!(r.msg.as_deref(), Some("Query 1: failed after 3.00 s"));

        // Esc on a long run: `idle`, the cancellation is no error.
        t.started(1, "Query 1", later);
        t.report(later + WORKING_AFTER, None);
        t.cancelled(1);
        t.statement_done(1, None);
        t.finished(1, later + WORKING_AFTER);
        assert_eq!(
            state(t.report(later + WORKING_AFTER, None)),
            Some(State::Idle)
        );
    }

    #[test]
    fn input_before_the_outcome_is_reported_does_not_hide_it() {
        let t0 = Instant::now();
        let later = t0 + Duration::from_secs(3);
        let mut t = Tracker::default();
        t.report(t0, None);
        t.started(1, "Query 1", t0);
        t.report(later, None);
        // Keys while it runs mean nothing.
        t.input();
        t.finished(1, later);
        assert_eq!(state(t.report(later, None)), Some(State::Done));
    }

    #[test]
    fn blocked_comes_first_and_goes_back() {
        let t0 = Instant::now();
        let mut t = Tracker::default();
        t.report(t0, None);
        let r = t
            .report(
                t0,
                Some((Kind::Permission, "Query 1: waiting for a confirmation")),
            )
            .expect("blocked");
        assert_eq!(r.state, State::Blocked(Kind::Permission));
        assert_eq!(
            t.report(
                t0,
                Some((Kind::Permission, "Query 1: waiting for a confirmation"))
            ),
            None
        );
        // The message changed: written again.
        assert!(
            t.report(
                t0,
                Some((Kind::Permission, "Query 2: waiting for a confirmation"))
            )
            .is_some()
        );
        assert_eq!(state(t.report(t0, None)), Some(State::Idle));

        // A run that went long only while a prompt was open was never
        // announced: its end reports nothing.
        t.started(2, "Query 2", t0);
        t.report(t0 + WORKING_AFTER, Some((Kind::Auth, "password")));
        assert_eq!(t.due(), None, "no busy loop on a long run under a prompt");
        t.finished(2, t0 + WORKING_AFTER);
        assert_eq!(state(t.report(t0 + WORKING_AFTER, None)), Some(State::Idle));
    }

    #[test]
    fn runs_the_app_does_not_report_and_closed_tabs_say_nothing() {
        let t0 = Instant::now();
        let later = t0 + Duration::from_secs(3);
        let mut t = Tracker::default();
        t.report(t0, None);
        // Background work never reaches the tracker: a long time with no
        // run started reports nothing.
        assert_eq!(t.report(later, None), None);
        assert_eq!(t.due(), None);
        // A run whose tab was closed is forgotten without an outcome.
        t.started(1, "Query 1", t0);
        t.started(2, "Query 2", t0);
        let r = t.report(later, None).expect("working");
        assert_eq!(r.msg.as_deref(), Some("Query 1: running (and 1 more tab)"));
        t.retain(|tab| tab == 2);
        let r = t.report(later, None).expect("working, one left");
        assert_eq!(r.msg.as_deref(), Some("Query 2: running"));
        t.retain(|_| false);
        assert_eq!(state(t.report(later, None)), Some(State::Idle));
        // Asked again after a resend: the same state is handed out again.
        t.resend();
        assert_eq!(state(t.report(later, None)), Some(State::Idle));
    }
}

/// Through the app, on a real SQLite file: the reports written for a slow
/// statement, a failing one and a confirmation. "Slow" is the clock the
/// test hands the app: asked at a time two seconds on while the run's end
/// is still in the queue, as the event loop asks when a run turns two
/// seconds old.
#[cfg(all(test, feature = "sqlite"))]
mod app_tests {
    use super::*;
    use crate::app::App;
    use crate::test_support::settle;
    use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};

    fn key(code: KeyCode) -> Event {
        Event::Key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    fn report(state: State, msg: Option<&str>) -> String {
        Report::new(state, msg).encode()
    }

    /// The decoded message of a written report ("" without one).
    fn message(sequence: &str) -> String {
        tests::decoded(sequence).unwrap_or_default()
    }

    #[tokio::test]
    async fn the_app_reports_slow_and_failing_runs_and_confirmations() {
        let dir = std::env::temp_dir().join(format!(
            "tablecli-status-{}-{}",
            std::process::id(),
            tablecli_store::new_profile_id()
        ));
        std::fs::create_dir_all(&dir).expect("dir");
        let path = dir.join("status.db");
        let adapter = crate::registry::by_id("sqlite").expect("sqlite");
        let mut parsed = adapter
            .parse_target(&path.display().to_string())
            .expect("target");
        parsed.values.insert("create".into(), "true".into());
        // Every write asks first.
        parsed
            .values
            .insert(crate::protect::CONFIRM_OPTION.into(), "all".into());

        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            tx,
            None,
            None,
            std::sync::Arc::new(tablecli_store::MemoryStore::default()),
        );
        app.program_status = Some(Tracker::default());
        // What the terminal is sent, in order.
        let mut written: Vec<String> = Vec::new();
        let mut look = |app: &mut App, at: Instant| {
            if let Some(r) = app.program_status_report(at) {
                written.push(r);
            }
        };
        let later = || Instant::now() + Duration::from_secs(3);
        look(&mut app, Instant::now());
        app.init_connections(Some(crate::connections::StartTarget::Adhoc(
            adapter, parsed,
        )));
        settle(&mut app, &mut rx).await;
        app.dismiss_overlays();
        // Connecting, the catalog loading: nothing.
        look(&mut app, later());

        // A slow statement: working, then done with its rows.
        app.run(vec!["select 1 union all select 2".into()]);
        look(&mut app, Instant::now());
        look(&mut app, later());
        settle(&mut app, &mut rx).await;
        look(&mut app, later());
        // Seen at the next key.
        app.on_event(key(KeyCode::Left));
        look(&mut app, later());

        // A quick one: nothing.
        app.run(vec!["select 3".into()]);
        look(&mut app, Instant::now());
        settle(&mut app, &mut rx).await;
        look(&mut app, later());

        // A failing slow one: working, then a failure that says the tab
        // and the time, not the error, which here quotes the statement
        // (`near "hunter2": syntax error`).
        app.run(vec!["select hunter2 hunter2 hunter2".into()]);
        look(&mut app, later());
        settle(&mut app, &mut rx).await;
        look(&mut app, later());
        app.on_event(key(KeyCode::Left));
        look(&mut app, later());

        // A write asks first: blocked while the confirmation is open,
        // idle once it is declined (nothing ran).
        app.run(vec!["create table t(n integer)".into()]);
        look(&mut app, Instant::now());
        app.on_event(key(KeyCode::Esc));
        look(&mut app, Instant::now());

        assert_eq!(written.len(), 9, "{written:#?}");
        assert_eq!(written[0], report(State::Idle, None));
        assert_eq!(written[1], report(State::Working, Some("Query 1: running")));
        assert!(
            written[2].starts_with("\x1b]7501;state=done:app=tablecli:msg="),
            "{:?}",
            written[2]
        );
        assert!(
            message(&written[2]).starts_with("Query 1: 2 rows in "),
            "{}",
            message(&written[2])
        );
        assert_eq!(written[3], report(State::Idle, None));
        assert_eq!(written[4], report(State::Working, Some("Query 1: running")));
        assert!(written[5].starts_with("\x1b]7501;state=error:app=tablecli:msg="));
        assert!(
            message(&written[5]).starts_with("Query 1: failed after "),
            "{}",
            message(&written[5])
        );
        assert_eq!(written[6], report(State::Idle, None));
        assert_eq!(
            written[7],
            report(
                State::Blocked(Kind::Permission),
                Some("Query 1: waiting for a confirmation to run")
            )
        );
        assert_eq!(written[8], report(State::Idle, None));
        // Never a statement's text.
        for w in &written {
            let m = message(w);
            for text in ["select", "create", "hunter2", "syntax", "near"] {
                assert!(!m.contains(text), "{m}");
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
