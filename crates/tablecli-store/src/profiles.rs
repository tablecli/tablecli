//! `connections.toml`: saved connection profiles.
//!
//! ```toml
//! version = 1
//!
//! [[connection]]
//! id = "8f3c…"
//! name = "local postgres"
//! adapter = "postgres"
//!
//! [connection.options]
//! host = "localhost"
//! user = "me"
//! ```

use std::collections::hash_map::RandomState;
use std::fs;
use std::hash::{BuildHasher, Hasher};
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tablecli_core::OptionValues;

use crate::{Result, StoreError};

/// Current file format version.
const VERSION: u32 = 1;
const FILE_NAME: &str = "connections.toml";

/// A saved connection. Secret option values are *not* part of it; they live in
/// the [`crate::SecretStore`] under `(id, option key)`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    /// Stable random id; keys secrets, so renaming never touches them.
    pub id: String,
    /// Display name, unique among profiles (case-insensitive).
    pub name: String,
    /// Adapter id (`postgres`, `sqlite`, …).
    pub adapter: String,
    /// Non-secret option values.
    #[serde(default)]
    pub options: OptionValues,
    /// Command whose output is the password (e.g. `pass show db/prod`);
    /// used instead of a stored secret. Nothing is stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password_command: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
struct File {
    version: u32,
    #[serde(default, rename = "connection")]
    connections: Vec<Profile>,
}

const HEADER: &str =
    "# tablecli saved connections. Secrets are stored in the OS keychain, not here.\n\n";

/// The saved profiles and the file they belong to.
#[derive(Debug, Clone)]
pub struct Profiles {
    path: PathBuf,
    items: Vec<Profile>,
}

impl Profiles {
    /// Loads `connections.toml` from `dir`; a missing file means no profiles.
    pub fn load(dir: &Path) -> Result<Self> {
        let path = dir.join(FILE_NAME);
        let items = match fs::read_to_string(&path) {
            Ok(text) => parse(&path, &text)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(source) => return Err(StoreError::Io { path, source }),
        };
        Ok(Self { path, items })
    }

    /// Profiles of `connections.toml` in `dir`, parsed from `text` (the
    /// file's content read by the caller, so what it checks is what is
    /// used); `None` means no file.
    pub fn from_text(dir: &Path, text: Option<&str>) -> Result<Self> {
        let path = dir.join(FILE_NAME);
        let items = match text {
            Some(text) => parse(&path, text)?,
            None => Vec::new(),
        };
        Ok(Self { path, items })
    }

    /// The profiles, in file order.
    pub fn list(&self) -> &[Profile] {
        &self.items
    }

    /// Looks up a profile by id.
    pub fn get(&self, id: &str) -> Option<&Profile> {
        self.items.iter().find(|p| p.id == id)
    }

    /// Looks up a profile by name (case-insensitive).
    pub fn find_by_name(&self, name: &str) -> Option<&Profile> {
        self.items
            .iter()
            .find(|p| p.name.eq_ignore_ascii_case(name))
    }

    /// Inserts or replaces (by id) a profile. Returns an error if another
    /// profile already uses the name.
    pub fn upsert(&mut self, profile: Profile) -> Result<()> {
        if self
            .items
            .iter()
            .any(|p| p.id != profile.id && p.name.eq_ignore_ascii_case(&profile.name))
        {
            return Err(StoreError::Parse {
                path: self.path.clone(),
                message: format!("a connection named \"{}\" already exists", profile.name),
            });
        }
        match self.items.iter_mut().find(|p| p.id == profile.id) {
            Some(existing) => *existing = profile,
            None => self.items.push(profile),
        }
        Ok(())
    }

    /// Removes a profile by id, returning it.
    pub fn remove(&mut self, id: &str) -> Option<Profile> {
        let pos = self.items.iter().position(|p| p.id == id)?;
        Some(self.items.remove(pos))
    }

    /// The file's content as [`Self::save`] writes it.
    pub fn text(&self) -> Result<String> {
        let body = toml::to_string_pretty(&File {
            version: VERSION,
            connections: self.items.clone(),
        })
        .map_err(|e| StoreError::Parse {
            path: self.path.clone(),
            message: e.to_string(),
        })?;
        Ok(format!("{HEADER}{body}"))
    }

    /// Writes the file atomically: a temporary file in the same directory
    /// (mode `0600` on Unix), flushed and synced, then renamed over the old
    /// one. A crash never leaves a half-written file.
    ///
    /// The temporary file has a name nobody can guess and is created new,
    /// so a link planted in the directory (a project's `.tablecli` comes
    /// from a repository) is never followed.
    pub fn save(&self) -> Result<()> {
        let io = |source| StoreError::Io {
            path: self.path.clone(),
            source,
        };
        let dir = self.path.parent().ok_or(StoreError::NoConfigDir)?;
        fs::create_dir_all(dir).map_err(io)?;
        let text = self.text()?;
        let tmp = dir.join(format!(
            ".{FILE_NAME}.{}.{}.tmp",
            std::process::id(),
            new_profile_id()
        ));
        let result = (|| {
            let mut file = open_private(&tmp)?;
            file.write_all(text.as_bytes())?;
            file.sync_all()?;
            fs::rename(&tmp, &self.path)
        })();
        if result.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        result.map_err(io)
    }
}

/// A new file (never an existing one, nor a link's target) at `path`,
/// readable by the user only on Unix.
#[cfg(unix)]
fn open_private(path: &Path) -> std::io::Result<fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
}

#[cfg(not(unix))]
fn open_private(path: &Path) -> std::io::Result<fs::File> {
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
}

fn parse(path: &Path, text: &str) -> Result<Vec<Profile>> {
    let file: File = toml::from_str(text).map_err(|e| StoreError::Parse {
        path: path.to_owned(),
        message: e.to_string(),
    })?;
    if file.version > VERSION {
        return Err(StoreError::Parse {
            path: path.to_owned(),
            message: format!(
                "written by a newer tablecli (format version {}, this build reads {VERSION})",
                file.version
            ),
        });
    }
    Ok(file.connections)
}

/// A random 128-bit id as 32 hex characters. Uses the OS-seeded keys of
/// `RandomState` instead of a random-number crate.
pub fn new_profile_id() -> String {
    let mut out = String::with_capacity(32);
    for _ in 0..2 {
        let mut h = RandomState::new().build_hasher();
        h.write_u128(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos()),
        );
        out.push_str(&format!("{:016x}", h.finish()));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tablecli-store-{name}-{}-{}",
            std::process::id(),
            new_profile_id()
        ));
        fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    fn profile(name: &str) -> Profile {
        let mut options = OptionValues::new();
        options.insert("host".into(), "localhost".into());
        Profile {
            id: new_profile_id(),
            name: name.into(),
            adapter: "postgres".into(),
            options,
            password_command: None,
        }
    }

    #[test]
    fn round_trips_through_the_file() {
        let dir = temp_dir("roundtrip");
        let mut profiles = Profiles::load(&dir).expect("empty load");
        assert!(profiles.list().is_empty());
        let p = profile("local");
        profiles.upsert(p.clone()).expect("upsert");
        profiles.save().expect("save");

        let loaded = Profiles::load(&dir).expect("load");
        assert_eq!(loaded.list(), std::slice::from_ref(&p));
        assert_eq!(loaded.find_by_name("LOCAL").map(|x| &x.id), Some(&p.id));
        let text = fs::read_to_string(dir.join(FILE_NAME)).expect("read");
        assert!(text.contains("[[connection]]"), "{text}");
        assert!(text.starts_with("# tablecli saved connections"));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(dir.join(FILE_NAME))
                .expect("meta")
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn names_are_unique_and_upsert_replaces() {
        let dir = temp_dir("unique");
        let mut profiles = Profiles::load(&dir).expect("load");
        let mut a = profile("a");
        profiles.upsert(a.clone()).expect("a");
        assert!(profiles.upsert(profile("A")).is_err());
        a.name = "renamed".into();
        profiles.upsert(a.clone()).expect("rename");
        assert_eq!(profiles.list().len(), 1);
        assert_eq!(
            profiles.remove(&a.id).map(|p| p.name),
            Some("renamed".into())
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn rejects_newer_versions_and_garbage() {
        let path = Path::new("connections.toml");
        assert!(parse(path, "version = 99\n").is_err());
        assert!(parse(path, "not toml [").is_err());
        assert!(parse(path, "version = 1\n").expect("empty").is_empty());
    }

    #[test]
    fn ids_are_unique_hex() {
        let a = new_profile_id();
        let b = new_profile_id();
        assert_eq!(a.len(), 32);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
    }

    /// The temporary file a save writes first is created new: a link a
    /// repository planted at its name (a project's `.tablecli` comes from
    /// one) is not followed.
    #[cfg(unix)]
    #[test]
    fn a_link_at_the_temporary_name_is_not_followed() {
        let dir = temp_dir("tmp-link");
        let victim = dir.join("victim");
        fs::write(&victim, "precious\n").expect("victim");
        std::os::unix::fs::symlink(
            &victim,
            dir.join(format!(".{FILE_NAME}.{}.tmp", std::process::id())),
        )
        .expect("link");
        let mut profiles = Profiles::load(&dir).expect("load");
        profiles.upsert(profile("local")).expect("upsert");
        profiles.save().expect("save");
        assert_eq!(fs::read_to_string(&victim).expect("victim"), "precious\n");
        assert_eq!(Profiles::load(&dir).expect("load").list().len(), 1);
        let _ = fs::remove_dir_all(dir);
    }
}
