//! Compile-time adapter registry (ADR 0002).
//!
//! Adding an adapter: add an optional dependency + feature in `Cargo.toml` and
//! one line here.

use tablecli_core::{Adapter, ParsedTarget};

/// All adapters compiled into this binary.
pub(crate) static ADAPTERS: &[&dyn Adapter] = &[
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

/// Looks up an adapter by id.
pub(crate) fn by_id(id: &str) -> Option<&'static dyn Adapter> {
    ADAPTERS.iter().copied().find(|a| a.info().id == id)
}

/// Finds the adapter that understands a command-line target (URL or path).
/// URL schemes are tried first, so `postgres://…` never falls through to a
/// file-sniffing adapter.
pub(crate) fn resolve_target(target: &str) -> Option<(&'static dyn Adapter, ParsedTarget)> {
    let scheme = target.split_once(':').map(|(s, _)| s.to_ascii_lowercase());
    let by_scheme = scheme.as_deref().and_then(|scheme| {
        ADAPTERS
            .iter()
            .copied()
            .find(|a| a.info().url_schemes.contains(&scheme))
    });
    if let Some(adapter) = by_scheme {
        return adapter.parse_target(target).map(|p| (adapter, p));
    }
    ADAPTERS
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

/// Comma-separated adapter ids, for help and error messages.
pub(crate) fn ids() -> String {
    ADAPTERS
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
