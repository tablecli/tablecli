//! Terminal lifecycle: raw mode, alternate screen, keyboard enhancement, panic
//! hook. Draws to **stderr** so stdout stays free for piping.

use std::io::{self, Stderr, Write};
use std::sync::atomic::{AtomicBool, Ordering};

use crossterm::event::{
    DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
    KeyboardEnhancementFlags, PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
    supports_keyboard_enhancement,
};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;

/// The terminal, drawn to through a buffer: stderr itself is unbuffered,
/// and the backend writes each run of cells on its own (move, colours,
/// text), so without one a full frame is thousands of `write` calls (the
/// first frame took 6 ms to send and 0.5 ms to render). ratatui flushes at
/// the end of every draw, so nothing waits in the buffer between frames.
pub(crate) type Tui = Terminal<CrosstermBackend<io::BufWriter<Stderr>>>;

/// Enough for a whole frame of a large terminal in one write.
const FRAME_BUFFER: usize = 64 * 1024;

/// Whether keyboard enhancement flags were pushed (and must be popped).
static KEYBOARD_ENHANCED: AtomicBool = AtomicBool::new(false);

/// What the terminal answered at start, when asked whether it reports keys
/// with the kitty protocol. Asked once: the answer does not change while
/// tablecli runs, and asking again on the way back from the editor or from
/// `Ctrl+Z` waits two seconds on a terminal that never answers, reading
/// the terminal outside the event loop meanwhile.
static KEYBOARD_SUPPORTED: AtomicBool = AtomicBool::new(false);

/// The terminal is in TUI mode (between [`init`] or [`resume`] and
/// [`restore`]).
static TUI_MODE: AtomicBool = AtomicBool::new(false);

/// The terminal reports keys with the kitty protocol, so Ctrl+Enter is
/// told apart from Enter (and ⌘ arrives, unless the terminal keeps it).
pub(crate) fn keyboard_enhanced() -> bool {
    KEYBOARD_ENHANCED.load(Ordering::SeqCst)
}

/// Puts the terminal into TUI mode. Pair with [`restore`].
pub(crate) fn init() -> io::Result<Tui> {
    install_panic_hook();
    TUI_MODE.store(true, Ordering::SeqCst);
    enable_raw_mode()?;
    let mut err = io::stderr();
    execute!(
        err,
        EnterAlternateScreen,
        EnableMouseCapture,
        EnableBracketedPaste
    )?;
    // Lets kitty/wezterm/ghostty/iTerm2 (CSI u) report Ctrl+Enter distinctly.
    // Query once and remember: querying again on exit makes the terminal's
    // reply arrive after raw mode is off, printing garbage in the shell.
    let enhanced = supports_keyboard_enhancement().unwrap_or(false);
    KEYBOARD_SUPPORTED.store(enhanced, Ordering::SeqCst);
    KEYBOARD_ENHANCED.store(enhanced, Ordering::SeqCst);
    tracing::info!(
        keyboard_enhanced = enhanced,
        term_program = std::env::var("TERM_PROGRAM").unwrap_or_default(),
        term = std::env::var("TERM").unwrap_or_default(),
        "terminal"
    );
    if enhanced {
        execute!(
            err,
            PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES)
        )?;
    }
    let mut terminal = Terminal::new(CrosstermBackend::new(io::BufWriter::with_capacity(
        FRAME_BUFFER,
        io::stderr(),
    )))?;
    clear(&mut terminal)?;
    Ok(terminal)
}

/// Clears the screen and makes the next draw repaint everything.
///
/// Not `Terminal::clear`, which first asks the terminal where the cursor is
/// and fails when nothing answers (a pseudo-terminal without an emulator,
/// some serial consoles); in the alternate screen there is no cursor
/// position worth keeping.
pub(crate) fn clear(tui: &mut Tui) -> io::Result<()> {
    execute!(
        io::stderr(),
        crossterm::terminal::Clear(crossterm::terminal::ClearType::All)
    )?;
    // Swapping twice resets both buffers, so nothing is skipped as unchanged.
    tui.swap_buffers();
    tui.swap_buffers();
    Ok(())
}

/// Whether tablecli is the terminal's foreground job; `None` when the
/// terminal can't say (it is gone, or this isn't Unix). A background job
/// that changes the terminal's settings is stopped by the kernel
/// (`SIGTTOU`), so [`resume`] is for the foreground only.
pub(crate) fn in_foreground() -> Option<bool> {
    #[cfg(unix)]
    {
        let foreground = rustix::termios::tcgetpgrp(io::stdin())
            .or_else(|_| rustix::termios::tcgetpgrp(io::stderr()))
            .ok()?;
        Some(foreground == rustix::process::getpgrp())
    }
    #[cfg(not(unix))]
    None
}

/// Re-enters TUI mode after [`restore`] (e.g. when the external editor
/// exits), with the same settings as [`init`].
pub(crate) fn resume() -> io::Result<()> {
    TUI_MODE.store(true, Ordering::SeqCst);
    enable_raw_mode()?;
    let mut err = io::stderr();
    execute!(
        err,
        EnterAlternateScreen,
        EnableMouseCapture,
        EnableBracketedPaste
    )?;
    if KEYBOARD_SUPPORTED.load(Ordering::SeqCst) {
        KEYBOARD_ENHANCED.store(true, Ordering::SeqCst);
        execute!(
            err,
            PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES)
        )?;
    }
    Ok(())
}

/// Restores the terminal. Safe to call more than once: when the terminal
/// isn't in TUI mode it writes nothing (after `Ctrl+Z` the terminal is the
/// shell's, and tablecli may be ending in the background).
pub(crate) fn restore() {
    if !TUI_MODE.swap(false, Ordering::SeqCst) {
        return;
    }
    let mut err = io::stderr();
    if KEYBOARD_ENHANCED.swap(false, Ordering::SeqCst) {
        let _ = execute!(err, PopKeyboardEnhancementFlags);
    }
    let _ = execute!(
        err,
        DisableBracketedPaste,
        DisableMouseCapture,
        LeaveAlternateScreen,
        crossterm::cursor::Show
    );
    let _ = disable_raw_mode();
    let _ = err.flush();
}

/// Puts back a terminal that another program left in its own mode (the
/// external editor, killed before it could): line input with echo, the
/// main screen, the cursor shown. Not for tablecli's own mode, which
/// [`restore`] undoes exactly.
pub(crate) fn reset() {
    // The settings the editor changed are not known here; `stty` has the
    // usual ones.
    #[cfg(unix)]
    let _ = std::process::Command::new("stty").arg("sane").status();
    let mut err = io::stderr();
    let _ = execute!(
        err,
        DisableBracketedPaste,
        DisableMouseCapture,
        LeaveAlternateScreen,
        crossterm::cursor::Show
    );
    let _ = err.flush();
}

/// Stops the processes tablecli started (tunnels, before-connect
/// commands), restores the terminal before the panic is reported, so the
/// message is readable and the shell usable, then writes a crash report
/// ([`crate::crash`]). Installed before the terminal enters TUI mode.
fn install_panic_hook() {
    std::panic::set_hook(Box::new(|info| {
        if panic_ends_tablecli() {
            crate::tunnel::close_all_now();
            crate::program_status::clear_at_exit();
        }
        restore();
        crate::crash::report(info);
    }));
}

/// For `-e`/`-f`, which keep the default report: stops the processes
/// tablecli started, then reports as before.
pub(crate) fn install_headless_panic_hook() {
    let report = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if panic_ends_tablecli() {
            crate::tunnel::close_all_now();
        }
        report(info);
    }));
}

/// Whether the panic being reported ends tablecli: always where a panic
/// aborts (release builds, `panic = "abort"`: nothing is dropped and no
/// code after the panic runs, so the hook is the last chance to stop
/// anything), and on the main thread. Elsewhere, in a build that unwinds,
/// the runtime catches a task's panic and tablecli goes on, with its
/// connections.
fn panic_ends_tablecli() -> bool {
    cfg!(panic = "abort") || std::thread::current().name() == Some("main")
}

/// Opens `url` with the desktop's opener (`open`, `xdg-open`, `start`),
/// without waiting for it.
pub(crate) fn open_in_browser(url: &str) -> io::Result<()> {
    use std::process::{Command, Stdio};
    #[cfg(target_os = "macos")]
    let mut cmd = Command::new("open");
    #[cfg(windows)]
    let mut cmd = {
        let mut c = Command::new("cmd");
        c.args(["/C", "start", ""]);
        c
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut cmd = Command::new("xdg-open");
    let mut child = cmd
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    // Reaped in the background so it doesn't linger as a zombie.
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// Whether this is a local macOS session (not over SSH), where `pbcopy` and
/// `pbpaste` reach the user's clipboard.
fn local_macos() -> bool {
    cfg!(target_os = "macos")
        && std::env::var_os("SSH_CONNECTION").is_none()
        && std::env::var_os("SSH_TTY").is_none()
}

/// Copies text to the system clipboard: with `pbcopy` on a local macOS
/// session (Terminal.app ignores OSC 52, iTerm2 asks first), otherwise with
/// the OSC 52 escape sequence, which works over SSH and needs no clipboard
/// library; terminals that don't support it ignore it.
pub(crate) fn copy_to_clipboard(text: &str) -> io::Result<()> {
    // Tests would set the clipboard of the terminal running them.
    if cfg!(test) {
        return Ok(());
    }
    if local_macos() {
        let mut child = std::process::Command::new("pbcopy")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(text.as_bytes())?;
        }
        let status = child.wait()?;
        if status.success() {
            return Ok(());
        }
    }
    let mut err = io::stderr();
    write!(err, "\x1b]52;c;{}\x07", base64(text.as_bytes()))?;
    err.flush()
}

/// The system clipboard's text, on a local macOS session (`pbpaste`);
/// `None` elsewhere, where terminals paste with their own key.
pub(crate) fn read_clipboard() -> Option<String> {
    if cfg!(test) || !local_macos() {
        return None;
    }
    let out = std::process::Command::new("pbpaste").output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Standard base64 (RFC 4648, with padding), for OSC 52 and the status
/// reports (`program_status.rs`).
pub(crate) fn base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(TABLE[(n >> (18 - 6 * i) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::base64;

    #[test]
    fn base64_matches_rfc4648_vectors() {
        for (input, expected) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("fooba", "Zm9vYmE="),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(base64(input.as_bytes()), expected);
        }
    }
}
