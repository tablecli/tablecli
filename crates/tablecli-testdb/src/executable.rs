//! Executables that tests write and then run (stand-in plugins, editors,
//! `ssh`).
//!
//! A file written with `std::fs::write` is open for writing in the test
//! process for a moment. Tests run on many threads, and one that starts a
//! process at that moment forks a child holding a copy of every descriptor,
//! that one included, until the child's `exec` closes it. Linux refuses to
//! run a file that any process has open for writing, so starting the new
//! executable then fails with "Text file busy" (`ETXTBSY`), once in a while.
//! [`write_executable`] writes the file from a separate short-lived process
//! instead: the descriptor never exists in the test process, so no other
//! thread can hand it on, whoever starts the file afterwards (the test, or
//! tablecli started by the test).

use std::path::Path;
use std::process::Command;

/// Writes `body` to `path` (replacing the file if it exists) and makes it
/// executable, without the test process ever holding it open for writing
/// (see the module's documentation). Panics if it can't: a test helper.
pub fn write_executable(path: &Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    let status = Command::new("sh")
        .args(["-c", "printf '%s' \"$2\" > \"$1\"", "sh"])
        .arg(path)
        .arg(body)
        .status()
        .expect("sh runs");
    assert!(status.success(), "writing {} failed", path.display());
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
        .expect("make the file executable");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_runs_and_rewrites() {
        let dir = std::env::temp_dir().join(format!("tablecli-testdb-exe-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        let exe = dir.join("say");
        // `%` and quotes are written as they are, not read as a format.
        let body = "#!/bin/sh\necho '100% \"first\"'\n";
        write_executable(&exe, body);
        assert_eq!(std::fs::read_to_string(&exe).expect("read"), body);
        let out = Command::new(&exe).output().expect("runs");
        assert_eq!(String::from_utf8_lossy(&out.stdout), "100% \"first\"\n");
        write_executable(&exe, "#!/bin/sh\necho second\n");
        let out = Command::new(&exe).output().expect("runs");
        assert_eq!(String::from_utf8_lossy(&out.stdout), "second\n");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
