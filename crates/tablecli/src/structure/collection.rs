//! A MongoDB collection's structure page (`I`): its fields from a sample
//! of its documents, its indexes with their options, sizes and uses, its
//! validation rule and options, or what a view is a view of; and what
//! couldn't be read. Documents (an index's keys, a partial filter, a
//! validator, a pipeline) are written in the shell's syntax, from the
//! Extended JSON `tablecli_core::table_info` carries (ADR 0026).

use std::fmt::Write as _;

use tablecli_core::{IndexInfo, Sample, SampledField, TableInfo};
use unicode_width::UnicodeWidthStr;

use crate::ui::json_tree::{Node, parse, read_extended};

/// The widest a document is written on one line before it is laid out
/// over several.
const WIDTH: usize = 76;

/// Whether `info` is a collection's: what only a collection has (a
/// sample, options), or no columns with what a table may have too (parts
/// not read, indexes described by the database, as ClickHouse's are).
pub(crate) fn is_collection(info: &TableInfo) -> bool {
    info.sample.is_some()
        || info.collection_options.is_some()
        || (info.columns.is_empty()
            && (!info.unread.is_empty() || info.indexes.iter().any(|i| i.spec.is_some())))
}

/// The page's text.
pub(crate) fn text(info: &TableInfo) -> String {
    let mut out = String::new();
    let options = info
        .collection_options
        .as_deref()
        .and_then(document)
        .unwrap_or_default();
    let get = |name: &str| options.iter().find(|(k, _)| k == name).map(|(_, v)| v);
    if let Some(sample) = &info.sample {
        fields(&mut out, sample, get("viewOn").is_some());
    }
    if !info.indexes.is_empty() {
        indexes(&mut out, &info.indexes, get("collation"));
    }
    if let Some(view_on) = get("viewOn") {
        let _ = writeln!(out, "\nView of {}", plain(view_on));
        if let Some(pipeline) = get("pipeline") {
            let _ = writeln!(out, "  {}", pretty(pipeline, 2, 2));
        }
    }
    let validator = get("validator").filter(|v| !matches!(v, Node::Object(f) if f.is_empty()));
    // With a rule, the server's defaults when they aren't set.
    let default = |name: &str, value: &str| {
        get(name)
            .map(compact)
            .or_else(|| validator.is_some().then(|| value.to_owned()))
    };
    let level = default("validationLevel", "strict");
    let action = default("validationAction", "error");
    if validator.is_some() || level.is_some() || action.is_some() {
        let mut how: Vec<String> = Vec::new();
        how.extend(level.map(|l| format!("level {}", l.trim_matches('"'))));
        how.extend(action.map(|a| format!("action {}", a.trim_matches('"'))));
        let how = if how.is_empty() {
            String::new()
        } else {
            format!(" ({})", how.join(", "))
        };
        let _ = writeln!(out, "\nValidation{how}");
        match validator {
            Some(v) => {
                let _ = writeln!(out, "  {}", pretty(v, 2, 2));
            }
            None => {
                let _ = writeln!(out, "  no rule");
            }
        }
    }
    let rest: Vec<&(String, Node)> = options
        .iter()
        .filter(|(k, _)| {
            !matches!(
                k.as_str(),
                "viewOn" | "pipeline" | "validator" | "validationLevel" | "validationAction"
            )
        })
        .collect();
    if !rest.is_empty() {
        let _ = writeln!(out, "\nOptions");
        for (k, v) in rest {
            let key = key_text(k);
            let mut value = pretty(v, 2, key.width() + 4);
            // A capped collection's size, readable.
            if k == "size"
                && let Node::Scalar(n) = v
                && let Ok(n) = n.parse::<f64>()
            {
                let _ = write!(value, " ({})", crate::ui::dashboard::bytes(n));
            }
            let _ = writeln!(out, "  {key}: {value}");
        }
    }
    if !info.unread.is_empty() {
        let _ = writeln!(out, "\nNot read");
        for line in &info.unread {
            let _ = writeln!(out, "  {line}");
        }
    }
    out.trim_start_matches('\n').trim_end().to_owned()
}

/// `n` of `of` as a whole percentage: `<1%` for a few, never `100%` for
/// fewer than all.
fn share(n: u64, of: u64) -> String {
    if of == 0 {
        return "-".to_owned();
    }
    let p = n.saturating_mul(100) / of;
    match p {
        0 if n > 0 => "<1%".to_owned(),
        p => format!("{p}%"),
    }
}

/// A count with its noun: `1 document`, `40 documents`.
fn count(n: u64, noun: &str) -> String {
    if n == 1 {
        format!("1 {noun}")
    } else {
        format!("{n} {noun}s")
    }
}

/// The types of `f`: `string`, `int 75%, string 25%`, `array of string`,
/// `array of int 100%, string 50%` (each element type's share of the
/// arrays that have elements, when one is not in all of them).
fn types(f: &SampledField) -> String {
    let elements = || {
        // Every type's share as soon as one is not in all the arrays.
        let all = f.elements.iter().all(|(_, n)| *n >= f.with_elements);
        let list: Vec<String> = f
            .elements
            .iter()
            .map(|(t, n)| {
                if all {
                    t.clone()
                } else {
                    format!("{t} {}", share(*n, f.with_elements))
                }
            })
            .collect();
        list.join(", ")
    };
    let one = f.types.len() == 1;
    let list: Vec<String> = f
        .types
        .iter()
        .map(|(t, n)| {
            let name = if t == "array" && !f.elements.is_empty() {
                if one {
                    format!("array of {}", elements())
                } else {
                    format!("array (of {})", elements())
                }
            } else {
                t.clone()
            };
            if one && *n >= f.documents {
                name
            } else {
                format!("{name} {}", share(*n, f.documents))
            }
        })
        .collect();
    list.join(", ")
}

fn fields(out: &mut String, sample: &Sample, view: bool) {
    let sampled = count(sample.documents, "document");
    let of = match sample.estimate {
        Some(n) if n != sample.documents => format!(" of about {n}"),
        _ => String::new(),
    };
    if sample.documents == 0 {
        let why = if view {
            "the view gives no document to sample"
        } else {
            "the collection is empty"
        };
        let _ = writeln!(out, "Fields: none, {why}");
        return;
    }
    let _ = writeln!(out, "Fields (from {sampled}{of}, picked at random)");
    let name_w = sample
        .fields
        .iter()
        .map(|f| f.name().width())
        .max()
        .unwrap_or(4)
        .clamp(4, 40);
    for f in &sample.fields {
        let _ = writeln!(
            out,
            "  {}  {:>4}  {}",
            super::pad(&f.name(), name_w),
            share(f.documents, sample.documents),
            types(f)
        );
    }
    if sample.left_out > 0 {
        let _ = writeln!(
            out,
            "  … and {} more {}, each in at most {} ({})",
            sample.left_out,
            if sample.left_out == 1 {
                "field"
            } else {
                "fields"
            },
            count(sample.left_out_documents, "document"),
            share(sample.left_out_documents, sample.documents)
        );
    }
    if sample.fields.iter().all(|f| f.leaf() == "_id") && sample.documents > 1 {
        let _ = writeln!(out, "  (no field besides _id in the documents sampled)");
    }
}

/// `collation`: the collection's, which its indexes have unless made with
/// another.
fn indexes(out: &mut String, list: &[IndexInfo], collation: Option<&Node>) {
    let rows: Vec<IndexRow> = list.iter().map(|i| index_row(i, collation)).collect();
    // Uses are counted since the server started or the index was made:
    // said once when it is the same for all.
    let first = rows.first().and_then(|r| r.since.clone());
    let same = first.is_some() && rows.iter().all(|r| r.since == first);
    match (&first, same) {
        (Some(since), true) => {
            let _ = writeln!(out, "\nIndexes ({}, uses since {since})", list.len());
        }
        _ => {
            let _ = writeln!(out, "\nIndexes ({})", list.len());
        }
    }
    let width = |f: fn(&IndexRow) -> &str| rows.iter().map(|r| f(r).width()).max().unwrap_or(0);
    let name_w = width(|r| &r.name);
    let keys_w = width(|r| &r.keys).min(40);
    let size_w = width(|r| &r.size);
    let uses_w = width(|r| &r.uses);
    for r in &rows {
        let mut uses = r.uses.clone();
        if !same && let Some(since) = &r.since {
            let _ = write!(uses, " since {since}");
        }
        let mut line = format!(
            "  {}  {}",
            super::pad(&r.name, name_w),
            super::pad(&r.keys, keys_w)
        );
        if size_w > 0 {
            let _ = write!(line, "  {:>size_w$}", r.size);
        }
        if uses_w > 0 {
            let _ = write!(line, "  {}", super::pad(&uses, uses_w));
        }
        let _ = write!(line, "  {}", r.notes);
        let _ = writeln!(out, "{}", line.trim_end());
    }
}

/// An index on the page.
struct IndexRow {
    name: String,
    /// `{status: 1, created: -1}`, a text index's fields as `"text"`.
    keys: String,
    /// Its size, or empty when not read.
    size: String,
    /// `12 uses`, or empty when not read.
    uses: String,
    /// Since when the uses are counted, to the minute.
    since: Option<String>,
    /// What is particular about it: unique, partial {…}, TTL….
    notes: String,
}

fn index_row(index: &IndexInfo, collation: Option<&Node>) -> IndexRow {
    let spec = index.spec.as_deref().and_then(document).unwrap_or_default();
    let get = |name: &str| spec.iter().find(|(k, _)| k == name).map(|(_, v)| v);
    let keys = match get("key") {
        Some(Node::Object(keys)) => compact(&Node::Object(text_keys(keys, get("weights")))),
        _ => format!("({})", index.columns.join(", ")),
    };
    let mut notes: Vec<String> = Vec::new();
    if index.primary {
        notes.push("primary key".into());
    }
    let is_true = |v: &Node| matches!(v, Node::Scalar(s) if s == "true");
    for (k, v) in &spec {
        match k.as_str() {
            "v" | "key" | "name" | "ns" | "textIndexVersion" | "2dsphereIndexVersion" => {}
            "unique" | "sparse" | "hidden" => {
                if is_true(v) {
                    notes.push(k.clone());
                }
            }
            "partialFilterExpression" => notes.push(format!("partial {}", compact(v))),
            "expireAfterSeconds" => notes.push(format!("TTL {} s", compact(v))),
            "weights" => {
                let all_one = matches!(v, Node::Object(w)
                    if w.iter().all(|(_, n)| matches!(n, Node::Scalar(s) if s == "1")));
                if !all_one {
                    notes.push(format!("weights {}", compact(v)));
                }
            }
            "default_language" if compact(v) == "\"english\"" => {}
            "default_language" => notes.push(format!("language {}", compact(v))),
            "language_override" if compact(v) == "\"language\"" => {}
            // Shown under Options when it is the collection's.
            "collation" if collation.is_some_and(|c| compact(c) == compact(v)) => {}
            "collation" => notes.push(collation_note(v)),
            _ => notes.push(format!("{}: {}", key_text(k), compact(v))),
        }
    }
    // Listed without one on a collection that has one: made with the
    // simple collation.
    if collation.is_some() && index.spec.is_some() && get("collation").is_none() {
        notes.push("collation simple".into());
    }
    if index.unique && !notes.iter().any(|n| n == "unique") && !index.primary {
        notes.push("unique".into());
    }
    let size = index
        .size
        .map(|size| crate::ui::dashboard::bytes(size as f64))
        .unwrap_or_default();
    let uses = index
        .uses
        .as_ref()
        .map(|u| count(u.ops, "use"))
        .unwrap_or_default();
    // `2026-12-09 10:00:00.123+00`: to the minute, in UTC.
    let since = index
        .uses
        .as_ref()
        .and_then(|u| u.since.as_ref())
        .map(|since| {
            let utc = since.ends_with("+00");
            let minute: String = since.chars().take(16).collect();
            format!("{minute}{}", if utc { " UTC" } else { "" })
        });
    IndexRow {
        name: index.name.clone(),
        keys,
        size,
        uses,
        since,
        notes: notes.join(", "),
    }
}

/// A collation in short: `collation fr, strength 2`, its locale and what
/// differs from the defaults (the ICU version left out).
fn collation_note(collation: &Node) -> String {
    let Node::Object(fields) = collation else {
        return format!("collation {}", compact(collation));
    };
    let get = |name: &str| {
        fields
            .iter()
            .find(|(k, _)| unquote(k) == name)
            .map(|(_, v)| plain(v))
    };
    let locale = get("locale").unwrap_or_else(|| "?".to_owned());
    let mut parts = vec![format!("collation {locale}")];
    // `backwards` is on by default for Canadian French only.
    let backwards = if locale == "fr_CA" { "true" } else { "false" };
    let defaults = [
        ("strength", "3"),
        ("caseLevel", "false"),
        ("caseFirst", "off"),
        ("numericOrdering", "false"),
        ("alternate", "non-ignorable"),
        ("maxVariable", "punct"),
        ("normalization", "false"),
        ("backwards", backwards),
    ];
    for (k, v) in fields {
        let k = unquote(k);
        if k == "locale" || k == "version" {
            continue;
        }
        let value = plain(v);
        match defaults.iter().find(|(name, _)| *name == k) {
            Some((_, default)) if *default == value => {}
            // Not a default but a switch on: its name alone.
            Some(_) if value == "true" => parts.push(k),
            _ => parts.push(format!("{k} {value}")),
        }
    }
    parts.join(", ")
}

/// A text index's keys as created: its `_fts`/`_ftsx` pair replaced by
/// each field of its weights as `"text"`.
fn text_keys(keys: &[(String, Node)], weights: Option<&Node>) -> Vec<(String, Node)> {
    let Some(Node::Object(weights)) = weights else {
        return keys.to_vec();
    };
    let mut out = Vec::new();
    for (k, v) in keys {
        match unquote(k).as_str() {
            "_fts" => out.extend(
                weights
                    .iter()
                    .map(|(w, _)| (w.clone(), Node::Scalar("\"text\"".into()))),
            ),
            "_ftsx" => {}
            _ => out.push((k.clone(), v.clone())),
        }
    }
    out
}

/// The fields of the JSON document `json`, read as the shell writes them
/// (Extended JSON values as `ObjectId(…)`, `ISODate(…)`), keys unquoted.
fn document(json: &str) -> Option<Vec<(String, Node)>> {
    match read_extended(parse(json)?) {
        Node::Object(fields) => Some(fields.into_iter().map(|(k, v)| (unquote(&k), v)).collect()),
        _ => None,
    }
}

/// A key's text without its quotes and escapes.
fn unquote(raw: &str) -> String {
    serde_json::from_str::<String>(raw).unwrap_or_else(|_| raw.trim_matches('"').to_owned())
}

/// A key as the shell writes it: bare when it is a name (`status`,
/// `$match`), else quoted (`"customer.name"`).
fn key_text(key: &str) -> String {
    let key = if key.starts_with('"') {
        unquote(key)
    } else {
        key.to_owned()
    };
    let mut chars = key.chars();
    let bare = chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_' || c == '$')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$');
    if bare {
        key
    } else {
        tablecli_core::mongo::quote(&key)
    }
}

/// A string's text without its quotes; anything else as [`compact`].
fn plain(node: &Node) -> String {
    match node {
        Node::Scalar(s) if s.starts_with('"') => unquote(s),
        other => compact(other),
    }
}

/// `node` on one line in the shell's syntax.
fn compact(node: &Node) -> String {
    match node {
        Node::Scalar(s) => s.clone(),
        Node::Typed { shown, .. } => shown.clone(),
        Node::Array(items) => {
            let items: Vec<String> = items.iter().map(compact).collect();
            format!("[{}]", items.join(", "))
        }
        Node::Object(fields) if fields.is_empty() => "{}".to_owned(),
        Node::Object(fields) => {
            let fields: Vec<String> = fields
                .iter()
                .map(|(k, v)| format!("{}: {}", key_text(k), compact(v)))
                .collect();
            format!("{{{}}}", fields.join(", "))
        }
    }
}

/// `node` in the shell's syntax, starting at column `at` of a line
/// indented by `indent`: on one line if it fits in [`WIDTH`], else one
/// field or element a line.
fn pretty(node: &Node, indent: usize, at: usize) -> String {
    let flat = compact(node);
    if at + flat.width() <= WIDTH {
        return flat;
    }
    let pad = " ".repeat(indent + 2);
    let (open, close, lines): (&str, &str, Vec<String>) = match node {
        Node::Array(items) if !items.is_empty() => (
            "[",
            "]",
            items
                .iter()
                .map(|i| format!("{pad}{}", pretty(i, indent + 2, indent + 2)))
                .collect(),
        ),
        Node::Object(fields) if !fields.is_empty() => (
            "{",
            "}",
            fields
                .iter()
                .map(|(k, v)| {
                    let key = key_text(k);
                    let at = indent + 2 + key.width() + 2;
                    format!("{pad}{key}: {}", pretty(v, indent + 2, at))
                })
                .collect(),
        ),
        _ => return flat,
    };
    format!(
        "{open}\n{}\n{}{close}",
        lines.join(",\n"),
        " ".repeat(indent)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use tablecli_core::IndexUses;

    fn field(path: &str, documents: u64, types: &[(&str, u64)]) -> SampledField {
        SampledField {
            path: path.split('.').map(str::to_owned).collect(),
            documents,
            types: types.iter().map(|(t, n)| ((*t).to_owned(), *n)).collect(),
            ..SampledField::default()
        }
    }

    #[test]
    fn a_collection_reads_as_its_fields_indexes_and_settings() {
        let mut tags = field("tags", 30, &[("array", 30)]);
        tags.elements = vec![("string".into(), 30), ("int".into(), 15)];
        tags.with_elements = 30;
        let info = TableInfo {
            sample: Some(Box::new(Sample {
                documents: 40,
                estimate: Some(1200),
                fields: vec![
                    field("_id", 40, &[("objectId", 40)]),
                    field("age", 40, &[("int", 30), ("string", 10)]),
                    field("address", 40, &[("object", 40)]),
                    field("address.city", 39, &[("string", 39)]),
                    field("nickname", 1, &[("string", 1)]),
                    tags,
                ],
                ..Sample::default()
            })),
            indexes: vec![
                IndexInfo {
                    name: "_id_".into(),
                    columns: vec!["_id".into()],
                    primary: true,
                    unique: true,
                    spec: Some(r#"{"v": 2, "key": {"_id": 1}, "name": "_id_"}"#.into()),
                    size: Some(20480),
                    uses: Some(IndexUses {
                        ops: 12,
                        since: Some("2026-12-09 10:00:00.123+00".into()),
                    }),
                },
                IndexInfo {
                    name: "adults".into(),
                    columns: vec!["age".into()],
                    spec: Some(
                        r#"{"v": 2, "key": {"age": 1}, "name": "adults", "sparse": true, "partialFilterExpression": {"age": {"$gt": 18}, "at": {"$date": "2026-01-01T00:00:00Z"}}, "expireAfterSeconds": 3600, "hidden": true}"#
                            .into(),
                    ),
                    ..IndexInfo::default()
                },
                IndexInfo {
                    name: "words".into(),
                    columns: vec!["_fts".into(), "_ftsx".into()],
                    spec: Some(
                        r#"{"v": 2, "key": {"_fts": "text", "_ftsx": 1}, "name": "words", "weights": {"bio": 1, "title": 5}, "default_language": "english", "language_override": "language", "textIndexVersion": 3}"#
                            .into(),
                    ),
                    ..IndexInfo::default()
                },
            ],
            collection_options: Some(
                r#"{"validator": {"$jsonSchema": {"bsonType": "object", "required": ["name"]}}, "validationLevel": "moderate", "validationAction": "warn", "capped": true, "size": 1048576}"#
                    .into(),
            ),
            unread: vec!["Index uses ($indexStats): not authorized on shop".into()],
            ..TableInfo::default()
        };
        assert!(is_collection(&info));
        let text = text(&info);
        assert_eq!(
            text,
            r#"Fields (from 40 documents of about 1200, picked at random)
  _id           100%  objectId
  age           100%  int 75%, string 25%
  address       100%  object
  address.city   97%  string
  nickname        2%  string
  tags           75%  array of string 100%, int 50%

Indexes (3)
  _id_    {_id: 1}                      20 KiB  12 uses since 2026-12-09 10:00 UTC  primary key
  adults  {age: 1}                                       sparse, partial {age: {$gt: 18}, at: ISODate("2026-01-01T00:00:00Z")}, TTL 3600 s, hidden
  words   {bio: "text", title: "text"}                   weights {bio: 1, title: 5}

Validation (level moderate, action warn)
  {$jsonSchema: {bsonType: "object", required: ["name"]}}

Options
  capped: true
  size: 1048576 (1.0 MiB)

Not read
  Index uses ($indexStats): not authorized on shop"#
        );
    }

    #[test]
    fn a_view_says_what_it_is_a_view_of() {
        let info = TableInfo {
            sample: Some(Box::default()),
            collection_options: Some(
                r#"{"viewOn": "people", "pipeline": [{"$match": {"age": {"$gte": 30}, "name": {"$regex": "^a very long name that needs some room", "$options": "i"}}}, {"$project": {"name": 1}}]}"#
                    .into(),
            ),
            ..TableInfo::default()
        };
        assert_eq!(
            text(&info),
            r#"Fields: none, the view gives no document to sample

View of people
  [
    {
      $match: {
        age: {$gte: 30},
        name: {
          $regex: "^a very long name that needs some room",
          $options: "i"
        }
      }
    },
    {$project: {name: 1}}
  ]"#
        );
    }

    #[test]
    fn an_empty_collection_and_documents_that_share_no_field() {
        let empty = TableInfo {
            sample: Some(Box::new(Sample {
                estimate: Some(0),
                ..Sample::default()
            })),
            ..TableInfo::default()
        };
        assert_eq!(text(&empty), "Fields: none, the collection is empty");
        let loose = TableInfo {
            sample: Some(Box::new(Sample {
                documents: 1000,
                estimate: Some(1000),
                fields: vec![
                    field("_id", 1000, &[("objectId", 1000)]),
                    field("f0", 1, &[("int", 1)]),
                ],
                left_out: 998,
                left_out_documents: 1,
            })),
            ..TableInfo::default()
        };
        assert_eq!(
            text(&loose),
            "Fields (from 1000 documents, picked at random)\n  \
             _id   100%  objectId\n  \
             f0     <1%  int\n  \
             … and 998 more fields, each in at most 1 document (<1%)"
        );
    }

    /// As MongoDB 8.0 lists a collection made with `{locale: "fr"}` and
    /// four indexes: one with its collation, one with strength 2, one
    /// with the simple collation (listed without one), one in English.
    #[test]
    fn an_index_says_its_collation_only_when_not_the_collections() {
        let fr = |strength: u8| {
            format!(
                r#"{{"locale": "fr", "caseLevel": false, "caseFirst": "off", "strength": {strength}, "numericOrdering": false, "alternate": "non-ignorable", "maxVariable": "punct", "normalization": false, "backwards": false, "version": "57.1"}}"#
            )
        };
        let index = |name: &str, key: &str, collation: Option<String>| IndexInfo {
            name: name.into(),
            columns: vec![key.into()],
            primary: name == "_id_",
            spec: Some(match collation {
                Some(c) => format!(
                    r#"{{"v": 2, "key": {{"{key}": 1}}, "name": "{name}", "collation": {c}}}"#
                ),
                None => format!(r#"{{"v": 2, "key": {{"{key}": 1}}, "name": "{name}"}}"#),
            }),
            ..IndexInfo::default()
        };
        let en = r#"{"locale": "en", "caseLevel": false, "caseFirst": "upper", "strength": 3, "numericOrdering": true, "alternate": "non-ignorable", "maxVariable": "punct", "normalization": false, "backwards": false, "version": "57.1"}"#;
        let info = TableInfo {
            indexes: vec![
                index("_id_", "_id", Some(fr(3))),
                index("same", "name", Some(fr(3))),
                index("fr2", "n", Some(fr(2))),
                index("simple", "m", None),
                index("en", "e", Some(en.into())),
            ],
            collection_options: Some(format!(r#"{{"collation": {}}}"#, fr(3))),
            ..TableInfo::default()
        };
        let text = text(&info);
        let indexes: Vec<&str> = text.lines().take(6).collect();
        assert_eq!(
            indexes,
            [
                "Indexes (5)",
                "  _id_    {_id: 1}   primary key",
                "  same    {name: 1}",
                "  fr2     {n: 1}     collation fr, strength 2",
                "  simple  {m: 1}     collation simple",
                "  en      {e: 1}     collation en, caseFirst upper, numericOrdering",
            ],
            "{text}"
        );
        // The collection's own is under Options, in full.
        assert!(
            text.contains("\nOptions\n  collation: {\n    locale: \"fr\","),
            "{text}"
        );
        // On a collection without a collation, an index's is said short.
        let plain = TableInfo {
            indexes: vec![index("fr2", "n", Some(fr(2))), index("m", "m", None)],
            ..TableInfo::default()
        };
        assert_eq!(
            super::text(&plain),
            "Indexes (2)\n  fr2  {n: 1}  collation fr, strength 2\n  m    {m: 1}"
        );
        assert_eq!(
            collation_note(&Node::Object(vec![
                ("\"locale\"".into(), Node::Scalar("\"fr_CA\"".into())),
                ("\"backwards\"".into(), Node::Scalar("false".into())),
            ])),
            "collation fr_CA, backwards false"
        );
    }

    #[test]
    fn keys_are_bare_when_they_are_names() {
        assert_eq!(key_text("\"status\""), "status");
        assert_eq!(key_text("\"$gt\""), "$gt");
        assert_eq!(key_text("\"customer.name\""), "\"customer.name\"");
        assert_eq!(key_text("\"2d\""), "\"2d\"");
        assert_eq!(key_text("\"\""), "\"\"");
    }
}
