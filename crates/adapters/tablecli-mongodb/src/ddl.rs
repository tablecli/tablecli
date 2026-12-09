//! The statements that would create a collection or view again (`s` in
//! the catalog), in the shell's syntax the adapter reads: `use` its
//! database, `db.createCollection("name", {…options})` with every option
//! `listCollections` gives (validation, capped, time series, collation,
//! clustered index…), or `db.createView("name", "source", [pipeline])`,
//! then a `createIndex` for each index but `_id_`. They are writes, shown
//! and never run: this version of the adapter refuses them.

use mongodb::Client;
use mongodb::bson::{Bson, Document, doc};
use tablecli_core::{ObjectKind, ObjectPath, Result};

use crate::catalog::all;
use crate::convert::shell;

/// The statements for the collection or view at `path`, or `None` for
/// anything else, or a collection the server doesn't list.
pub(crate) async fn ddl(client: &Client, path: &ObjectPath) -> Result<Option<String>> {
    let (Some(db_name), Some(name)) = (
        path.find(ObjectKind::Database),
        path.find(ObjectKind::Collection)
            .or_else(|| path.find(ObjectKind::View)),
    ) else {
        return Ok(None);
    };
    let db = client.database(db_name);
    let specs = all(
        &db,
        doc! {"listCollections": 1, "filter": {"name": name}, "authorizedCollections": true},
    )
    .await?;
    let Some(spec) = specs.first() else {
        return Ok(None);
    };
    let options = spec.get_document("options").cloned().unwrap_or_default();
    let view = spec.get_str("type").is_ok_and(|t| t == "view");
    let indexes = if view {
        Vec::new()
    } else {
        all(&db, doc! {"listIndexes": name}).await?
    };
    Ok(Some(statements(db_name, name, &options, view, &indexes)))
}

/// The statements, from what `listCollections` and `listIndexes` say.
fn statements(
    db: &str,
    name: &str,
    options: &Document,
    view: bool,
    indexes: &[Document],
) -> String {
    let quoted = tablecli_core::mongo::quote(name);
    let mut out = vec![format!("use {db}")];
    if view {
        let source = options.get_str("viewOn").unwrap_or_default();
        let pipeline = options
            .get("pipeline")
            .cloned()
            .unwrap_or_else(|| Bson::Array(Vec::new()));
        let mut rest = options.clone();
        rest.remove("viewOn");
        rest.remove("pipeline");
        let head = format!(
            "db.createView({quoted}, {}, ",
            tablecli_core::mongo::quote(source)
        );
        let mut text = format!("{head}{}", shell(&pipeline, 0, head.len()));
        if !rest.is_empty() {
            let at = text.lines().last().map_or(0, str::len) + 2;
            text.push_str(&format!(", {}", shell(&Bson::Document(rest), 0, at)));
        }
        text.push(')');
        out.push(text);
    } else if options.is_empty() {
        out.push(format!("db.createCollection({quoted})"));
    } else {
        let head = format!("db.createCollection({quoted}, ");
        out.push(format!(
            "{head}{})",
            shell(&Bson::Document(options.clone()), 0, head.len())
        ));
    }
    let target = format!("db{}", tablecli_core::mongo::collection_part(name));
    for index in indexes {
        let name = index.get_str("name").unwrap_or_default();
        // The `_id` index comes with the collection (a clustered one with
        // its options).
        if name == "_id_" || index.get_bool("clustered").unwrap_or(false) {
            continue;
        }
        let keys = text_keys(index);
        let mut rest = index.clone();
        for k in ["v", "key", "ns"] {
            rest.remove(k);
        }
        // On a collection with a collation, an index the server lists
        // without one was made with the simple collation: left out, the
        // index would take the collection's.
        if options.contains_key("collation") && !rest.contains_key("collation") {
            rest.insert("collation", doc! {"locale": "simple"});
        }
        let head = format!("{target}.createIndex(");
        let keys = shell(&Bson::Document(keys), 0, head.len());
        let at = format!("{head}{keys}").lines().last().map_or(0, str::len) + 2;
        out.push(format!(
            "{head}{keys}, {})",
            shell(&Bson::Document(rest), 0, at)
        ));
    }
    out.join("\n")
}

/// An index's keys as `createIndex` takes them: a text index's
/// `_fts`/`_ftsx` pair as each field of its weights, `"text"`.
fn text_keys(index: &Document) -> Document {
    let keys = index.get_document("key").cloned().unwrap_or_default();
    let Ok(weights) = index.get_document("weights") else {
        return keys;
    };
    let mut out = Document::new();
    for (k, v) in &keys {
        match k.as_str() {
            "_fts" => {
                for field in weights.keys() {
                    out.insert(field.clone(), "text");
                }
            }
            "_ftsx" => {}
            _ => {
                out.insert(k.clone(), v.clone());
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_collection_with_its_options_and_indexes() {
        let options = doc! {
            "validator": {"$jsonSchema": {"bsonType": "object", "required": ["name"]}},
            "validationLevel": "moderate",
            "validationAction": "warn",
        };
        let indexes = vec![
            doc! {"v": 2, "key": {"_id": 1}, "name": "_id_"},
            doc! {"v": 2, "key": {"name": 1, "age": -1}, "name": "name_age", "unique": true},
            doc! {"v": 2, "key": {"_fts": "text", "_ftsx": 1}, "name": "words",
            "weights": {"bio": 1, "title": 5}, "default_language": "english",
            "language_override": "language", "textIndexVersion": 3},
            doc! {"v": 2, "key": {"at": 1}, "name": "ttl", "expireAfterSeconds": 3600,
            "partialFilterExpression": {"age": {"$gt": 18}}},
        ];
        assert_eq!(
            statements("shop", "people", &options, false, &indexes),
            r#"use shop
db.createCollection("people", {
  validator: {$jsonSchema: {bsonType: "object", required: ["name"]}},
  validationLevel: "moderate",
  validationAction: "warn"
})
db.people.createIndex({name: 1, age: -1}, {name: "name_age", unique: true})
db.people.createIndex({bio: "text", title: "text"}, {
  name: "words",
  weights: {bio: 1, title: 5},
  default_language: "english",
  language_override: "language",
  textIndexVersion: 3
})
db.people.createIndex({at: 1}, {
  name: "ttl",
  expireAfterSeconds: 3600,
  partialFilterExpression: {age: {$gt: 18}}
})"#
        );
    }

    #[test]
    fn a_view_an_odd_name_and_no_options() {
        let view = doc! {"viewOn": "people", "pipeline": [{"$match": {"age": {"$gte": 30}}}],
        "collation": {"locale": "fr"}};
        assert_eq!(
            statements("shop", "adults", &view, true, &[]),
            "use shop\ndb.createView(\"adults\", \"people\", [{$match: {age: {$gte: 30}}}], \
             {\n  collation: {locale: \"fr\"}\n})"
        );
        let indexes = vec![doc! {"v": 2, "key": {"n": 1}, "name": "n_1"}];
        assert_eq!(
            statements("shop", "my orders", &Document::new(), false, &indexes),
            "use shop\ndb.createCollection(\"my orders\")\n\
             db.getCollection(\"my orders\").createIndex({n: 1}, {name: \"n_1\"})"
        );
    }

    /// On a collection with a collation, an index listed without one has
    /// the simple collation, which is written; one with a collation keeps
    /// it.
    #[test]
    fn an_index_without_the_collections_collation() {
        let options = doc! {"collation": {"locale": "fr", "strength": 3}};
        let indexes = vec![
            doc! {"v": 2, "key": {"_id": 1}, "name": "_id_", "collation": {"locale": "fr", "strength": 3}},
            doc! {"v": 2, "key": {"a": 1}, "name": "a", "collation": {"locale": "fr", "strength": 2}},
            doc! {"v": 2, "key": {"b": 1}, "name": "b"},
        ];
        assert_eq!(
            statements("shop", "people", &options, false, &indexes),
            "use shop\n\
             db.createCollection(\"people\", {collation: {locale: \"fr\", strength: 3}})\n\
             db.people.createIndex({a: 1}, {\n  \
               name: \"a\",\n  \
               collation: {locale: \"fr\", strength: 2}\n\
             })\n\
             db.people.createIndex({b: 1}, {name: \"b\", collation: {locale: \"simple\"}})"
        );
    }

    /// Each statement is one the adapter's parser reads (as a write it
    /// refuses), so the editor splits and colours them as the shell's.
    #[test]
    fn the_statements_read_as_the_shells() {
        let text = statements(
            "shop",
            "people",
            &doc! {"capped": true, "size": 1_048_576, "max": 100},
            false,
            &[doc! {"v": 2, "key": {"loc": "2dsphere"}, "name": "loc"}],
        );
        let parts = tablecli_core::split_statements(&text, tablecli_core::Dialect::MongoDb);
        assert_eq!(parts.len(), 3, "{text}");
        for part in &parts[1..] {
            let e = crate::shell::parse(&text[part.range.clone()]).expect_err("a write");
            assert!(e.to_string().contains("writes, and this version"), "{e}");
        }
    }
}
