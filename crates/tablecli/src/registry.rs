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
    #[cfg(feature = "duckdb")]
    &tablecli_duckdb::FilesAdapter,
    #[cfg(feature = "mysql")]
    &tablecli_mysql::MySqlAdapter,
    #[cfg(feature = "clickhouse")]
    &tablecli_clickhouse::ClickHouseAdapter,
    #[cfg(feature = "dynamodb")]
    &tablecli_dynamodb::DynamoDbAdapter,
    #[cfg(feature = "sqlserver")]
    &tablecli_sqlserver::SqlServerAdapter,
    #[cfg(feature = "mongodb")]
    &tablecli_mongodb::MongoAdapter,
];

/// Built-ins, then plugins whose id no built-in uses.
static ALL: OnceLock<Vec<&'static dyn Adapter>> = OnceLock::new();

/// Plugins found at startup: (adapter id, executable), and failures.
static PLUGINS: OnceLock<PluginReport> = OnceLock::new();

/// Loaded plugins (adapter id, executable) and rejected candidates (path, why).
type PluginReport = (Vec<(&'static str, PathBuf)>, Vec<(PathBuf, String)>);

/// What a plugin executable answered to `hello`, kept in the state
/// directory so the next start doesn't have to start the plugin to learn
/// which adapters it serves (starting the DuckDB plugin for that took two
/// thirds of the whole start-up). An entry is used as long as the file it
/// was read from hasn't changed.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
struct Remembered {
    path: PathBuf,
    stamp: Stamp,
    hello: serde_json::Value,
}

/// Size and modification time (seconds, nanoseconds) of an executable.
type Stamp = (u64, u64, u32);

#[derive(Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
struct Known {
    /// The tablecli that wrote the file: another version asks again.
    version: String,
    plugins: Vec<Remembered>,
}

const KNOWN_FILE: &str = "plugins.json";

fn stamp(exe: &Path) -> Option<Stamp> {
    let meta = std::fs::metadata(exe).ok()?;
    let modified = meta
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?;
    Some((meta.len(), modified.as_secs(), modified.subsec_nanos()))
}

impl Known {
    /// The answers kept in `state_dir`, if they were written by this
    /// version; nothing otherwise (a missing or damaged file is no error).
    fn read(state_dir: &Path) -> Self {
        std::fs::read(state_dir.join(KNOWN_FILE))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Self>(&bytes).ok())
            .filter(|k| k.version == env!("CARGO_PKG_VERSION"))
            .unwrap_or_default()
    }

    /// The answer of `exe`, if the file is the one that gave it.
    fn hello(&self, exe: &Path) -> Option<serde_json::Value> {
        let now = stamp(exe)?;
        self.plugins
            .iter()
            .find(|r| r.path == exe && r.stamp == now)
            .map(|r| r.hello.clone())
    }

    /// Written whole to a file of its own and renamed, so another tablecli
    /// starting at the same moment reads the old file or the new one.
    fn write(&self, state_dir: &Path) -> std::io::Result<()> {
        use std::io::Write as _;
        tablecli_store::private::create_private_dir(state_dir)?;
        let tmp = state_dir.join(format!("{KNOWN_FILE}.{}", std::process::id()));
        let mut file = tablecli_store::private::create_private_file(&tmp)?;
        file.write_all(&serde_json::to_vec(self).map_err(std::io::Error::other)?)?;
        drop(file);
        std::fs::rename(&tmp, state_dir.join(KNOWN_FILE))
    }
}

/// Finds plugins (in `$TABLECLI_PLUGIN_PATH`, `<config dir>/plugins` and next
/// to the executable) and registers them. Call once at startup, before
/// anything looks adapters up; later calls do nothing. A plugin whose
/// answer to `hello` is kept in `state_dir` isn't started.
pub(crate) fn load_plugins(config_dir: Option<&Path>, state_dir: Option<&Path>) {
    let started = std::time::Instant::now();
    let mut adapters: Vec<&'static dyn Adapter> = BUILTIN.to_vec();
    let mut found = Vec::new();
    let mut failed = Vec::new();
    let known = state_dir.map(Known::read).unwrap_or_default();
    let (probes, asked) = tablecli_plugin::discover::discover_with(
        &tablecli_plugin::discover::plugin_dirs(config_dir),
        &|exe| known.hello(exe),
    );
    let started_plugins = asked.len();
    if let Some(dir) = state_dir {
        // What is still there and unchanged, plus what was asked just now.
        let mut plugins: Vec<Remembered> = known
            .plugins
            .iter()
            .filter(|r| stamp(&r.path) == Some(r.stamp))
            .filter(|r| asked.iter().all(|(path, _)| *path != r.path))
            .cloned()
            .collect();
        plugins.extend(asked.into_iter().filter_map(|(path, hello)| {
            let stamp = stamp(&path)?;
            Some(Remembered { path, stamp, hello })
        }));
        let now = Known {
            version: env!("CARGO_PKG_VERSION").to_owned(),
            plugins,
        };
        if now != known
            && let Err(e) = now.write(dir)
        {
            tracing::debug!("plugin answers not kept: {e}");
        }
    }
    for probe in probes {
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
        started = started_plugins,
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

/// Extensions of data files DuckDB reads directly.
const DATA_FILES: &[&str] = &["csv", "tsv", "parquet", "json", "jsonl", "ndjson"];

/// `sales.csv`, `logs/*.parquet`: a data file (or glob) DuckDB can query.
/// Returns an in-memory DuckDB target, the SQL that makes the file a view
/// named after it and shows it, and the view's name. `None` when it isn't
/// such a file or DuckDB isn't available.
pub(crate) fn data_file_target(
    target: &str,
) -> Option<(&'static dyn Adapter, ParsedTarget, String, String)> {
    let (sql, name) = data_file_view(target)?;
    let adapter = by_id("duckdb")?;
    let parsed = adapter.parse_target("duckdb:")?;
    Some((adapter, parsed, sql, name))
}

/// The view SQL and name for a data file or glob (see [`data_file_target`]).
pub(crate) fn data_file_view(target: &str) -> Option<(String, String)> {
    let path = Path::new(target);
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    if !DATA_FILES.contains(&ext.as_str()) {
        return None;
    }
    let glob = target.contains(['*', '?']);
    if !glob && !path.is_file() {
        return None;
    }
    // `logs/*.parquet` is named after its folder.
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().replace(['*', '?'], ""))
        .filter(|s| !s.trim_matches(['_', '-', '.']).is_empty())
        .or_else(|| {
            path.parent()
                .and_then(Path::file_name)
                .map(|n| n.to_string_lossy().into_owned())
        })
        .unwrap_or_else(|| "data".into());
    let name = crate::import::safe_name(&stem).to_lowercase();
    let view = if tablecli_core::is_bare_identifier(&name) {
        name.clone()
    } else {
        tablecli_core::Dialect::DuckDb.quote_ident(&name)
    };
    let literal = target.replace('\'', "''");
    let sql = format!("CREATE VIEW {view} AS SELECT * FROM '{literal}';\nSELECT * FROM {view};");
    Some((sql, name))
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
    ("clickhouse", &["clickhouse", "ch"], &[]),
    ("dynamodb", &["dynamodb"], &[]),
    ("mongodb", &["mongodb", "mongodb+srv"], &[]),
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

#[cfg(test)]
mod data_file_tests {
    use super::data_file_view;

    #[test]
    fn data_files_become_views() {
        let dir = std::env::temp_dir().join(format!("tablecli-data-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("logs")).expect("dir");
        let csv = dir.join("Sales 2026.csv");
        std::fs::write(&csv, "a\n1\n").expect("csv");
        let (sql, name) = data_file_view(&csv.display().to_string()).expect("a data file");
        assert_eq!(name, "sales_2026");
        assert!(
            sql.starts_with("CREATE VIEW sales_2026 AS SELECT * FROM '"),
            "{sql}"
        );
        let glob = dir.join("logs").join("*.parquet");
        let (_, name) = data_file_view(&glob.display().to_string()).expect("a glob");
        assert_eq!(name, "logs");
        assert!(data_file_view(&dir.join("missing.csv").display().to_string()).is_none());
        assert!(data_file_view("notes.txt").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
