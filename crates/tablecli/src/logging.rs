//! File logging with `tracing` (milestone 5.2).
//!
//! A terminal UI owns the screen, so logs go to `<state dir>/tablecli.log`
//! (truncated at each start). Logging is off unless asked for, with
//! `--log <filter>`, `TABLECLI_LOG` or `RUST_LOG`. A bare level (`debug`)
//! applies to tablecli's own crates, with drivers kept at `warn`. A full
//! filter (`info,tokio_postgres=debug`) is used as written.
//!
//! What is logged: startup, connections opened and closed (adapter and label,
//! never options or secrets), statement timings and row counts (never SQL
//! text or values), errors, slow redraws and panics.

use std::path::PathBuf;
use std::str::FromStr;
use std::sync::Mutex;

use tracing_subscriber::filter::Targets;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

/// Where the log goes (whether or not logging is on).
pub(crate) fn log_path() -> Option<PathBuf> {
    tablecli_store::state_dir().map(|d| d.join("tablecli.log"))
}

/// The filter from `--log`, else `TABLECLI_LOG`, else `RUST_LOG`.
fn requested(flag: Option<&str>) -> Option<String> {
    flag.map(str::to_owned)
        .or_else(|| std::env::var("TABLECLI_LOG").ok())
        .or_else(|| std::env::var("RUST_LOG").ok())
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty() && s != "off")
}

/// `debug` → tablecli's crates at debug, everything else at warn; anything
/// with a `=` or `,` is a full filter.
fn filter_spec(requested: &str) -> String {
    if requested.contains(['=', ',']) {
        requested.to_owned()
    } else {
        // Targets match by prefix, so `tablecli` covers every tablecli_* crate.
        format!("warn,tablecli={requested}")
    }
}

/// Starts logging if requested. Returns the log file's path, or an error
/// message to show (logging never stops the app from starting).
pub(crate) fn init(flag: Option<&str>) -> Result<Option<PathBuf>, String> {
    let Some(requested) = requested(flag) else {
        return Ok(None);
    };
    let filter = Targets::from_str(&filter_spec(&requested))
        .map_err(|e| format!("invalid log filter {requested:?}: {e}"))?;
    let path = log_path().ok_or("no state directory for the log file")?;
    let file = open_log(&path)?;
    let layer = tracing_subscriber::fmt::layer()
        .with_ansi(false)
        .with_target(true)
        .with_writer(Mutex::new(file));
    tracing_subscriber::registry()
        .with(layer.with_filter(filter))
        .try_init()
        .map_err(|e| e.to_string())?;
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        os = std::env::consts::OS,
        arch = std::env::consts::ARCH,
        builtin_adapters = %crate::registry::builtin_ids(),
        "tablecli starting"
    );
    Ok(Some(path))
}

use tracing_subscriber::Layer as _;

/// Creates (truncating) the log file, readable by the user only, in a
/// private state directory.
fn open_log(path: &std::path::Path) -> Result<std::fs::File, String> {
    use tablecli_store::private;
    if let Some(dir) = path.parent() {
        private::create_private_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    private::create_private_file(path).map_err(|e| format!("{}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bare_levels_target_our_crates() {
        assert_eq!(filter_spec("debug"), "warn,tablecli=debug");
        assert_eq!(
            filter_spec("info,tokio_postgres=debug"),
            "info,tokio_postgres=debug"
        );
        let t = Targets::from_str(&filter_spec("debug")).expect("valid");
        assert!(t.would_enable("tablecli_postgres::connection", &tracing::Level::DEBUG));
        assert!(!t.would_enable("tokio_postgres::query", &tracing::Level::DEBUG));
        assert!(t.would_enable("tokio_postgres::query", &tracing::Level::WARN));
    }

    #[cfg(unix)]
    #[test]
    fn log_file_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!(
            "tablecli-log-{}-{}",
            std::process::id(),
            tablecli_store::new_profile_id()
        ));
        let path = dir.join("tablecli.log");
        let mode = |p: &std::path::Path| {
            std::fs::metadata(p).expect("metadata").permissions().mode() & 0o777
        };
        drop(open_log(&path).expect("created"));
        assert_eq!(mode(&path), 0o600);
        assert_eq!(mode(&dir), 0o700);
        // A log left by an older version, readable by everyone.
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).expect("chmod");
        drop(open_log(&path).expect("reopened"));
        assert_eq!(mode(&path), 0o600);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn off_and_empty_mean_no_logging() {
        assert_eq!(requested(Some("off")), None);
        assert_eq!(requested(Some("  ")), None);
        assert_eq!(requested(Some("debug")).as_deref(), Some("debug"));
    }
}
