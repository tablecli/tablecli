//! Foreign keys as a [Mermaid](https://mermaid.js.org) entity-relationship
//! diagram (`erDiagram`): one entity per table with its columns (primary
//! and foreign keys marked), one relationship per foreign key. The text
//! pastes into Markdown on most code hosts and wikis, which draw it.

use crate::adapter::Connection;
use crate::catalog::{ObjectKind, ObjectPath};
use crate::dialect::Dialect;
use crate::error::Result;
use crate::structure::{TableInfo, table_info};

/// At most this many tables go in one diagram (more isn't readable).
pub const MAX_TABLES: usize = 300;

/// The tables under `parent` (a connection, database or schema): its
/// tables, those in folders the adapter groups them into, and those of the
/// databases and schemas below it (two levels at most). Sorted by path.
pub async fn tables_under(conn: &dyn Connection, parent: &ObjectPath) -> Result<Vec<ObjectPath>> {
    let mut out = Vec::new();
    let mut queue = vec![(parent.clone(), 0)];
    while let Some((path, depth)) = queue.pop() {
        for entry in conn.children(&path).await? {
            let child = path.child(entry.kind, &entry.name);
            match entry.kind {
                ObjectKind::Table => out.push(child),
                // Not the server's other databases (a different session).
                ObjectKind::Folder if entry.name == crate::catalog::OTHER_DATABASES => {}
                // Nor system schemas (`pg_catalog`, `information_schema`).
                ObjectKind::Schema if entry.detail.as_deref() == Some("system") => {}
                ObjectKind::Folder | ObjectKind::Schema | ObjectKind::Database
                    if depth < 2 && entry.has_children =>
                {
                    queue.push((child, depth + 1));
                }
                _ => {}
            }
        }
    }
    out.sort_by_key(|p| p.to_string());
    Ok(out)
}

/// The diagram of the tables under `parent`, and how many tables were
/// left out past [`MAX_TABLES`].
pub async fn diagram(
    conn: &dyn Connection,
    dialect: Dialect,
    parent: &ObjectPath,
) -> Result<(String, usize)> {
    let paths = tables_under(conn, parent).await?;
    let skipped = paths.len().saturating_sub(MAX_TABLES);
    let mut tables = Vec::new();
    for path in paths.into_iter().take(MAX_TABLES) {
        if let Some(info) = table_info(conn, dialect, &path).await? {
            let schema = path.find(ObjectKind::Schema).map(str::to_owned);
            let name = path.last().map(|s| s.name.clone()).unwrap_or_default();
            tables.push(DiagramTable { schema, name, info });
        }
    }
    Ok((mermaid(&tables), skipped))
}

/// A table to draw.
#[derive(Debug, Clone)]
pub struct DiagramTable {
    pub schema: Option<String>,
    pub name: String,
    pub info: TableInfo,
}

/// The `erDiagram` text for `tables`. Tables are named `schema.table` when
/// they span several schemas, else by name; relationships to tables that
/// aren't drawn are left out.
pub fn mermaid(tables: &[DiagramTable]) -> String {
    let schemas: std::collections::BTreeSet<Option<&str>> =
        tables.iter().map(|t| t.schema.as_deref()).collect();
    let qualify = schemas.len() > 1;
    let label = |schema: Option<&str>, name: &str| match (qualify, schema) {
        (true, Some(s)) => entity(&format!("{s}.{name}")),
        _ => entity(name),
    };
    let mut out = String::from("erDiagram\n");
    for t in tables {
        let pk = t.info.primary_key();
        out.push_str(&format!("    {} {{\n", label(t.schema.as_deref(), &t.name)));
        for c in &t.info.columns {
            let is_pk = pk.contains(&c.name.as_str()) || c.primary_key;
            let is_fk = t.info.foreign_key_of(&c.name).is_some();
            let keys = match (is_pk, is_fk) {
                (true, true) => " PK, FK",
                (true, false) => " PK",
                (false, true) => " FK",
                (false, false) => "",
            };
            out.push_str(&format!(
                "        {} {}{keys}\n",
                word(&c.type_name, "unknown"),
                word(&c.name, "column")
            ));
        }
        out.push_str("    }\n");
    }
    for t in tables {
        for fk in &t.info.foreign_keys {
            let ref_schema = fk.ref_schema.as_deref().or(t.schema.as_deref());
            let Some(target) = tables
                .iter()
                .find(|o| o.name == fk.ref_table && o.schema.as_deref() == ref_schema)
            else {
                continue;
            };
            // Optional when any of the key's columns may be NULL.
            let optional = fk.columns.iter().any(|c| {
                t.info
                    .columns
                    .iter()
                    .any(|col| &col.name == c && col.nullable)
            });
            let one = if optional { "|o" } else { "||" };
            out.push_str(&format!(
                "    {} {one}--o{{ {} : \"{}\"\n",
                label(target.schema.as_deref(), &target.name),
                label(t.schema.as_deref(), &t.name),
                fk.columns.join(", ").replace('"', "'")
            ));
        }
    }
    out
}

/// An entity name: bare when Mermaid accepts it, else quoted.
fn entity(name: &str) -> String {
    let bare = name
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    if bare {
        name.to_owned()
    } else {
        format!("\"{}\"", name.replace('"', "'"))
    }
}

/// A column name or type as one Mermaid word: other characters become `_`
/// (`numeric(10,2)` → `numeric(10_2)`, `double precision` →
/// `double_precision`).
fn word(text: &str, empty: &str) -> String {
    let w: String = text
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '(' | ')' | '[' | ']') {
                c
            } else {
                '_'
            }
        })
        .collect();
    match w.chars().next() {
        None => empty.to_owned(),
        Some(c) if c.is_ascii_alphabetic() || c == '_' => w,
        Some(_) => format!("_{w}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::structure::{ColumnInfo, ForeignKey};

    fn col(name: &str, ty: &str, nullable: bool, pk: bool) -> ColumnInfo {
        ColumnInfo {
            name: name.into(),
            type_name: ty.into(),
            nullable,
            default: None,
            primary_key: pk,
        }
    }

    fn table(
        schema: Option<&str>,
        name: &str,
        columns: Vec<ColumnInfo>,
        fks: Vec<ForeignKey>,
    ) -> DiagramTable {
        DiagramTable {
            schema: schema.map(str::to_owned),
            name: name.into(),
            info: TableInfo {
                columns,
                foreign_keys: fks,
                ..TableInfo::default()
            },
        }
    }

    fn fk(columns: &[&str], ref_schema: Option<&str>, ref_table: &str) -> ForeignKey {
        ForeignKey {
            name: None,
            columns: columns.iter().map(|c| (*c).into()).collect(),
            ref_schema: ref_schema.map(str::to_owned),
            ref_table: ref_table.into(),
            ref_columns: vec!["id".into()],
        }
    }

    #[test]
    fn tables_columns_and_relationships() {
        let tables = [
            table(
                None,
                "customers",
                vec![
                    col("id", "integer", false, true),
                    col("name", "character varying(80)", true, false),
                ],
                vec![],
            ),
            table(
                None,
                "orders",
                vec![
                    col("id", "integer", false, true),
                    col("customer", "integer", false, false),
                    col("referrer", "integer", true, false),
                    col("total", "numeric(10,2)", true, false),
                ],
                vec![
                    fk(&["customer"], None, "customers"),
                    fk(&["referrer"], None, "customers"),
                    fk(&["x"], None, "not_drawn"),
                ],
            ),
        ];
        let text = mermaid(&tables);
        assert_eq!(
            text,
            "erDiagram
    customers {
        integer id PK
        character_varying(80) name
    }
    orders {
        integer id PK
        integer customer FK
        integer referrer FK
        numeric(10_2) total
    }
    customers ||--o{ orders : \"customer\"
    customers |o--o{ orders : \"referrer\"
"
        );
    }

    #[test]
    fn several_schemas_are_qualified() {
        let tables = [
            table(
                Some("sales"),
                "orders",
                vec![col("by", "int", false, false)],
                vec![fk(&["by"], Some("hr"), "staff member")],
            ),
            table(
                Some("hr"),
                "staff member",
                vec![col("id", "int", false, true)],
                vec![],
            ),
        ];
        let text = mermaid(&tables);
        assert!(
            text.contains("    sales.orders {") || text.contains("    \"sales.orders\" {"),
            "{text}"
        );
        assert!(
            text.contains("\"hr.staff member\" ||--o{ \"sales.orders\" : \"by\""),
            "{text}"
        );
    }
}
