//! Query history: `history.toml` in the state directory.
//!
//! Each executed statement is *appended* as a `[[query]]` table — appending
//! TOML array-of-tables blocks keeps the file valid without rewriting it.
//! When the file grows past twice the retention limit it is compacted to the
//! newest entries (atomically).

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{Result, StoreError};

const FILE_NAME: &str = "history.toml";
/// Entries kept after compaction.
pub(crate) const RETAIN: usize = 1000;

/// One executed statement.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryEntry {
    /// Unix time in seconds.
    pub at: u64,
    /// Connection label it ran against.
    pub connection: String,
    /// The statement text.
    pub sql: String,
    /// Whether it succeeded.
    pub ok: bool,
    /// Duration in milliseconds.
    pub ms: u64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct File {
    #[serde(default)]
    query: Vec<HistoryEntry>,
}

/// The history file and its entries (oldest first).
#[derive(Debug, Clone)]
pub struct History {
    path: PathBuf,
    entries: Vec<HistoryEntry>,
}

impl History {
    /// Loads history from `dir`. A missing or unreadable file yields an empty
    /// history (history is a convenience, never a reason to fail).
    pub fn load(dir: &Path) -> Self {
        let path = dir.join(FILE_NAME);
        let entries = fs::read_to_string(&path)
            .ok()
            .and_then(|t| toml::from_str::<File>(&t).ok())
            .map(|f| f.query)
            .unwrap_or_default();
        Self { path, entries }
    }

    /// Entries, oldest first.
    pub fn entries(&self) -> &[HistoryEntry] {
        &self.entries
    }

    /// Appends an entry in memory and on disk.
    pub fn append(&mut self, entry: HistoryEntry) -> Result<()> {
        let io = |source| StoreError::Io {
            path: self.path.clone(),
            source,
        };
        if let Some(dir) = self.path.parent() {
            fs::create_dir_all(dir).map_err(io)?;
        }
        let block = toml::to_string(&File {
            query: vec![entry.clone()],
        })
        .map_err(|e| StoreError::Parse {
            path: self.path.clone(),
            message: e.to_string(),
        })?;
        let mut file = open_append(&self.path).map_err(io)?;
        file.write_all(b"\n").map_err(io)?;
        file.write_all(block.as_bytes()).map_err(io)?;
        self.entries.push(entry);
        if self.entries.len() > RETAIN * 2 {
            self.compact()?;
        }
        Ok(())
    }

    /// Rewrites the file with the newest [`RETAIN`] entries.
    fn compact(&mut self) -> Result<()> {
        let keep = self.entries.len().saturating_sub(RETAIN);
        self.entries.drain(..keep);
        let text = toml::to_string(&File {
            query: self.entries.clone(),
        })
        .map_err(|e| StoreError::Parse {
            path: self.path.clone(),
            message: e.to_string(),
        })?;
        let tmp = self.path.with_extension("toml.tmp");
        let io = |source| StoreError::Io {
            path: self.path.clone(),
            source,
        };
        fs::write(&tmp, text).map_err(io)?;
        fs::rename(&tmp, &self.path).map_err(io)
    }
}

#[cfg(unix)]
fn open_append(path: &Path) -> std::io::Result<fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(path)
}

#[cfg(not(unix))]
fn open_append(path: &Path) -> std::io::Result<fs::File> {
    fs::OpenOptions::new().create(true).append(true).open(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(i: u64) -> HistoryEntry {
        HistoryEntry {
            at: 1_700_000_000 + i,
            connection: "local".into(),
            sql: format!("select {i};\n-- with ''' quotes and \"\"\""),
            ok: i.is_multiple_of(2),
            ms: i,
        }
    }

    #[test]
    fn appends_reload_and_compacts() {
        let dir = std::env::temp_dir().join(format!(
            "tablecli-history-{}-{}",
            std::process::id(),
            crate::new_profile_id()
        ));
        let mut h = History::load(&dir);
        assert!(h.entries().is_empty());
        for i in 0..3 {
            h.append(entry(i)).expect("append");
        }
        let loaded = History::load(&dir);
        assert_eq!(loaded.entries(), &[entry(0), entry(1), entry(2)]);

        let mut h = loaded;
        for i in 3..(RETAIN as u64 * 2 + 2) {
            h.append(entry(i)).expect("append");
        }
        assert_eq!(h.entries().len(), RETAIN + 1);
        let reloaded = History::load(&dir);
        assert_eq!(reloaded.entries().len(), RETAIN + 1);
        assert_eq!(reloaded.entries().last(), h.entries().last());
        let _ = fs::remove_dir_all(dir);
    }
}
