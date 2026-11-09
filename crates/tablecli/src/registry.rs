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
    }
}
