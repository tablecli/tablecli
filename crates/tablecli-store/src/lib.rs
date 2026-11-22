//! Saved connection profiles and secret storage for tablecli.
//!
//! - [`Profiles`]: `connections.toml` in the config directory (ADR 0006).
//!   Never contains secrets; written atomically with `0600` permissions.
//! - [`SecretStore`]: where secret option values live (ADR 0005): the OS store
//!   ([`OsKeyringStore`]: macOS Keychain, Windows Credential Manager, Linux
//!   Secret Service), or memory when none is available.
//! - [`Settings`]: `settings.toml`, hand-edited preferences (theme, …).
//! - [`StateDb`]: `state.db` (SQLite) in the state directory for data that is
//!   not configuration: query history now, caches and session state later
//!   (ADR 0008).

mod paths;
pub mod private;
mod profiles;
mod secrets;
mod settings;
mod state;

pub use paths::{config_dir, state_dir};
pub use profiles::{Profile, Profiles, new_profile_id};
pub use secrets::{MemoryStore, SecretStore, default_secret_store};
pub use settings::{KeyList, KeyPreset, Settings, ThemeChoice};
pub use state::{HistoryEntry, RecentConnection, SavedQuery, SavedTab, StateDb, connection_key};

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
pub use secrets::OsKeyringStore;

/// Errors from the store.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    /// Reading or writing a file failed.
    #[error("{path}: {source}")]
    Io {
        /// The file involved.
        path: std::path::PathBuf,
        /// The underlying error.
        source: std::io::Error,
    },
    /// `connections.toml` is not valid.
    #[error("{path}: {message}")]
    Parse {
        /// The file involved.
        path: std::path::PathBuf,
        /// What is wrong.
        message: String,
    },
    /// A file whose exact content matters changed on disk since it was
    /// read; it was not written.
    #[error("{path} changed since tablecli read it")]
    Changed {
        /// The file involved.
        path: std::path::PathBuf,
    },
    /// No configuration directory could be determined.
    #[error("cannot determine the configuration directory (set TABLECLI_CONFIG_DIR)")]
    NoConfigDir,
    /// The state database failed.
    #[error("state database: {0}")]
    State(String),
    /// The secret store failed.
    #[error("secret store: {0}")]
    Secret(String),
}

/// Result alias using [`StoreError`].
pub type Result<T, E = StoreError> = std::result::Result<T, E>;
