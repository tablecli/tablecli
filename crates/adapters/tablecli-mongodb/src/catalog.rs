//! The catalog: databases, their collections and views, a collection's
//! fields (from a sample of its documents) and indexes.
//!
//! `system.` collections are left out, as other adapters leave out system
//! schemas (`system.profile`, `system.views`, a time-series collection's
//! `system.buckets.…`). A collection or view lists its top-level fields
//! with their type, from the sample the structure page reads (core's
//! `mongo::fields_statement`), when it is expanded; the application keeps
//! them as it keeps a table's columns, until the catalog is refreshed.

use mongodb::bson::{Bson, Document, doc};
use mongodb::{Client, Database};
use tablecli_core::{CatalogEntry, Error, ObjectKind, ObjectPath, Result, Sample};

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
            let mut out = fields(client, parent).await;
            out.push(CatalogEntry::branch(ObjectKind::Folder, INDEXES));
            Ok(out)
        }
        [db, v] if db.kind == ObjectKind::Database && v.kind == ObjectKind::View => {
            Ok(fields(client, parent).await)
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
pub(crate) async fn all(db: &Database, command: Document) -> Result<Vec<Document>> {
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
            "view" => CatalogEntry::branch(ObjectKind::View, name).with_detail("view"),
            "timeseries" => {
                CatalogEntry::branch(ObjectKind::Collection, name).with_detail("time series")
            }
            "collection" => CatalogEntry::branch(ObjectKind::Collection, name),
            other => CatalogEntry::branch(ObjectKind::Collection, name).with_detail(other),
        })
        .collect())
}

/// The top-level fields of the collection or view at `path`, each with
/// its type (the only one besides null, else `mixed`), from a sample of
/// its documents. When the server refuses the sample, one entry says
/// why, and the collection's indexes are still listed.
async fn fields(client: &Client, path: &ObjectPath) -> Vec<CatalogEntry> {
    match sampled(client, path).await {
        Ok(sample) => sample
            .top_level()
            .map(|f| CatalogEntry::leaf(ObjectKind::Column, f.leaf()).with_detail(f.type_label()))
            .collect(),
        Err(e) => vec![
            CatalogEntry::leaf(ObjectKind::Other, "(fields not read)").with_detail(e.to_string()),
        ],
    }
}

/// The sample of the collection or view at `path`: core's statement, read
/// and run as one typed in the editor would be.
async fn sampled(client: &Client, path: &ObjectPath) -> Result<Sample> {
    let Some(statement) = tablecli_core::mongo::fields_statement(path) else {
        return Ok(Sample::default());
    };
    let run = match crate::shell::parse(&statement) {
        Ok(crate::shell::Statement::Run(run)) => run,
        Ok(crate::shell::Statement::Use(_)) => return Ok(Sample::default()),
        Err(e) => return Err(Error::Query(format!("the sample's statement: {e}"))),
    };
    let db = run
        .database
        .or_else(|| path.find(ObjectKind::Database).map(str::to_owned))
        .unwrap_or_default();
    let rows = all(&client.database(&db), run.command).await?;
    Ok(Sample::from_rows(rows.iter().map(|r| {
        let n = match r.get("n") {
            Some(Bson::Int32(n)) => u64::try_from(*n).unwrap_or(0),
            Some(Bson::Int64(n)) => u64::try_from(*n).unwrap_or(0),
            _ => 0,
        };
        (
            r.get_str("path").unwrap_or_default().to_owned(),
            r.get_str("type").unwrap_or_default().to_owned(),
            n,
        )
    })))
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
