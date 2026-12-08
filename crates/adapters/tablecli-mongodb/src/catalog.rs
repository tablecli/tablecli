//! The catalog: databases, their collections and views, a collection's
//! indexes.
//!
//! `system.` collections are left out, as other adapters leave out system
//! schemas (`system.profile`, `system.views`, a time-series collection's
//! `system.buckets.…`). The fields of a collection, from a sample of its
//! documents, come with task 34.5; for now a collection lists its indexes.

use mongodb::bson::{Bson, Document, doc};
use mongodb::{Client, Database};
use tablecli_core::{CatalogEntry, Error, ObjectKind, ObjectPath, Result};

use crate::driver_message;

/// The folder under a collection holding its indexes.
pub(crate) const INDEXES: &str = "Indexes";

pub(crate) async fn children(
    client: &Client,
    default_db: &str,
    parent: &ObjectPath,
) -> Result<Vec<CatalogEntry>> {
    match parent.segments() {
        [] => databases(client, default_db).await,
        [db] if db.kind == ObjectKind::Database => collections(&client.database(&db.name)).await,
        [db, c] if db.kind == ObjectKind::Database && c.kind == ObjectKind::Collection => {
            Ok(vec![CatalogEntry::branch(ObjectKind::Folder, INDEXES)])
        }
        [db, c, f]
            if db.kind == ObjectKind::Database
                && c.kind == ObjectKind::Collection
                && f.kind == ObjectKind::Folder
                && f.name == INDEXES =>
        {
            indexes(&client.database(&db.name), &c.name).await
        }
        _ => Ok(Vec::new()),
    }
}

fn query_error(e: &mongodb::error::Error) -> Error {
    Error::Query(driver_message(e))
}

/// The databases the user may read (`authorizedDatabases`, so a user
/// without the `listDatabases` privilege sees theirs), and the
/// connection's own even when it is empty or not listed.
async fn databases(client: &Client, default_db: &str) -> Result<Vec<CatalogEntry>> {
    let reply = client
        .database("admin")
        .run_command(doc! {"listDatabases": 1, "nameOnly": true, "authorizedDatabases": true})
        .await
        .map_err(|e| query_error(&e))?;
    let mut names: Vec<String> = reply
        .get_array("databases")
        .map(|dbs| {
            dbs.iter()
                .filter_map(|d| match d {
                    Bson::Document(d) => d.get_str("name").ok().map(str::to_owned),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default();
    if !names.iter().any(|n| n == default_db) {
        names.push(default_db.to_owned());
    }
    names.sort();
    Ok(names
        .into_iter()
        .map(|n| CatalogEntry::branch(ObjectKind::Database, n))
        .collect())
}

/// Every document of a cursor command's result.
async fn all(db: &Database, command: Document) -> Result<Vec<Document>> {
    let mut cursor = db
        .run_cursor_command(command)
        .await
        .map_err(|e| query_error(&e))?;
    let mut out = Vec::new();
    while cursor.advance().await.map_err(|e| query_error(&e))? {
        let doc = Document::try_from(cursor.current())
            .map_err(|e| Error::Query(format!("unreadable catalog entry: {e}")))?;
        out.push(doc);
    }
    Ok(out)
}

/// Collections, views and time-series collections, by name.
async fn collections(db: &Database) -> Result<Vec<CatalogEntry>> {
    let specs = all(
        db,
        doc! {"listCollections": 1, "nameOnly": true, "authorizedCollections": true},
    )
    .await?;
    let mut out: Vec<(String, &str)> = specs
        .iter()
        .filter_map(|s| {
            let name = s.get_str("name").ok()?;
            let kind = s.get_str("type").unwrap_or("collection");
            (!name.starts_with("system.")).then(|| (name.to_owned(), kind))
        })
        .collect();
    out.sort();
    Ok(out
        .into_iter()
        .map(|(name, kind)| match kind {
            "view" => CatalogEntry::leaf(ObjectKind::View, name).with_detail("view"),
            "timeseries" => {
                CatalogEntry::branch(ObjectKind::Collection, name).with_detail("time series")
            }
            "collection" => CatalogEntry::branch(ObjectKind::Collection, name),
            other => CatalogEntry::branch(ObjectKind::Collection, name).with_detail(other),
        })
        .collect())
}

/// A collection's indexes: name, then its keys and what is particular
/// about it.
async fn indexes(db: &Database, collection: &str) -> Result<Vec<CatalogEntry>> {
    let specs = all(db, doc! {"listIndexes": collection}).await?;
    Ok(specs
        .iter()
        .filter_map(|s| {
            let name = s.get_str("name").ok()?;
            Some(CatalogEntry::leaf(ObjectKind::Index, name).with_detail(index_detail(s)))
        })
        .collect())
}

/// `status: 1, created: -1 · unique` from an index's description.
fn index_detail(spec: &Document) -> String {
    let keys = spec
        .get_document("key")
        .map(|k| {
            k.iter()
                .map(|(field, dir)| format!("{field}: {}", key_kind(dir)))
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_default();
    let mut marks: Vec<String> = Vec::new();
    for flag in ["unique", "sparse", "hidden"] {
        if spec.get_bool(flag).unwrap_or(false) {
            marks.push(flag.to_owned());
        }
    }
    if spec.contains_key("partialFilterExpression") {
        marks.push("partial".into());
    }
    if let Some(secs) = spec.get("expireAfterSeconds") {
        marks.push(format!("TTL {}s", key_kind(secs)));
    }
    if marks.is_empty() {
        keys
    } else {
        format!("{keys} · {}", marks.join(", "))
    }
}

fn key_kind(v: &Bson) -> String {
    match v {
        Bson::String(s) => s.clone(),
        Bson::Double(f) => format!("{f}"),
        Bson::Int32(i) => i.to_string(),
        Bson::Int64(i) => i.to_string(),
        other => crate::convert::json(other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn index_details() {
        assert_eq!(
            index_detail(&doc! {"key": {"_id": 1}, "name": "_id_"}),
            "_id: 1"
        );
        assert_eq!(
            index_detail(
                &doc! {"key": {"a": 1, "b": -1.0, "t": "text"}, "unique": true, "partialFilterExpression": {}}
            ),
            "a: 1, b: -1, t: text · unique, partial"
        );
        assert_eq!(
            index_detail(&doc! {"key": {"at": 1}, "expireAfterSeconds": 3600}),
            "at: 1 · TTL 3600s"
        );
    }
}
