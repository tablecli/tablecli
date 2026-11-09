//! Configuration directory resolution (ADR 0006), without extra crates.

use std::path::PathBuf;

/// `$TABLECLI_CONFIG_DIR`, else `$XDG_CONFIG_HOME/tablecli`, else
/// `~/.config/tablecli` (macOS and Linux) or `%APPDATA%\tablecli` (Windows).
pub fn config_dir() -> Option<PathBuf> {
    resolve(&|key| std::env::var_os(key))
}

/// `$TABLECLI_STATE_DIR`, else `$XDG_STATE_HOME/tablecli`, else
/// `~/.local/state/tablecli` (macOS and Linux) or `%LOCALAPPDATA%\tablecli`
/// (Windows). Holds history and other data that is not configuration.
pub fn state_dir() -> Option<PathBuf> {
    resolve_state(&|key| std::env::var_os(key))
}

fn resolve_state(env: &dyn Fn(&str) -> Option<std::ffi::OsString>) -> Option<PathBuf> {
    let non_empty = |key: &str| env(key).filter(|v| !v.is_empty()).map(PathBuf::from);
    if let Some(dir) = non_empty("TABLECLI_STATE_DIR") {
        return Some(dir);
    }
    if cfg!(windows) {
        return non_empty("LOCALAPPDATA").map(|d| d.join("tablecli"));
    }
    if let Some(xdg) = non_empty("XDG_STATE_HOME").filter(|p| p.is_absolute()) {
        return Some(xdg.join("tablecli"));
    }
    non_empty("HOME").map(|h| h.join(".local").join("state").join("tablecli"))
}

fn resolve(env: &dyn Fn(&str) -> Option<std::ffi::OsString>) -> Option<PathBuf> {
    let non_empty = |key: &str| env(key).filter(|v| !v.is_empty()).map(PathBuf::from);
    if let Some(dir) = non_empty("TABLECLI_CONFIG_DIR") {
        return Some(dir);
    }
    if cfg!(windows) {
        return non_empty("APPDATA").map(|d| d.join("tablecli"));
    }
    if let Some(xdg) = non_empty("XDG_CONFIG_HOME").filter(|p| p.is_absolute()) {
        return Some(xdg.join("tablecli"));
    }
    non_empty("HOME").map(|h| h.join(".config").join("tablecli"))
}

#[cfg(all(test, unix))]
mod tests {
    use std::collections::HashMap;
    use std::ffi::OsString;

    use super::*;

    fn with(vars: &[(&str, &str)]) -> Option<PathBuf> {
        let map: HashMap<String, OsString> = vars
            .iter()
            .map(|(k, v)| ((*k).to_owned(), OsString::from(v)))
            .collect();
        resolve(&|k| map.get(k).cloned())
    }

    #[test]
    fn precedence() {
        assert_eq!(
            with(&[("TABLECLI_CONFIG_DIR", "/x"), ("HOME", "/h")]),
            Some(PathBuf::from("/x"))
        );
        assert_eq!(
            with(&[("XDG_CONFIG_HOME", "/c"), ("HOME", "/h")]),
            Some(PathBuf::from("/c/tablecli"))
        );
        // Relative XDG paths are ignored, per the XDG spec.
        assert_eq!(
            with(&[("XDG_CONFIG_HOME", "rel"), ("HOME", "/h")]),
            Some(PathBuf::from("/h/.config/tablecli"))
        );
        assert_eq!(with(&[("TABLECLI_CONFIG_DIR", "")]), None);
    }

    #[test]
    fn state_dir_precedence() {
        let map: HashMap<String, OsString> = [("HOME", "/h")]
            .iter()
            .map(|(k, v)| ((*k).to_owned(), OsString::from(v)))
            .collect();
        assert_eq!(
            resolve_state(&|k| map.get(k).cloned()),
            Some(PathBuf::from("/h/.local/state/tablecli"))
        );
    }
}
