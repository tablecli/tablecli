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
                // Nor system schemas (`pg_catalog`, `information_schema`)
                // or databases (MySQL's `mysql` and `sys`, SQL Server's
                // `master`, ClickHouse's `system`).
                ObjectKind::Schema | ObjectKind::Database
                    if entry.detail.as_deref() == Some("system") => {}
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

/// A table named in `:erd name …`, and how far around it to go: `name+`
/// also takes the tables it references and those referencing it (one
/// step), `name++` the tables linked to those too (two steps), and so on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pick {
    /// The table as a diagram labels it, matched ignoring case: `table`,
    /// `schema.table`, `database.table` (where a database holds tables
    /// directly: MySQL, MariaDB, SQLite) or `database.schema.table` (where
    /// it holds schemas: Postgres, SQL Server, DuckDB). See [`spellings`].
    pub name: String,
    /// Steps of foreign keys, either way, taken around the table: one per
    /// `+`.
    pub steps: usize,
}

impl Pick {
    /// The table `name` and what is `steps` steps around it.
    pub fn new(name: impl Into<String>, steps: usize) -> Self {
        Self {
            name: name.into(),
            steps,
        }
    }

    /// Names separated by spaces or commas, each with optional `+`s.
    pub fn parse(text: &str) -> Vec<Pick> {
        text.split(|c: char| c.is_whitespace() || c == ',')
            .filter(|w| !w.is_empty() && !w.chars().all(|c| c == '+'))
            .map(|w| {
                let name = w.trim_end_matches('+');
                Pick::new(name, w.len() - name.len())
            })
            .collect()
    }

    /// As typed: the name and a `+` per step.
    pub fn text(&self) -> String {
        format!("{}{}", self.name, "+".repeat(self.steps))
    }

    /// Whether the table at `path` is one this pick names: by any of its
    /// [`spellings`], ignoring case.
    pub fn matches(&self, path: &ObjectPath) -> bool {
        spellings(path)
            .iter()
            .any(|s| self.name.eq_ignore_ascii_case(s))
    }

    /// Whether this pick spells the table at `path` exactly as one of its
    /// [`spellings`], case included.
    fn spells(&self, path: &ObjectPath) -> bool {
        spellings(path).contains(&self.name)
    }
}

/// The ways a pick may name the table at `path`: its name, `schema.name`,
/// `database.name` when the database holds the table directly (MySQL,
/// MariaDB and SQLite have no schema level) and `database.schema.name`
/// when it holds schemas. Every label [`Diagram::label`] writes is one of
/// these. Names are compared whole, so a table or schema with a dot in its
/// name is found too.
fn spellings(path: &ObjectPath) -> Vec<String> {
    let Some(table) = path.last().map(|s| s.name.as_str()) else {
        return Vec::new();
    };
    let database = path.find(ObjectKind::Database);
    let schema = path.find(ObjectKind::Schema);
    let mut out = vec![table.to_owned()];
    match (database, schema) {
        (Some(d), Some(s)) => {
            out.push(format!("{s}.{table}"));
            out.push(format!("{d}.{s}.{table}"));
        }
        (None, Some(s)) => out.push(format!("{s}.{table}")),
        (Some(d), None) => out.push(format!("{d}.{table}")),
        (None, None) => {}
    }
    out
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
            let database = path.find(ObjectKind::Database).map(str::to_owned);
            let schema = path.find(ObjectKind::Schema).map(str::to_owned);
            let name = path.last().map(|s| s.name.clone()).unwrap_or_default();
            tables.push(DiagramTable {
                database,
                schema,
                name,
                info,
                path,
            });
        }
    }
    Ok(tables)
}

/// What [`read`] read: the tables to draw, and every table's keys when
/// they had to be read to find them.
#[derive(Debug, Clone)]
pub struct Read {
    /// The tables `picks` keep, up to [`MAX_TABLES`].
    pub shown: Diagram,
    /// Every table under the parent with its structure, read to find the
    /// tables around a picked one (or to draw them all): a diagram drawn
    /// around another table of it ([`Diagram::pick`]) needs no query.
    /// `None` when only the named tables were read.
    pub all: Option<Diagram>,
}

/// The tables under `parent` with their structure, up to [`MAX_TABLES`]:
/// all of them, or only those `picks` name (and the tables around a
/// `name+`). A name that matches no table is an error.
pub async fn diagram(
    conn: &dyn Connection,
    dialect: Dialect,
    parent: &ObjectPath,
    picks: &[Pick],
) -> Result<Diagram> {
    read(conn, dialect, parent, picks).await.map(|r| r.shown)
}

/// [`diagram`], and every table's keys when they were read: for all the
/// tables (up to [`MAX_TABLES`]), or to find the tables around a `name+`
/// (then every table, once).
pub async fn read(
    conn: &dyn Connection,
    dialect: Dialect,
    parent: &ObjectPath,
    picks: &[Pick],
) -> Result<Read> {
    let mut paths = tables_under(conn, parent).await?;
    if let Some(p) = picks
        .iter()
        .find(|p| !paths.iter().any(|path| p.matches(path)))
    {
        return Err(unknown(p));
    }
    if picks.is_empty() {
        let skipped = paths.len().saturating_sub(MAX_TABLES);
        paths.truncate(MAX_TABLES);
        let tables = read_tables(conn, dialect, paths).await?;
        let shown = Diagram { tables, skipped };
        return Ok(Read {
            all: Some(shown.clone()),
            shown,
        });
    }
    if picks.iter().any(|p| p.steps > 0) {
        // Every table's keys, to find the ones linked to a picked table.
        let all = Diagram {
            tables: read_tables(conn, dialect, paths).await?,
            skipped: 0,
        };
        return Ok(Read {
            shown: all.pick(picks)?,
            all: Some(all),
        });
    }
    paths.retain(|path| picks.iter().any(|p| p.matches(path)));
    let tables = read_tables(conn, dialect, paths).await?;
    let skipped = tables.len().saturating_sub(MAX_TABLES);
    let tables = tables.into_iter().take(MAX_TABLES).collect();
    Ok(Read {
        shown: Diagram { tables, skipped },
        all: None,
    })
}

fn unknown(p: &Pick) -> crate::error::Error {
    crate::error::Error::Query(format!("No table named {}", p.name))
}

/// Which of `all`'s tables `picks` keep: the named ones, and the tables
/// within each one's steps, following foreign keys either way. A name
/// matching tables that differ only in case keeps the one spelt the same,
/// when there is one.
fn select(all: &Diagram, picks: &[Pick]) -> Vec<bool> {
    let n = all.tables.len();
    let mut around: Vec<Vec<usize>> = vec![Vec::new(); n];
    for link in all.links() {
        around[link.from].push(link.to);
        around[link.to].push(link.from);
    }
    let mut keep = vec![false; n];
    for p in picks {
        let matching: Vec<usize> = (0..n).filter(|&i| p.matches(&all.tables[i].path)).collect();
        let exact: Vec<usize> = matching
            .iter()
            .copied()
            .filter(|&i| p.spells(&all.tables[i].path))
            .collect();
        let mut frontier = if exact.is_empty() { matching } else { exact };
        let mut seen = vec![false; n];
        for &i in &frontier {
            seen[i] = true;
        }
        for _ in 0..p.steps {
            let mut next = Vec::new();
            for &i in &frontier {
                for &j in &around[i] {
                    if !seen[j] {
                        seen[j] = true;
                        next.push(j);
                    }
                }
            }
            if next.is_empty() {
                break;
            }
            frontier = next;
        }
        for (k, s) in keep.iter_mut().zip(seen) {
            *k |= s;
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
    /// Whether the tables span several databases, and several schemas.
    fn spans(&self) -> (bool, bool) {
        let mut databases = std::collections::BTreeSet::new();
        let mut schemas = std::collections::BTreeSet::new();
        for t in &self.tables {
            databases.insert(t.database.as_deref());
            schemas.insert(t.schema.as_deref());
        }
        (databases.len() > 1, schemas.len() > 1)
    }

    /// Table `i`'s name as shown, saying what differs between the tables
    /// drawn: `database.schema.table` (`database.table` where databases
    /// hold tables directly, as on MySQL) when they span several
    /// databases, `schema.table` when they span several schemas of one
    /// database, else the name alone. Each is one of the names a [`Pick`]
    /// finds the table by.
    pub fn label(&self, i: usize) -> String {
        let t = &self.tables[i];
        let (databases, schemas) = self.spans();
        let mut out = String::new();
        if databases && let Some(d) = &t.database {
            out.push_str(d);
            out.push('.');
        }
        if (databases || schemas)
            && let Some(s) = &t.schema
        {
            out.push_str(s);
            out.push('.');
        }
        out.push_str(&t.name);
        out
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
    /// drawn are left out. A key links to the table of its name in the
    /// schema it names, or in the database it names where databases hold
    /// tables directly (MySQL), else beside the table holding it: never to
    /// a table of that name elsewhere.
    pub fn links(&self) -> Vec<Link> {
        let mut out = Vec::new();
        for (to, t) in self.tables.iter().enumerate() {
            for fk in &t.info.foreign_keys {
                let place = referenced_place(t, fk.ref_schema.as_deref());
                let Some(from) = self.tables.iter().position(|o| {
                    o.name == fk.ref_table && (o.database.as_deref(), o.schema.as_deref()) == place
                }) else {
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

    /// The tables `picks` keep (the named ones and those within their
    /// steps; all of them for no picks), up to [`MAX_TABLES`], in this
    /// diagram's order. Asks nothing of the database: `self` holds every
    /// table's keys already. A name that matches no table is an error.
    pub fn pick(&self, picks: &[Pick]) -> Result<Diagram> {
        if let Some(p) = picks
            .iter()
            .find(|p| !self.tables.iter().any(|t| p.matches(&t.path)))
        {
            return Err(unknown(p));
        }
        let tables: Vec<DiagramTable> = if picks.is_empty() {
            self.tables.clone()
        } else {
            let keep = select(self, picks);
            self.tables
                .iter()
                .zip(keep)
                .filter(|(_, k)| *k)
                .map(|(t, _)| t.clone())
                .collect()
        };
        let skipped = tables.len().saturating_sub(MAX_TABLES) + self.skipped;
        let tables = tables.into_iter().take(MAX_TABLES).collect();
        Ok(Diagram { tables, skipped })
    }

    /// Whether table `i` has a foreign key to or from another table of
    /// the diagram (or to itself).
    pub fn linked(&self, i: usize) -> bool {
        self.links().iter().any(|l| l.from == i || l.to == i)
    }
}

/// The (database, schema) of the table a key of `holder` references, the
/// key naming `ref_schema` (see [`crate::structure::ForeignKey`]: the
/// schema, or on MySQL and MariaDB the database, when it isn't the
/// holder's own). The holder's schema is replaced when it has one, else
/// its database (MySQL has no schema level, and its keys may reach another
/// database); keys never leave a database that holds schemas.
fn referenced_place<'a>(
    holder: &'a DiagramTable,
    ref_schema: Option<&'a str>,
) -> (Option<&'a str>, Option<&'a str>) {
    let database = holder.database.as_deref();
    let schema = holder.schema.as_deref();
    match ref_schema {
        None => (database, schema),
        Some(r) if schema.is_none() && database.is_some() => (Some(r), None),
        Some(r) => (database, Some(r)),
    }
}

/// A table to draw.
#[derive(Debug, Clone)]
pub struct DiagramTable {
    /// The database the table is in, where the catalog has that level
    /// (MySQL's databases, DuckDB's and SQLite's attached files, SQL
    /// Server's databases); `None` read from Mermaid text.
    pub database: Option<String>,
    /// The schema the table is in, where the catalog has that level.
    pub schema: Option<String>,
    pub name: String,
    pub info: TableInfo,
    /// Where the table is in the catalog (to open it).
    pub path: ObjectPath,
}

/// The `erDiagram` text for `tables`. Tables are named as
/// [`Diagram::label`] names them (qualified by what differs between them,
/// else by name); relationships to tables that aren't drawn are left out.
/// Read back ([`parse`]), a qualified name's part before its last dot is
/// the table's schema: the same names, and the same relationships.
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
        table_in(None, schema, name, columns, fks)
    }

    /// A table in `database` and `schema`, its path as the catalog has it.
    fn table_in(
        database: Option<&str>,
        schema: Option<&str>,
        name: &str,
        columns: Vec<ColumnInfo>,
        fks: Vec<ForeignKey>,
    ) -> DiagramTable {
        let mut path = ObjectPath::root();
        if let Some(d) = database {
            path = path.child(ObjectKind::Database, d);
        }
        if let Some(s) = schema {
            path = path.child(ObjectKind::Schema, s);
        }
        DiagramTable {
            database: database.map(str::to_owned),
            schema: schema.map(str::to_owned),
            name: name.into(),
            path: path.child(ObjectKind::Table, name),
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
            Pick::parse("orders, public.Customers+  items ++ x++"),
            vec![
                Pick::new("orders", 0),
                Pick::new("public.Customers", 1),
                Pick::new("items", 0),
                Pick::new("x", 2),
            ]
        );
        assert_eq!(Pick::new("x", 2).text(), "x++");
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

    /// A chain a → b → c → d → e (each referencing the next), and f alone.
    fn chain() -> Diagram {
        let id = || vec![col("id", "int", false, true)];
        let t = |name: &str, to: Option<&str>| {
            let fks = to.map(|to| vec![fk(&["r"], None, to)]).unwrap_or_default();
            table(None, name, id(), fks)
        };
        Diagram {
            tables: vec![
                t("a", Some("b")),
                t("b", Some("c")),
                t("c", Some("d")),
                t("d", Some("e")),
                t("e", None),
                t("f", None),
            ],
            skipped: 0,
        }
    }

    fn names(d: &Diagram) -> Vec<&str> {
        d.tables.iter().map(|t| t.name.as_str()).collect()
    }

    #[test]
    fn steps_go_further_either_way() {
        let all = chain();
        let around = |text: &str| all.pick(&Pick::parse(text)).expect("known");
        assert_eq!(names(&around("c")), ["c"]);
        assert_eq!(names(&around("c+")), ["b", "c", "d"]);
        assert_eq!(names(&around("c++")), ["a", "b", "c", "d", "e"]);
        assert_eq!(names(&around("a++")), ["a", "b", "c"]);
        // A step past everything reached stops there.
        assert_eq!(names(&around("e+++++")), ["a", "b", "c", "d", "e"]);
        // Alone: just itself.
        assert_eq!(names(&around("f++")), ["f"]);
        assert!(!all.linked(5) && all.linked(0));
        // Several picks, each with its own steps; none is all of them.
        assert_eq!(names(&around("a f+")), ["a", "f"]);
        assert_eq!(names(&around("")).len(), 6);
        assert!(all.pick(&Pick::parse("nope+")).is_err());
    }

    #[test]
    fn names_match_exactly_first_and_may_hold_a_dot() {
        let id = || vec![col("id", "int", false, true)];
        let all = Diagram {
            tables: vec![
                table(None, "Orders", id(), vec![]),
                table(None, "orders", id(), vec![]),
                table(None, "v1.2", id(), vec![]),
            ],
            skipped: 0,
        };
        assert_eq!(
            names(&all.pick(&Pick::parse("orders")).expect("ok")),
            ["orders"]
        );
        assert_eq!(
            names(&all.pick(&Pick::parse("ORDERS")).expect("ok")),
            ["Orders", "orders"]
        );
        assert_eq!(
            names(&all.pick(&Pick::parse("v1.2")).expect("ok")),
            ["v1.2"]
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

    /// Each link as (referenced label, holder label, columns).
    fn linked(d: &Diagram) -> Vec<(String, String, String)> {
        let mut out: Vec<_> = d
            .links()
            .iter()
            .map(|l| (d.label(l.from), d.label(l.to), l.columns.join(", ")))
            .collect();
        out.sort();
        out
    }

    fn labels(d: &Diagram) -> Vec<String> {
        (0..d.tables.len()).map(|i| d.label(i)).collect()
    }

    fn link(from: &str, to: &str, columns: &str) -> (String, String, String) {
        (from.into(), to.into(), columns.into())
    }

    /// The tables of `picked` (drawn from `all`) as `all` labels them: a
    /// diagram of tables in one schema names them alone.
    fn labels_in(all: &Diagram, picked: &Diagram) -> Vec<String> {
        picked
            .tables
            .iter()
            .filter_map(|t| all.tables.iter().position(|o| o.path == t.path))
            .map(|i| all.label(i))
            .collect()
    }

    /// Two MySQL databases (no schema level), each with `customers`,
    /// `orders` and `products`; keys within one and to the other. In
    /// catalog order: `crm` first, so a key matched by name alone goes to
    /// `crm`'s table of that name whatever database it is in.
    fn two_databases() -> Diagram {
        let id = || vec![col("id", "int", false, true)];
        let fk2 = |columns: &[&str], db: Option<&str>, table: &str| {
            let mut k = fk(columns, db, table);
            k.ref_columns = vec!["sku".into(), "region".into()];
            k
        };
        let t =
            |db: &str, name: &str, fks: Vec<ForeignKey>| table_in(Some(db), None, name, id(), fks);
        Diagram {
            tables: vec![
                t("crm", "customers", vec![]),
                t(
                    "crm",
                    "orders",
                    vec![fk(&["customer_id"], None, "customers")],
                ),
                t("crm", "products", vec![]),
                t("sales", "customers", vec![]),
                t(
                    "sales",
                    "order_lines",
                    vec![
                        fk(&["order_id"], None, "orders"),
                        fk2(&["sku", "region"], Some("crm"), "products"),
                    ],
                ),
                t(
                    "sales",
                    "orders",
                    vec![fk(&["customer_id"], Some("crm"), "customers")],
                ),
                t("sales", "products", vec![]),
            ],
            skipped: 0,
        }
    }

    #[test]
    fn same_names_in_two_databases_link_and_read_apart() {
        let d = two_databases();
        assert_eq!(
            linked(&d),
            vec![
                link("crm.customers", "crm.orders", "customer_id"),
                link("crm.customers", "sales.orders", "customer_id"),
                link("crm.products", "sales.order_lines", "sku, region"),
                link("sales.orders", "sales.order_lines", "order_id"),
            ]
        );
        assert_eq!(
            labels(&d),
            [
                "crm.customers",
                "crm.orders",
                "crm.products",
                "sales.customers",
                "sales.order_lines",
                "sales.orders",
                "sales.products"
            ]
        );
        let text = d.mermaid();
        assert!(
            text.contains("    \"crm.customers\" ||--o{ \"sales.orders\" : \"customer_id\"\n"),
            "{text}"
        );
        assert!(text.contains("    \"sales.customers\" {\n"), "{text}");
        round_trips(&d.tables);
        // Read back, the same tables linked the same way.
        assert_eq!(linked(&parse(&text).expect("parses")), linked(&d));

        // One database alone: names, as before.
        let crm = Diagram {
            tables: d.tables[..3].to_vec(),
            skipped: 0,
        };
        assert_eq!(labels(&crm), ["customers", "orders", "products"]);
        assert_eq!(
            linked(&crm),
            vec![link("customers", "orders", "customer_id")]
        );
    }

    #[test]
    fn picks_name_a_database_where_there_is_no_schema() {
        let d = two_databases();
        let around = |text: &str| labels_in(&d, &d.pick(&Pick::parse(text)).expect("known"));
        assert_eq!(
            around("crm.customers+"),
            ["crm.customers", "crm.orders", "sales.orders"]
        );
        assert_eq!(around("CRM.Customers"), ["crm.customers"]);
        assert_eq!(around("sales.orders"), ["sales.orders"]);
        assert_eq!(around("customers"), ["crm.customers", "sales.customers"]);
        // A database is no schema: `x.y.customers` names neither.
        assert!(d.pick(&Pick::parse("crm.crm.customers")).is_err());
        // Every label finds its own table, and only it.
        for i in 0..d.tables.len() {
            let found = d.pick(&[Pick::new(d.label(i), 0)]).expect("known");
            assert_eq!(labels_in(&d, &found), [d.label(i)]);
        }
    }

    #[test]
    fn same_names_in_two_schemas_are_labelled_as_before() {
        let id = || vec![col("id", "int", false, true)];
        // A Postgres diagram: one database (named in the path or not),
        // two schemas.
        for db in [None, Some("shop")] {
            let t = |schema: &str, name: &str, fks: Vec<ForeignKey>| {
                table_in(db, Some(schema), name, id(), fks)
            };
            let d = Diagram {
                tables: vec![
                    t("crm", "customers", vec![]),
                    t(
                        "crm",
                        "orders",
                        vec![fk(&["customer_id"], None, "customers")],
                    ),
                    t("sales", "customers", vec![]),
                    t(
                        "sales",
                        "orders",
                        vec![fk(&["customer_id"], Some("crm"), "customers")],
                    ),
                ],
                skipped: 0,
            };
            assert_eq!(
                labels(&d),
                [
                    "crm.customers",
                    "crm.orders",
                    "sales.customers",
                    "sales.orders"
                ]
            );
            assert_eq!(
                linked(&d),
                vec![
                    link("crm.customers", "crm.orders", "customer_id"),
                    link("crm.customers", "sales.orders", "customer_id"),
                ]
            );
            round_trips(&d.tables);
            let around = |text: &str| labels_in(&d, &d.pick(&Pick::parse(text)).expect("known"));
            assert_eq!(
                around("crm.customers+"),
                ["crm.customers", "crm.orders", "sales.orders"]
            );
            assert_eq!(around("sales.customers+"), ["sales.customers"]);
            if db.is_some() {
                assert_eq!(around("shop.sales.orders"), ["sales.orders"]);
            }
        }
    }

    #[test]
    fn two_databases_with_schemas_say_both() {
        let id = || vec![col("id", "int", false, true)];
        // DuckDB with a copy attached as `other`: the same schemas and
        // tables in both; keys never leave their database.
        let mut tables = Vec::new();
        for db in ["main", "other"] {
            let t = |schema: &str, name: &str, fks: Vec<ForeignKey>| {
                table_in(Some(db), Some(schema), name, id(), fks)
            };
            tables.extend([
                t("main", "customers", vec![]),
                t(
                    "main",
                    "orders",
                    vec![fk(&["customer_id"], None, "customers")],
                ),
                t("sales", "customers", vec![]),
                t(
                    "sales",
                    "orders",
                    vec![fk(&["customer_id"], Some("main"), "customers")],
                ),
            ]);
        }
        let d = Diagram { tables, skipped: 0 };
        assert_eq!(
            labels(&d)[4..],
            [
                "other.main.customers",
                "other.main.orders",
                "other.sales.customers",
                "other.sales.orders"
            ]
        );
        assert_eq!(
            linked(&d),
            vec![
                link("main.main.customers", "main.main.orders", "customer_id"),
                link("main.main.customers", "main.sales.orders", "customer_id"),
                link("other.main.customers", "other.main.orders", "customer_id"),
                link("other.main.customers", "other.sales.orders", "customer_id"),
            ]
        );
        let text = d.mermaid();
        assert!(
            text.contains(
                "    \"other.main.customers\" ||--o{ \"other.sales.orders\" : \"customer_id\"\n"
            ),
            "{text}"
        );
        round_trips(&d.tables);
        let read = parse(&text).expect("parses");
        assert_eq!(linked(&read), linked(&d));
        let around = |text: &str| labels_in(&d, &d.pick(&Pick::parse(text)).expect("known"));
        assert_eq!(
            around("other.main.customers+"),
            [
                "other.main.customers",
                "other.main.orders",
                "other.sales.orders"
            ]
        );
        // A schema alone names the table in each database.
        assert_eq!(
            around("sales.orders"),
            ["main.sales.orders", "other.sales.orders"]
        );
        // So does a pick of the text read back, by the same labels.
        let around_read =
            |text: &str| labels_in(&read, &read.pick(&Pick::parse(text)).expect("known"));
        assert_eq!(around_read("other.sales.orders"), ["other.sales.orders"]);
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
