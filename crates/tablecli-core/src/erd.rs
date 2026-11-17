//! Foreign keys as a [Mermaid](https://mermaid.js.org) entity-relationship
//! diagram (`erDiagram`): one entity per table with its columns (primary
//! and foreign keys marked), one relationship per foreign key. The text
//! pastes into Markdown on most code hosts and wikis, which draw it.

mod parse;

pub use parse::{ParseError, is_er_diagram, parse};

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

/// A table named in `:erd name …`; `name+` also takes the tables it
/// references and those referencing it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pick {
    /// `table` or `schema.table`, matched ignoring case.
    pub name: String,
    pub neighbours: bool,
}

impl Pick {
    /// Names separated by spaces or commas, each with an optional `+`.
    pub fn parse(text: &str) -> Vec<Pick> {
        text.split(|c: char| c.is_whitespace() || c == ',')
            .filter(|w| !w.is_empty() && *w != "+")
            .map(|w| Pick {
                name: w.trim_end_matches('+').to_owned(),
                neighbours: w.ends_with('+'),
            })
            .collect()
    }

    fn matches(&self, path: &ObjectPath) -> bool {
        let Some(table) = path.last().map(|s| s.name.as_str()) else {
            return false;
        };
        match self.name.rsplit_once('.') {
            Some((schema, name)) => {
                name.eq_ignore_ascii_case(table)
                    && path
                        .find(ObjectKind::Schema)
                        .is_some_and(|s| s.eq_ignore_ascii_case(schema))
            }
            None => self.name.eq_ignore_ascii_case(table),
        }
    }
}

/// The structure of each of `paths` (those that have one).
async fn read_tables(
    conn: &dyn Connection,
    dialect: Dialect,
    paths: Vec<ObjectPath>,
) -> Result<Vec<DiagramTable>> {
    let mut tables = Vec::new();
    for path in paths {
        if let Some(info) = table_info(conn, dialect, &path).await? {
            let schema = path.find(ObjectKind::Schema).map(str::to_owned);
            let name = path.last().map(|s| s.name.clone()).unwrap_or_default();
            tables.push(DiagramTable {
                schema,
                name,
                info,
                path,
            });
        }
    }
    Ok(tables)
}

/// The tables under `parent` with their structure, up to [`MAX_TABLES`]:
/// all of them, or only those `picks` name (and their neighbours for a
/// `name+`). A name that matches no table is an error.
pub async fn diagram(
    conn: &dyn Connection,
    dialect: Dialect,
    parent: &ObjectPath,
    picks: &[Pick],
) -> Result<Diagram> {
    let mut paths = tables_under(conn, parent).await?;
    for p in picks {
        if !paths.iter().any(|path| p.matches(path)) {
            return Err(crate::error::Error::Query(format!(
                "No table named {}",
                p.name
            )));
        }
    }
    let tables = if picks.is_empty() {
        let skipped = paths.len().saturating_sub(MAX_TABLES);
        paths.truncate(MAX_TABLES);
        let tables = read_tables(conn, dialect, paths).await?;
        return Ok(Diagram { tables, skipped });
    } else if picks.iter().any(|p| p.neighbours) {
        // Every table's keys, to find the ones pointing at a picked table.
        let all = Diagram {
            tables: read_tables(conn, dialect, paths).await?,
            skipped: 0,
        };
        let keep = select(&all, picks);
        all.tables
            .into_iter()
            .zip(keep)
            .filter_map(|(t, k)| k.then_some(t))
            .collect()
    } else {
        paths.retain(|path| picks.iter().any(|p| p.matches(path)));
        read_tables(conn, dialect, paths).await?
    };
    let skipped = tables.len().saturating_sub(MAX_TABLES);
    let tables = tables.into_iter().take(MAX_TABLES).collect();
    Ok(Diagram { tables, skipped })
}

/// Which of `all`'s tables `picks` keep: the named ones, and the tables
/// linked to a `name+` one either way.
fn select(all: &Diagram, picks: &[Pick]) -> Vec<bool> {
    let named = |i: usize, plus: bool| {
        picks
            .iter()
            .any(|p| (!plus || p.neighbours) && p.matches(&all.tables[i].path))
    };
    let mut keep: Vec<bool> = (0..all.tables.len()).map(|i| named(i, false)).collect();
    for link in all.links() {
        if named(link.from, true) {
            keep[link.to] = true;
        }
        if named(link.to, true) {
            keep[link.from] = true;
        }
    }
    keep
}

/// Tables and their foreign keys, to draw or to write as Mermaid.
#[derive(Debug, Clone, Default)]
pub struct Diagram {
    pub tables: Vec<DiagramTable>,
    /// Tables left out past [`MAX_TABLES`].
    pub skipped: usize,
}

/// A foreign key between two drawn tables.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    /// Index of the referenced table in [`Diagram::tables`].
    pub from: usize,
    /// Index of the referencing table (the one holding the key).
    pub to: usize,
    pub columns: Vec<String>,
    /// Any of the key's columns may be NULL.
    pub optional: bool,
}

/// How a column is part of a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyMark {
    None,
    Primary,
    Foreign,
    Both,
}

impl KeyMark {
    /// `PK`, `FK`, `PK, FK` or nothing.
    pub fn label(self) -> &'static str {
        match self {
            Self::None => "",
            Self::Primary => "PK",
            Self::Foreign => "FK",
            Self::Both => "PK, FK",
        }
    }
}

impl Diagram {
    /// Tables are named `schema.table` when they span several schemas.
    fn qualified(&self) -> bool {
        let schemas: std::collections::BTreeSet<Option<&str>> =
            self.tables.iter().map(|t| t.schema.as_deref()).collect();
        schemas.len() > 1
    }

    /// Table `i`'s name as shown: `schema.table` when the diagram spans
    /// several schemas, else its name.
    pub fn label(&self, i: usize) -> String {
        let t = &self.tables[i];
        match (self.qualified(), &t.schema) {
            (true, Some(s)) => format!("{s}.{}", t.name),
            _ => t.name.clone(),
        }
    }

    /// Table `i`'s columns with how each is part of a key.
    pub fn columns(&self, i: usize) -> Vec<(&crate::structure::ColumnInfo, KeyMark)> {
        let info = &self.tables[i].info;
        let pk = info.primary_key();
        info.columns
            .iter()
            .map(|c| {
                let is_pk = pk.contains(&c.name.as_str()) || c.primary_key;
                let is_fk = info.foreign_key_of(&c.name).is_some();
                let mark = match (is_pk, is_fk) {
                    (true, true) => KeyMark::Both,
                    (true, false) => KeyMark::Primary,
                    (false, true) => KeyMark::Foreign,
                    (false, false) => KeyMark::None,
                };
                (c, mark)
            })
            .collect()
    }

    /// The foreign keys between drawn tables; keys to tables that aren't
    /// drawn are left out.
    pub fn links(&self) -> Vec<Link> {
        let mut out = Vec::new();
        for (to, t) in self.tables.iter().enumerate() {
            for fk in &t.info.foreign_keys {
                let ref_schema = fk.ref_schema.as_deref().or(t.schema.as_deref());
                let Some(from) = self
                    .tables
                    .iter()
                    .position(|o| o.name == fk.ref_table && o.schema.as_deref() == ref_schema)
                else {
                    continue;
                };
                let optional = fk.columns.iter().any(|c| {
                    t.info
                        .columns
                        .iter()
                        .any(|col| &col.name == c && col.nullable)
                });
                out.push(Link {
                    from,
                    to,
                    columns: fk.columns.clone(),
                    optional,
                });
            }
        }
        out
    }

    /// The Mermaid `erDiagram` text.
    pub fn mermaid(&self) -> String {
        mermaid(&self.tables)
    }
}

/// A table to draw.
#[derive(Debug, Clone)]
pub struct DiagramTable {
    pub schema: Option<String>,
    pub name: String,
    pub info: TableInfo,
    /// Where the table is in the catalog (to open it).
    pub path: ObjectPath,
}

/// The `erDiagram` text for `tables`. Tables are named `schema.table` when
/// they span several schemas, else by name; relationships to tables that
/// aren't drawn are left out.
pub fn mermaid(tables: &[DiagramTable]) -> String {
    let diagram = Diagram {
        tables: tables.to_vec(),
        skipped: 0,
    };
    let label = |i: usize| entity(&diagram.label(i));
    let mut out = String::from("erDiagram\n");
    for i in 0..diagram.tables.len() {
        out.push_str(&format!("    {} {{\n", label(i)));
        for (c, mark) in diagram.columns(i) {
            let keys = match mark {
                KeyMark::None => String::new(),
                m => format!(" {}", m.label()),
            };
            out.push_str(&format!(
                "        {} {}{keys}\n",
                word(&c.type_name, "unknown"),
                word(&c.name, "column")
            ));
        }
        out.push_str("    }\n");
    }
    for link in diagram.links() {
        // Optional when any of the key's columns may be NULL.
        let one = if link.optional { "|o" } else { "||" };
        out.push_str(&format!(
            "    {} {one}--o{{ {} : \"{}\"\n",
            label(link.from),
            label(link.to),
            link.columns.join(", ").replace('"', "'")
        ));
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
            path: ObjectPath::root().child(ObjectKind::Table, name),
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
    fn picks_parse_and_select_neighbours() {
        assert_eq!(
            Pick::parse("orders, public.Customers+  items"),
            vec![
                Pick {
                    name: "orders".into(),
                    neighbours: false
                },
                Pick {
                    name: "public.Customers".into(),
                    neighbours: true
                },
                Pick {
                    name: "items".into(),
                    neighbours: false
                },
            ]
        );
        let id = || vec![col("id", "int", false, true)];
        let all = Diagram {
            tables: vec![
                table(None, "customers", id(), vec![]),
                table(
                    None,
                    "orders",
                    id(),
                    vec![fk(&["customer_id"], None, "customers")],
                ),
                table(None, "items", id(), vec![fk(&["order_id"], None, "orders")]),
                table(None, "products", id(), vec![]),
            ],
            skipped: 0,
        };
        // `orders+`: what it references and what references it, one step.
        assert_eq!(
            select(&all, &Pick::parse("orders+")),
            vec![true, true, true, false]
        );
        assert_eq!(
            select(&all, &Pick::parse("Customers products")),
            vec![true, false, false, true]
        );
        assert_eq!(
            select(&all, &Pick::parse("customers+")),
            vec![true, true, false, false]
        );
    }

    #[test]
    fn links_and_key_marks() {
        let diagram = Diagram {
            tables: vec![
                table(
                    None,
                    "customers",
                    vec![col("id", "int", false, true)],
                    vec![],
                ),
                table(
                    None,
                    "orders",
                    vec![
                        col("id", "int", false, true),
                        col("customer", "int", true, false),
                    ],
                    vec![
                        fk(&["customer"], None, "customers"),
                        fk(&["x"], None, "gone"),
                    ],
                ),
            ],
            skipped: 0,
        };
        assert_eq!(
            diagram.links(),
            vec![Link {
                from: 0,
                to: 1,
                columns: vec!["customer".into()],
                optional: true,
            }]
        );
        let marks: Vec<KeyMark> = diagram.columns(1).into_iter().map(|(_, m)| m).collect();
        assert_eq!(marks, vec![KeyMark::Primary, KeyMark::Foreign]);
        assert_eq!(diagram.label(1), "orders");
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

    /// Writing, reading back and writing again gives the same text.
    fn round_trips(tables: &[DiagramTable]) {
        let text = mermaid(tables);
        let read = parse(&text).unwrap_or_else(|e| panic!("{e}\n{text}"));
        assert_eq!(mermaid(&read.tables), text);
        assert_eq!(
            read.links().len(),
            Diagram {
                tables: tables.to_vec(),
                skipped: 0
            }
            .links()
            .len()
        );
    }

    #[test]
    fn written_text_reads_back_the_same() {
        round_trips(&[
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
                    col("a", "int", false, false),
                    col("b", "int", true, false),
                ],
                vec![
                    fk(&["customer"], None, "customers"),
                    fk(&["referrer"], None, "customers"),
                    fk(&["a", "b"], None, "customers"),
                    fk(&["x"], None, "not_drawn"),
                ],
            ),
            table(
                None,
                "order lines",
                vec![
                    col("order", "integer", false, true),
                    col("line", "integer", false, true),
                    col("parent", "integer", true, false),
                ],
                vec![
                    fk(&["order"], None, "orders"),
                    fk(&["parent"], None, "order lines"),
                ],
            ),
            table(None, "empty", vec![], vec![]),
        ]);
        round_trips(&[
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
        ]);
    }

    #[test]
    fn a_300_table_diagram_reads_back_quickly() {
        let tables: Vec<DiagramTable> = (0..MAX_TABLES)
            .map(|i| {
                let fks = if i == 0 {
                    vec![]
                } else {
                    vec![fk(&["parent"], None, &format!("t{}", i / 2))]
                };
                let mut cols: Vec<ColumnInfo> = (0..20)
                    .map(|c| col(&format!("c{c}"), "text", true, false))
                    .collect();
                cols.push(col("id", "int", false, true));
                cols.push(col("parent", "int", false, false));
                table(None, &format!("t{i}"), cols, fks)
            })
            .collect();
        let text = mermaid(&tables);
        let started = std::time::Instant::now();
        let read = parse(&text).expect("parses");
        let took = started.elapsed();
        assert_eq!(read.tables.len(), MAX_TABLES);
        assert_eq!(read.links().len(), MAX_TABLES - 1);
        // Well under a frame even in a debug build.
        assert!(took < std::time::Duration::from_millis(200), "{took:?}");
    }
}
