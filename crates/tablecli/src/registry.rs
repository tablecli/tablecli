//! Adapter registry: built-in adapters (ADR 0002) plus plugins found at
//! startup (milestone 6).
//!
//! Adding a built-in adapter: add an optional dependency + feature in
//! `Cargo.toml` and one line in [`BUILTIN`]. Adding a plugin: put a
//! `tablecli-<name>` executable where [`tablecli_plugin::discover`] looks.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use tablecli_core::{Adapter, ParsedTarget};
use tablecli_plugin::discover::Probe;

/// Adapters compiled into this binary.
static BUILTIN: &[&dyn Adapter] = &[
    #[cfg(feature = "sqlite")]
    &tablecli_sqlite::SqliteAdapter,
    #[cfg(feature = "postgres")]
    &tablecli_postgres::PostgresAdapter,
    #[cfg(feature = "duckdb")]
    &tablecli_duckdb::DuckDbAdapter,
    #[cfg(feature = "mysql")]
    &tablecli_mysql::MySqlAdapter,
    #[cfg(feature = "dynamodb")]
    &tablecli_dynamodb::DynamoDbAdapter,
];

/// Built-ins, then plugins whose id no built-in uses.
static ALL: OnceLock<Vec<&'static dyn Adapter>> = OnceLock::new();

/// Plugins found at startup: (adapter id, executable), and failures.
static PLUGINS: OnceLock<PluginReport> = OnceLock::new();

/// Loaded plugins (adapter id, executable) and rejected candidates (path, why).
type PluginReport = (Vec<(&'static str, PathBuf)>, Vec<(PathBuf, String)>);

/// Finds plugins (in `$TABLECLI_PLUGIN_PATH`, `<config dir>/plugins` and next
/// to the executable) and registers them. Call once at startup, before
/// anything looks adapters up; later calls do nothing.
pub(crate) fn load_plugins(config_dir: Option<&Path>) {
    let started = std::time::Instant::now();
    let mut adapters: Vec<&'static dyn Adapter> = BUILTIN.to_vec();
    let mut found = Vec::new();
    let mut failed = Vec::new();
    for probe in
        tablecli_plugin::discover::discover(&tablecli_plugin::discover::plugin_dirs(config_dir))
    {
        match probe {
            Probe::Found(plugin) => {
                let id = plugin.info().id;
                if adapters.iter().any(|a| a.info().id == id) {
                    tracing::info!(id, path = %plugin.path().display(), "plugin shadowed by an adapter with the same id");
                    continue;
                }
                tracing::info!(id, path = %plugin.path().display(), "plugin loaded");
                found.push((id, plugin.path().to_owned()));
                adapters.push(plugin);
            }
            Probe::Failed(path, why) => {
                tracing::warn!(path = %path.display(), "plugin not loaded: {why}");
                failed.push((path, why));
            }
        }
    }
    tracing::debug!(
        ms = started.elapsed().as_millis() as u64,
        "plugin discovery"
    );
    if ALL.set(adapters).is_err() {
        // Something listed adapters before plugins were loaded: a bug, as
        // plugins would then be invisible.
        debug_assert!(false, "registry::adapters() used before load_plugins()");
        tracing::error!("adapters were listed before plugins loaded; plugins ignored");
    }
    let _ = PLUGINS.set((found, failed));
}

/// Every available adapter: built-ins first, then plugins.
pub(crate) fn adapters() -> &'static [&'static dyn Adapter] {
    ALL.get_or_init(|| BUILTIN.to_vec())
}

/// The executable behind a plugin adapter (`None` for built-ins).
pub(crate) fn plugin_path(id: &str) -> Option<&'static Path> {
    PLUGINS
        .get()?
        .0
        .iter()
        .find(|(pid, _)| *pid == id)
        .map(|(_, p)| p.as_path())
}

/// Plugin executables that were found but couldn't be used, and why.
pub(crate) fn plugin_failures() -> &'static [(PathBuf, String)] {
    PLUGINS.get().map_or(&[], |p| p.1.as_slice())
}

/// Looks up an adapter by id.
pub(crate) fn by_id(id: &str) -> Option<&'static dyn Adapter> {
    adapters().iter().copied().find(|a| a.info().id == id)
}

/// Finds the adapter that understands a command-line target (URL or path).
/// URL schemes are tried first, so `postgres://…` never falls through to a
/// file-sniffing adapter.
pub(crate) fn resolve_target(target: &str) -> Option<(&'static dyn Adapter, ParsedTarget)> {
    let scheme = target.split_once(':').map(|(s, _)| s.to_ascii_lowercase());
    let by_scheme = scheme.as_deref().and_then(|scheme| {
        adapters()
            .iter()
            .copied()
            .find(|a| a.info().url_schemes.contains(&scheme))
    });
    if let Some(adapter) = by_scheme {
        return adapter.parse_target(target).map(|p| (adapter, p));
    }
    adapters()
        .iter()
        .copied()
        .find_map(|a| a.parse_target(target).map(|p| (a, p)))
}

/// URL schemes and file extensions of every adapter tablecli knows about,
/// compiled in or not — used only to explain *why* a target can't be opened.
static KNOWN: &[(&str, &[&str], &[&str])] = &[
    (
        "sqlite",
        &["sqlite", "sqlite3"],
        &["db", "sqlite", "sqlite3", "db3"],
    ),
    ("postgres", &["postgres", "postgresql"], &[]),
    ("duckdb", &["duckdb"], &["duckdb", "ddb"]),
    ("mysql", &["mysql", "mariadb"], &[]),
    ("dynamodb", &["dynamodb"], &[]),
    ("odbc", &["odbc"], &[]),
];

/// If `target` looks like it belongs to an adapter this build lacks, its id.
pub(crate) fn missing_adapter_for(target: &str) -> Option<&'static str> {
    let scheme = target.split_once(':').map(|(s, _)| s.to_ascii_lowercase());
    let ext = std::path::Path::new(target)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    KNOWN
        .iter()
        .find(|(_, schemes, exts)| {
            scheme.as_deref().is_some_and(|s| schemes.contains(&s))
                || ext.as_deref().is_some_and(|e| exts.contains(&e))
        })
        .map(|(id, _, _)| *id)
        .filter(|id| by_id(id).is_none())
}

/// Comma-separated ids of the built-in adapters.
pub(crate) fn builtin_ids() -> String {
    BUILTIN
        .iter()
        .map(|a| a.info().id)
        .collect::<Vec<_>>()
        .join(", ")
}

/// Comma-separated adapter ids, for help and error messages.
pub(crate) fn ids() -> String {
    adapters()
        .iter()
        .map(|a| a.info().id)
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(all(test, feature = "sqlite"))]
mod tests {
    use super::*;

    #[test]
    fn resolves_sqlite_targets() {
        let (adapter, parsed) = resolve_target("sqlite::memory:").expect("resolves");
        assert_eq!(adapter.info().id, "sqlite");
        assert_eq!(
            parsed.values.get("path").map(String::as_str),
            Some(":memory:")
        );
        assert!(resolve_target("nope://x").is_none());
        assert_eq!(missing_adapter_for("x.db"), None, "sqlite is compiled in");
    }
}
