//! User settings: `settings.toml` in the config directory.
//!
//! Hand-edited preferences (unlike `connections.toml`, which the app writes).
//! Every key is optional and unknown keys are rejected, so a typo is reported
//! instead of silently ignored. A missing file means defaults.
//!
//! ```toml
//! # ~/.config/tablecli/settings.toml
//! theme = "auto"   # "auto" (follow the terminal), "dark", "light" or a preset
//!
//! [colors]          # override any colour of the theme by name
//! keyword = "#c678dd"
//! selection = "238"
//! ```

use std::fs;
use std::path::Path;

use serde::Deserialize;

use crate::{Result, StoreError};

const FILE_NAME: &str = "settings.toml";

/// Colour theme choice.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub enum ThemeChoice {
    /// Detect from the terminal's background colour.
    #[default]
    Auto,
    /// Dark backgrounds.
    Dark,
    /// Light backgrounds.
    Light,
    /// A bundled preset by name (`nord`); the app checks the name.
    Preset(String),
}

impl std::str::FromStr for ThemeChoice {
    type Err = String;

    fn from_str(s: &str) -> std::result::Result<Self, Self::Err> {
        let name = s.trim().to_ascii_lowercase();
        Ok(match name.as_str() {
            "auto" => Self::Auto,
            "dark" => Self::Dark,
            "light" => Self::Light,
            "" => return Err("empty theme name".into()),
            _ => Self::Preset(name),
        })
    }
}

impl TryFrom<String> for ThemeChoice {
    type Error = String;

    fn try_from(s: String) -> std::result::Result<Self, Self::Error> {
        s.parse()
    }
}

/// Built-in key sets (`key_preset`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum KeyPreset {
    /// tablecli's keys: NORMAL and INSERT modes in the editor.
    #[default]
    Default,
    /// No modes: the editor always types; Ctrl and function keys for the
    /// rest, like GUI editors.
    Modeless,
}

impl std::str::FromStr for KeyPreset {
    type Err = String;

    fn from_str(s: &str) -> std::result::Result<Self, Self::Err> {
        match s.to_ascii_lowercase().as_str() {
            "default" => Ok(Self::Default),
            "modeless" => Ok(Self::Modeless),
            other => Err(format!(
                "unknown key preset {other:?} (default or modeless)"
            )),
        }
    }
}

/// Contents of `settings.toml`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    /// Colour theme.
    #[serde(default)]
    pub theme: ThemeChoice,
    /// Cancel a statement that runs longer than this many seconds (0 or
    /// absent: no limit). `--timeout` overrides it.
    #[serde(default)]
    pub query_timeout: Option<u64>,
    /// Spaces per indent level and per Tab in the editor (default 4).
    #[serde(default)]
    pub tab_width: Option<u8>,
    /// The built-in key set; `[keys]` applies on top of it.
    #[serde(default)]
    pub key_preset: KeyPreset,
    /// Extra key bindings: action name → key or keys (`format_sql = "="`).
    #[serde(default)]
    pub keys: std::collections::BTreeMap<String, KeyList>,
    /// Colour overrides on top of the theme: name → colour (`#rrggbb`, a
    /// 256-colour number, a colour name, or `fg on bg`).
    #[serde(default)]
    pub colors: std::collections::BTreeMap<String, String>,
    /// Tell the terminal what tablecli is doing (OSC 7501 status reports;
    /// absent: yes). `false` for a terminal that shows the sequence
    /// instead of ignoring it.
    #[serde(default)]
    pub status_reports: Option<bool>,
}

/// One key or several, as written in `[keys]`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum KeyList {
    One(String),
    Many(Vec<String>),
}

impl Settings {
    /// Whether status reports are written to the terminal
    /// (`status_reports`, on unless set to `false`).
    pub fn status_reports(&self) -> bool {
        self.status_reports != Some(false)
    }

    /// Loads `settings.toml` from `dir`; defaults when it doesn't exist.
    pub fn load(dir: &Path) -> Result<Self> {
        let path = dir.join(FILE_NAME);
        match fs::read_to_string(&path) {
            Ok(text) => toml::from_str(&text).map_err(|e| StoreError::Parse {
                path,
                message: e.to_string(),
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(source) => Err(StoreError::Io { path, source }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_theme_and_rejects_typos() {
        let s: Settings = toml::from_str(r#"theme = "light""#).expect("valid");
        assert_eq!(s.theme, ThemeChoice::Light);
        let s: Settings = toml::from_str("query_timeout = 30").expect("valid");
        assert_eq!(s.query_timeout, Some(30));
        let s: Settings = toml::from_str(r#"key_preset = "modeless""#).expect("valid");
        assert_eq!(s.key_preset, KeyPreset::Modeless);
        assert!(toml::from_str::<Settings>(r#"key_preset = "emacs""#).is_err());
        let s: Settings =
            toml::from_str("[keys]\nhistory = \"ctrl+h\"\nformat_sql = [\"=\", \"alt+f\"]")
                .expect("valid");
        assert_eq!(s.keys["history"], KeyList::One("ctrl+h".into()));
        assert_eq!(
            s.keys["format_sql"],
            KeyList::Many(vec!["=".into(), "alt+f".into()])
        );
        assert_eq!(
            toml::from_str::<Settings>("").expect("empty"),
            Settings::default()
        );
        assert!(toml::from_str::<Settings>(r#"theem = "light""#).is_err());
        let s: Settings =
            toml::from_str("theme = \"Nord\"\n[colors]\nkeyword = \"#c678dd\"").expect("valid");
        assert_eq!(s.theme, ThemeChoice::Preset("nord".into()));
        assert_eq!(s.colors["keyword"], "#c678dd");
        assert_eq!("Dark".parse::<ThemeChoice>(), Ok(ThemeChoice::Dark));
        assert!(Settings::default().status_reports());
        let s: Settings = toml::from_str("status_reports = false").expect("valid");
        assert!(!s.status_reports());
    }

    #[test]
    fn missing_file_means_defaults() {
        let dir =
            std::env::temp_dir().join(format!("tablecli-settings-{}", crate::new_profile_id()));
        assert_eq!(Settings::load(&dir).expect("defaults"), Settings::default());
    }
}
