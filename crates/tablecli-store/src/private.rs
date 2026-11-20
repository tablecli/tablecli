//! Files and folders only their owner can read.
//!
//! The state directory holds the SQL history, tab contents, the log and
//! crash reports. On Unix the directory is `0700` and its files are `0600`,
//! set when created and corrected when an existing one is opened. Windows
//! keeps the user profile's own access rules, so these are plain file
//! operations there.

use std::fs;
use std::io;
use std::path::Path;

/// Creates `dir` (and its parents) if needed and makes `dir` itself
/// owner-only (`0700` on Unix).
pub fn create_private_dir(dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    set_mode(dir, 0o700)
}

/// Opens `path` for writing, creating it owner-only (`0600` on Unix) and
/// truncating it; an existing file's mode is corrected.
pub fn create_private_file(path: &Path) -> io::Result<fs::File> {
    let file = options()
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)?;
    set_mode(path, 0o600)?;
    Ok(file)
}

/// Creates a new owner-only file at `path`; fails if anything is already
/// there, so a file or link planted at that path is never written through.
pub fn create_new_private_file(path: &Path) -> io::Result<fs::File> {
    options().write(true).create_new(true).open(path)
}

/// Makes an existing file owner-only (`0600` on Unix); a missing file is
/// not an error.
pub fn make_private(path: &Path) -> io::Result<()> {
    match set_mode(path, 0o600) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

#[cfg(unix)]
fn options() -> fs::OpenOptions {
    use std::os::unix::fs::OpenOptionsExt;
    let mut o = fs::OpenOptions::new();
    o.mode(0o600);
    o
}

#[cfg(not(unix))]
fn options() -> fs::OpenOptions {
    fs::OpenOptions::new()
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let current = fs::metadata(path)?.permissions().mode() & 0o777;
    if current == mode {
        return Ok(());
    }
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
}

#[cfg(not(unix))]
fn set_mode(path: &Path, _mode: u32) -> io::Result<()> {
    fs::metadata(path).map(|_| ())
}

/// The permission bits of `path` (tests).
#[cfg(all(test, unix))]
pub(crate) fn mode(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path).expect("metadata").permissions().mode() & 0o777
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    fn temp(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "tablecli-private-{name}-{}-{}",
            std::process::id(),
            crate::new_profile_id()
        ))
    }

    #[test]
    fn directories_and_files_are_owner_only() {
        let dir = temp("dir");
        create_private_dir(&dir.join("state")).expect("dir");
        assert_eq!(mode(&dir.join("state")), 0o700);

        let file = dir.join("state").join("a.log");
        fs::write(&file, "old").expect("write");
        fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).expect("chmod");
        drop(create_private_file(&file).expect("open"));
        assert_eq!(mode(&file), 0o600);
        assert_eq!(fs::read_to_string(&file).expect("read"), "", "truncated");

        let fresh = dir.join("state").join("b.txt");
        drop(create_new_private_file(&fresh).expect("new"));
        assert_eq!(mode(&fresh), 0o600);
        assert!(create_new_private_file(&fresh).is_err(), "never reused");

        make_private(&dir.join("missing")).expect("missing is fine");
        let _ = fs::remove_dir_all(dir);
    }
}
