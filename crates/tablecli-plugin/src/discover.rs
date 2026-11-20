//! Finding plugin executables (see `docs/plugins.md`).
//!
//! Candidates are files named `tablecli-<name>` (`.exe` on Windows) in, in
//! order: `$TABLECLI_PLUGIN_PATH`, `<config dir>/plugins`, and the directory
//! of the running `tablecli`. The first plugin with a given adapter id wins.

use std::path::{Path, PathBuf};

use crate::host::PluginAdapter;

/// Where plugins are looked for, in priority order.
pub fn plugin_dirs(config_dir: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::env::var_os("TABLECLI_PLUGIN_PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    if let Some(c) = config_dir {
        dirs.push(c.join("plugins"));
    }
    if let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|e| e.canonicalize().ok())
        .and_then(|e| e.parent().map(Path::to_path_buf))
    {
        dirs.push(dir);
    }
    dirs
}

/// Whether `path` looks like a plugin executable.
pub fn is_candidate(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let stem = if cfg!(windows) {
        match name.strip_suffix(".exe") {
            Some(s) => s,
            None => return false,
        }
    } else {
        name
    };
    let Some(rest) = stem.strip_prefix("tablecli-") else {
        return false;
    };
    // `tablecli-installer.sh`, `tablecli-x.toml`, … aren't plugins.
    if rest.is_empty() || rest.contains('.') {
        return false;
    }
    is_executable(path)
}

#[cfg(unix)]
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn is_executable(path: &Path) -> bool {
    path.is_file()
}

/// Plugin executables in `dirs`, in priority order, without duplicates.
pub fn candidates(dirs: &[PathBuf]) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        let mut found: Vec<PathBuf> = entries
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| is_candidate(p))
            .collect();
        found.sort();
        for p in found {
            let canonical = p.canonicalize().unwrap_or_else(|_| p.clone());
            if !out
                .iter()
                .any(|o| o.canonicalize().unwrap_or_else(|_| o.clone()) == canonical)
            {
                out.push(p);
            }
        }
    }
    out
}

/// Outcome of probing one candidate.
#[derive(Debug)]
pub enum Probe {
    /// A working plugin.
    Found(&'static PluginAdapter),
    /// Not usable; why (logged, shown by `tablecli --adapters`).
    Failed(PathBuf, String),
}

/// Probes every candidate in parallel (each answers `hello` or times out).
/// Results keep the priority order of `candidates`; a plugin serving
/// several adapters gives one `Found` per adapter.
pub fn discover(dirs: &[PathBuf]) -> Vec<Probe> {
    discover_with(dirs, &|_| None).0
}

/// Like [`discover`], but a candidate whose answer to `hello` is `known`
/// (kept from an earlier start, see [`PluginAdapter::hello`]) isn't
/// started: its adapters come from that answer. Also returns the answers
/// obtained by starting a plugin now, for the caller to keep. A known
/// answer that no longer parses is dropped and the plugin asked again.
pub fn discover_with(
    dirs: &[PathBuf],
    known: &dyn Fn(&Path) -> Option<serde_json::Value>,
) -> (Vec<Probe>, Vec<(PathBuf, serde_json::Value)>) {
    type Outcome = (Vec<Probe>, Option<(PathBuf, serde_json::Value)>);
    let ask = |exe: PathBuf| -> Outcome {
        match PluginAdapter::hello(&exe).and_then(|hello| {
            PluginAdapter::from_hello(&exe, &hello).map(|adapters| (adapters, hello))
        }) {
            Ok((adapters, hello)) => (
                adapters.into_iter().map(Probe::Found).collect(),
                Some((exe, hello)),
            ),
            Err(e) => (vec![Probe::Failed(exe, e)], None),
        }
    };
    // Known answers are read here; only the others cost a process, and
    // those start side by side.
    enum Pending {
        Done(Outcome),
        Asking(std::thread::JoinHandle<Outcome>),
    }
    let pending: Vec<Pending> = candidates(dirs)
        .into_iter()
        .map(|exe| {
            let adapters =
                known(&exe).and_then(|hello| PluginAdapter::from_hello(&exe, &hello).ok());
            match adapters {
                Some(adapters) => {
                    Pending::Done((adapters.into_iter().map(Probe::Found).collect(), None))
                }
                None => Pending::Asking(std::thread::spawn(move || ask(exe))),
            }
        })
        .collect();
    let mut probes = Vec::new();
    let mut fresh = Vec::new();
    for p in pending {
        let outcome = match p {
            Pending::Done(outcome) => Some(outcome),
            Pending::Asking(handle) => handle.join().ok(),
        };
        if let Some((found, hello)) = outcome {
            probes.extend(found);
            fresh.extend(hello);
        }
    }
    (probes, fresh)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn only_tablecli_executables_are_candidates() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("tablecli-plugins-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        for (name, exec) in [
            ("tablecli-duckdb", true),
            ("tablecli-notexec", false),
            ("tablecli-installer.sh", true),
            ("tablecli-", true),
            ("other-tool", true),
        ] {
            let p = dir.join(name);
            std::fs::write(&p, "#!/bin/sh\n").expect("write");
            let mode = if exec { 0o755 } else { 0o644 };
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(mode)).expect("chmod");
        }
        let names: Vec<_> = candidates(std::slice::from_ref(&dir))
            .into_iter()
            .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
            .collect();
        assert_eq!(names, vec!["tablecli-duckdb"]);
        // The same directory twice yields each plugin once.
        assert_eq!(candidates(&[dir.clone(), dir.clone()]).len(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }
}
