//! ClickHouse: a table's structure from its `system` tables. Columns with
//! the kind of their default (`DEFAULT`, `MATERIALIZED`, `ALIAS`,
//! `EPHEMERAL`), comments and codecs; the primary key (sparse, so not
//! unique) and skip indexes; and as properties what a ClickHouse user
//! looks at: the engine, its keys, TTL and settings, rows, sizes, parts
//! and partitions, projections; a view's query, a materialized view's
//! query and target, a dictionary's source, layout and lifetime.
//!
//! Only `system.tables` and `system.columns` are needed. What else the
//! server refuses (an older server without `system.projections`, a user
//! not allowed to read `system.parts`) is said in [`TableInfo::unread`].

use super::{ColumnInfo, IndexInfo, TableInfo, quote_literal, rows, text, truthy, unread};
use crate::adapter::Connection;
use crate::catalog::{ObjectKind, ObjectPath};
use crate::dialect::Dialect;
use crate::error::Result;
use crate::value::Value;

const D: Dialect = Dialect::ClickHouse;

/// The structure of the table, view or dictionary at `path`.
pub(super) async fn info(conn: &dyn Connection, path: &ObjectPath) -> Result<Option<TableInfo>> {
    let Some(rel) = path.relation() else {
        return Ok(None);
    };
    let q = |s: &str| quote_literal(D, s);
    let db = match path.find(ObjectKind::Database) {
        Some(db) => q(db)?,
        None => "currentDatabase()".to_owned(),
    };
    let table = q(&rel.name)?;
    let where_ = format!("database = {db} AND table = {table}");

    let columns = rows(
        conn,
        &format!(
            "SELECT name, type, default_kind, default_expression, comment, \
             is_in_primary_key, compression_codec \
             FROM system.columns WHERE {where_} ORDER BY position"
        ),
    )
    .await?;
    let mut info = TableInfo::default();
    for r in &columns {
        let name = text(r.first()).unwrap_or_default();
        let type_name = text(r.get(1)).unwrap_or_default();
        if let Some(comment) = text(r.get(4)).filter(|c| !c.is_empty()) {
            info.comments.push((name.clone(), comment));
        }
        info.columns.push(ColumnInfo {
            nullable: is_nullable(&type_name),
            default: default_text(
                text(r.get(2)).as_deref().unwrap_or(""),
                text(r.get(3)).as_deref().unwrap_or(""),
            ),
            primary_key: truthy(r.get(5)),
            name,
            type_name,
        });
    }

    let tables = rows(
        conn,
        &format!(
            "SELECT engine, engine_full, as_select, partition_key, sorting_key, primary_key, \
             sampling_key, comment, toString(total_rows), create_table_query, toString(uuid) \
             FROM system.tables WHERE database = {db} AND name = {table}"
        ),
    )
    .await?;
    let Some(t) = tables.first() else {
        return Ok(Some(info));
    };
    let field = |i: usize| text(t.get(i)).unwrap_or_default();
    let engine = field(0);
    let props = &mut info.properties;
    let mut put = |label: &str, value: String| {
        if !value.is_empty() {
            props.push((label.to_owned(), value));
        }
    };
    // Where the rows are kept: the table, or a materialized view's target.
    let mut storage: Option<(String, String)> = None;
    match engine.as_str() {
        "View" | "LiveView" | "WindowView" => {
            put("Engine", engine.clone());
            put("Query", field(2));
        }
        "MaterializedView" => {
            put("Engine", engine.clone());
            put("Query", field(2));
            match mv_target(&field(9)) {
                Some(target) => put("Target", target),
                None => {
                    // The hidden table it writes to: `.inner_id.<uuid>` in
                    // an Atomic database, `.inner.<name>` in an Ordinary one.
                    let names = [
                        format!(".inner_id.{}", field(10)),
                        format!(".inner.{}", rel.name),
                    ];
                    let inner = rows(
                        conn,
                        &format!(
                            "SELECT name, engine_full FROM system.tables \
                             WHERE database = {db} AND name IN ({}, {})",
                            q(&names[0])?,
                            q(&names[1])?
                        ),
                    )
                    .await
                    .unwrap_or_default();
                    if let Some(r) = inner.first() {
                        let name = text(r.first()).unwrap_or_default();
                        put("Target", format!("{name} (the view's own table)"));
                        put(
                            "Target engine",
                            without_default_settings(&text(r.get(1)).unwrap_or_default()),
                        );
                        storage = Some((db.clone(), q(&name)?));
                    }
                }
            }
        }
        "Dictionary" => {
            put("Engine", engine.clone());
            let mut create = field(9);
            if create.is_empty() {
                // Not in `system.tables` for every user: asked for.
                create = rows(
                    conn,
                    &format!(
                        "SHOW CREATE DICTIONARY {}.{}",
                        D.quote_ident(path.find(ObjectKind::Database).unwrap_or_default()),
                        D.quote_ident(&rel.name)
                    ),
                )
                .await
                .ok()
                .and_then(|r| r.first().and_then(|r| text(r.first())))
                .unwrap_or_default();
            }
            if let Some(key) =
                dictionary(conn, &db, &table, &create, &mut put, &mut info.unread).await
            {
                // Its key identifies an entry.
                for c in &mut info.columns {
                    c.primary_key = key.contains(&c.name);
                }
            }
        }
        _ => {
            let (head, clauses) = split_engine(&field(1));
            put(
                "Engine",
                if head.is_empty() {
                    engine.clone()
                } else {
                    head
                },
            );
            let sorting = field(4);
            let primary = field(5);
            put("Sorting key", sorting.clone());
            info.sorting_key = split_list(&sorting)
                .iter()
                .filter_map(|e| column_name(e))
                .collect();
            if primary != sorting {
                put("Primary key", primary.clone());
            }
            put("Partition key", field(3));
            put("Sampling key", field(6));
            for (keyword, body) in &clauses {
                match *keyword {
                    "TTL" => put("TTL", body.clone()),
                    "SETTINGS" => put("Settings", non_default_settings(body)),
                    _ => {}
                }
            }
            if engine.ends_with("MergeTree") {
                storage = Some((db.clone(), table.clone()));
                if !primary.is_empty() {
                    // Sparse: a mark per granule, many rows per key.
                    info.indexes.push(IndexInfo {
                        name: "(primary key)".into(),
                        columns: split_list(&primary),
                        unique: false,
                        primary: true,
                        spec: Some("sparse, one mark per granule".into()),
                        ..IndexInfo::default()
                    });
                }
            }
        }
    }
    let props = &mut info.properties;
    let mut put = |label: &str, value: String| {
        if !value.is_empty() {
            props.push((label.to_owned(), value));
        }
    };
    put("Comment", field(7));
    if !matches!(
        engine.as_str(),
        "Dictionary" | "View" | "LiveView" | "WindowView" | "MaterializedView"
    ) {
        put("Rows", field(8));
    }

    if let Some((sdb, stable)) = &storage {
        let parts = rows(
            conn,
            &format!(
                "SELECT count(), uniqExact(partition_id), \
                 formatReadableSize(sum(bytes_on_disk)), \
                 formatReadableSize(sum(data_uncompressed_bytes)), \
                 if(sum(data_compressed_bytes) = 0, '', \
                    toString(round(sum(data_uncompressed_bytes) / sum(data_compressed_bytes), 2))), \
                 sum(rows) \
                 FROM system.parts WHERE database = {sdb} AND table = {stable} AND active"
            ),
        )
        .await;
        match parts {
            Ok(r) => {
                if let Some(r) = r.first() {
                    let f = |i: usize| text(r.get(i)).unwrap_or_default();
                    if storage.as_ref().is_some_and(|(_, t)| *t != table) {
                        put("Rows", f(5));
                    }
                    if f(0) != "0" {
                        put("Size on disk", f(2));
                        let ratio = f(4);
                        put(
                            "Uncompressed",
                            if ratio.is_empty() {
                                f(3)
                            } else {
                                format!("{}, compression ratio {ratio}", f(3))
                            },
                        );
                    }
                    put("Parts (active)", f(0));
                    put("Partitions", f(1));
                }
            }
            Err(e) => info.unread.push(unread("Parts and sizes", "SELECT", &e)),
        }
    }

    if storage.as_ref().is_some_and(|(_, t)| *t == table) {
        match rows(
            conn,
            &format!(
                "SELECT name, type_full, expr, granularity, data_compressed_bytes \
                 FROM system.data_skipping_indices WHERE {where_}"
            ),
        )
        .await
        {
            Ok(skips) => info.indexes.extend(skips.iter().map(|r| IndexInfo {
                name: text(r.first()).unwrap_or_default(),
                columns: vec![text(r.get(2)).unwrap_or_default()],
                spec: Some(format!(
                    "skip index {}, granularity {}",
                    text(r.get(1)).unwrap_or_default(),
                    text(r.get(3)).unwrap_or_default()
                )),
                size: number(r.get(4)),
                ..IndexInfo::default()
            })),
            Err(e) => info.unread.push(unread("Skip indexes", "SELECT", &e)),
        }
        match rows(
            conn,
            &format!("SELECT name, query FROM system.projections WHERE {where_}"),
        )
        .await
        {
            Ok(projections) => {
                for r in &projections {
                    info.properties.push((
                        format!("Projection {}", text(r.first()).unwrap_or_default()),
                        text(r.get(1)).unwrap_or_default(),
                    ));
                }
            }
            Err(e) => info.unread.push(unread("Projections", "SELECT", &e)),
        }
    }
    for c in &columns {
        if let Some(codec) = text(c.get(6)).filter(|c| !c.is_empty()) {
            let name = text(c.first()).unwrap_or_default();
            info.properties.push((format!("Codec of {name}"), codec));
        }
    }
    Ok(Some(info))
}

/// A dictionary's source, layout, key, lifetime and state, from
/// `system.dictionaries`; returns its key's columns.
async fn dictionary(
    conn: &dyn Connection,
    db: &str,
    name: &str,
    create: &str,
    put: &mut impl FnMut(&str, String),
    unread_lines: &mut Vec<String>,
) -> Option<Vec<String>> {
    let sql = format!(
        "SELECT source, type, arrayStringConcat(`key.names`, ', '), lifetime_min, lifetime_max, \
         status, element_count, formatReadableSize(bytes_allocated), \
         toString(last_successful_update_time), last_exception \
         FROM system.dictionaries WHERE database = {db} AND name = {name}"
    );
    match rows(conn, &sql).await {
        Ok(r) => {
            let r = r.first()?;
            let f = |i: usize| text(r.get(i)).unwrap_or_default();
            // Until it is first used, a dictionary isn't loaded and these
            // are empty: what its definition says instead (the source's
            // kind only, not its settings, which may hold a password).
            let declared = |clause: &str| call_argument(create, clause).unwrap_or_default();
            let source = f(0);
            put(
                "Source",
                if source.is_empty() {
                    let s = declared("SOURCE");
                    s.split('(').next().unwrap_or("").trim().to_owned()
                } else {
                    source
                },
            );
            let layout = f(1);
            put(
                "Layout",
                if layout.is_empty() {
                    declared("LAYOUT")
                } else {
                    layout
                },
            );
            put("Key", f(2));
            let (min, max) = (f(3), f(4));
            put(
                "Lifetime",
                if f(5) == "NOT_LOADED" {
                    declared("LIFETIME")
                } else if min == max {
                    format!("{max} s")
                } else {
                    format!("{min} to {max} s")
                },
            );
            put("Status", f(5));
            put("Elements", f(6));
            put("Memory", f(7));
            put("Last update", f(8).replace("1970-01-01 00:00:00", ""));
            put("Last error", f(9));
            Some(split_list(&f(2)))
        }
        Err(e) => {
            unread_lines.push(unread("Dictionary", "SELECT", &e));
            None
        }
    }
}

/// The text inside `KEYWORD(…)` at the top level of `create` (a
/// dictionary's `LAYOUT(HASHED())`: `HASHED()`).
fn call_argument(create: &str, keyword: &str) -> Option<String> {
    let mut found = None;
    scan(create, |i, b| {
        if b == b'(' && create[..i].ends_with(keyword) {
            let before = create[..i - keyword.len()].chars().next_back();
            if before.is_none_or(|c| c == ' ') {
                found = Some(i);
                return true;
            }
        }
        false
    });
    let open = found?;
    let inner = &create[open + 1..];
    // The matching bracket: the first byte at depth 0 of the rest is `)`.
    let close = scan(inner, |_, b| b == b')')?;
    Some(inner[..close].trim().to_owned())
}

/// `Nullable(T)`, also inside `LowCardinality`.
fn is_nullable(type_name: &str) -> bool {
    type_name.starts_with("Nullable(") || type_name.starts_with("LowCardinality(Nullable(")
}

/// [`ColumnInfo::default`] for a column with `kind` and `expression` from
/// `system.columns`: the expression of a plain default, the kind and the
/// expression of the others, nothing without one.
fn default_text(kind: &str, expression: &str) -> Option<String> {
    match (kind, expression) {
        ("", _) => None,
        ("DEFAULT", e) => Some(e.to_owned()).filter(|e| !e.is_empty()),
        (k, "") => Some(k.to_owned()),
        (k, e) => Some(format!("{k} {e}")),
    }
}

/// A number in a cell.
fn number(v: Option<&Value>) -> Option<u64> {
    match v? {
        Value::UInt(u) => Some(*u),
        Value::Int(i) => u64::try_from(*i).ok(),
        other => other.to_string().parse().ok(),
    }
}

/// Splits `text` at the commas outside brackets and quotes.
fn split_list(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut start = 0;
    scan(text, |i, b| {
        if b == b',' {
            out.push(text[start..i].trim().to_owned());
            start = i + 1;
        }
        false
    });
    let last = text[start..].trim();
    if !last.is_empty() {
        out.push(last.to_owned());
    }
    out
}

/// The column an entry of a key names (`id`, `` `my col` ``, `n.x`), or
/// `None` for an expression (`toDate(ts)`, `id % 8`).
fn column_name(entry: &str) -> Option<String> {
    let e = entry.trim();
    if let Some(inner) = e.strip_prefix('`').and_then(|r| r.strip_suffix('`')) {
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(c) = chars.next() {
            match c {
                '\\' => out.push(chars.next()?),
                // An unescaped backquote: not one name.
                '`' => return None,
                c => out.push(c),
            }
        }
        return Some(out);
    }
    let plain = e
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && e.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.');
    plain.then(|| e.to_owned())
}

/// Calls `at(i, byte)` for each byte of `text` outside brackets and
/// quotes (and for each opening one, and a closing one that closes
/// nothing), until it returns `true`; returns that index.
fn scan(text: &str, mut at: impl FnMut(usize, u8) -> bool) -> Option<usize> {
    let bytes = text.as_bytes();
    let (mut depth, mut quote, mut escaped) = (0usize, None::<u8>, false);
    for (i, &b) in bytes.iter().enumerate() {
        if let Some(q) = quote {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == q {
                quote = None;
            }
            continue;
        }
        // An opening quote or bracket at depth 0 is seen too (a word may
        // start with one); what is inside is not.
        if depth == 0 && matches!(b, b'\'' | b'"' | b'`' | b'(' | b'[') && at(i, b) {
            return Some(i);
        }
        match b {
            b'\'' | b'"' | b'`' => quote = Some(b),
            b'(' | b'[' => depth += 1,
            // One that closes nothing opened in `text` is seen too.
            b')' | b']' if depth == 0 => {
                if at(i, b) {
                    return Some(i);
                }
            }
            b')' | b']' => depth -= 1,
            _ if depth == 0 && at(i, b) => return Some(i),
            _ => {}
        }
    }
    None
}

/// The clauses of an `engine_full` after the engine.
const CLAUSES: [&str; 7] = [
    "PARTITION BY",
    "PRIMARY KEY",
    "ORDER BY",
    "SAMPLE BY",
    "TTL",
    "SETTINGS",
    "COMMENT",
];

/// `engine_full` as the engine with its arguments
/// (`ReplacingMergeTree(version)`) and its clauses, each `(keyword, body)`.
fn split_engine(engine_full: &str) -> (String, Vec<(&'static str, String)>) {
    let mut marks: Vec<(usize, &'static str)> = Vec::new();
    scan(engine_full, |i, b| {
        if b == b' ' {
            let rest = &engine_full[i + 1..];
            if let Some(k) = CLAUSES
                .iter()
                .find(|k| rest.starts_with(*k) && rest[k.len()..].starts_with(' '))
            {
                marks.push((i, k));
            }
        }
        false
    });
    let head = engine_full[..marks.first().map_or(engine_full.len(), |m| m.0)]
        .trim()
        .to_owned();
    let clauses = marks
        .iter()
        .enumerate()
        .map(|(n, &(i, k))| {
            let end = marks.get(n + 1).map_or(engine_full.len(), |m| m.0);
            (k, engine_full[i + 1 + k.len()..end].trim().to_owned())
        })
        .collect();
    (head, clauses)
}

/// `engine_full` without the default setting every table is written with
/// ([`non_default_settings`]).
fn without_default_settings(engine_full: &str) -> String {
    let (head, clauses) = split_engine(engine_full);
    let mut out = head;
    for (keyword, body) in clauses {
        let body = if keyword == "SETTINGS" {
            non_default_settings(&body)
        } else {
            body
        };
        if !body.is_empty() {
            out.push_str(&format!(" {keyword} {body}"));
        }
    }
    out
}

/// A `SETTINGS` clause without the one every table is written with
/// (`index_granularity = 8192`, the default).
fn non_default_settings(body: &str) -> String {
    split_list(body)
        .into_iter()
        .filter(|s| s.replace(' ', "") != "index_granularity=8192")
        .collect::<Vec<_>>()
        .join(", ")
}

/// Where a materialized view created with `TO` writes: the name after
/// `TO` in its `CREATE MATERIALIZED VIEW db.view [REFRESH …] TO db.target
/// (…) AS SELECT …`. `None` for one that keeps its own table.
fn mv_target(create: &str) -> Option<String> {
    // Words outside brackets and quotes, up to `AS` (the query).
    let mut words: Vec<&str> = Vec::new();
    let mut start: Option<usize> = None;
    let stop = scan(create, |i, b| {
        if b == b' ' {
            if let Some(s) = start.take() {
                words.push(&create[s..i]);
                return matches!(words.last(), Some(&"AS"));
            }
        } else if start.is_none() {
            start = Some(i);
        }
        false
    });
    if stop.is_none()
        && let Some(s) = start
    {
        words.push(&create[s..]);
    }
    let to = words.iter().position(|w| *w == "TO")?;
    words.get(to + 1).map(|w| (*w).to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_names_columns_and_expressions_are_left_out() {
        let names: Vec<String> = split_list("id, toDate(ts), `my col`, n.x, `a\\`b`, id % 8")
            .iter()
            .filter_map(|e| column_name(e))
            .collect();
        assert_eq!(names, ["id", "my col", "n.x", "a`b"]);
        assert_eq!(column_name("tuple()"), None);
        assert_eq!(column_name(""), None);
        assert_eq!(column_name("1"), None);
    }

    #[test]
    fn defaults_by_kind() {
        assert_eq!(default_text("", ""), None);
        assert_eq!(default_text("DEFAULT", "'view'").as_deref(), Some("'view'"));
        assert_eq!(
            default_text("MATERIALIZED", "toDate(ts)").as_deref(),
            Some("MATERIALIZED toDate(ts)")
        );
        assert_eq!(default_text("EPHEMERAL", "").as_deref(), Some("EPHEMERAL"));
        assert!(is_nullable("Nullable(String)"));
        assert!(is_nullable("LowCardinality(Nullable(String))"));
        assert!(!is_nullable("Array(Nullable(String))"));
    }

    #[test]
    fn engine_and_clauses() {
        let (head, clauses) = split_engine(
            "ReplacingMergeTree(version) PARTITION BY toYYYYMM(ts) ORDER BY (a, b) \
             TTL toDateTime(ts) + toIntervalYear(1) SETTINGS index_granularity = 4096, \
             merge_with_ttl_timeout = 3600",
        );
        assert_eq!(head, "ReplacingMergeTree(version)");
        assert_eq!(
            clauses.iter().map(|(k, _)| *k).collect::<Vec<_>>(),
            ["PARTITION BY", "ORDER BY", "TTL", "SETTINGS"]
        );
        assert_eq!(clauses[2].1, "toDateTime(ts) + toIntervalYear(1)");
        assert_eq!(
            non_default_settings("index_granularity = 8192, storage_policy = 'hot'"),
            "storage_policy = 'hot'"
        );
        // A keyword inside the engine's arguments is not a clause.
        let (head, clauses) = split_engine("Distributed('c', 'db', 'ORDER BY x', rand())");
        assert_eq!(head, "Distributed('c', 'db', 'ORDER BY x', rand())");
        assert!(clauses.is_empty());
        assert_eq!(
            without_default_settings(
                "SummingMergeTree ORDER BY (day, kind) SETTINGS index_granularity = 8192"
            ),
            "SummingMergeTree ORDER BY (day, kind)"
        );
        assert_eq!(
            split_list("kind, cityHash64(a, b), ts"),
            ["kind", "cityHash64(a, b)", "ts"]
        );
    }

    #[test]
    fn a_dictionary_definition() {
        let create = "CREATE DICTIONARY shop.d (`id` UInt64) PRIMARY KEY id \
                      SOURCE(CLICKHOUSE(DB 'shop' TABLE 'users' PASSWORD '[HIDDEN]')) \
                      LIFETIME(MIN 0 MAX 300) LAYOUT(HASHED())";
        assert_eq!(call_argument(create, "LAYOUT").as_deref(), Some("HASHED()"));
        assert_eq!(
            call_argument(create, "LIFETIME").as_deref(),
            Some("MIN 0 MAX 300")
        );
        assert!(call_argument(create, "SOURCE").is_some_and(|s| s.starts_with("CLICKHOUSE(")));
        assert_eq!(call_argument(create, "RANGE"), None);
        let create = "CREATE DICTIONARY shop.d2 (`id` UInt64, `name` String) PRIMARY KEY id \
                      SOURCE(CLICKHOUSE(DB 'shop' TABLE 'users' USER 'u' PASSWORD '[HIDDEN]')) \
                      LIFETIME(MIN 0 MAX 300) LAYOUT(FLAT())";
        assert_eq!(call_argument(create, "LAYOUT").as_deref(), Some("FLAT()"));
    }

    #[test]
    fn materialized_view_targets() {
        assert_eq!(
            mv_target(
                "CREATE MATERIALIZED VIEW shop.to_totals TO shop.totals (`kind` String) \
                 AS SELECT kind FROM shop.events"
            )
            .as_deref(),
            Some("shop.totals")
        );
        assert_eq!(
            mv_target(
                "CREATE MATERIALIZED VIEW shop.r REFRESH EVERY 1 HOUR TO `my db`.`the t` \
                 (`k` String) AS SELECT 'TO x' AS k"
            )
            .as_deref(),
            Some("`my db`.`the t`")
        );
        assert_eq!(
            mv_target(
                "CREATE MATERIALIZED VIEW shop.daily (`day` Date) ENGINE = SummingMergeTree \
                 ORDER BY day AS SELECT toDate(ts) AS day FROM shop.events"
            ),
            None
        );
    }
}
