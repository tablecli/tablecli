//! Declarative connection options.
//!
//! Each adapter declares its connection fields as a static list of
//! [`OptionSpec`]s. The same declaration drives the connection form, URL
//! parsing, validation and secret routing (secrets go to the keychain, never to
//! the profile file). This is the idea another terminal SQL IDE and other tools share, expressed as
//! plain data.

use std::collections::BTreeMap;
use std::str::FromStr;

use secrecy::{ExposeSecret, SecretString};

use crate::error::{Error, Result};

/// The kind of value an option holds, which decides how it is edited and stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OptionKind {
    /// Free text.
    Text,
    /// TCP port, 1–65535.
    Port,
    /// Non-negative integer.
    Integer,
    /// Filesystem path.
    Path,
    /// Boolean flag, stored as `true` / `false`.
    Bool,
    /// One of a fixed set of `(value, label)` choices.
    Select(&'static [(&'static str, &'static str)]),
    /// Secret (password, token). Stored in the OS keychain, never in files,
    /// never logged.
    Secret,
}

/// Static description of one connection option.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OptionSpec {
    /// Stable key used in profile files and URLs (`host`, `port`, ...).
    pub key: &'static str,
    /// Human label for forms.
    pub label: &'static str,
    /// Value kind.
    pub kind: OptionKind,
    /// Whether a value must be present to connect.
    pub required: bool,
    /// Default value, applied when the option is absent.
    pub default: Option<&'static str>,
    /// Example shown in empty form fields.
    pub placeholder: &'static str,
    /// One-line help text.
    pub help: &'static str,
}

impl OptionSpec {
    /// A minimal spec; refine with the builder-style methods. `const` so adapter
    /// option lists can be `static`.
    pub const fn new(key: &'static str, label: &'static str, kind: OptionKind) -> Self {
        Self {
            key,
            label,
            kind,
            required: false,
            default: None,
            placeholder: "",
            help: "",
        }
    }

    /// Marks the option as required.
    pub const fn required(mut self) -> Self {
        self.required = true;
        self
    }

    /// Sets the default value.
    pub const fn default(mut self, value: &'static str) -> Self {
        self.default = Some(value);
        self
    }

    /// Sets the placeholder.
    pub const fn placeholder(mut self, value: &'static str) -> Self {
        self.placeholder = value;
        self
    }

    /// Sets the help text.
    pub const fn help(mut self, value: &'static str) -> Self {
        self.help = value;
        self
    }

    /// `true` for [`OptionKind::Secret`].
    pub const fn is_secret(&self) -> bool {
        matches!(self.kind, OptionKind::Secret)
    }

    /// Checks a raw value against the option kind.
    pub fn validate(&self, value: &str) -> Result<()> {
        let bad = |what: &str| Err(Error::config(format!("{}: {what}", self.label)));
        match self.kind {
            OptionKind::Port => match value.parse::<u16>() {
                Ok(p) if p > 0 => Ok(()),
                _ => bad("must be a port number between 1 and 65535"),
            },
            OptionKind::Integer => match value.parse::<u64>() {
                Ok(_) => Ok(()),
                Err(_) => bad("must be a non-negative integer"),
            },
            OptionKind::Bool => match value {
                "true" | "false" => Ok(()),
                _ => bad("must be true or false"),
            },
            OptionKind::Select(choices) => {
                if choices.iter().any(|(v, _)| *v == value) {
                    Ok(())
                } else {
                    let allowed: Vec<_> = choices.iter().map(|(v, _)| *v).collect();
                    bad(&format!("must be one of {}", allowed.join(", ")))
                }
            }
            OptionKind::Text | OptionKind::Path | OptionKind::Secret => Ok(()),
        }
    }
}

/// Non-secret option values, as stored in a profile. Keys are
/// [`OptionSpec::key`]s; values are raw strings validated against the spec.
pub type OptionValues = BTreeMap<String, String>;

/// Everything an adapter needs to connect: non-secret values plus resolved
/// secrets. Built by the application, consumed by [`crate::Adapter::connect`].
///
/// Adapters should convert this into their own typed config struct right away
/// using the typed accessors, so invalid input fails early with a clear message.
#[derive(Debug, Default)]
pub struct ConnectConfig {
    values: OptionValues,
    secrets: BTreeMap<String, SecretString>,
}

impl ConnectConfig {
    /// Builds a config, applying defaults from `specs` and validating every
    /// value. Missing required options produce [`Error::Config`].
    pub fn new(
        specs: &[OptionSpec],
        mut values: OptionValues,
        secrets: BTreeMap<String, SecretString>,
    ) -> Result<Self> {
        for spec in specs {
            if spec.is_secret() {
                // A secret must never travel in the plain value map.
                if values.remove(spec.key).is_some() {
                    return Err(Error::config(format!(
                        "{} is a secret and must be supplied separately",
                        spec.label
                    )));
                }
                if spec.required && !secrets.contains_key(spec.key) {
                    return Err(Error::config(format!("{} is required", spec.label)));
                }
                continue;
            }
            match values.get(spec.key).filter(|v| !v.is_empty()) {
                Some(v) => spec.validate(v)?,
                None => match spec.default {
                    Some(d) => {
                        values.insert(spec.key.to_owned(), d.to_owned());
                    }
                    None if spec.required => {
                        return Err(Error::config(format!("{} is required", spec.label)));
                    }
                    None => {
                        values.remove(spec.key);
                    }
                },
            }
        }
        Ok(Self { values, secrets })
    }

    /// Raw value of a non-secret option.
    pub fn get(&self, key: &str) -> Option<&str> {
        self.values.get(key).map(String::as_str)
    }

    /// Value of a required option (already checked by [`ConnectConfig::new`]
    /// when the spec says so).
    pub fn require(&self, key: &str) -> Result<&str> {
        self.get(key)
            .ok_or_else(|| Error::config(format!("missing option `{key}`")))
    }

    /// Parses an option with [`FromStr`].
    pub fn parse<T: FromStr>(&self, key: &str) -> Result<Option<T>> {
        self.get(key)
            .map(|v| {
                v.parse()
                    .map_err(|_| Error::config(format!("invalid value for `{key}`: {v}")))
            })
            .transpose()
    }

    /// Boolean option; absent means `false`.
    pub fn flag(&self, key: &str) -> bool {
        self.get(key) == Some("true")
    }

    /// A secret value. Call `expose_secret()` only at the point of use.
    pub fn secret(&self, key: &str) -> Option<&SecretString> {
        self.secrets.get(key)
    }

    /// Secret as `&str`, for passing straight to a driver.
    pub fn secret_str(&self, key: &str) -> Option<&str> {
        self.secrets.get(key).map(ExposeSecret::expose_secret)
    }

    /// All non-secret values (e.g. to save a profile).
    pub fn values(&self) -> &OptionValues {
        &self.values
    }

    /// All secrets, by option key (e.g. to hand them to a plugin process).
    pub fn secrets(&self) -> &BTreeMap<String, SecretString> {
        &self.secrets
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    static SPECS: &[OptionSpec] = &[
        OptionSpec::new("host", "Host", OptionKind::Text).default("localhost"),
        OptionSpec::new("port", "Port", OptionKind::Port).default("5432"),
        OptionSpec::new("db", "Database", OptionKind::Text).required(),
        OptionSpec::new("password", "Password", OptionKind::Secret),
        OptionSpec::new(
            "sslmode",
            "SSL mode",
            OptionKind::Select(&[("disable", "Disable"), ("require", "Require")]),
        ),
    ];

    fn values(pairs: &[(&str, &str)]) -> OptionValues {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    }

    #[test]
    fn applies_defaults_and_parses() {
        let cfg =
            ConnectConfig::new(SPECS, values(&[("db", "app")]), BTreeMap::new()).expect("valid");
        assert_eq!(cfg.get("host"), Some("localhost"));
        assert_eq!(cfg.parse::<u16>("port").expect("port"), Some(5432));
        assert_eq!(cfg.secret_str("password"), None);
    }

    #[test]
    fn rejects_missing_required() {
        let err = ConnectConfig::new(SPECS, OptionValues::new(), BTreeMap::new())
            .expect_err("db is required");
        assert!(err.to_string().contains("Database is required"));
    }

    #[test]
    fn rejects_bad_port_and_select() {
        assert!(
            ConnectConfig::new(
                SPECS,
                values(&[("db", "a"), ("port", "0")]),
                BTreeMap::new()
            )
            .is_err()
        );
        assert!(
            ConnectConfig::new(
                SPECS,
                values(&[("db", "a"), ("sslmode", "x")]),
                BTreeMap::new()
            )
            .is_err()
        );
    }

    #[test]
    fn refuses_secrets_in_plain_values() {
        let err = ConnectConfig::new(
            SPECS,
            values(&[("db", "a"), ("password", "hunter2")]),
            BTreeMap::new(),
        )
        .expect_err("secret in plain map");
        assert!(!err.to_string().contains("hunter2"));
    }

    #[test]
    fn secrets_are_not_debug_printed() {
        let mut secrets = BTreeMap::new();
        secrets.insert("password".to_owned(), SecretString::from("hunter2"));
        let cfg = ConnectConfig::new(SPECS, values(&[("db", "a")]), secrets).expect("valid");
        assert_eq!(cfg.secret_str("password"), Some("hunter2"));
        assert!(!format!("{cfg:?}").contains("hunter2"));
    }
}
