//! The statements that turn a diff's left side into its right one
//! ([`script`]), for Postgres, MySQL, SQLite and DuckDB.
//!
//! - In an order that works: keys, triggers, checks and indexes that go
//!   are dropped first; then new tables are created (on SQLite and DuckDB,
//!   which can't add a key to a table later, with their keys, the tables
//!   they point to first); columns are added and changed; indexes and
//!   checks are created; keys are added after every table exists;
//!   triggers last; dropped tables at the end.
//! - A step that loses data (a table or column dropped, a type changed, a
//!   column made `NOT NULL`) is commented out, with a line saying why, for
//!   the reader to uncomment: the script as given drops no data. Dropping
//!   an index, a key, a check or a trigger the right side lacks loses no
//!   rows and runs.
//! - What the dialect can't do in place (SQLite: most `ALTER TABLE`) is a
//!   comment saying so, never a statement that does something else.
//! - Definitions are written as read: types, defaults, checks and
//!   triggers, and on Postgres indexes. What isn't read (identity
//!   columns, sequences) isn't written; the script's first lines say what,
//!   for its dialect.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use super::{Change, ColumnAttribute, Diff, SchemaDiff, Status, TableChanges, TableDiff};
use crate::dialect::Dialect;
use crate::structure::{ColumnInfo, ForeignKey, IndexInfo, TableInfo, quote_literal};

/// A script: the steps that turn the left side into the right one, in
/// order. [`Script::render`] writes it as one text for the editor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Script {
    pub dialect: Dialect,
    pub left_schema: String,
    pub right_schema: String,
    pub steps: Vec<Step>,
}

/// One step of a [`Script`], for one table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    /// The table it changes.
    pub table: String,
    pub kind: StepKind,
}

/// What a [`Step`] is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StepKind {
    /// A statement (ending with `;`) to run as it is.
    Run(String),
    /// A statement written commented out, for the reader to uncomment:
    /// `why` says what it would cost (it loses data, or restates more than
    /// was read).
    Commented { why: String, sql: String },
    /// What the dialect can't do in place, and what to do instead: a
    /// comment, no statement.
    Cannot(String),
}

/// The dialect has no scripts: only Postgres, MySQL, SQLite and DuckDB do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NoScript(pub Dialect);

impl fmt::Display for NoScript {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "no script is written for {} (only for Postgres, MySQL, SQLite and DuckDB): \
             the differences are listed, not scripted",
            dialect_name(self.0)
        )
    }
}

impl std::error::Error for NoScript {}

fn dialect_name(d: Dialect) -> &'static str {
    match d {
        Dialect::Ansi => "this database",
        Dialect::Postgres => "Postgres",
        Dialect::MySql => "MySQL",
        Dialect::Sqlite => "SQLite",
        Dialect::DuckDb => "DuckDB",
        Dialect::SqlServer => "SQL Server",
        Dialect::ClickHouse => "ClickHouse",
        Dialect::MongoDb => "MongoDB",
    }
}

/// How many steps of a [`Script`] run, are commented out, and can't be
/// done in place.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StepCounts {
    pub run: usize,
    pub commented: usize,
    pub cannot: usize,
}

impl Script {
    /// No steps: the sides are alike.
    pub fn is_empty(&self) -> bool {
        self.steps.is_empty()
    }

    /// The steps counted by kind.
    pub fn counts(&self) -> StepCounts {
        let mut c = StepCounts::default();
        for s in &self.steps {
            match s.kind {
                StepKind::Run(_) => c.run += 1,
                StepKind::Commented { .. } => c.commented += 1,
                StepKind::Cannot(_) => c.cannot += 1,
            }
        }
        c
    }

    /// The script as one text: a few lines saying what it is, then each
    /// step, a blank line between two. Commented steps and what can't be
    /// done are `--` comments, so only the statements that run are left
    /// to the statement splitter.
    pub fn render(&self) -> String {
        let q = |s: &str| self.dialect.quote_ident(s);
        let mut out = format!(
            "-- Turns {} into {} ({}), written from their structure as read.\n\
             -- Nothing here has run. Steps that lose data are commented out, each with\n\
             -- a line saying why: uncomment them to run them.\n",
            q(&self.left_schema),
            q(&self.right_schema),
            dialect_name(self.dialect),
        );
        for line in notes(self.dialect) {
            out.push_str("-- ");
            out.push_str(line);
            out.push('\n');
        }
        if self.steps.is_empty() {
            out.push_str("-- The two sides are alike: nothing to do.\n");
        }
        for step in &self.steps {
            out.push('\n');
            match &step.kind {
                StepKind::Run(sql) => out.push_str(sql),
                StepKind::Commented { why, sql } => {
                    push_comment(&mut out, why);
                    out.push('\n');
                    push_comment(&mut out, sql);
                }
                StepKind::Cannot(text) => push_comment(&mut out, text),
            }
            out.push('\n');
        }
        out
    }
}

/// `text` with each line made a `--` comment, without the last line break.
fn push_comment(out: &mut String, text: &str) {
    for (i, line) in text.lines().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        out.push_str("--");
        if !line.is_empty() {
            out.push(' ');
            out.push_str(line);
        }
    }
}

/// What a dialect's script can't know, for its first lines.
fn notes(d: Dialect) -> &'static [&'static str] {
    match d {
        Dialect::Postgres => &[
            "Not read, so not written: identity columns, sequences, index tablespaces,",
            "and the types and functions columns, indexes and triggers use.",
            "Indexes (method, order, INCLUDE, predicate) and triggers are written as",
            "read, the right side's schema named as the left's; the index of a UNIQUE",
            "or EXCLUDE constraint as the constraint.",
        ],
        Dialect::MySql => &[
            "Not read, so not written: AUTO_INCREMENT, ON UPDATE, character sets, and",
            "a primary key's prefix lengths and order (other indexes keep theirs).",
            "A default is read as its value: text is written as a string.",
        ],
        Dialect::Sqlite => &[
            "SQLite changes little of a table in place: what it can't is a comment",
            "saying so (rebuild the table: create the new one, copy the rows, swap them).",
        ],
        Dialect::DuckDb => &[
            "DuckDB reads an index's columns as one text, and can't add or drop a key",
            "or a check of a table in place: those are comments to act on by hand.",
        ],
        _ => &[],
    }
}

/// The statements that turn `diff`'s left side into its right one, in
/// `dialect`, the dialect of the left side's connection. Tables are named
/// in the left side's schema. Fails for a dialect with no scripts
/// ([`NoScript`]): everything but Postgres, MySQL, SQLite and DuckDB.
pub fn script(diff: &SchemaDiff, dialect: Dialect) -> Result<Script, NoScript> {
    script_in(diff, dialect, None)
}

/// [`script`], the left side's schema being in `database` (DuckDB: an
/// attached database that isn't the current one), which then qualifies
/// every name the script writes in it: `"other"."main"."t"`. `None` for
/// the current database ([`super::script_database`]): the script names
/// `"main"."t"`, and runs on any copy of the file.
pub fn script_in(
    diff: &SchemaDiff,
    dialect: Dialect,
    database: Option<&str>,
) -> Result<Script, NoScript> {
    if !matches!(
        dialect,
        Dialect::Postgres | Dialect::MySql | Dialect::Sqlite | Dialect::DuckDb
    ) {
        return Err(NoScript(dialect));
    }
    let mut w = Writer {
        d: dialect,
        database,
        schema: &diff.left_schema,
        right_schema: &diff.right_schema,
        steps: Vec::new(),
    };
    let changed: Vec<(&TableDiff, &TableInfo, &TableChanges)> = diff
        .tables
        .iter()
        .filter_map(|t| match (t.status(), &t.right) {
            (Status::Changed, Some(right)) => Some((t, right, &t.changes)),
            _ => None,
        })
        .collect();
    let added: Vec<(&str, &TableInfo)> = diff
        .tables
        .iter()
        .filter_map(|t| match (&t.left, &t.right) {
            (None, Some(r)) => Some((t.name.as_str(), r)),
            _ => None,
        })
        .collect();
    let removed: Vec<(&str, &TableInfo)> = diff
        .tables
        .iter()
        .filter_map(|t| match (&t.left, &t.right) {
            (Some(l), None) => Some((t.name.as_str(), l)),
            _ => None,
        })
        .collect();

    // 1. Keys that go, before the columns and tables they need.
    for (t, _, c) in &changed {
        for k in &c.foreign_keys {
            match k {
                Diff::Removed(k) | Diff::Changed(Change { left: k, .. }) => w.drop_key(&t.name, k),
                Diff::Added(_) => {}
            }
        }
    }
    // 2. Triggers, checks and indexes that go or change.
    for (t, _, c) in &changed {
        for d in &c.triggers {
            match d {
                Diff::Removed(tr) => w.drop_trigger(&t.name, &tr.0),
                Diff::Changed(ch) if is_definition(&ch.right.1) => {
                    w.drop_trigger(&t.name, &ch.left.0);
                }
                _ => {}
            }
        }
        for d in &c.checks {
            match d {
                Diff::Removed(ck) | Diff::Changed(Change { left: ck, .. }) => {
                    w.drop_check(&t.name, &ck.0);
                }
                Diff::Added(_) => {}
            }
        }
        for d in &c.indexes {
            match d {
                Diff::Removed(i) => w.drop_index(&t.name, i),
                Diff::Changed(ch) => match w.create_index(&t.name, &ch.right) {
                    Ok(_) => w.drop_index(&t.name, &ch.left),
                    Err(why) => w.cannot(&t.name, why),
                },
                Diff::Added(_) => {}
            }
        }
    }
    // 3. New tables; on SQLite and DuckDB with their keys, so the tables
    // they point to first.
    let inline_keys = matches!(dialect, Dialect::Sqlite | Dialect::DuckDb);
    let order = if inline_keys {
        dependency_order(&added)
    } else {
        added.clone()
    };
    for (name, info) in &order {
        w.create_table(name, info, inline_keys);
    }
    // 4. Columns of the tables on both sides, then their primary keys.
    for (t, right, c) in &changed {
        w.columns(&t.name, right, c);
        if let Some(pk) = &c.primary_key {
            let left = t.left.as_ref();
            w.primary_key(&t.name, pk, left);
        }
        if let Some(rowid) = &c.rowid {
            w.cannot(
                &t.name,
                format!(
                    "{}: {} in place: rebuild the table.",
                    t.name,
                    if rowid.right {
                        "a WITHOUT ROWID table can't get a rowid"
                    } else {
                        "a table can't be made WITHOUT ROWID"
                    }
                ),
            );
        }
    }
    // 5. Indexes, 6. checks and comments.
    for (t, _, c) in &changed {
        for d in &c.indexes {
            match d {
                Diff::Added(i) => w.index(&t.name, i),
                Diff::Changed(ch) => {
                    if let Ok(sql) = w.create_index(&t.name, &ch.right) {
                        w.run(&t.name, sql);
                    }
                }
                Diff::Removed(_) => {}
            }
        }
    }
    for (t, right, c) in &changed {
        for d in &c.checks {
            match d {
                Diff::Added(ck) => w.add_check(&t.name, ck),
                // Where checks can't be changed in place, that was said
                // when the old one was to go.
                Diff::Changed(ch) if w.alters_constraints() => w.add_check(&t.name, &ch.right),
                _ => {}
            }
        }
        w.comments(&t.name, right, c);
    }
    // 7. Keys, once every table they point to exists.
    if !inline_keys {
        for (name, info) in &added {
            for k in &info.foreign_keys {
                w.add_key(name, k);
            }
        }
    }
    for (t, _, c) in &changed {
        for d in &c.foreign_keys {
            match d {
                Diff::Added(k) => w.add_key(&t.name, k),
                // Where keys can't be changed in place, that was said when
                // the old one was to go.
                Diff::Changed(ch) if w.alters_constraints() => w.add_key(&t.name, &ch.right),
                _ => {}
            }
        }
    }
    // 8. Triggers.
    for (name, info) in &added {
        for tr in &info.triggers {
            w.create_trigger(name, tr);
        }
    }
    for (t, _, c) in &changed {
        for d in &c.triggers {
            if let Diff::Added(tr) | Diff::Changed(Change { right: tr, .. }) = d {
                w.create_trigger(&t.name, tr);
            }
        }
    }
    // 9. Tables that go: those pointing at others first.
    let mut drops = dependency_order(&removed);
    drops.reverse();
    for (name, _) in drops {
        let sql = format!("DROP TABLE {};", w.table(name));
        w.commented(name, "Drops the table and its rows.", sql);
    }
    Ok(Script {
        dialect,
        left_schema: diff.left_schema.clone(),
        right_schema: diff.right_schema.clone(),
        steps: w.steps,
    })
}

/// `tables` in an order where a table comes after those its keys point to
/// (within `tables`, by name), ties by name; a cycle's tables at the end,
/// by name.
fn dependency_order<'a>(tables: &[(&'a str, &'a TableInfo)]) -> Vec<(&'a str, &'a TableInfo)> {
    let names: BTreeSet<&str> = tables.iter().map(|(n, _)| *n).collect();
    let mut needs: BTreeMap<&str, BTreeSet<&str>> = tables
        .iter()
        .map(|(n, info)| {
            let deps = info
                .foreign_keys
                .iter()
                .filter(|k| k.ref_schema.is_none())
                .map(|k| k.ref_table.as_str())
                .filter(|r| r != n && names.contains(r))
                .collect();
            (*n, deps)
        })
        .collect();
    let mut order: Vec<&str> = Vec::with_capacity(tables.len());
    while let Some(next) = needs
        .iter()
        .find(|(_, deps)| deps.is_empty())
        .map(|(n, _)| *n)
    {
        needs.remove(next);
        for deps in needs.values_mut() {
            deps.remove(next);
        }
        order.push(next);
    }
    order.extend(needs.into_keys());
    let info: BTreeMap<&str, &TableInfo> = tables.iter().copied().collect();
    order
        .into_iter()
        .filter_map(|n| Some((n, *info.get(n)?)))
        .collect()
}

/// Whether a trigger's text is its definition (`CREATE TRIGGER …`), not
/// only when it fires (MySQL reads `BEFORE INSERT`).
fn is_definition(text: &str) -> bool {
    text.trim_start()
        .get(..6)
        .is_some_and(|w| w.eq_ignore_ascii_case("create"))
}

/// `sql` ending with one `;`.
fn statement(sql: &str) -> String {
    format!("{};", sql.trim().trim_end_matches(';').trim_end())
}

/// A CHECK constraint's definition as `CHECK (…)`: Postgres reads it so,
/// MySQL reads only the condition.
fn check_sql(def: &str) -> String {
    let def = def.trim();
    if def
        .get(..5)
        .is_some_and(|w| w.eq_ignore_ascii_case("check"))
    {
        def.to_owned()
    } else if def.starts_with('(') {
        format!("CHECK {def}")
    } else {
        format!("CHECK ({def})")
    }
}

/// A short form of a key for messages: `(a, b) -> t(x, y)`.
fn key_text(k: &ForeignKey) -> String {
    let target = match &k.ref_schema {
        Some(s) => format!("{s}.{}", k.ref_table),
        None => k.ref_table.clone(),
    };
    format!(
        "({}) -> {target}({})",
        k.columns.join(", "),
        k.ref_columns.join(", ")
    )
}

/// The attributes as words, for messages.
fn attribute_words(attrs: &[ColumnAttribute]) -> String {
    attrs
        .iter()
        .map(|a| match a {
            ColumnAttribute::Type => "type",
            ColumnAttribute::Nullability => "nullability",
            ColumnAttribute::Default => "default",
            ColumnAttribute::PrimaryKey => "primary key",
        })
        .collect::<Vec<_>>()
        .join(", ")
}

const TYPE_CHANGE: &str =
    "Changes the type: values are converted, and may be cut or refused (check them first).";
const NOT_NULL: &str =
    "Makes the column NOT NULL: fails while rows hold NULL in it (fill them first).";
const MYSQL_RESTATES: &str = "MODIFY COLUMN restates the whole column: AUTO_INCREMENT, ON UPDATE \
     and a character set it has are not read and would be dropped.";

/// Builds the steps.
struct Writer<'a> {
    d: Dialect,
    /// The database the left side's schema is in, when it is named.
    database: Option<&'a str>,
    /// The left side's schema, which tables are named in.
    schema: &'a str,
    /// The right side's schema, which its definitions may name.
    right_schema: &'a str,
    steps: Vec<Step>,
}

impl Writer<'_> {
    fn run(&mut self, table: &str, sql: String) {
        self.steps.push(Step {
            table: table.to_owned(),
            kind: StepKind::Run(sql),
        });
    }

    fn commented(&mut self, table: &str, why: impl Into<String>, sql: String) {
        self.steps.push(Step {
            table: table.to_owned(),
            kind: StepKind::Commented {
                why: why.into(),
                sql,
            },
        });
    }

    fn cannot(&mut self, table: &str, text: impl Into<String>) {
        self.steps.push(Step {
            table: table.to_owned(),
            kind: StepKind::Cannot(text.into()),
        });
    }

    fn name(&self) -> &'static str {
        dialect_name(self.d)
    }

    fn ident(&self, s: &str) -> String {
        self.d.quote_ident(s)
    }

    /// `name` in the left side's schema (and its database, when named).
    fn qualified(&self, name: &str) -> String {
        match (self.database, self.schema.is_empty()) {
            (_, true) => self.ident(name),
            (Some(db), false) => format!(
                "{}.{}.{}",
                self.ident(db),
                self.ident(self.schema),
                self.ident(name)
            ),
            (None, false) => format!("{}.{}", self.ident(self.schema), self.ident(name)),
        }
    }

    fn table(&self, name: &str) -> String {
        self.qualified(name)
    }

    fn idents(&self, names: &[String]) -> String {
        names
            .iter()
            .map(|n| self.ident(n))
            .collect::<Vec<_>>()
            .join(", ")
    }

    fn literal(&self, text: &str) -> String {
        // Only `Dialect::Ansi` refuses a text, and it has no scripts.
        quote_literal(self.d, text).unwrap_or_else(|_| unreachable!("a dialect with scripts"))
    }

    /// A default as SQL: as read, except on MySQL, which reads a default as
    /// its value (`abc` for `DEFAULT 'abc'`).
    fn default_sql(&self, text: &str) -> String {
        let t = text.trim();
        if self.d != Dialect::MySql {
            return t.to_owned();
        }
        let lower = t.to_ascii_lowercase();
        let numeric = t.starts_with(|c: char| c.is_ascii_digit() || c == '-' || c == '.')
            && t.chars()
                .all(|c| c.is_ascii_digit() || matches!(c, '-' | '+' | '.' | 'e' | 'E'));
        let sql = t.starts_with(['\'', '(']) || lower.starts_with("b'") || lower.starts_with("x'");
        let keyword = matches!(lower.as_str(), "null" | "true" | "false")
            || [
                "current_timestamp",
                "current_date",
                "current_time",
                "localtime",
                "now(",
            ]
            .iter()
            .any(|k| lower.starts_with(k));
        if numeric || sql || keyword {
            t.to_owned()
        } else {
            self.literal(t)
        }
    }

    /// A column's definition: name, type, `NOT NULL`, default, and on
    /// MySQL its comment.
    fn column_def(&self, c: &ColumnInfo, comment: Option<&str>) -> String {
        let mut s = self.ident(&c.name);
        if !c.type_name.trim().is_empty() {
            s.push(' ');
            s.push_str(c.type_name.trim());
        }
        if !c.nullable {
            s.push_str(" NOT NULL");
        }
        if let Some(d) = &c.default {
            s.push_str(" DEFAULT ");
            s.push_str(&self.default_sql(d));
        }
        if self.d == Dialect::MySql
            && let Some(text) = comment
        {
            s.push_str(" COMMENT ");
            s.push_str(&self.literal(text));
        }
        s
    }

    /// `REFERENCES t (cols)`; SQLite names no schema there. A table of
    /// another schema is in the left side's database (DuckDB has no keys
    /// across databases), named when the left side's is.
    fn references(&self, k: &ForeignKey) -> String {
        let target = match (&k.ref_schema, self.d) {
            (_, Dialect::Sqlite) => self.ident(&k.ref_table),
            (Some(s), _) => match self.database {
                Some(db) => format!(
                    "{}.{}.{}",
                    self.ident(db),
                    self.ident(s),
                    self.ident(&k.ref_table)
                ),
                None => format!("{}.{}", self.ident(s), self.ident(&k.ref_table)),
            },
            (None, _) => self.qualified(&k.ref_table),
        };
        if k.ref_columns.is_empty() {
            format!("REFERENCES {target}")
        } else {
            format!("REFERENCES {target} ({})", self.idents(&k.ref_columns))
        }
    }

    /// SQLite's own index of a UNIQUE or PRIMARY KEY constraint, which
    /// can't be created or dropped by name.
    fn is_constraint_index(&self, i: &IndexInfo) -> bool {
        self.d == Dialect::Sqlite && i.name.starts_with("sqlite_autoindex_")
    }

    /// An index's columns for `CREATE INDEX`, or why they can't be written.
    fn index_columns(&self, i: &IndexInfo) -> Result<String, String> {
        match self.d {
            Dialect::DuckDb => Err(format!(
                "DuckDB reads an index's columns as one text: write the index by hand \
                 ({}{} on {}).",
                if i.unique { "unique, " } else { "" },
                i.name,
                i.columns.join(", ")
            )),
            // As Postgres writes them: names quoted where needed, or
            // expressions, which go in brackets.
            Dialect::Postgres => Ok(i
                .columns
                .iter()
                .map(|c| {
                    let plain = c
                        .chars()
                        .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_');
                    let quoted = c.len() >= 2 && c.starts_with('"') && c.ends_with('"');
                    if plain || quoted {
                        c.clone()
                    } else {
                        format!("({c})")
                    }
                })
                .collect::<Vec<_>>()
                .join(", ")),
            _ if i.columns.iter().any(|c| c == "(expression)") => Err(format!(
                "Index {} is on an expression, which isn't read: write it by hand.",
                i.name
            )),
            _ => Ok(self.idents(&i.columns)),
        }
    }

    /// A definition of the right side, what it names in its own schema
    /// named in the left one instead (Postgres names the schema of an
    /// index's table, and of a trigger's when not on the search path).
    fn in_left(&self, def: &str) -> String {
        if self.schema.is_empty() || self.right_schema == self.schema {
            def.to_owned()
        } else {
            super::replace_schema(
                def,
                self.right_schema,
                &format!("{}.", self.ident(self.schema)),
            )
        }
    }

    /// Postgres: the index of a UNIQUE or EXCLUDE constraint, read as the
    /// constraint (`CONSTRAINT name UNIQUE (…)`), which is added and
    /// dropped as one.
    fn pg_constraint<'i>(&self, i: &'i IndexInfo) -> Option<&'i str> {
        (self.d == Dialect::Postgres)
            .then(|| i.constraint_spec())
            .flatten()
    }

    /// MySQL: an index's type and key parts, when read
    /// ([`IndexInfo::spec`]: `BTREE (`name`(10), `at` DESC)`).
    fn mysql_parts<'i>(&self, i: &'i IndexInfo) -> Option<(&'i str, &'i str)> {
        if self.d != Dialect::MySql || i.columns.iter().any(|c| c == "(expression)") {
            return None;
        }
        let (kind, parts) = i.spec.as_deref()?.split_once(" (")?;
        let parts = parts.strip_suffix(')')?;
        matches!(kind, "BTREE" | "HASH" | "FULLTEXT" | "SPATIAL" | "RTREE").then_some((kind, parts))
    }

    /// `CREATE INDEX` for `i` of `table`, or why it can't be written.
    /// MySQL writes an index's type and key parts (prefix lengths, `DESC`).
    /// Postgres writes an index from its definition as read (method,
    /// order, operator classes, `INCLUDE`, predicate), and the index of a
    /// constraint as the constraint.
    fn create_index(&self, table: &str, i: &IndexInfo) -> Result<String, String> {
        if self.d == Dialect::Postgres {
            if let Some(def) = i.create_index_spec() {
                return Ok(statement(&self.in_left(def)));
            }
            if let Some(def) = self.pg_constraint(i) {
                let t = self.table(table);
                return Ok(format!("ALTER TABLE {t} ADD {};", self.in_left(def).trim()));
            }
        }
        if self.is_constraint_index(i) {
            return Err(format!(
                "{table}: index {} belongs to a UNIQUE constraint, which SQLite can't add \
                 or drop in place: rebuild the table.",
                i.name
            ));
        }
        let unique = if i.unique { "UNIQUE " } else { "" };
        if let Some((kind, parts)) = self.mysql_parts(i) {
            let (what, using) = match kind {
                "FULLTEXT" => ("FULLTEXT ", ""),
                "SPATIAL" | "RTREE" => ("SPATIAL ", ""),
                "HASH" => ("", " USING HASH"),
                _ => ("", ""),
            };
            return Ok(format!(
                "CREATE {unique}{what}INDEX {} ON {} ({parts}){using};",
                self.ident(&i.name),
                self.table(table)
            ));
        }
        let columns = self.index_columns(i)?;
        // SQLite names the schema on the index, the others on the table.
        let (name, on) = match self.d {
            Dialect::Sqlite => (self.qualified(&i.name), self.ident(table)),
            _ => (self.ident(&i.name), self.table(table)),
        };
        Ok(format!("CREATE {unique}INDEX {name} ON {on} ({columns});"))
    }

    fn index(&mut self, table: &str, i: &IndexInfo) {
        match self.create_index(table, i) {
            Ok(sql) => self.run(table, sql),
            Err(why) => self.cannot(table, why),
        }
    }

    fn drop_index(&mut self, table: &str, i: &IndexInfo) {
        if self.is_constraint_index(i) {
            let why = format!(
                "{table}: index {} belongs to a UNIQUE constraint, which SQLite can't drop \
                 in place: rebuild the table.",
                i.name
            );
            return self.cannot(table, why);
        }
        let sql = match self.d {
            Dialect::Postgres if self.pg_constraint(i).is_some() => format!(
                "ALTER TABLE {} DROP CONSTRAINT {};",
                self.table(table),
                self.ident(&i.name)
            ),
            Dialect::MySql => format!(
                "DROP INDEX {} ON {};",
                self.ident(&i.name),
                self.table(table)
            ),
            _ => format!("DROP INDEX {};", self.qualified(&i.name)),
        };
        self.run(table, sql);
    }

    /// A new table, its indexes and (Postgres) its comments; with its keys
    /// when `keys`.
    fn create_table(&mut self, name: &str, info: &TableInfo, keys: bool) {
        let comment = |col: &str| {
            info.comments
                .iter()
                .find(|(c, _)| c == col)
                .map(|(_, t)| t.as_str())
        };
        let mut lines: Vec<String> = info
            .columns
            .iter()
            .map(|c| self.column_def(c, comment(&c.name)))
            .collect();
        let pk: Vec<String> = info.primary_key().into_iter().map(str::to_owned).collect();
        if !pk.is_empty() {
            lines.push(format!("PRIMARY KEY ({})", self.idents(&pk)));
        }
        let mut later: Vec<&IndexInfo> = Vec::new();
        for i in info.indexes.iter().filter(|i| !i.primary) {
            if self.is_constraint_index(i) {
                lines.push(format!("UNIQUE ({})", self.idents(&i.columns)));
            } else if let Some(def) = self.pg_constraint(i) {
                lines.push(self.in_left(def).trim().to_owned());
            } else {
                later.push(i);
            }
        }
        for (n, def) in &info.checks {
            lines.push(format!("CONSTRAINT {} {}", self.ident(n), check_sql(def)));
        }
        if keys {
            for k in &info.foreign_keys {
                lines.push(format!(
                    "FOREIGN KEY ({}) {}",
                    self.idents(&k.columns),
                    self.references(k)
                ));
            }
        }
        let without_rowid = self.d == Dialect::Sqlite && !info.rowid && !pk.is_empty();
        let sql = format!(
            "CREATE TABLE {} (\n    {}\n){};",
            self.table(name),
            lines.join(",\n    "),
            if without_rowid { " WITHOUT ROWID" } else { "" }
        );
        self.run(name, sql);
        for i in later {
            self.index(name, i);
        }
        if self.d != Dialect::MySql {
            for (col, text) in &info.comments {
                self.comment(name, col, Some(text));
            }
        }
    }

    /// A column's comment set (`None`: removed), where the dialect can.
    fn comment(&mut self, table: &str, column: &str, text: Option<&str>) {
        if self.d != Dialect::Postgres {
            let why = format!(
                "{table}.{column}: {} has no comment statement tablecli writes: \
                 set the comment by hand.",
                self.name()
            );
            return self.cannot(table, why);
        }
        let value = text.map_or_else(|| "NULL".to_owned(), |t| self.literal(t));
        let sql = format!(
            "COMMENT ON COLUMN {}.{} IS {value};",
            self.table(table),
            self.ident(column)
        );
        self.run(table, sql);
    }

    /// Columns added, changed and dropped of a table on both sides.
    fn columns(&mut self, table: &str, right: &TableInfo, c: &TableChanges) {
        let comment_of = |col: &str| {
            right
                .comments
                .iter()
                .find(|(c, _)| c == col)
                .map(|(_, t)| t.as_str())
        };
        // MySQL: a comment changes with the column's whole definition.
        let comment_changed: BTreeSet<&str> = if self.d == Dialect::MySql {
            c.comments.iter().map(|d| d.either().0.as_str()).collect()
        } else {
            BTreeSet::new()
        };
        let t = self.table(table);
        for d in &c.columns {
            if let Diff::Added(col) = d {
                self.add_column(table, col, comment_of(&col.name));
            }
        }
        let mut modified: BTreeSet<&str> = BTreeSet::new();
        for d in &c.columns {
            let Diff::Changed(ch) = d else { continue };
            let attrs: Vec<ColumnAttribute> = ch
                .attributes()
                .into_iter()
                .filter(|a| *a != ColumnAttribute::PrimaryKey)
                .collect();
            let col = &ch.right.name;
            let comment = comment_changed.contains(col.as_str());
            if attrs.is_empty() && !comment {
                continue;
            }
            let c_q = self.ident(col);
            match self.d {
                Dialect::Sqlite => {
                    let why = format!(
                        "{table}.{col}: SQLite can't change a column in place ({}): \
                         rebuild the table.",
                        attribute_words(&attrs)
                    );
                    self.cannot(table, why);
                }
                Dialect::MySql if attrs == [ColumnAttribute::Default] && !comment => {
                    let sql = match &ch.right.default {
                        Some(d) => format!(
                            "ALTER TABLE {t} ALTER COLUMN {c_q} SET DEFAULT {};",
                            self.default_sql(d)
                        ),
                        None => format!("ALTER TABLE {t} ALTER COLUMN {c_q} DROP DEFAULT;"),
                    };
                    self.run(table, sql);
                }
                Dialect::MySql => {
                    modified.insert(col);
                    let why = if attrs.contains(&ColumnAttribute::Type) {
                        format!("{TYPE_CHANGE} {MYSQL_RESTATES}")
                    } else if !ch.right.nullable && ch.left.nullable {
                        format!("{NOT_NULL} {MYSQL_RESTATES}")
                    } else {
                        MYSQL_RESTATES.to_owned()
                    };
                    let sql = format!(
                        "ALTER TABLE {t} MODIFY COLUMN {};",
                        self.column_def(&ch.right, comment_of(col))
                    );
                    self.commented(table, why, sql);
                }
                _ => {
                    let alter = format!("ALTER TABLE {t} ALTER COLUMN {c_q}");
                    for a in attrs {
                        match a {
                            ColumnAttribute::Type => self.commented(
                                table,
                                TYPE_CHANGE,
                                format!("{alter} TYPE {};", ch.right.type_name.trim()),
                            ),
                            ColumnAttribute::Default => {
                                let sql = match &ch.right.default {
                                    Some(d) => {
                                        format!("{alter} SET DEFAULT {};", self.default_sql(d))
                                    }
                                    None => format!("{alter} DROP DEFAULT;"),
                                };
                                self.run(table, sql);
                            }
                            ColumnAttribute::Nullability if ch.right.nullable => {
                                self.run(table, format!("{alter} DROP NOT NULL;"));
                            }
                            ColumnAttribute::Nullability => {
                                self.commented(table, NOT_NULL, format!("{alter} SET NOT NULL;"));
                            }
                            ColumnAttribute::PrimaryKey => {}
                        }
                    }
                }
            }
        }
        // MySQL: a comment changed alone restates its column too.
        if self.d == Dialect::MySql {
            for col in &comment_changed {
                // Added, dropped and changed columns were written above.
                let in_columns = c.columns.iter().any(|d| d.either().name == *col);
                if modified.contains(col) || in_columns {
                    continue;
                }
                let Some(info) = right.columns.iter().find(|x| x.name == *col) else {
                    continue;
                };
                let sql = format!(
                    "ALTER TABLE {t} MODIFY COLUMN {};",
                    self.column_def(info, comment_of(col))
                );
                self.commented(table, MYSQL_RESTATES, sql);
            }
        }
        for d in &c.columns {
            if let Diff::Removed(col) = d {
                let sql = format!("ALTER TABLE {t} DROP COLUMN {};", self.ident(&col.name));
                self.commented(table, "Drops the column and its values.", sql);
            }
        }
    }

    fn add_column(&mut self, table: &str, col: &ColumnInfo, comment: Option<&str>) {
        if self.d == Dialect::Sqlite {
            let refusal = if col.primary_key {
                Some("a new column can't be in the primary key")
            } else if !col.nullable && col.default.is_none() {
                Some("a new NOT NULL column needs a default")
            } else if col.default.as_deref().is_some_and(|d| {
                let d = d.trim().to_ascii_lowercase();
                d.starts_with('(') || d.starts_with("current_")
            }) {
                Some("a new column's default must be a constant")
            } else {
                None
            };
            if let Some(why) = refusal {
                let text = format!(
                    "{table}.{}: SQLite can't add this column in place ({why}): \
                     rebuild the table.",
                    col.name
                );
                return self.cannot(table, text);
            }
        }
        let sql = format!(
            "ALTER TABLE {} ADD COLUMN {};",
            self.table(table),
            self.column_def(col, comment)
        );
        self.run(table, sql);
    }

    /// The primary key changed: dropped by its left index's name where the
    /// dialect needs one, and added.
    fn primary_key(&mut self, table: &str, pk: &Change<Vec<String>>, left: Option<&TableInfo>) {
        let t = self.table(table);
        let add = format!("ADD PRIMARY KEY ({})", self.idents(&pk.right));
        let cannot = format!(
            "{table}: {} can't change a table's primary key in place ({} to {}): \
             rebuild the table.",
            self.name(),
            if pk.left.is_empty() {
                "none".to_owned()
            } else {
                pk.left.join(", ")
            },
            if pk.right.is_empty() {
                "none".to_owned()
            } else {
                pk.right.join(", ")
            },
        );
        let sql = match self.d {
            Dialect::MySql => match (pk.left.is_empty(), pk.right.is_empty()) {
                (true, _) => format!("ALTER TABLE {t} {add};"),
                (false, true) => format!("ALTER TABLE {t} DROP PRIMARY KEY;"),
                (false, false) => format!("ALTER TABLE {t} DROP PRIMARY KEY, {add};"),
            },
            Dialect::Postgres => {
                let constraint = left
                    .and_then(|l| l.indexes.iter().find(|i| i.primary))
                    .map(|i| self.ident(&i.name));
                match (constraint, pk.right.is_empty()) {
                    (None, _) if !pk.left.is_empty() => return self.cannot(table, cannot),
                    (None, _) => format!("ALTER TABLE {t} {add};"),
                    (Some(c), true) => format!("ALTER TABLE {t} DROP CONSTRAINT {c};"),
                    (Some(c), false) => format!("ALTER TABLE {t} DROP CONSTRAINT {c}, {add};"),
                }
            }
            Dialect::DuckDb if pk.left.is_empty() => format!("ALTER TABLE {t} {add};"),
            _ => return self.cannot(table, cannot),
        };
        self.run(table, sql);
    }

    fn drop_key(&mut self, table: &str, k: &ForeignKey) {
        let t = self.table(table);
        let sql = match (self.d, &k.name) {
            (Dialect::Postgres, Some(n)) => {
                format!("ALTER TABLE {t} DROP CONSTRAINT {};", self.ident(n))
            }
            (Dialect::MySql, Some(n)) => {
                format!("ALTER TABLE {t} DROP FOREIGN KEY {};", self.ident(n))
            }
            (Dialect::Postgres | Dialect::MySql, None) => {
                let why = format!(
                    "{table}: the key {} has no name to drop it by: drop it by hand.",
                    key_text(k)
                );
                return self.cannot(table, why);
            }
            _ => {
                let why = format!(
                    "{table}: {} can't drop a key of a table in place ({}): rebuild the table.",
                    self.name(),
                    key_text(k)
                );
                return self.cannot(table, why);
            }
        };
        self.run(table, sql);
    }

    fn add_key(&mut self, table: &str, k: &ForeignKey) {
        if !self.alters_constraints() {
            let why = format!(
                "{table}: {} can't add a key to a table in place ({}): rebuild the table.",
                self.name(),
                key_text(k)
            );
            return self.cannot(table, why);
        }
        let constraint = k
            .name
            .as_ref()
            .map_or_else(String::new, |n| format!("CONSTRAINT {} ", self.ident(n)));
        let sql = format!(
            "ALTER TABLE {} ADD {constraint}FOREIGN KEY ({}) {};",
            self.table(table),
            self.idents(&k.columns),
            self.references(k)
        );
        self.run(table, sql);
    }

    fn drop_check(&mut self, table: &str, name: &str) {
        if !self.alters_constraints() {
            let why = format!(
                "{table}: {} can't drop or change a check of a table in place ({name}): \
                 rebuild the table.",
                self.name()
            );
            return self.cannot(table, why);
        }
        let sql = format!(
            "ALTER TABLE {} DROP CONSTRAINT {};",
            self.table(table),
            self.ident(name)
        );
        self.run(table, sql);
    }

    /// Whether constraints (checks, keys) are added to and dropped from a
    /// table in place.
    fn alters_constraints(&self) -> bool {
        matches!(self.d, Dialect::Postgres | Dialect::MySql)
    }

    fn add_check(&mut self, table: &str, (name, def): &(String, String)) {
        if !self.alters_constraints() {
            let why = format!(
                "{table}: {} can't add a check to a table in place ({name}): rebuild the table.",
                self.name()
            );
            return self.cannot(table, why);
        }
        let sql = format!(
            "ALTER TABLE {} ADD CONSTRAINT {} {};",
            self.table(table),
            self.ident(name),
            check_sql(def)
        );
        self.run(table, sql);
    }

    /// Comments of a table on both sides (MySQL's go with their columns).
    fn comments(&mut self, table: &str, right: &TableInfo, c: &TableChanges) {
        if self.d == Dialect::MySql {
            return;
        }
        for d in &c.comments {
            let column = &d.either().0;
            if !right.columns.iter().any(|x| &x.name == column) {
                continue;
            }
            self.comment(table, column, d.right().map(|n| n.1.as_str()));
        }
    }

    fn drop_trigger(&mut self, table: &str, name: &str) {
        let sql = match self.d {
            Dialect::Postgres => format!(
                "DROP TRIGGER {} ON {};",
                self.ident(name),
                self.table(table)
            ),
            Dialect::MySql | Dialect::Sqlite => format!("DROP TRIGGER {};", self.qualified(name)),
            _ => {
                let why = format!("{table}: {} has no triggers ({name}).", self.name());
                return self.cannot(table, why);
            }
        };
        self.run(table, sql);
    }

    fn create_trigger(&mut self, table: &str, (name, def): &(String, String)) {
        if is_definition(def) {
            // What the definition names in its own schema goes in the left
            // one (Postgres names a schema not on the search path).
            return self.run(table, statement(&self.in_left(def)));
        }
        let why = format!(
            "{table}: trigger {name} is read only as \"{}\", not its definition: \
             write it by hand.",
            def.trim()
        );
        self.cannot(table, why);
    }
}

#[cfg(test)]
mod tests;
