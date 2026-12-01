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

    /// Applies `change` to the file as it is on disk now, not as it was
    /// read, and writes the result: a connection another instance, a hand
    /// edit or a `git pull` put in the file meanwhile is kept. Afterwards
    /// `self` holds what was written.
    ///
    /// Other saves of the same file (other processes, other threads) wait
    /// for this one, so two saves at the same moment both keep their
    /// change. A file that no longer parses is not overwritten: the error
    /// says so. Nothing is written when `change` fails.
    pub fn update<T>(&mut self, change: impl FnOnce(&mut Profiles) -> Result<T>) -> Result<T> {
        self.apply(None, change)
    }

    /// [`Self::update`], but only while the file's text is still `read`
    /// (`None`: there was no file). Otherwise nothing is written and the
    /// error is [`StoreError::Changed`]. For a file whose exact content
    /// matters, like a project's, which the user trusts as it was shown.
    pub fn update_if_unchanged<T>(
        &mut self,
        read: Option<&str>,
        change: impl FnOnce(&mut Profiles) -> Result<T>,
    ) -> Result<T> {
        self.apply(Some(read), change)
    }

    fn apply<T>(
        &mut self,
        expected: Option<Option<&str>>,
        change: impl FnOnce(&mut Profiles) -> Result<T>,
    ) -> Result<T> {
        let io = |source| StoreError::Io {
            path: self.path.clone(),
            source,
        };
        let dir = self.path.parent().ok_or(StoreError::NoConfigDir)?;
        fs::create_dir_all(dir).map_err(io)?;
        // Held until the end of this function (dropping it unlocks).
        let _lock = lock(dir).map_err(io)?;
        let now = match fs::read_to_string(&self.path) {
            Ok(text) => Some(text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(source) => return Err(io(source)),
        };
        if let Some(expected) = expected
            && expected != now.as_deref()
        {
            return Err(StoreError::Changed {
                path: self.path.clone(),
            });
        }
        let items = match &now {
            Some(text) => parse(&self.path, text).map_err(|e| match e {
                StoreError::Parse { path, message } => StoreError::Parse {
                    path,
                    message: format!(
                        "{message} (not saved, so that the file isn't overwritten: \
                         fix it, then save again)"
                    ),
                },
                other => other,
            })?,
            None => Vec::new(),
        };
        let mut fresh = Profiles {
            path: self.path.clone(),
            items,
        };
        let out = change(&mut fresh)?;
        fresh.write()?;
        *self = fresh;
        Ok(out)
    }

    /// The file's content as it is written.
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
    /// from a repository) is never followed. Called with the lock held.
    fn write(&self) -> Result<()> {
        let io = |source| StoreError::Io {
            path: self.path.clone(),
            source,
        };
        let dir = self.path.parent().ok_or(StoreError::NoConfigDir)?;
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

/// How long a save waits for another one of the same file to finish.
const LOCK_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

/// An exclusive lock for changing the connections file in `dir`, released
/// when the returned file is dropped (or the process ends, even by a
/// crash, so a lock is never left behind).
///
/// On Unix the folder itself is locked (`flock` on it), so nothing new
/// appears in it: a project's `.tablecli` is in a git repository. Windows
/// can't open a folder as a file, and uses a lock file next to
/// `connections.toml` instead.
fn lock(dir: &Path) -> std::io::Result<fs::File> {
    #[cfg(unix)]
    let file = fs::File::open(dir)?;
    #[cfg(not(unix))]
    let file = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join(format!(".{FILE_NAME}.lock")))?;
    let start = std::time::Instant::now();
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(fs::TryLockError::WouldBlock) if start.elapsed() < LOCK_WAIT => {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            Err(fs::TryLockError::WouldBlock) => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "another tablecli is saving this file; try again",
                ));
            }
            Err(fs::TryLockError::Error(e)) => return Err(e),
        }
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
        profiles.update(|f| f.upsert(p.clone())).expect("save");
        assert_eq!(profiles.list(), std::slice::from_ref(&p));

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
        profiles
            .update(|f| f.upsert(profile("local")))
            .expect("save");
        assert_eq!(fs::read_to_string(&victim).expect("victim"), "precious\n");
        assert_eq!(Profiles::load(&dir).expect("load").list().len(), 1);
        let _ = fs::remove_dir_all(dir);
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = Profiles::load(dir)
            .expect("load")
            .list()
            .iter()
            .map(|p| p.name.clone())
            .collect();
        names.sort();
        names
    }

    /// Two instances loaded from one file, a change saved from each: both
    /// changes are in the file, and each instance sees the other's.
    #[test]
    fn two_instances_keep_each_others_changes() {
        let dir = temp_dir("two");
        let mut a = Profiles::load(&dir).expect("a");
        let mut b = Profiles::load(&dir).expect("b");
        let gone = profile("to remove");
        a.update(|f| f.upsert(gone.clone())).expect("a adds");
        a.update(|f| f.upsert(profile("from a"))).expect("a adds");
        b.update(|f| f.upsert(profile("from b"))).expect("b adds");
        assert_eq!(names(&dir), ["from a", "from b", "to remove"]);
        assert_eq!(b.list().len(), 3, "b now holds the file as written");
        // A removal removes that one only; a's later change keeps it removed.
        b.update(|f| Ok(f.remove(&gone.id))).expect("b removes");
        a.update(|f| f.upsert(profile("again from a")))
            .expect("a adds");
        assert_eq!(names(&dir), ["again from a", "from a", "from b"]);
        // A name the other instance took meanwhile is refused, and nothing
        // is written.
        let before = fs::read_to_string(dir.join(FILE_NAME)).expect("read");
        let mut c = Profiles::from_text(&dir, None).expect("c");
        assert!(c.update(|f| f.upsert(profile("FROM B"))).is_err());
        assert_eq!(
            fs::read_to_string(dir.join(FILE_NAME)).expect("read"),
            before
        );
        let _ = fs::remove_dir_all(dir);
    }

    /// A file that no longer parses is not overwritten by a save.
    #[test]
    fn an_unparseable_file_is_not_overwritten() {
        let dir = temp_dir("broken");
        let mut a = Profiles::load(&dir).expect("load");
        let broken = "version = 1\n[[connection]\nname = \"half an edit\"\n";
        fs::write(dir.join(FILE_NAME), broken).expect("hand edit");
        let err = a
            .update(|f| f.upsert(profile("new")))
            .expect_err("refused")
            .to_string();
        assert!(err.contains("not saved"), "{err}");
        assert_eq!(
            fs::read_to_string(dir.join(FILE_NAME)).expect("read"),
            broken
        );
        // Written by a newer tablecli: not overwritten either.
        fs::write(dir.join(FILE_NAME), "version = 99\n").expect("newer");
        assert!(a.update(|f| f.upsert(profile("new"))).is_err());
        assert_eq!(
            fs::read_to_string(dir.join(FILE_NAME)).expect("read"),
            "version = 99\n"
        );
        let _ = fs::remove_dir_all(dir);
    }

    /// `update_if_unchanged` writes only over the text it was given.
    #[test]
    fn a_file_that_must_not_change_is_compared_first() {
        let dir = temp_dir("unchanged");
        let mut a = Profiles::load(&dir).expect("load");
        // No file then, none now.
        a.update_if_unchanged(None, |f| f.upsert(profile("one")))
            .expect("first");
        let written = fs::read_to_string(dir.join(FILE_NAME)).expect("read");
        a.update_if_unchanged(Some(&written), |f| f.upsert(profile("two")))
            .expect("unchanged");
        // Changed underneath: refused, nothing written, nothing applied.
        let pulled = format!(
            "{}\n# pulled\n",
            fs::read_to_string(dir.join(FILE_NAME)).expect("read")
        );
        fs::write(dir.join(FILE_NAME), &pulled).expect("pull");
        let before = a.list().len();
        let err = a
            .update_if_unchanged(Some(&written), |f| f.upsert(profile("three")))
            .expect_err("changed");
        assert!(matches!(err, StoreError::Changed { .. }), "{err}");
        assert_eq!(
            fs::read_to_string(dir.join(FILE_NAME)).expect("read"),
            pulled
        );
        assert_eq!(a.list().len(), before);
        // A file that appeared, or disappeared, counts as changed.
        assert!(a.update_if_unchanged(None, |_| Ok(())).is_err());
        fs::remove_file(dir.join(FILE_NAME)).expect("rm");
        assert!(a.update_if_unchanged(Some(&pulled), |_| Ok(())).is_err());
        assert!(!dir.join(FILE_NAME).exists());
        let _ = fs::remove_dir_all(dir);
    }

    /// Threads, each with the profiles it loaded at the start, saving
    /// different connections many times at once: none is lost.
    #[test]
    fn saves_at_the_same_moment_lose_nothing() {
        const THREADS: usize = 6;
        const SAVES: usize = 40;
        let dir = temp_dir("race");
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(THREADS));
        let handles: Vec<_> = (0..THREADS)
            .map(|t| {
                let dir = dir.clone();
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    let mut mine = Profiles::load(&dir).expect("load");
                    barrier.wait();
                    for i in 0..SAVES {
                        // Six threads saving without a pause: one can
                        // wait longer for its turn than a save is willing
                        // to (seen on Windows). It is told so, nothing is
                        // written, and here it tries again.
                        loop {
                            match mine.update(|f| f.upsert(profile(&format!("t{t}-{i}")))) {
                                Ok(()) => break,
                                Err(StoreError::Io { source, .. })
                                    if source.kind() == std::io::ErrorKind::TimedOut => {}
                                Err(e) => panic!("save: {e:?}"),
                            }
                        }
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().expect("thread");
        }
        assert_eq!(names(&dir).len(), THREADS * SAVES);
        // No temporary file left behind. Where the lock is a file of its
        // own (not Unix, see `lock`), that one stays.
        let lock_file = format!(".{FILE_NAME}.lock");
        let left: Vec<_> = fs::read_dir(&dir)
            .expect("dir")
            .flatten()
            .map(|e| e.file_name())
            .filter(|n| n != FILE_NAME)
            .filter(|n| cfg!(unix) || n.to_string_lossy() != lock_file)
            .collect();
        assert!(left.is_empty(), "{left:?}");
        let _ = fs::remove_dir_all(dir);
    }
}
