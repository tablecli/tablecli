//! Reading one side of a comparison off a connection: where a schema named
//! by the user is in the catalog ([`find_schema`]), and its tables with
//! their structure ([`read_snapshot`]).
//!
//! A "schema" is whatever level of the catalog holds tables: a Postgres or
//! DuckDB schema, a MySQL database, a SQLite database (`main`, or an
//! attached one). Nothing here writes.

use std::sync::atomic::{AtomicBool, Ordering};

use super::Snapshot;
use crate::adapter::Connection;
use crate::catalog::{CatalogEntry, OTHER_DATABASES, ObjectKind, ObjectPath};
use crate::dialect::Dialect;
use crate::error::{Error, Result};
use crate::structure::table_info;

/// What [`read_snapshot`] read: the snapshot, and the tables whose
/// structure could not be read, each with why.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SnapshotRead {
    pub snapshot: Snapshot,
    /// `(table, error)`, in the order read.
    pub problems: Vec<(String, String)>,
}

/// A level that holds tables or schemas: a schema, or a database.
fn is_container(e: &CatalogEntry) -> bool {
    // Not the folder of a server's other databases: each is a connection.
    matches!(e.kind, ObjectKind::Schema | ObjectKind::Database) && e.name != OTHER_DATABASES
}

fn is_system(e: &CatalogEntry) -> bool {
    e.detail.as_deref() == Some("system")
}

/// Databases in this dialect hold schemas (DuckDB, SQL Server), so a bare
/// schema name may be one level down.
fn databases_hold_schemas(dialect: Dialect) -> bool {
    matches!(dialect, Dialect::DuckDb | Dialect::SqlServer)
}

/// The non-system schemas inside `db` (empty where a database holds its
/// tables itself).
async fn schemas_in(conn: &dyn Connection, db: &ObjectPath) -> Result<Vec<String>> {
    Ok(conn
        .children(db)
        .await?
        .into_iter()
        .filter(|e| e.kind == ObjectKind::Schema && !is_system(e))
        .map(|e| e.name)
        .collect())
}

/// A database that holds schemas stands for its only (non-system) one;
/// one that holds tables is itself.
async fn settle(conn: &dyn Connection, path: ObjectPath, shown: &str) -> Result<ObjectPath> {
    if path.last().map(|s| s.kind) != Some(ObjectKind::Database) {
        return Ok(path);
    }
    let schemas = schemas_in(conn, &path).await?;
    match schemas.as_slice() {
        [] => Ok(path),
        [only] => Ok(path.child(ObjectKind::Schema, only)),
        many => Err(Error::Query(format!(
            "{shown} has schemas {}: name one, as {shown}.{}",
            many.join(", "),
            many[0]
        ))),
    }
}

/// Where the schema `name` is on `conn`: a schema or database at the top of
/// the catalog, matched exactly (then ignoring case when only one matches);
/// `database.schema`, or a schema inside a database, where databases hold
/// schemas (DuckDB, SQL Server). An unknown or ambiguous name is an error
/// that lists what there is.
pub async fn find_schema(
    conn: &dyn Connection,
    dialect: Dialect,
    name: &str,
) -> Result<ObjectPath> {
    let top: Vec<CatalogEntry> = conn
        .children(&ObjectPath::root())
        .await?
        .into_iter()
        .filter(is_container)
        .collect();
    let exact = top.iter().find(|e| e.name == name);
    let folded: Vec<&CatalogEntry> = top
        .iter()
        .filter(|e| e.name.eq_ignore_ascii_case(name))
        .collect();
    let hit = exact.or(match folded.as_slice() {
        [one] => Some(*one),
        _ => None,
    });
    if let Some(e) = hit {
        let path = ObjectPath::root().child(e.kind, &e.name);
        return settle(conn, path, &e.name).await;
    }
    if databases_hold_schemas(dialect) {
        let databases: Vec<&CatalogEntry> = top
            .iter()
            .filter(|e| e.kind == ObjectKind::Database)
            .collect();
        // `database.schema`, split at each dot in turn (names may hold dots).
        for (i, _) in name.match_indices('.') {
            let (db, schema) = (&name[..i], &name[i + 1..]);
            if let Some(d) = databases.iter().find(|d| d.name == db) {
                let path = ObjectPath::root().child(ObjectKind::Database, &d.name);
                if schemas_in(conn, &path).await?.iter().any(|s| s == schema) {
                    return Ok(path.child(ObjectKind::Schema, schema));
                }
            }
        }
        let mut found = Vec::new();
        for d in &databases {
            let path = ObjectPath::root().child(ObjectKind::Database, &d.name);
            if schemas_in(conn, &path).await?.iter().any(|s| s == name) {
                found.push(path.child(ObjectKind::Schema, name));
            }
        }
        match found.len() {
            0 => {}
            1 => return Ok(found.remove(0)),
            _ => {
                let spelled: Vec<String> = found
                    .iter()
                    .filter_map(|p| p.find(ObjectKind::Database).map(|d| format!("{d}.{name}")))
                    .collect();
                return Err(Error::Query(format!(
                    "{name} is in more than one database: name one of {}",
                    spelled.join(", ")
                )));
            }
        }
    }
    let known: Vec<&str> = top
        .iter()
        .filter(|e| !is_system(e))
        .map(|e| e.name.as_str())
        .take(12)
        .collect();
    Err(Error::Query(if known.is_empty() {
        format!("No schema named {name}")
    } else {
        format!("No schema named {name}; there are: {}", known.join(", "))
    }))
}

/// The only schema (or database) of `conn` that isn't a system one, for a
/// side named without a schema; an error naming them when there are
/// several.
pub async fn only_schema(conn: &dyn Connection) -> Result<ObjectPath> {
    let top: Vec<CatalogEntry> = conn
        .children(&ObjectPath::root())
        .await?
        .into_iter()
        .filter(|e| is_container(e) && !is_system(e))
        .collect();
    match top.as_slice() {
        [only] => {
            let path = ObjectPath::root().child(only.kind, &only.name);
            settle(conn, path, &only.name).await
        }
        [] => Err(Error::Query(
            "This connection has no schema to compare".into(),
        )),
        many => {
            let names: Vec<&str> = many.iter().map(|e| e.name.as_str()).take(12).collect();
            Err(Error::Query(format!(
                "Which schema? Select one in the catalog, or name it ({})",
                names.join(", ")
            )))
        }
    }
}

/// The tables under `at` (a schema, or a database that holds tables) with
/// their structure. `progress(done, total)` is called before each table
/// and once at the end; `cancelled` is looked at between tables (then the
/// read ends with [`Error::Cancelled`]). A table whose structure can't be
/// read goes in [`SnapshotRead::problems`]; the rest are read. Only reads.
pub async fn read_snapshot<F>(
    conn: &dyn Connection,
    dialect: Dialect,
    at: &ObjectPath,
    cancelled: &AtomicBool,
    mut progress: F,
) -> Result<SnapshotRead>
where
    F: FnMut(usize, usize) + Send,
{
    let schema = at.last().map(|s| s.name.clone()).unwrap_or_default();
    let paths = crate::erd::tables_under(conn, at).await?;
    let total = paths.len();
    let mut out = SnapshotRead {
        snapshot: Snapshot::new(schema, Vec::new()),
        problems: Vec::new(),
    };
    for (done, path) in paths.iter().enumerate() {
        if cancelled.load(Ordering::Relaxed) {
            return Err(Error::Cancelled);
        }
        progress(done, total);
        let name = path.last().map(|s| s.name.clone()).unwrap_or_default();
        match table_info(conn, dialect, path).await {
            Ok(Some(info)) => out.snapshot.tables.push((name, info)),
            // Gone since it was listed.
            Ok(None) => {}
            Err(Error::Cancelled) => return Err(Error::Cancelled),
            Err(e) => out.problems.push((name, e.to_string())),
        }
    }
    if cancelled.load(Ordering::Relaxed) {
        return Err(Error::Cancelled);
    }
    progress(total, total);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::CatalogEntry;
    use crate::sink::{ExecSummary, RowSink};

    /// A catalog without tables: DuckDB-like databases holding schemas.
    struct Tree;

    #[async_trait::async_trait]
    impl Connection for Tree {
        async fn execute(&self, _sql: &str, sink: RowSink) -> Result<ExecSummary> {
            Ok(sink.finish(None).await)
        }

        async fn children(&self, parent: &ObjectPath) -> Result<Vec<CatalogEntry>> {
            let names: &[&str] = match parent.segments() {
                [] => &["memory", "other", "solo"],
                [d] if d.name == "memory" => &["main", "sales"],
                [d] if d.name == "other" => &["main"],
                [d] if d.name == "solo" => &["only"],
                _ => &[],
            };
            let kind = if parent.is_root() {
                ObjectKind::Database
            } else {
                ObjectKind::Schema
            };
            Ok(names
                .iter()
                .map(|n| CatalogEntry::branch(kind, *n))
                .collect())
        }
    }

    fn shown(p: &ObjectPath) -> String {
        p.segments()
            .iter()
            .map(|s| s.name.as_str())
            .collect::<Vec<_>>()
            .join(".")
    }

    #[tokio::test]
    async fn schemas_are_found_at_either_level() {
        let d = Dialect::DuckDb;
        let found = async |n: &str| find_schema(&Tree, d, n).await.map(|p| shown(&p));
        assert_eq!(found("memory.sales").await.expect("dotted"), "memory.sales");
        assert_eq!(
            found("sales").await.expect("one level down"),
            "memory.sales"
        );
        assert_eq!(found("solo").await.expect("its only schema"), "solo.only");
        let e = found("main").await.expect_err("two of them").to_string();
        assert!(e.contains("memory.main, other.main"), "{e}");
        let e = found("memory").await.expect_err("two schemas").to_string();
        assert!(e.contains("main, sales"), "{e}");
        let e = found("nope").await.expect_err("unknown").to_string();
        assert!(e.contains("there are: memory, other, solo"), "{e}");
        // Elsewhere databases hold tables: a bare name is looked for at the top only.
        let e = find_schema(&Tree, Dialect::Postgres, "sales")
            .await
            .expect_err("not searched")
            .to_string();
        assert!(e.starts_with("No schema named sales"), "{e}");
        let e = only_schema(&Tree).await.expect_err("three").to_string();
        assert!(e.contains("memory, other, solo"), "{e}");
    }

    #[tokio::test]
    async fn a_cancelled_read_stops() {
        let flag = AtomicBool::new(true);
        let at = ObjectPath::root().child(ObjectKind::Schema, "s");
        let mut calls = Vec::new();
        let r = read_snapshot(&Tree, Dialect::DuckDb, &at, &flag, |a, b| {
            calls.push((a, b))
        })
        .await;
        assert!(matches!(r, Err(Error::Cancelled)), "{r:?}");
        flag.store(false, Ordering::Relaxed);
        let r = read_snapshot(&Tree, Dialect::DuckDb, &at, &flag, |a, b| {
            calls.push((a, b))
        })
        .await
        .expect("an empty schema");
        assert_eq!(r.snapshot.schema, "s");
        assert!(r.snapshot.tables.is_empty());
        assert_eq!(calls, [(0, 0)]);
    }
}
