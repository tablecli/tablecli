//! Saved connection profiles and secret storage for tablecli.
//!
//! - [`Profiles`]: `connections.toml` in the config directory (ADR 0006).
//!   Never contains secrets; written atomically with `0600` permissions.
//! - [`SecretStore`]: where secret option values live (ADR 0005). On macOS the
//!   login Keychain ([`KeychainStore`]); elsewhere, for now, memory only.
//! - [`History`]: executed statements, in the state directory.

mod history;
mod paths;
mod profiles;
mod secrets;

pub use history::{History, HistoryEntry};
pub use paths::{config_dir, state_dir};
pub use profiles::{Profile, Profiles, new_profile_id};
pub use secrets::{MemoryStore, SecretStore, default_secret_store};

#[cfg(target_os = "macos")]
pub use secrets::KeychainStore;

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
    /// No configuration directory could be determined.
    #[error("cannot determine the configuration directory (set TABLECLI_CONFIG_DIR)")]
    NoConfigDir,
    /// The secret store failed.
    #[error("secret store: {0}")]
    Secret(String),
}

/// Result alias using [`StoreError`].
pub type Result<T, E = StoreError> = std::result::Result<T, E>;
