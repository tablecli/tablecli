//! Two schemas compared table by table, from what [`table_info`] reads:
//! the tables added, removed and changed, and for a changed table its
//! columns, primary key, indexes, foreign keys, checks, triggers and
//! column comments.
//!
//! The rules:
//!
//! - Things are matched by name, exactly (case counts: `Users` and `users`
//!   are two tables). A renamed column is a removal and an addition: a
//!   rename guessed from types is wrong often enough to lose data.
//! - Foreign keys are matched first by what they say (their columns, and
//!   the schema, table and columns they point to): two that say the same
//!   are one key, whatever their names. The rest are matched by name when
//!   they have one. SQLite names its keys by position, so a key's name
//!   alone says little.
//! - What says nothing about the schema is left out: an index's size and
//!   uses, a collection's sample, the parts that could not be read, and
//!   the facts about where a data file's rows live
//!   ([`TableInfo::properties`]).
//! - The primary key is compared as a list of columns, in key order, once
//!   for the table ([`TableChanges::primary_key`]); the primary key's index
//!   is not compared as an index too (its name is the database's choice).
//! - A Postgres index is compared by its whole definition (method, key
//!   order, operator classes, `INCLUDE`, predicate), its table's schema
//!   taken out; a UNIQUE or EXCLUDE constraint's index by the constraint.
//! - Column order alone is not a change. Type names, defaults and
//!   definitions are compared as the adapter gave them.
//!
//! Every list is sorted by name, so the output is stable. Each changed
//! thing keeps both its definitions: a page shows them side by side, and a
//! script ([`script()`]) is written from the right one.
//!
//! [`table_info`]: crate::table_info

mod read;
mod script;

pub use read::{SnapshotRead, find_schema, only_schema, read_snapshot, script_database};
pub use script::{NoScript, Script, Step, StepCounts, StepKind, script, script_in};

use std::collections::BTreeMap;

use crate::structure::{ColumnInfo, ForeignKey, IndexInfo, TableInfo};

/// One side of a comparison: a schema's name and its tables, each a name
/// and its structure.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Snapshot {
    /// The schema (or database, where it holds the tables) as named on its
    /// connection.
    pub schema: String,
    /// Its tables: a name and the structure [`crate::table_info`] read.
    pub tables: Vec<(String, TableInfo)>,
}

impl Snapshot {
    /// A snapshot of `schema` with `tables`.
    pub fn new(schema: impl Into<String>, tables: Vec<(String, TableInfo)>) -> Self {
        Self {
            schema: schema.into(),
            tables,
        }
    }
}

/// A thing on both sides that differs: its left and right definitions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change<T> {
    pub left: T,
    pub right: T,
}

/// One thing that differs between the sides.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Diff<T> {
    /// Only on the right.
    Added(T),
    /// Only on the left.
    Removed(T),
    /// On both, defined differently.
    Changed(Change<T>),
}

impl<T> Diff<T> {
    /// The left side's definition, if it has one.
    pub fn left(&self) -> Option<&T> {
        match self {
            Self::Removed(t) | Self::Changed(Change { left: t, .. }) => Some(t),
            Self::Added(_) => None,
        }
    }

    /// The right side's definition, if it has one.
    pub fn right(&self) -> Option<&T> {
        match self {
            Self::Added(t) | Self::Changed(Change { right: t, .. }) => Some(t),
            Self::Removed(_) => None,
        }
    }

    /// Whether it is an addition, a removal or a change.
    pub fn status(&self) -> Status {
        match self {
            Self::Added(_) => Status::Added,
            Self::Removed(_) => Status::Removed,
            Self::Changed(_) => Status::Changed,
        }
    }

    /// The definition the thing is known by: the right one, or the left
    /// one for a removal.
    pub fn either(&self) -> &T {
        match self {
            Self::Added(t) | Self::Removed(t) | Self::Changed(Change { right: t, .. }) => t,
        }
    }
}

/// What happened to a thing between the sides.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Status {
    Added,
    Removed,
    Changed,
}

/// How many things were added, removed and changed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    pub added: usize,
    pub removed: usize,
    pub changed: usize,
}

impl Counts {
    /// All of them.
    pub fn total(&self) -> usize {
        self.added + self.removed + self.changed
    }

    fn count(&mut self, status: Status) {
        match status {
            Status::Added => self.added += 1,
            Status::Removed => self.removed += 1,
            Status::Changed => self.changed += 1,
        }
    }
}

/// An attribute of a column that differs ([`Change::attributes`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ColumnAttribute {
    Type,
    Nullability,
    Default,
    PrimaryKey,
}

impl Change<ColumnInfo> {
    /// The attributes that differ, in a fixed order.
    pub fn attributes(&self) -> Vec<ColumnAttribute> {
        let (l, r) = (&self.left, &self.right);
        [
            (l.type_name != r.type_name, ColumnAttribute::Type),
            (l.nullable != r.nullable, ColumnAttribute::Nullability),
            (default_of(l) != default_of(r), ColumnAttribute::Default),
            (l.primary_key != r.primary_key, ColumnAttribute::PrimaryKey),
        ]
        .into_iter()
        .filter_map(|(differs, a)| differs.then_some(a))
        .collect()
    }
}

/// A named text of a table: a CHECK constraint `(name, definition)`, a
/// trigger `(name, definition)` or a column comment `(column, comment)`.
pub type Named = (String, String);

/// What differs inside a table on both sides. Each list is sorted by name
/// (foreign keys without one by what they say).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TableChanges {
    pub columns: Vec<Diff<ColumnInfo>>,
    /// The primary key's columns, in key order (empty: none), when they
    /// differ.
    pub primary_key: Option<Change<Vec<String>>>,
    /// Indexes other than the primary key's.
    pub indexes: Vec<Diff<IndexInfo>>,
    pub foreign_keys: Vec<Diff<ForeignKey>>,
    pub checks: Vec<Diff<Named>>,
    pub triggers: Vec<Diff<Named>>,
    /// Column comments.
    pub comments: Vec<Diff<Named>>,
    /// SQLite: whether rows have a `rowid` ([`TableInfo::rowid`]), when it
    /// differs.
    pub rowid: Option<Change<bool>>,
}

impl TableChanges {
    /// Nothing differs.
    pub fn is_empty(&self) -> bool {
        self.counts().total() == 0
    }

    /// How many things were added, removed and changed; the primary key
    /// and `rowid` count as a change each.
    pub fn counts(&self) -> Counts {
        let mut c = Counts::default();
        let statuses = self
            .columns
            .iter()
            .map(Diff::status)
            .chain(self.indexes.iter().map(Diff::status))
            .chain(self.foreign_keys.iter().map(Diff::status))
            .chain(self.checks.iter().map(Diff::status))
            .chain(self.triggers.iter().map(Diff::status))
            .chain(self.comments.iter().map(Diff::status));
        for s in statuses {
            c.count(s);
        }
        c.changed += usize::from(self.primary_key.is_some()) + usize::from(self.rowid.is_some());
        c
    }
}

/// A table that differs between the sides.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableDiff {
    pub name: String,
    /// Its structure on the left; `None`: added.
    pub left: Option<TableInfo>,
    /// Its structure on the right; `None`: removed.
    pub right: Option<TableInfo>,
    /// What differs, for a table on both sides (empty otherwise).
    pub changes: TableChanges,
}

impl TableDiff {
    /// Added, removed or changed.
    pub fn status(&self) -> Status {
        match (&self.left, &self.right) {
            (None, _) => Status::Added,
            (_, None) => Status::Removed,
            _ => Status::Changed,
        }
    }

    /// What differs inside it, counted ([`TableChanges::counts`]); zero for
    /// a table added or removed.
    pub fn counts(&self) -> Counts {
        self.changes.counts()
    }
}

/// Two schemas compared ([`diff`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SchemaDiff {
    /// The left side's schema: what a script turns into the right one.
    pub left_schema: String,
    pub right_schema: String,
    /// The tables that differ, sorted by name.
    pub tables: Vec<TableDiff>,
    /// The tables alike on both sides, sorted by name.
    pub unchanged: Vec<String>,
}

impl SchemaDiff {
    /// The two sides are alike.
    pub fn is_empty(&self) -> bool {
        self.tables.is_empty()
    }

    /// How many tables were added, removed and changed.
    pub fn counts(&self) -> Counts {
        let mut c = Counts::default();
        for t in &self.tables {
            c.count(t.status());
        }
        c
    }

    /// The table `name`, if it differs.
    pub fn table(&self, name: &str) -> Option<&TableDiff> {
        self.tables.iter().find(|t| t.name == name)
    }
}

/// What turns `left` into `right`. A name given twice on one side counts
/// once (the first).
pub fn diff(left: &Snapshot, right: &Snapshot) -> SchemaDiff {
    let by_name = |s: &Snapshot| {
        let mut map: BTreeMap<String, TableInfo> = BTreeMap::new();
        for (name, info) in &s.tables {
            map.entry(name.clone()).or_insert_with(|| info.clone());
        }
        map
    };
    let (mut l, r) = (by_name(left), by_name(right));
    let (left_schema, right_schema) = (&left.schema, &right.schema);
    let mut out = SchemaDiff {
        left_schema: left.schema.clone(),
        right_schema: right.schema.clone(),
        ..SchemaDiff::default()
    };
    for (name, right) in r {
        match l.remove(&name) {
            None => out.tables.push(TableDiff {
                name,
                left: None,
                right: Some(right),
                changes: TableChanges::default(),
            }),
            Some(left) => {
                let changes = changes_in(&left, &right, left_schema, right_schema);
                if changes.is_empty() {
                    out.unchanged.push(name);
                } else {
                    out.tables.push(TableDiff {
                        name,
                        left: Some(left),
                        right: Some(right),
                        changes,
                    });
                }
            }
        }
    }
    out.tables
        .extend(l.into_iter().map(|(name, left)| TableDiff {
            name,
            left: Some(left),
            right: None,
            changes: TableChanges::default(),
        }));
    out.tables.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// What differs between two definitions of one table, both read in the
/// same schema (or with no schema named in their definitions).
pub fn table_changes(left: &TableInfo, right: &TableInfo) -> TableChanges {
    changes_in(left, right, "", "")
}

/// What differs between two definitions of one table, the left read in
/// `left_schema` and the right in `right_schema`: a trigger's or an
/// index's definition naming its own schema (Postgres writes
/// `ON staging.orders`) is compared without that name.
fn changes_in(
    left: &TableInfo,
    right: &TableInfo,
    left_schema: &str,
    right_schema: &str,
) -> TableChanges {
    let same_trigger = |a: &Named, b: &Named| {
        replace_schema(&a.1, left_schema, "") == replace_schema(&b.1, right_schema, "")
    };
    let pk =
        |t: &TableInfo| -> Vec<String> { t.primary_key().into_iter().map(str::to_owned).collect() };
    let (lpk, rpk) = (pk(left), pk(right));
    let indexes = |t: &TableInfo| -> Vec<IndexInfo> {
        t.indexes.iter().filter(|i| !i.primary).cloned().collect()
    };
    TableChanges {
        columns: by_name(&left.columns, &right.columns, |c| &c.name, same_column),
        primary_key: (lpk != rpk).then_some(Change {
            left: lpk,
            right: rpk,
        }),
        indexes: by_name(
            &indexes(left),
            &indexes(right),
            |i| &i.name,
            |a, b| same_index(a, left_schema, b, right_schema),
        ),
        foreign_keys: foreign_keys(&left.foreign_keys, &right.foreign_keys),
        checks: by_name(&left.checks, &right.checks, |n| &n.0, |a, b| a == b),
        triggers: by_name(&left.triggers, &right.triggers, |n| &n.0, same_trigger),
        comments: by_name(&left.comments, &right.comments, |n| &n.0, |a, b| a == b),
        rowid: (left.rowid != right.rowid).then_some(Change {
            left: left.rowid,
            right: right.rowid,
        }),
    }
}

/// `text` with each `schema.` (or `"schema".`) that starts a qualified
/// name replaced by `with`; unchanged for an empty `schema`. Text in quotes
/// other than the schema's own is left alone.
pub(crate) fn replace_schema(text: &str, schema: &str, with: &str) -> String {
    if schema.is_empty() {
        return text.to_owned();
    }
    let quoted = format!("\"{}\".", schema.replace('"', "\"\""));
    let bare = format!("{schema}.");
    let word = |c: char| c.is_alphanumeric() || matches!(c, '_' | '$' | '"' | '\'' | '.');
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    let mut prev: Option<char> = None;
    let mut in_string = false;
    while let Some(c) = rest.chars().next() {
        if c == '\'' {
            in_string = !in_string;
        }
        if !in_string && !prev.is_some_and(word) {
            let hit = [&quoted, &bare]
                .into_iter()
                .find(|p| rest.starts_with(p.as_str()));
            if let Some(p) = hit {
                out.push_str(with);
                rest = &rest[p.len()..];
                prev = Some('.');
                continue;
            }
        }
        out.push(c);
        prev = Some(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}

/// A column's default, `DEFAULT NULL` being none (MariaDB reads a nullable
/// column without a default as `NULL`).
fn default_of(c: &ColumnInfo) -> Option<&str> {
    c.default
        .as_deref()
        .filter(|d| !d.trim().eq_ignore_ascii_case("null"))
}

/// Two columns alike, `DEFAULT NULL` being no default.
fn same_column(a: &ColumnInfo, b: &ColumnInfo) -> bool {
    a.name == b.name
        && a.type_name == b.type_name
        && a.nullable == b.nullable
        && a.primary_key == b.primary_key
        && default_of(a) == default_of(b)
}

/// An index's definition, without what it says about its use; `a` read
/// in `a_schema`, `b` in `b_schema`. A Postgres definition names its
/// table's schema (`ON staging.orders`): it is compared without it.
fn same_index(a: &IndexInfo, a_schema: &str, b: &IndexInfo, b_schema: &str) -> bool {
    let spec = |i: &IndexInfo, schema: &str| match &i.spec {
        Some(s) if i.spec_is_definition() => Some(replace_schema(s, schema, "")),
        other => other.clone(),
    };
    a.columns == b.columns
        && a.unique == b.unique
        && a.primary == b.primary
        && spec(a, a_schema) == spec(b, b_schema)
}

/// Things matched by `name` (the first of a name on each side), sorted by
/// it; `same` says whether two of one name are alike.
fn by_name<T: Clone>(
    left: &[T],
    right: &[T],
    name: impl Fn(&T) -> &String,
    same: impl Fn(&T, &T) -> bool,
) -> Vec<Diff<T>> {
    let mut l: BTreeMap<&String, &T> = BTreeMap::new();
    for t in left {
        l.entry(name(t)).or_insert(t);
    }
    let mut r: BTreeMap<&String, &T> = BTreeMap::new();
    for t in right {
        r.entry(name(t)).or_insert(t);
    }
    let mut out: Vec<(&String, Diff<T>)> = Vec::new();
    for (n, rt) in &r {
        match l.remove(n) {
            None => out.push((n, Diff::Added((*rt).clone()))),
            Some(lt) if !same(lt, rt) => out.push((
                n,
                Diff::Changed(Change {
                    left: lt.clone(),
                    right: (*rt).clone(),
                }),
            )),
            Some(_) => {}
        }
    }
    out.extend(l.into_iter().map(|(n, lt)| (n, Diff::Removed(lt.clone()))));
    out.sort_by(|a, b| a.0.cmp(b.0));
    out.into_iter().map(|(_, d)| d).collect()
}

/// What a foreign key says: its columns, and the schema, table and
/// columns they point to.
type KeyContent<'a> = (&'a [String], Option<&'a str>, &'a str, &'a [String]);

/// What a foreign key says ([`KeyContent`]).
fn key_content(k: &ForeignKey) -> KeyContent<'_> {
    (
        &k.columns,
        k.ref_schema.as_deref(),
        &k.ref_table,
        &k.ref_columns,
    )
}

/// How a foreign key sorts: by name, then by what it says.
fn key_order(k: &ForeignKey) -> (Option<&str>, KeyContent<'_>) {
    (k.name.as_deref(), key_content(k))
}

/// Foreign keys matched by what they say, then the rest by name.
fn foreign_keys(left: &[ForeignKey], right: &[ForeignKey]) -> Vec<Diff<ForeignKey>> {
    let mut l: Vec<&ForeignKey> = left.iter().collect();
    let mut r: Vec<&ForeignKey> = Vec::new();
    for k in right {
        match l.iter().position(|o| key_content(o) == key_content(k)) {
            Some(i) => {
                l.remove(i);
            }
            None => r.push(k),
        }
    }
    let mut out: Vec<Diff<ForeignKey>> = Vec::new();
    for k in r {
        let named = k.name.as_ref().and_then(|n| {
            l.iter()
                .position(|o| o.name.as_ref() == Some(n))
                .map(|i| l.remove(i))
        });
        out.push(match named {
            Some(o) => Diff::Changed(Change {
                left: o.clone(),
                right: k.clone(),
            }),
            None => Diff::Added(k.clone()),
        });
    }
    out.extend(l.into_iter().map(|k| Diff::Removed(k.clone())));
    out.sort_by(|a, b| key_order(a.either()).cmp(&key_order(b.either())));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn col(name: &str, ty: &str) -> ColumnInfo {
        ColumnInfo {
            name: name.into(),
            type_name: ty.into(),
            nullable: true,
            default: None,
            primary_key: false,
        }
    }

    fn pk(name: &str, ty: &str) -> ColumnInfo {
        ColumnInfo {
            nullable: false,
            primary_key: true,
            ..col(name, ty)
        }
    }

    fn index(name: &str, columns: &[&str], unique: bool) -> IndexInfo {
        IndexInfo {
            name: name.into(),
            columns: columns.iter().map(|c| (*c).into()).collect(),
            unique,
            ..IndexInfo::default()
        }
    }

    fn fk(name: Option<&str>, columns: &[&str], table: &str, refs: &[&str]) -> ForeignKey {
        ForeignKey {
            name: name.map(Into::into),
            columns: columns.iter().map(|c| (*c).into()).collect(),
            ref_schema: None,
            ref_table: table.into(),
            ref_columns: refs.iter().map(|c| (*c).into()).collect(),
        }
    }

    fn users() -> TableInfo {
        TableInfo {
            columns: vec![pk("id", "integer"), col("email", "text")],
            indexes: vec![
                IndexInfo {
                    primary: true,
                    ..index("users_pkey", &["id"], true)
                },
                index("users_email", &["email"], true),
            ],
            checks: vec![("email_at".into(), "CHECK (email LIKE '%@%')".into())],
            ..TableInfo::default()
        }
    }

    fn orders() -> TableInfo {
        TableInfo {
            columns: vec![pk("id", "integer"), col("user_id", "integer")],
            foreign_keys: vec![fk(Some("orders_user"), &["user_id"], "users", &["id"])],
            ..TableInfo::default()
        }
    }

    fn snap(schema: &str, tables: Vec<(&str, TableInfo)>) -> Snapshot {
        Snapshot::new(
            schema,
            tables.into_iter().map(|(n, t)| (n.to_owned(), t)).collect(),
        )
    }

    /// The one changed table of a diff of `left` and `right` tables named `t`.
    fn changes(left: TableInfo, right: TableInfo) -> TableChanges {
        let d = diff(
            &snap("a", vec![("t", left)]),
            &snap("b", vec![("t", right)]),
        );
        assert_eq!(d.tables.len(), 1, "{d:?}");
        assert_eq!(d.tables[0].status(), Status::Changed);
        d.tables[0].changes.clone()
    }

    #[test]
    fn identical_snapshots_differ_in_nothing() {
        let s = snap("public", vec![("users", users()), ("orders", orders())]);
        let d = diff(
            &s,
            &snap(
                "staging",
                s.tables
                    .iter()
                    .map(|(n, t)| (n.as_str(), t.clone()))
                    .collect(),
            ),
        );
        assert!(d.is_empty());
        assert_eq!(d.counts(), Counts::default());
        assert_eq!(d.unchanged, ["orders", "users"]);
        assert_eq!(
            (d.left_schema.as_str(), d.right_schema.as_str()),
            ("public", "staging")
        );
        assert!(diff(&Snapshot::default(), &Snapshot::default()).is_empty());
    }

    #[test]
    fn tables_added_removed_and_changed_sorted_by_name() {
        let mut users2 = users();
        users2.columns.push(col("name", "text"));
        let d = diff(
            &snap(
                "a",
                vec![("users", users()), ("zebra", TableInfo::default())],
            ),
            &snap("b", vec![("orders", orders()), ("users", users2)]),
        );
        let got: Vec<(&str, Status)> = d
            .tables
            .iter()
            .map(|t| (t.name.as_str(), t.status()))
            .collect();
        assert_eq!(
            got,
            [
                ("orders", Status::Added),
                ("users", Status::Changed),
                ("zebra", Status::Removed)
            ]
        );
        assert_eq!(
            d.counts(),
            Counts {
                added: 1,
                removed: 1,
                changed: 1
            }
        );
        // Both definitions are kept.
        let users = d.table("users").expect("changed");
        assert!(users.left.is_some() && users.right.is_some());
        assert_eq!(
            users.counts(),
            Counts {
                added: 1,
                removed: 0,
                changed: 0
            }
        );
        assert!(d.table("orders").expect("added").left.is_none());
        assert!(d.table("zebra").expect("removed").right.is_none());
        assert!(d.table("nothing").is_none());
    }

    #[test]
    fn names_match_exactly() {
        let d = diff(
            &snap("a", vec![("Users", users())]),
            &snap("b", vec![("users", users())]),
        );
        let got: Vec<(&str, Status)> = d
            .tables
            .iter()
            .map(|t| (t.name.as_str(), t.status()))
            .collect();
        assert_eq!(got, [("Users", Status::Removed), ("users", Status::Added)]);
        let mut right = users();
        right.columns[1].name = "Email".into();
        let c = changes(users(), right);
        assert_eq!(c.columns.len(), 2);
        assert!(matches!(&c.columns[0], Diff::Added(c) if c.name == "Email"));
        assert!(matches!(&c.columns[1], Diff::Removed(c) if c.name == "email"));
    }

    #[test]
    fn a_column_changed_in_each_attribute() {
        let base = || TableInfo {
            columns: vec![col("n", "integer")],
            ..TableInfo::default()
        };
        let one = |f: fn(&mut ColumnInfo)| {
            let mut right = base();
            f(&mut right.columns[0]);
            let c = changes(base(), right);
            let [Diff::Changed(ch)] = c.columns.as_slice() else {
                panic!("one change: {c:?}");
            };
            assert_eq!(ch.left, base().columns[0]);
            ch.attributes()
        };
        assert_eq!(
            one(|c| c.type_name = "bigint".into()),
            [ColumnAttribute::Type]
        );
        assert_eq!(one(|c| c.nullable = false), [ColumnAttribute::Nullability]);
        assert_eq!(
            one(|c| c.default = Some("0".into())),
            [ColumnAttribute::Default]
        );
        assert_eq!(one(|c| c.primary_key = true), [ColumnAttribute::PrimaryKey]);
        assert_eq!(
            one(|c| {
                c.type_name = "text".into();
                c.default = Some("'x'".into());
            }),
            [ColumnAttribute::Type, ColumnAttribute::Default]
        );
        // `DEFAULT NULL` is no default.
        let null_default = TableInfo {
            columns: vec![ColumnInfo {
                default: Some("NULL".into()),
                ..col("n", "integer")
            }],
            ..TableInfo::default()
        };
        assert!(table_changes(&base(), &null_default).is_empty());
        // Type names are compared as given.
        assert_eq!(
            one(|c| c.type_name = "INTEGER".into()),
            [ColumnAttribute::Type]
        );
    }

    #[test]
    fn column_order_alone_is_no_change() {
        let mut right = users();
        right.columns.reverse();
        let d = diff(
            &snap("a", vec![("u", users())]),
            &snap("b", vec![("u", right)]),
        );
        assert!(d.is_empty(), "{d:?}");
    }

    #[test]
    fn columns_are_sorted_by_name() {
        let left = TableInfo {
            columns: vec![col("z", "int"), col("b", "int")],
            ..TableInfo::default()
        };
        let right = TableInfo {
            columns: vec![col("c", "int"), col("a", "int"), col("b", "text")],
            ..TableInfo::default()
        };
        let c = changes(left, right);
        let got: Vec<(&str, Status)> = c
            .columns
            .iter()
            .map(|d| (d.either().name.as_str(), d.status()))
            .collect();
        assert_eq!(
            got,
            [
                ("a", Status::Added),
                ("b", Status::Changed),
                ("c", Status::Added),
                ("z", Status::Removed)
            ]
        );
        assert_eq!(
            c.counts(),
            Counts {
                added: 2,
                removed: 1,
                changed: 1
            }
        );
    }

    #[test]
    fn primary_key_compared_in_key_order() {
        let t = |pk_cols: &[&str]| TableInfo {
            columns: vec![col("a", "int"), col("b", "int")],
            indexes: vec![IndexInfo {
                primary: true,
                ..index("pk", pk_cols, true)
            }],
            ..TableInfo::default()
        };
        let c = changes(t(&["a", "b"]), t(&["b", "a"]));
        assert_eq!(
            c.primary_key,
            Some(Change {
                left: vec!["a".into(), "b".into()],
                right: vec!["b".into(), "a".into()]
            })
        );
        // Not as an index too.
        assert!(c.indexes.is_empty());
        // The primary key's index name is the database's choice.
        let mut renamed = t(&["a", "b"]);
        renamed.indexes[0].name = "other_pkey".into();
        let d = diff(
            &snap("a", vec![("t", t(&["a", "b"]))]),
            &snap("b", vec![("t", renamed)]),
        );
        assert!(d.is_empty(), "{d:?}");
    }

    #[test]
    fn indexes_ignore_size_and_uses() {
        let mut right = users();
        right.indexes[1].size = Some(8192);
        right.indexes[1].uses = Some(crate::structure::IndexUses {
            ops: 3,
            since: None,
        });
        right.unread.push("triggers: permission denied".into());
        right.properties.push(("Rows".into(), "10".into()));
        let d = diff(
            &snap("a", vec![("u", users())]),
            &snap("b", vec![("u", right)]),
        );
        assert!(d.is_empty(), "{d:?}");
    }

    #[test]
    fn indexes_added_removed_changed() {
        let mut right = users();
        right.indexes[1].unique = false;
        right
            .indexes
            .push(index("users_lower", &["lower(email)"], false));
        let mut left = users();
        left.indexes.push(index("old", &["id", "email"], false));
        let c = changes(left, right);
        let got: Vec<(&str, Status)> = c
            .indexes
            .iter()
            .map(|d| (d.either().name.as_str(), d.status()))
            .collect();
        assert_eq!(
            got,
            [
                ("old", Status::Removed),
                ("users_email", Status::Changed),
                ("users_lower", Status::Added)
            ]
        );
        let Diff::Changed(ch) = &c.indexes[1] else {
            unreachable!()
        };
        assert!(ch.left.unique && !ch.right.unique);
    }

    #[test]
    fn postgres_indexes_compare_by_definition_without_their_schema() {
        let t = |schema: &str, def: &str| TableInfo {
            columns: vec![col("at", "timestamp")],
            indexes: vec![IndexInfo {
                spec: Some(format!("CREATE INDEX i ON {schema}.t USING btree {def}")),
                ..index("i", &["at"], false)
            }],
            ..TableInfo::default()
        };
        let d = diff(
            &snap("dev", vec![("t", t("dev", "(at DESC)"))]),
            &snap("Prod", vec![("t", t("\"Prod\"", "(at DESC)"))]),
        );
        assert!(d.is_empty(), "{d:?}");
        // The order alone is a change, with both definitions.
        let d = diff(
            &snap("dev", vec![("t", t("dev", "(at)"))]),
            &snap("prod", vec![("t", t("prod", "(at DESC)"))]),
        );
        let [Diff::Changed(ch)] = d.tables[0].changes.indexes.as_slice() else {
            panic!("{d:?}");
        };
        assert!(ch.left.spec.as_deref().is_some_and(|s| s.ends_with("(at)")));
        assert!(
            ch.right
                .spec
                .as_deref()
                .is_some_and(|s| s.ends_with("(at DESC)"))
        );
    }

    #[test]
    fn unnamed_keys_match_by_what_they_say() {
        let t = |keys: Vec<ForeignKey>| TableInfo {
            columns: vec![col("a", "int"), col("b", "int")],
            foreign_keys: keys,
            ..TableInfo::default()
        };
        // The same keys in another order: alike.
        let left = t(vec![
            fk(None, &["a"], "x", &["id"]),
            fk(None, &["b"], "y", &["id"]),
        ]);
        let right = t(vec![
            fk(None, &["b"], "y", &["id"]),
            fk(None, &["a"], "x", &["id"]),
        ]);
        assert!(
            diff(
                &snap("l", vec![("t", left.clone())]),
                &snap("r", vec![("t", right)])
            )
            .is_empty()
        );
        // One pointing elsewhere: a removal and an addition, never a change.
        let right = t(vec![
            fk(None, &["a"], "x", &["id"]),
            fk(None, &["b"], "z", &["id"]),
        ]);
        let c = changes(left.clone(), right);
        let got: Vec<(String, Status)> = c
            .foreign_keys
            .iter()
            .map(|d| (d.either().ref_table.clone(), d.status()))
            .collect();
        assert_eq!(
            got,
            [("y".into(), Status::Removed), ("z".into(), Status::Added)]
        );
        // Another schema is another key.
        let mut elsewhere = fk(None, &["a"], "x", &["id"]);
        elsewhere.ref_schema = Some("other".into());
        let c = changes(t(vec![fk(None, &["a"], "x", &["id"])]), t(vec![elsewhere]));
        assert_eq!(c.foreign_keys.len(), 2);
    }

    #[test]
    fn named_keys_match_by_what_they_say_then_by_name() {
        let t = |keys: Vec<ForeignKey>| TableInfo {
            columns: vec![col("a", "int")],
            foreign_keys: keys,
            ..TableInfo::default()
        };
        // SQLite names keys by position: "0" on one side may be "1" on the
        // other, and say the same.
        let left = t(vec![
            fk(Some("0"), &["a"], "x", &["id"]),
            fk(Some("1"), &["a"], "y", &["id"]),
        ]);
        let right = t(vec![
            fk(Some("0"), &["a"], "y", &["id"]),
            fk(Some("1"), &["a"], "x", &["id"]),
        ]);
        assert!(
            diff(
                &snap("l", vec![("t", left)]),
                &snap("r", vec![("t", right)])
            )
            .is_empty()
        );
        // A key of one name pointing elsewhere is a change, with both sides.
        let c = changes(
            t(vec![fk(Some("k"), &["a"], "x", &["id"])]),
            t(vec![fk(Some("k"), &["a"], "x", &["code"])]),
        );
        let [Diff::Changed(ch)] = c.foreign_keys.as_slice() else {
            panic!("{c:?}");
        };
        assert_eq!(
            (
                ch.left.ref_columns[0].as_str(),
                ch.right.ref_columns[0].as_str()
            ),
            ("id", "code")
        );
        // Named and unnamed, sorted: unnamed first.
        let c = changes(
            t(vec![]),
            t(vec![
                fk(Some("k"), &["a"], "x", &["id"]),
                fk(None, &["a"], "y", &["id"]),
            ]),
        );
        let names: Vec<Option<&str>> = c
            .foreign_keys
            .iter()
            .map(|d| d.either().name.as_deref())
            .collect();
        assert_eq!(names, [None, Some("k")]);
    }

    #[test]
    fn checks_triggers_comments_and_rowid() {
        let left = TableInfo {
            checks: vec![("pos".into(), "CHECK (n > 0)".into())],
            triggers: vec![("t1".into(), "CREATE TRIGGER t1 …".into())],
            comments: vec![("n".into(), "a number".into())],
            rowid: true,
            ..TableInfo::default()
        };
        let right = TableInfo {
            checks: vec![("pos".into(), "CHECK (n >= 0)".into())],
            triggers: vec![("t2".into(), "CREATE TRIGGER t2 …".into())],
            comments: vec![("m".into(), "another".into())],
            rowid: false,
            ..TableInfo::default()
        };
        let c = changes(left, right);
        let [Diff::Changed(check)] = c.checks.as_slice() else {
            panic!("{c:?}")
        };
        assert_eq!(check.right.1, "CHECK (n >= 0)");
        let triggers: Vec<(&str, Status)> = c
            .triggers
            .iter()
            .map(|d| (d.either().0.as_str(), d.status()))
            .collect();
        assert_eq!(triggers, [("t1", Status::Removed), ("t2", Status::Added)]);
        assert_eq!(c.comments.len(), 2);
        assert_eq!(
            c.rowid,
            Some(Change {
                left: true,
                right: false
            })
        );
        assert_eq!(
            c.counts(),
            Counts {
                added: 2,
                removed: 2,
                changed: 2
            }
        );
    }

    #[test]
    fn a_name_given_twice_counts_once() {
        let left = snap("a", vec![("t", users()), ("t", orders())]);
        let right = snap("b", vec![("t", users())]);
        assert!(diff(&left, &right).is_empty());
    }

    #[test]
    fn triggers_naming_their_own_schema_are_alike() {
        let t = |def: &str| TableInfo {
            triggers: vec![("tr".into(), def.into())],
            ..TableInfo::default()
        };
        let def = |s: &str| {
            format!(
                "CREATE TRIGGER tr BEFORE UPDATE ON {s}.t FOR EACH ROW EXECUTE FUNCTION {s}.f()"
            )
        };
        let d = diff(
            &snap("dev", vec![("t", t(&def("dev")))]),
            &snap("Prod", vec![("t", t(&def("\"Prod\"")))]),
        );
        assert!(d.is_empty(), "{d:?}");
        // Another schema named is a change.
        let d = diff(
            &snap("dev", vec![("t", t(&def("dev")))]),
            &snap("prod", vec![("t", t(&def("other")))]),
        );
        assert_eq!(d.tables.len(), 1);
    }

    #[test]
    fn schema_names_are_replaced_where_they_qualify_a_name() {
        let r = |text: &str| replace_schema(text, "s", "\"l\".");
        assert_eq!(
            r("ON s.t EXECUTE FUNCTION s.f()"),
            "ON \"l\".t EXECUTE FUNCTION \"l\".f()"
        );
        assert_eq!(r("ON \"s\".t"), "ON \"l\".t");
        // Not inside another name, a literal or a quoted name.
        assert_eq!(
            r("ON xs.t, s_s.t, 's.t', \"a s\".t, a.s.t"),
            "ON xs.t, s_s.t, 's.t', \"a s\".t, a.s.t"
        );
        assert_eq!(replace_schema("s.t", "", "x"), "s.t");
    }

    #[test]
    fn diff_accessors() {
        let d: Diff<i32> = Diff::Changed(Change { left: 1, right: 2 });
        assert_eq!((d.left(), d.right(), d.either()), (Some(&1), Some(&2), &2));
        let d: Diff<i32> = Diff::Removed(1);
        assert_eq!((d.left(), d.right(), d.either()), (Some(&1), None, &1));
        let d: Diff<i32> = Diff::Added(2);
        assert_eq!(
            (d.left(), d.right(), d.status()),
            (None, Some(&2), Status::Added)
        );
    }
}
