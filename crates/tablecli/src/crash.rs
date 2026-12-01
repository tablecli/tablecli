//! Crash reports (milestone 5.1).
//!
//! The panic hook in [`crate::terminal`] restores the terminal, then calls
//! [`report`]. Debug builds print the panic with a full backtrace (what
//! `better-panic` gives). Release builds print a short apology and the path
//! of a report file in the state directory, which users can attach to an
//! issue (what `human-panic` does, without its dependencies; optimised
//! backtraces are mostly useful to us, not on screen).
//!
//! Reports contain the version, platform, panic message, location and
//! backtrace — never connection settings or secrets, which our code never
//! formats into panic messages (CLAUDE.md rule 7).

use std::backtrace::Backtrace;
use std::panic::PanicHookInfo;
use std::path::{Path, PathBuf};

const ISSUES_URL: &str = "https://github.com/tablecli/tablecli/issues";

/// Prints (debug) or saves and summarises (release) a panic.
pub(crate) fn report(info: &PanicHookInfo<'_>) {
    let message = panic_message(info);
    let location = info
        .location()
        .map_or_else(|| "unknown location".to_owned(), ToString::to_string);
    let backtrace = Backtrace::force_capture();
    tracing::error!(%location, "panic: {message}");

    if cfg!(debug_assertions) {
        eprintln!("tablecli panicked at {location}:\n{message}\n\n{backtrace}");
        return;
    }
    let text = format_report(&message, &location, &backtrace.to_string());
    let saved = tablecli_store::state_dir().and_then(|dir| write_report(&dir, &text).ok());
    eprintln!("{}", summary(&message, &location, saved.as_deref()));
}

fn panic_message(info: &PanicHookInfo<'_>) -> String {
    let payload = info.payload();
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_owned()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "(no message)".to_owned()
    }
}

/// The report file's contents.
fn format_report(message: &str, location: &str, backtrace: &str) -> String {
    format!(
        "tablecli crash report\n\
         \n\
         version:  {}\n\
         platform: {} {}\n\
         adapters: {}\n\
         location: {location}\n\
         message:  {message}\n\
         \n\
         backtrace:\n{backtrace}\n",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH,
        crate::registry::adapters()
            .iter()
            .map(|a| a.info().id)
            .collect::<Vec<_>>()
            .join(", "),
    )
}

/// Writes `crash-<unix seconds>.txt` in `dir` (created if needed), readable
/// by the user only.
fn write_report(dir: &Path, text: &str) -> std::io::Result<PathBuf> {
    use std::io::Write as _;
    use tablecli_store::private;
    private::create_private_dir(dir)?;
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let path = dir.join(format!("crash-{secs}.txt"));
    private::create_private_file(&path)?.write_all(text.as_bytes())?;
    Ok(path)
}

/// What the user sees after a crash in a release build.
fn summary(message: &str, location: &str, saved: Option<&Path>) -> String {
    let report = match saved {
        Some(path) => format!(
            "A crash report was saved to:\n  {}\n\nPlease open an issue at {ISSUES_URL}\nand attach it. It contains no passwords or connection settings, but\ncheck it first: the message may mention table or file names.",
            path.display()
        ),
        None => format!("Please open an issue at {ISSUES_URL} with the message below."),
    };
    format!("\ntablecli crashed — sorry about that.\n\n{report}\n\n  {message}\n  at {location}\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_has_version_platform_and_message() {
        let text = format_report("boom", "src/app.rs:1:2", "0: main");
        assert!(text.contains(env!("CARGO_PKG_VERSION")));
        assert!(text.contains(std::env::consts::OS));
        assert!(text.contains("message:  boom"));
        assert!(text.contains("location: src/app.rs:1:2"));
        assert!(text.ends_with("0: main\n"));
    }

    #[test]
    fn report_is_written_and_summarised() {
        let dir = std::env::temp_dir().join(format!(
            "tablecli-crash-{}-{}",
            std::process::id(),
            tablecli_store::new_profile_id()
        ));
        let path = write_report(&dir, "report").expect("written");
        assert_eq!(std::fs::read_to_string(&path).expect("read"), "report");
        let s = summary("boom", "here", Some(&path));
        assert!(s.contains(&path.display().to_string()) && s.contains(ISSUES_URL));
        assert!(summary("boom", "here", None).contains("message below"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| std::fs::metadata(p).expect("meta").permissions().mode() & 0o777;
            assert_eq!(mode(&path), 0o600);
            assert_eq!(mode(&dir), 0o700);
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}
