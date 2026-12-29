//! A table's structure (columns, primary key, indexes, foreign keys), read
//! with catalog queries through [`Connection::execute`], one set per
//! dialect. Working at the dialect level means every adapter of a dialect,
//! plugins included, gets it without code of its own.

mod clickhouse;
mod clickhouse_literal;

use std::future::{Future, poll_fn};
use std::pin::pin;
use std::task::Poll;

use crate::adapter::Connection;
use crate::catalog::{ObjectKind, ObjectPath};
use crate::dialect::Dialect;
use crate::error::Result;
use crate::sink::{ResultEvent, RowSink};
use crate::value::Value;

/// One column of a table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColumnInfo {
    pub name: String,
    /// The declared type, as the database prints it.
    pub type_name: String,
    pub nullable: bool,
    /// The default expression, as SQL text. Where the database has kinds
    /// of defaults other than a plain one, the kind comes first as the
    /// column definition writes it (ClickHouse: `MATERIALIZED toDate(ts)`,
    /// `ALIAS concat(a, b)`, `EPHEMERAL`); see [`ColumnInfo::default_note`].
    pub default: Option<String>,
    /// Part of the primary key.
    pub primary_key: bool,
}

/// Words that start a column's generated value instead of a plain default
/// ([`ColumnInfo::default`]).
const DEFAULT_KINDS: [&str; 3] = ["MATERIALIZED", "ALIAS", "EPHEMERAL"];

impl ColumnInfo {
    /// Whether the database computes the column and never takes a value
    /// for it (ClickHouse's `MATERIALIZED` and `ALIAS`; an `EPHEMERAL`
    /// one takes a value, it is only not stored).
    pub fn computed(&self) -> bool {
        self.default.as_deref().is_some_and(|d| {
            ["MATERIALIZED", "ALIAS"].iter().any(|k| {
                d.strip_prefix(k)
                    .is_some_and(|r| r.is_empty() || r.starts_with(' '))
            })
        })
    }

    /// The column's default as the structure page says it: `default 0`,
    /// or for the other kinds the kind in lower case and the expression
    /// (`materialized toDate(ts)`, `alias concat(a, b)`, `ephemeral`).
    pub fn default_note(&self) -> Option<String> {
        let d = self.default.as_deref()?;
        for kind in DEFAULT_KINDS {
            if let Some(rest) = d.strip_prefix(kind)
                && (rest.is_empty() || rest.starts_with(' '))
            {
                return Some(format!("{}{rest}", kind.to_lowercase()));
            }
        }
        Some(format!("default {d}"))
    }
}

/// An index.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IndexInfo {
    pub name: String,
    /// Column names (or expressions), in index order.
    pub columns: Vec<String>,
    pub unique: bool,
    /// The primary key's index.
    pub primary: bool,
    /// The index as its database describes it, for the structure page to
    /// show: MongoDB, as relaxed Extended JSON (a document of
    /// `listIndexes`, with its keys and their kinds, and options such as
    /// `sparse`, `partialFilterExpression`, `expireAfterSeconds`,
    /// `hidden`); ClickHouse, as text (`skip index minmax, granularity 4`,
    /// or what its sparse primary index is); Postgres, as its definition:
    /// `CREATE INDEX name ON schema.table USING method (…) …` as
    /// `pg_get_indexdef` writes it, or for the index of a UNIQUE or
    /// EXCLUDE constraint `CONSTRAINT name UNIQUE (…)`, the constraint as
    /// `pg_get_constraintdef` writes it. [`IndexInfo::spec_note`] is the
    /// part the structure page shows.
    pub spec: Option<String>,
    /// Its size on disk in bytes, when the database says.
    pub size: Option<u64>,
    /// How often it was used since its server started, when the database
    /// says (MongoDB's `$indexStats`).
    pub uses: Option<IndexUses>,
}

impl IndexInfo {
    /// Whether [`IndexInfo::spec`] is a Postgres definition: a statement
    /// `CREATE … INDEX …`, or a constraint `CONSTRAINT name …`.
    pub fn spec_is_definition(&self) -> bool {
        self.create_index_spec().is_some() || self.constraint_spec().is_some()
    }

    /// The spec when it is a `CREATE [UNIQUE] INDEX` statement.
    pub fn create_index_spec(&self) -> Option<&str> {
        let s = self.spec.as_deref()?;
        let upper = s.get(..13).map(str::to_ascii_uppercase)?;
        (upper.starts_with("CREATE INDEX ") || upper.starts_with("CREATE UNIQUE")).then_some(s)
    }

    /// The spec when it is a constraint `CONSTRAINT name …`, the index of
    /// a UNIQUE or EXCLUDE constraint.
    pub fn constraint_spec(&self) -> Option<&str> {
        let s = self.spec.as_deref()?;
        s.starts_with("CONSTRAINT ").then_some(s)
    }

    /// The spec as the structure page shows it: a Postgres definition from
    /// its method on (`USING btree (placed_at DESC)`), a constraint without
    /// its name (`UNIQUE (email)`), any other spec as it is.
    pub fn spec_note(&self) -> Option<&str> {
        if let Some(def) = self.create_index_spec() {
            return Some(def.find(" USING ").map_or(def, |at| &def[at + 1..]));
        }
        if let Some(def) = self.constraint_spec() {
            let rest = &def["CONSTRAINT ".len()..];
            // Past the name: quoted (`""` inside), or up to a space.
            let after = if let Some(quoted) = rest.strip_prefix('"') {
                let mut end = None;
                let mut chars = quoted.char_indices().peekable();
                while let Some((i, c)) = chars.next() {
                    if c == '"' {
                        if chars.peek().is_some_and(|(_, n)| *n == '"') {
                            chars.next();
                        } else {
                            end = Some(i + 1);
                            break;
                        }
                    }
                }
                end.map(|e| &quoted[e..])
            } else {
                rest.find(' ').map(|e| &rest[e..])
            };
            return Some(after.map_or(def, str::trim_start));
        }
        self.spec.as_deref()
    }
}

/// How often an index was used ([`IndexInfo::uses`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IndexUses {
    /// Operations that used it.
    pub ops: u64,
    /// Since when they are counted (the server's start, or the index's
    /// creation), as the database writes the time.
    pub since: Option<String>,
}

/// A foreign key: `columns` reference `ref_columns` of another table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForeignKey {
    pub name: Option<String>,
    pub columns: Vec<String>,
    /// The referenced table's schema when it differs from the table's own
    /// (Postgres, DuckDB) or its database (MySQL); `None`: the same.
    pub ref_schema: Option<String>,
    pub ref_table: String,
    pub ref_columns: Vec<String>,
}

/// A foreign key elsewhere that points at a table: rows of `table` whose
/// `columns` hold values of the table's `ref_columns` (see [`referencing`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IncomingKey {
    /// The referencing table's schema (Postgres, DuckDB) or database
    /// (MySQL), when known.
    pub schema: Option<String>,
    pub table: String,
    pub columns: Vec<String>,
    /// Columns of the referenced table; empty on SQLite for `REFERENCES t`
    /// without columns (its primary key).
    pub ref_columns: Vec<String>,
}

/// What [`table_info`] returns.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TableInfo {
    pub columns: Vec<ColumnInfo>,
    pub indexes: Vec<IndexInfo>,
    pub foreign_keys: Vec<ForeignKey>,
    /// SQLite: rows have a `rowid` (the table isn't `WITHOUT ROWID`), so
    /// they can be identified without a primary key.
    pub rowid: bool,
    /// Column comments: (column, comment).
    pub comments: Vec<(String, String)>,
    /// CHECK constraints: (name, definition).
    pub checks: Vec<(String, String)>,
    /// Triggers: (name, when it fires or its definition).
    pub triggers: Vec<(String, String)>,
    /// Facts about where the rows live, as (label, value): for a data file
    /// its format, rows, row groups and compression.
    pub properties: Vec<(String, String)>,
    /// The columns its rows are kept sorted by (ClickHouse's sorting key,
    /// `ORDER BY`), in order, those of the key that are plain columns: an
    /// expression in it (`toDate(ts)`) is left out. Empty elsewhere.
    pub sorting_key: Vec<String>,
    /// A collection's fields from a sample of its documents (MongoDB),
    /// where it has no columns.
    pub sample: Option<Box<crate::sample::Sample>>,
    /// A collection's settings as its database describes them, as relaxed
    /// Extended JSON (MongoDB: `listCollections`' `options`, with its
    /// validation rule, capped size, time series, collation, clustered
    /// index, or what a view is a view of and its pipeline).
    pub collection_options: Option<String>,
    /// Parts that could not be read, a line each saying what and why (a
    /// privilege the user lacks): the rest of the structure is shown.
    pub unread: Vec<String>,
}

impl TableInfo {
    /// The columns that identify one row: the primary key, unless the
    /// database says it doesn't make rows unique (ClickHouse's sparse
    /// primary key, an index with `primary` and not `unique`): then none,
    /// and rows can't be edited or matched by key.
    pub fn row_key(&self) -> Vec<&str> {
        if self.primary_key_not_unique() {
            return Vec::new();
        }
        self.primary_key()
    }

    /// Whether the table has a primary key that doesn't make its rows
    /// unique (see [`TableInfo::row_key`]).
    pub fn primary_key_not_unique(&self) -> bool {
        self.indexes.iter().any(|i| i.primary && !i.unique)
    }

    /// The primary key's columns, in key order.
    pub fn primary_key(&self) -> Vec<&str> {
        if let Some(index) = self.indexes.iter().find(|i| i.primary) {
            return index.columns.iter().map(String::as_str).collect();
        }
        self.columns
            .iter()
            .filter(|c| c.primary_key)
            .map(|c| c.name.as_str())
            .collect()
    }

    /// The foreign key `column` belongs to, if any.
    pub fn foreign_key_of(&self, column: &str) -> Option<&ForeignKey> {
        self.foreign_keys
            .iter()
            .find(|fk| fk.columns.iter().any(|c| c == column))
    }
}

/// A text that can't be written as a string literal: it contains a
/// backslash, and the connection's dialect ([`Dialect::Ansi`]: ODBC sources,
/// plugins that name no dialect) doesn't say whether a backslash is an
/// escape. Written one way, a server that reads it the other way would end
/// the string somewhere else and run the rest of the text as SQL.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error(
    "a text with a backslash can't be written into SQL safely on this connection: \
     its dialect doesn't say whether a backslash is an escape"
)]
pub struct UnsafeLiteral;

impl From<UnsafeLiteral> for crate::Error {
    fn from(e: UnsafeLiteral) -> Self {
        Self::query(e)
    }
}

/// A string literal for `dialect`: quotes doubled, and backslashes written
/// the way the dialect reads them. Fails for a text with a backslash on a
/// dialect that doesn't say how it reads one ([`UnsafeLiteral`]).
pub fn quote_literal(dialect: Dialect, text: &str) -> Result<String, UnsafeLiteral> {
    let backslash = text.contains('\\');
    let mut out = String::with_capacity(text.len() + 4);
    match dialect {
        Dialect::Ansi if backslash => return Err(UnsafeLiteral),
        // A Unicode literal: a plain '…' is converted to the column's code page.
        Dialect::SqlServer => out.push('N'),
        // An escape string reads a backslash as an escape whatever
        // `standard_conforming_strings` is set to; a plain one depends on it.
        Dialect::Postgres if backslash => out.push('E'),
        _ => {}
    }
    // Backslash is an escape in MySQL and ClickHouse strings (and in the
    // Postgres escape string chosen above).
    let escapes = matches!(
        dialect,
        Dialect::MySql | Dialect::ClickHouse | Dialect::Postgres
    ) && backslash;
    out.push('\'');
    for c in text.chars() {
        match c {
            // ClickHouse takes both; its own catalog queries use this one.
            '\'' if dialect == Dialect::ClickHouse => out.push_str("\\'"),
            '\'' => out.push_str("''"),
            '\\' if escapes => out.push_str("\\\\"),
            c => out.push(c),
        }
    }
    out.push('\'');
    Ok(out)
}

/// A value as an SQL literal for `dialect`: numbers as they are, text and
/// everything else quoted, bytes as hex. Fails like [`quote_literal`].
pub fn sql_literal(dialect: Dialect, value: &Value) -> Result<String, UnsafeLiteral> {
    Ok(match value {
        Value::Null => "NULL".into(),
        // T-SQL has no boolean literals; `bit` takes 1 and 0.
        Value::Bool(b) if dialect == Dialect::SqlServer => if *b { "1" } else { "0" }.into(),
        Value::Bool(b) => if *b { "TRUE" } else { "FALSE" }.into(),
        Value::Int(i) => i.to_string(),
        Value::UInt(u) => u.to_string(),
        Value::Float(f) if f.is_finite() => f.to_string(),
        Value::Decimal(d) => d.to_string(),
        Value::Bytes(b) => {
            let hex: String = b.iter().map(|x| format!("{x:02x}")).collect();
            match dialect {
                Dialect::Postgres => format!("'\\x{hex}'::bytea"),
                Dialect::SqlServer => format!("0x{hex}"),
                _ => format!("X'{hex}'"),
            }
        }
        other => quote_literal(dialect, &other.to_string())?,
    })
}

/// A value of a column of type `type_name` as an SQL literal for
/// `dialect`: [`sql_literal`], except for a ClickHouse array, map, tuple
/// or nested value, which is read as the server's JSON and written as a
/// ClickHouse literal of the type (`['a', 'b']`, `{'k': 5}`, `(3, 'x')`).
/// JSON that isn't of the type is written as text, for the server to
/// parse or refuse.
pub fn typed_literal(
    dialect: Dialect,
    type_name: &str,
    value: &Value,
) -> Result<String, UnsafeLiteral> {
    if dialect == Dialect::ClickHouse
        && let Value::Json(json) = value
        && let Some(literal) = clickhouse_literal::literal(type_name, json)
    {
        return Ok(literal);
    }
    sql_literal(dialect, value)
}

/// Runs `sql` and collects every row (for small catalog-style results).
pub async fn collect_rows(conn: &dyn Connection, sql: &str) -> Result<Vec<Vec<Value>>> {
    rows(conn, sql).await
}

/// Runs `sql` and collects its column names and every row (for small
/// results read by column name, such as a MongoDB command's reply).
pub async fn collect_columns_and_rows(
    conn: &dyn Connection,
    sql: &str,
) -> Result<(Vec<String>, Vec<Vec<Value>>)> {
    columns_and_rows(conn, sql).await
}

/// Runs `sql` and collects every row.
async fn rows(conn: &dyn Connection, sql: &str) -> Result<Vec<Vec<Value>>> {
    Ok(columns_and_rows(conn, sql).await?.1)
}

/// Runs `sql` and collects its column names and every row, each as long
/// as the columns (a row sent before a column was added lacks it:
/// [`Value::Absent`]).
async fn columns_and_rows(
    conn: &dyn Connection,
    sql: &str,
) -> Result<(Vec<String>, Vec<Vec<Value>>)> {
    let (sink, mut rx) = RowSink::channel(None);
    let exec = pin!(conn.execute(sql, sink));
    let collect = pin!(async move {
        let mut names: Vec<String> = Vec::new();
        let mut out: Vec<Vec<Value>> = Vec::new();
        while let Some(ev) = rx.recv().await {
            match ev {
                ResultEvent::Columns(cols) => names = cols.into_iter().map(|c| c.name).collect(),
                ResultEvent::ColumnsAdded(cols) => names.extend(cols.into_iter().map(|c| c.name)),
                ResultEvent::Rows(batch) => out.extend(batch.into_iter().map(|r| r.into_vec())),
                ResultEvent::Message(_) => {}
            }
        }
        for row in &mut out {
            if row.len() < names.len() {
                row.resize(names.len(), Value::Absent);
            }
        }
        (names, out)
    });
    // Both at once: the channel is bounded, so rows must be drained while
    // the statement runs.
    let (mut exec, mut collect) = (exec, collect);
    let (mut done, mut got) = (None, None);
    poll_fn(|cx| {
        if done.is_none()
            && let Poll::Ready(r) = exec.as_mut().poll(cx)
        {
            done = Some(r);
        }
        if got.is_none()
            && let Poll::Ready(r) = collect.as_mut().poll(cx)
        {
            got = Some(r);
        }
        if done.is_some() && got.is_some() {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    })
    .await;
    done.unwrap_or_else(|| unreachable!("polled to completion"))?;
    Ok(got.unwrap_or_default())
}

fn text(v: Option<&Value>) -> Option<String> {
    match v? {
        Value::Null => None,
        v => Some(v.to_string()),
    }
}

fn truthy(v: Option<&Value>) -> bool {
    match v {
        Some(Value::Bool(b)) => *b,
        Some(Value::Int(i)) => *i != 0,
        Some(Value::UInt(i)) => *i != 0,
        Some(v) => matches!(
            v.to_string().to_ascii_lowercase().as_str(),
            "yes" | "true" | "t" | "1"
        ),
        None => false,
    }
}

/// Groups rows `(name, unique, primary, column)` into indexes, in order.
fn group_indexes(rows: &[Vec<Value>]) -> Vec<IndexInfo> {
    let mut out: Vec<IndexInfo> = Vec::new();
    for r in rows {
        let Some(name) = text(r.first()) else {
            continue;
        };
        let column = text(r.get(3)).unwrap_or_else(|| "(expression)".into());
        match out.last_mut() {
            Some(last) if last.name == name => last.columns.push(column),
            _ => out.push(IndexInfo {
                name,
                columns: vec![column],
                unique: truthy(r.get(1)),
                primary: truthy(r.get(2)),
                spec: text(r.get(4)).filter(|s| !s.is_empty()),
                ..IndexInfo::default()
            }),
        }
    }
    out
}

/// MySQL indexes with their [`IndexInfo::spec`] where their columns say
/// too little: the index type and key parts (`FULLTEXT (`body`)`,
/// `BTREE (`name`(10), `at` DESC)`) of an index with a prefix length, a
/// descending part or a type other than BTREE. `rows` are the indexes'
/// rows, `(name, unique, primary, column, _, prefix length, collation,
/// type)`, one per key part in order.
fn mysql_index_specs(mut indexes: Vec<IndexInfo>, rows: &[Vec<Value>]) -> Vec<IndexInfo> {
    for index in &mut indexes {
        let mut plain = true;
        let mut kind = String::new();
        let mut parts = Vec::new();
        for r in rows
            .iter()
            .filter(|r| text(r.first()).as_ref() == Some(&index.name))
        {
            let Some(column) = text(r.get(3)) else {
                // An expression: written by hand (its columns say so).
                parts.clear();
                break;
            };
            let mut part = Dialect::MySql.quote_ident(&column);
            if let Some(len) = text(r.get(5)).filter(|l| !l.is_empty()) {
                part.push_str(&format!("({len})"));
                plain = false;
            }
            if text(r.get(6)).as_deref() == Some("D") {
                part.push_str(" DESC");
                plain = false;
            }
            kind = text(r.get(7)).unwrap_or_default();
            if !kind.is_empty() && kind != "BTREE" {
                plain = false;
            }
            parts.push(part);
        }
        if !plain && !parts.is_empty() {
            index.spec = Some(format!("{kind} ({})", parts.join(", ")));
        }
    }
    indexes
}

/// Groups rows `(name, ref schema, ref table, column, ref column)` into
/// foreign keys, in order. `own_schema` is dropped from `ref_schema`.
fn group_foreign_keys(rows: &[Vec<Value>], own_schema: Option<&str>) -> Vec<ForeignKey> {
    let mut out: Vec<ForeignKey> = Vec::new();
    for r in rows {
        let name = text(r.first());
        let Some(ref_table) = text(r.get(2)) else {
            continue;
        };
        let ref_schema = text(r.get(1)).filter(|s| Some(s.as_str()) != own_schema);
        let column = text(r.get(3)).unwrap_or_default();
        let ref_column = text(r.get(4));
        match out.last_mut() {
            Some(last) if last.name == name && last.ref_table == ref_table => {
                last.columns.push(column);
                last.ref_columns.extend(ref_column);
            }
            _ => out.push(ForeignKey {
                name,
                columns: vec![column],
                ref_schema,
                ref_table,
                ref_columns: ref_column.into_iter().collect(),
            }),
        }
    }
    out
}

/// The structure of the table or view at `path`, or `None` when the path
/// isn't a relation or the dialect has no catalog queries here.
pub async fn table_info(
    conn: &dyn Connection,
    dialect: Dialect,
    path: &ObjectPath,
) -> Result<Option<TableInfo>> {
    if path.relation().is_some_and(|r| r.kind == ObjectKind::File) {
        return file_info(conn, dialect, path).await;
    }
    let Some(mut info) = base_info(conn, dialect, path).await? else {
        return Ok(None);
    };
    // Comments, checks and triggers are extras: a database that refuses
    // these queries still gets the rest.
    if let Some(sqls) = extras_sql(dialect, path) {
        let [comments, checks, triggers] = sqls;
        let pairs = async |sql: Option<String>| -> Vec<(String, String)> {
            let Some(sql) = sql else { return Vec::new() };
            rows(conn, &sql)
                .await
                .unwrap_or_default()
                .iter()
                .filter_map(|r| Some((text(r.first())?, text(r.get(1)).unwrap_or_default())))
                .filter(|(_, v)| !v.is_empty())
                .collect()
        };
        info.comments = pairs(comments).await;
        info.checks = pairs(checks).await;
        info.triggers = pairs(triggers).await;
    }
    Ok(Some(info))
}

/// A data file read in place (DuckDB): its columns from `DESCRIBE`, and
/// for Parquet what its metadata says, without reading the rows.
async fn file_info(
    conn: &dyn Connection,
    dialect: Dialect,
    path: &ObjectPath,
) -> Result<Option<TableInfo>> {
    let Some(name) = dialect.qualified_name(path) else {
        return Ok(None);
    };
    let columns = rows(conn, &format!("DESCRIBE SELECT * FROM {name}"))
        .await?
        .iter()
        .map(|r| ColumnInfo {
            name: text(r.first()).unwrap_or_default(),
            type_name: text(r.get(1)).unwrap_or_default().to_lowercase(),
            nullable: true,
            default: None,
            primary_key: false,
        })
        .collect();
    let location = path.relation().map_or("", |r| r.name.as_str());
    let mut properties = Vec::new();
    let format = location
        .rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .unwrap_or_default();
    if !format.is_empty() {
        properties.push(("Format".to_owned(), format.clone()));
    }
    if format == "parquet" {
        let meta = rows(
            conn,
            &format!(
                "SELECT count(*), sum(num_rows), sum(num_row_groups), any_value(created_by) \
                 FROM parquet_file_metadata({name})"
            ),
        )
        .await
        .unwrap_or_default();
        if let Some(r) = meta.first() {
            let files = text(r.first()).unwrap_or_default();
            if files != "1" {
                properties.push(("Files".to_owned(), files));
            }
            for (label, i) in [("Rows", 1), ("Row groups", 2), ("Written by", 3)] {
                if let Some(v) = text(r.get(i)).filter(|v| !v.is_empty()) {
                    properties.push((label.to_owned(), v));
                }
            }
        }
        let compression = rows(
            conn,
            &format!("SELECT string_agg(DISTINCT compression, ', ') FROM parquet_metadata({name})"),
        )
        .await
        .unwrap_or_default();
        if let Some(c) = compression.first().and_then(|r| text(r.first())) {
            properties.push(("Compression".to_owned(), c.to_lowercase()));
        }
    }
    properties.push(("Location".to_owned(), location.to_owned()));
    Ok(Some(TableInfo {
        columns,
        properties,
        ..TableInfo::default()
    }))
}

/// Queries for comments, CHECK constraints and triggers (each `(name,
/// text)` rows), where the dialect has them.
fn extras_sql(dialect: Dialect, path: &ObjectPath) -> Option<[Option<String>; 3]> {
    let rel = path.relation()?;
    let q = |s: &str| quote_literal(dialect, s).ok();
    let table = q(&rel.name)?;
    Some(match dialect {
        Dialect::Postgres => {
            let schema = path.find(ObjectKind::Schema).unwrap_or("public");
            let rel_lit = q(&format!(
                "{}.{}",
                dialect.quote_ident(schema),
                dialect.quote_ident(&rel.name)
            ))?;
            let r = format!("to_regclass({rel_lit})");
            [
                Some(format!(
                    "SELECT attname, col_description(attrelid, attnum) FROM pg_attribute \
                     WHERE attrelid = {r} AND attnum > 0 AND NOT attisdropped ORDER BY attnum"
                )),
                Some(format!(
                    "SELECT conname, pg_get_constraintdef(oid) FROM pg_constraint \
                     WHERE conrelid = {r} AND contype = 'c' ORDER BY conname"
                )),
                Some(format!(
                    "SELECT tgname, pg_get_triggerdef(oid) FROM pg_trigger \
                     WHERE tgrelid = {r} AND NOT tgisinternal ORDER BY tgname"
                )),
            ]
        }
        Dialect::MySql => {
            let schema = path
                .find(ObjectKind::Database)
                .map_or_else(|| Some("DATABASE()".to_owned()), q)?;
            [
                Some(format!(
                    "SELECT COLUMN_NAME, COLUMN_COMMENT FROM information_schema.COLUMNS \
                     WHERE TABLE_SCHEMA = {schema} AND TABLE_NAME = {table} ORDER BY ORDINAL_POSITION"
                )),
                Some(format!(
                    "SELECT cc.CONSTRAINT_NAME, cc.CHECK_CLAUSE \
                     FROM information_schema.CHECK_CONSTRAINTS cc \
                     JOIN information_schema.TABLE_CONSTRAINTS tc \
                       ON tc.CONSTRAINT_SCHEMA = cc.CONSTRAINT_SCHEMA \
                      AND tc.CONSTRAINT_NAME = cc.CONSTRAINT_NAME \
                     WHERE tc.TABLE_SCHEMA = {schema} AND tc.TABLE_NAME = {table} \
                       AND tc.CONSTRAINT_TYPE = 'CHECK' ORDER BY cc.CONSTRAINT_NAME"
                )),
                Some(format!(
                    "SELECT TRIGGER_NAME, CONCAT(ACTION_TIMING, ' ', EVENT_MANIPULATION) \
                     FROM information_schema.TRIGGERS \
                     WHERE EVENT_OBJECT_SCHEMA = {schema} AND EVENT_OBJECT_TABLE = {table} \
                     ORDER BY TRIGGER_NAME"
                )),
            ]
        }
        Dialect::Sqlite => {
            let db = dialect.quote_ident(path.find(ObjectKind::Database).unwrap_or("main"));
            [
                None,
                None,
                Some(format!(
                    "SELECT name, sql FROM {db}.sqlite_master \
                     WHERE type = 'trigger' AND tbl_name = {table} ORDER BY name"
                )),
            ]
        }
        Dialect::SqlServer => {
            let (sys, object) = sql_server_object(path)?;
            [
                Some(format!(
                    "SELECT c.name, CAST(ep.value AS nvarchar(4000)) FROM {sys}.columns c \
                     JOIN {sys}.extended_properties ep ON ep.class = 1 \
                      AND ep.major_id = c.object_id AND ep.minor_id = c.column_id \
                      AND ep.name = 'MS_Description' \
                     WHERE c.object_id = {object} ORDER BY c.column_id"
                )),
                Some(format!(
                    "SELECT name, definition FROM {sys}.check_constraints \
                     WHERE parent_object_id = {object} ORDER BY name"
                )),
                Some(format!(
                    "SELECT t.name, CASE WHEN t.is_instead_of_trigger = 1 \
                       THEN 'INSTEAD OF ' ELSE 'AFTER ' END \
                     + STUFF((SELECT ', ' + te.type_desc FROM {sys}.trigger_events te \
                       WHERE te.object_id = t.object_id FOR XML PATH('')), 1, 2, '') \
                     FROM {sys}.triggers t WHERE t.parent_id = {object} ORDER BY t.name"
                )),
            ]
        }
        Dialect::DuckDb | Dialect::Ansi | Dialect::ClickHouse | Dialect::MongoDb => return None,
    })
}

/// SQL Server: the `[db].sys` prefix of the relation's database (the
/// current one without a database segment) and `OBJECT_ID(N'…')` of the
/// relation.
fn sql_server_object(path: &ObjectPath) -> Option<(String, String)> {
    let dialect = Dialect::SqlServer;
    let name = dialect.qualified_name(path)?;
    let sys = path.find(ObjectKind::Database).map_or_else(
        || "sys".to_owned(),
        |d| format!("{}.sys", dialect.quote_ident(d)),
    );
    Some((
        sys,
        format!("OBJECT_ID({})", quote_literal(dialect, &name).ok()?),
    ))
}

/// SQL Server: a column's type as declared (`nvarchar(50)`,
/// `decimal(10,2)`), from `sys.types t` and `sys.columns c`.
const SQL_SERVER_TYPE: &str = "CASE \
    WHEN t.name IN ('varchar', 'char', 'varbinary', 'binary') THEN t.name + '(' \
      + CASE WHEN c.max_length = -1 THEN 'max' ELSE CAST(c.max_length AS varchar(10)) END + ')' \
    WHEN t.name IN ('nvarchar', 'nchar') THEN t.name + '(' \
      + CASE WHEN c.max_length = -1 THEN 'max' ELSE CAST(c.max_length / 2 AS varchar(10)) END + ')' \
    WHEN t.name IN ('decimal', 'numeric') THEN t.name + '(' \
      + CAST(c.precision AS varchar(3)) + ',' + CAST(c.scale AS varchar(3)) + ')' \
    WHEN t.name IN ('datetime2', 'time', 'datetimeoffset') THEN t.name + '(' \
      + CAST(c.scale AS varchar(3)) + ')' \
    ELSE t.name END";

async fn base_info(
    conn: &dyn Connection,
    dialect: Dialect,
    path: &ObjectPath,
) -> Result<Option<TableInfo>> {
    let Some(rel) = path.relation() else {
        return Ok(None);
    };
    let q = |s: &str| quote_literal(dialect, s);
    let table = q(&rel.name)?;
    match dialect {
        Dialect::Sqlite => {
            let db = q(path.find(ObjectKind::Database).unwrap_or("main"))?;
            let columns = rows(
                conn,
                &format!(
                    "SELECT name, type, \"notnull\", dflt_value, pk \
                     FROM pragma_table_info({table}, {db}) ORDER BY cid"
                ),
            )
            .await?;
            let indexes = rows(
                conn,
                &format!(
                    "SELECT il.name, il.\"unique\", il.origin = 'pk', ii.name \
                     FROM pragma_index_list({table}, {db}) il \
                     JOIN pragma_index_info(il.name, {db}) ii \
                     ORDER BY il.seq, ii.seqno"
                ),
            )
            .await?;
            let fks = rows(
                conn,
                &format!(
                    "SELECT id, NULL, \"table\", \"from\", \"to\" \
                     FROM pragma_foreign_key_list({table}, {db}) ORDER BY id, seq"
                ),
            )
            .await?;
            let schema_sql = rows(
                conn,
                &format!(
                    "SELECT type, sql FROM {}.sqlite_master WHERE name = {table}",
                    dialect.quote_ident(path.find(ObjectKind::Database).unwrap_or("main"))
                ),
            )
            .await?;
            let mut info = TableInfo {
                properties: Vec::new(),
                comments: Vec::new(),
                checks: Vec::new(),
                triggers: Vec::new(),
                columns: columns
                    .iter()
                    .map(|r| ColumnInfo {
                        name: text(r.first()).unwrap_or_default(),
                        type_name: text(r.get(1)).unwrap_or_default(),
                        nullable: !truthy(r.get(2)),
                        default: text(r.get(3)),
                        primary_key: truthy(r.get(4)),
                    })
                    .collect(),
                indexes: group_indexes(&indexes),
                foreign_keys: group_foreign_keys(&fks, None),
                rowid: schema_sql.first().is_some_and(|r| {
                    text(r.first()).as_deref() == Some("table")
                        && !text(r.get(1))
                            .unwrap_or_default()
                            .to_ascii_uppercase()
                            .contains("WITHOUT ROWID")
                }),
                ..TableInfo::default()
            };
            // Primary keys of the columns, in key order (pk is 1-based).
            let mut pk: Vec<(i64, String)> = columns
                .iter()
                .filter_map(|r| match r.get(4) {
                    Some(Value::Int(n)) if *n > 0 => Some((*n, text(r.first())?)),
                    _ => None,
                })
                .collect();
            pk.sort();
            if !pk.is_empty() && !info.indexes.iter().any(|i| i.primary) {
                info.indexes.insert(
                    0,
                    IndexInfo {
                        name: "(primary key)".into(),
                        columns: pk.into_iter().map(|(_, n)| n).collect(),
                        unique: true,
                        primary: true,
                        ..IndexInfo::default()
                    },
                );
            }
            // `REFERENCES t` without columns means t's primary key.
            for fk in &mut info.foreign_keys {
                if fk.ref_columns.len() < fk.columns.len() {
                    let pk = rows(
                        conn,
                        &format!(
                            "SELECT name FROM pragma_table_info({}, {db}) WHERE pk > 0 ORDER BY pk",
                            q(&fk.ref_table)?
                        ),
                    )
                    .await?;
                    fk.ref_columns = pk.iter().filter_map(|r| text(r.first())).collect();
                }
            }
            Ok(Some(info))
        }
        Dialect::Postgres => {
            let schema = path.find(ObjectKind::Schema).unwrap_or("public");
            let rel_lit = q(&format!(
                "{}.{}",
                dialect.quote_ident(schema),
                dialect.quote_ident(&rel.name)
            ))?;
            let rel = format!("to_regclass({rel_lit})");
            let columns = rows(
                conn,
                &format!(
                    "SELECT a.attname, format_type(a.atttypid, a.atttypmod), NOT a.attnotnull, \
                     pg_get_expr(d.adbin, d.adrelid), \
                     coalesce(a.attnum = ANY(i.indkey), false) \
                     FROM pg_attribute a \
                     LEFT JOIN pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum \
                     LEFT JOIN pg_index i ON i.indrelid = a.attrelid AND i.indisprimary \
                     WHERE a.attrelid = {rel} AND a.attnum > 0 AND NOT a.attisdropped \
                     ORDER BY a.attnum"
                ),
            )
            .await?;
            // Each key column, and the whole definition: the index's
            // `CREATE INDEX`, or for the index of a UNIQUE or EXCLUDE
            // constraint the constraint (an index that can't be created or
            // dropped as one). See `IndexInfo::spec`.
            let indexes = rows(
                conn,
                &format!(
                    "SELECT ic.relname, i.indisunique, i.indisprimary, \
                     pg_get_indexdef(i.indexrelid, k.n, true), \
                     CASE WHEN c.contype IN ('u', 'x') \
                     THEN 'CONSTRAINT ' || quote_ident(c.conname) || ' ' || \
                     pg_get_constraintdef(c.oid) \
                     ELSE pg_get_indexdef(i.indexrelid) END \
                     FROM pg_index i JOIN pg_class ic ON ic.oid = i.indexrelid \
                     LEFT JOIN pg_constraint c ON c.conindid = i.indexrelid \
                      AND c.conrelid = i.indrelid AND c.contype IN ('p', 'u', 'x') \
                     CROSS JOIN LATERAL generate_series(1, i.indnkeyatts::int) k(n) \
                     WHERE i.indrelid = {rel} ORDER BY i.indisprimary DESC, ic.relname, k.n"
                ),
            )
            .await?;
            let fks = rows(
                conn,
                &format!(
                    "SELECT c.conname, rn.nspname, rc.relname, a.attname, fa.attname \
                     FROM pg_constraint c \
                     JOIN pg_class rc ON rc.oid = c.confrelid \
                     JOIN pg_namespace rn ON rn.oid = rc.relnamespace \
                     CROSS JOIN LATERAL unnest(c.conkey, c.confkey) WITH ORDINALITY k(col, ref, o) \
                     JOIN pg_attribute a ON a.attrelid = c.conrelid AND a.attnum = k.col \
                     JOIN pg_attribute fa ON fa.attrelid = c.confrelid AND fa.attnum = k.ref \
                     WHERE c.conrelid = {rel} AND c.contype = 'f' ORDER BY c.conname, k.o"
                ),
            )
            .await?;
            Ok(Some(TableInfo {
                properties: Vec::new(),
                comments: Vec::new(),
                checks: Vec::new(),
                triggers: Vec::new(),
                columns: columns
                    .iter()
                    .map(|r| ColumnInfo {
                        name: text(r.first()).unwrap_or_default(),
                        type_name: text(r.get(1)).unwrap_or_default(),
                        nullable: truthy(r.get(2)),
                        default: text(r.get(3)),
                        primary_key: truthy(r.get(4)),
                    })
                    .collect(),
                indexes: group_indexes(&indexes),
                foreign_keys: group_foreign_keys(&fks, Some(schema)),
                rowid: false,
                ..TableInfo::default()
            }))
        }
        Dialect::MySql => {
            let db = path.find(ObjectKind::Database);
            let schema = db.map_or_else(|| Ok("DATABASE()".to_owned()), q)?;
            let columns = rows(
                conn,
                &format!(
                    "SELECT COLUMN_NAME, COLUMN_TYPE, IS_NULLABLE = 'YES', COLUMN_DEFAULT, \
                     COLUMN_KEY = 'PRI' FROM information_schema.COLUMNS \
                     WHERE TABLE_SCHEMA = {schema} AND TABLE_NAME = {table} \
                     ORDER BY ORDINAL_POSITION"
                ),
            )
            .await?;
            let indexes = rows(
                conn,
                &format!(
                    "SELECT INDEX_NAME, NON_UNIQUE = 0, INDEX_NAME = 'PRIMARY', COLUMN_NAME, \
                     NULL, SUB_PART, COLLATION, INDEX_TYPE \
                     FROM information_schema.STATISTICS \
                     WHERE TABLE_SCHEMA = {schema} AND TABLE_NAME = {table} \
                     ORDER BY INDEX_NAME = 'PRIMARY' DESC, INDEX_NAME, SEQ_IN_INDEX"
                ),
            )
            .await?;
            let fks = rows(
                conn,
                &format!(
                    "SELECT CONSTRAINT_NAME, REFERENCED_TABLE_SCHEMA, REFERENCED_TABLE_NAME, \
                     COLUMN_NAME, REFERENCED_COLUMN_NAME \
                     FROM information_schema.KEY_COLUMN_USAGE \
                     WHERE TABLE_SCHEMA = {schema} AND TABLE_NAME = {table} \
                     AND REFERENCED_TABLE_NAME IS NOT NULL \
                     ORDER BY CONSTRAINT_NAME, ORDINAL_POSITION"
                ),
            )
            .await?;
            Ok(Some(TableInfo {
                properties: Vec::new(),
                comments: Vec::new(),
                checks: Vec::new(),
                triggers: Vec::new(),
                columns: columns
                    .iter()
                    .map(|r| ColumnInfo {
                        name: text(r.first()).unwrap_or_default(),
                        type_name: text(r.get(1)).unwrap_or_default(),
                        nullable: truthy(r.get(2)),
                        default: text(r.get(3)),
                        primary_key: truthy(r.get(4)),
                    })
                    .collect(),
                indexes: mysql_index_specs(group_indexes(&indexes), &indexes),
                foreign_keys: group_foreign_keys(&fks, db),
                rowid: false,
                ..TableInfo::default()
            }))
        }
        // A collection: its fields from a sample, its indexes (the header
        // marks the fields that lead one), its settings.
        Dialect::MongoDb => collection_info(conn, path).await,
        Dialect::ClickHouse => clickhouse::info(conn, path).await,
        Dialect::DuckDb | Dialect::Ansi => information_schema(conn, dialect, path, &rel.name)
            .await
            .map(Some),
        Dialect::SqlServer => {
            let Some((sys, object)) = sql_server_object(path) else {
                return Ok(None);
            };
            let columns = rows(
                conn,
                &format!(
                    "SELECT c.name, {SQL_SERVER_TYPE}, c.is_nullable, dc.definition, \
                     CAST(CASE WHEN EXISTS (SELECT 1 FROM {sys}.index_columns ic \
                       JOIN {sys}.indexes i ON i.object_id = ic.object_id \
                        AND i.index_id = ic.index_id \
                       WHERE i.is_primary_key = 1 AND ic.object_id = c.object_id \
                         AND ic.column_id = c.column_id) THEN 1 ELSE 0 END AS bit) \
                     FROM {sys}.all_columns c \
                     JOIN {sys}.types t ON t.user_type_id = c.user_type_id \
                     LEFT JOIN {sys}.default_constraints dc ON dc.object_id = c.default_object_id \
                     WHERE c.object_id = {object} ORDER BY c.column_id"
                ),
            )
            .await?;
            let indexes = rows(
                conn,
                &format!(
                    "SELECT i.name, i.is_unique, i.is_primary_key, c.name \
                     FROM {sys}.indexes i \
                     JOIN {sys}.index_columns ic ON ic.object_id = i.object_id \
                      AND ic.index_id = i.index_id AND ic.key_ordinal > 0 \
                     JOIN {sys}.columns c ON c.object_id = ic.object_id \
                      AND c.column_id = ic.column_id \
                     WHERE i.object_id = {object} AND i.index_id > 0 AND i.is_hypothetical = 0 \
                     ORDER BY i.is_primary_key DESC, i.name, ic.key_ordinal"
                ),
            )
            .await?;
            let fks = rows(
                conn,
                &format!(
                    "SELECT fk.name, rs.name, rt.name, pc.name, rc.name \
                     FROM {sys}.foreign_keys fk \
                     JOIN {sys}.foreign_key_columns fkc ON fkc.constraint_object_id = fk.object_id \
                     JOIN {sys}.columns pc ON pc.object_id = fkc.parent_object_id \
                      AND pc.column_id = fkc.parent_column_id \
                     JOIN {sys}.columns rc ON rc.object_id = fkc.referenced_object_id \
                      AND rc.column_id = fkc.referenced_column_id \
                     JOIN {sys}.objects rt ON rt.object_id = fk.referenced_object_id \
                     JOIN {sys}.schemas rs ON rs.schema_id = rt.schema_id \
                     WHERE fk.parent_object_id = {object} \
                     ORDER BY fk.name, fkc.constraint_column_id"
                ),
            )
            .await?;
            Ok(Some(TableInfo {
                properties: Vec::new(),
                comments: Vec::new(),
                checks: Vec::new(),
                triggers: Vec::new(),
                columns: columns
                    .iter()
                    .map(|r| ColumnInfo {
                        name: text(r.first()).unwrap_or_default(),
                        type_name: text(r.get(1)).unwrap_or_default(),
                        nullable: truthy(r.get(2)),
                        default: text(r.get(3)),
                        primary_key: truthy(r.get(4)),
                    })
                    .collect(),
                indexes: group_indexes(&indexes),
                foreign_keys: group_foreign_keys(&fks, path.find(ObjectKind::Schema)),
                rowid: false,
                ..TableInfo::default()
            }))
        }
    }
}

/// A cell as one JSON value: an exact value's Extended JSON, a JSON cell
/// as it is, text quoted; `None` for an absent one.
fn json_of(v: &Value) -> Option<String> {
    Some(match v {
        Value::Absent => return None,
        Value::Exact(e) => e.json.to_string(),
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string(),
        Value::Int(i) => i.to_string(),
        Value::UInt(u) => u.to_string(),
        Value::Float(f) if f.is_finite() => {
            let s = f.to_string();
            if s.contains(['.', 'e', 'E']) {
                s
            } else {
                format!("{s}.0")
            }
        }
        Value::Json(j) => j.to_string(),
        other => crate::mongo::quote(&other.to_string()),
    })
}

/// A row of named cells as one JSON document, its absent cells left out:
/// a MongoDB reply (one row, a column per field) as the document it was,
/// in Extended JSON where plain JSON would lose a type.
pub fn row_document(names: &[String], row: &[Value]) -> String {
    let fields: Vec<String> = names
        .iter()
        .zip(row)
        .filter_map(|(n, v)| Some(format!("{}: {}", crate::mongo::quote(n), json_of(v)?)))
        .collect();
    format!("{{{}}}", fields.join(", "))
}

/// A count in a cell, as a number.
fn count(v: Option<&Value>) -> Option<u64> {
    match v?.plain() {
        Value::Int(i) => u64::try_from(*i).ok(),
        Value::UInt(u) => Some(*u),
        Value::Float(f) if *f >= 0.0 => Some(*f as u64),
        other => other.to_string().parse().ok(),
    }
}

/// Why a part of a collection's structure wasn't read, in a line: the
/// server's message without the command it quotes back (`not authorized
/// on shop to execute command { aggregate: … }`).
fn reason(e: &crate::Error) -> String {
    let text = e.to_string();
    let text = text.split(" to execute command").next().unwrap_or(&text);
    let text = text.split(" {").next().unwrap_or(text);
    text.trim().trim_end_matches([':', ',']).to_owned()
}

/// The line saying that `what` wasn't read because of `e`, naming the
/// privilege `action` when the server refused it for want of one.
fn unread(what: &str, action: &str, e: &crate::Error) -> String {
    let why = reason(e);
    if why.contains("not authorized") || why.contains("Unauthorized") {
        format!("{what}: {why} (the user lacks the {action} privilege)")
    } else {
        format!("{what}: {why}")
    }
}

/// The collection or view at `path` (MongoDB): its settings
/// (`listCollections`), its indexes with their sizes (`$collStats`) and
/// uses (`$indexStats`), and its fields from a sample of its documents
/// ([`crate::mongo::fields_statement`]). Only the indexes are needed (the
/// grid's header marks the fields that lead one): what else is refused,
/// for want of a privilege or because the server doesn't do it for this
/// kind of collection, is said in [`TableInfo::unread`].
async fn collection_info(conn: &dyn Connection, path: &ObjectPath) -> Result<Option<TableInfo>> {
    use crate::mongo;
    let Some(options) = mongo::options_statement(path) else {
        return Ok(None);
    };
    let mut info = TableInfo::default();
    let mut view = path.relation().is_some_and(|r| r.kind == ObjectKind::View);
    let column = |names: &[String], row: &[Value], name: &str| {
        names
            .iter()
            .position(|n| n == name)
            .and_then(|i| row.get(i))
            .cloned()
    };
    match columns_and_rows(conn, &options).await {
        Ok((names, rows)) => {
            if let Some(row) = rows.first() {
                view |= text(column(&names, row, "type").as_ref()).as_deref() == Some("view");
                info.collection_options = column(&names, row, "options")
                    .as_ref()
                    .and_then(json_of)
                    .filter(|o| o != "{}");
            }
        }
        Err(e) => info.unread.push(unread("Options", "listCollections", &e)),
    }
    if !view && let Some(sql) = mongo::indexes_statement(path) {
        let (names, specs) = columns_and_rows(conn, &sql).await?;
        info.indexes = specs
            .iter()
            .filter_map(|spec| {
                let name = text(column(&names, spec, "name").as_ref())?;
                let key = column(&names, spec, "key")?;
                Some(IndexInfo {
                    primary: name == "_id_",
                    columns: mongo::document_keys(&key.to_string()),
                    // `_id` is unique, though `listIndexes` doesn't say so.
                    unique: name == "_id_"
                        || matches!(column(&names, spec, "unique"), Some(Value::Bool(true))),
                    spec: Some(row_document(&names, spec)),
                    name,
                    ..IndexInfo::default()
                })
            })
            .collect();
        let by_name = |rows: &[Vec<Value>], name: &str| {
            rows.iter()
                .find(|r| r.first().map(Value::to_string).as_deref() == Some(name))
                .cloned()
        };
        if let Some(sql) = mongo::index_sizes_statement(path) {
            match rows(conn, &sql).await {
                Ok(sizes) => {
                    for index in &mut info.indexes {
                        index.size = by_name(&sizes, &index.name).and_then(|r| count(r.get(1)));
                    }
                }
                Err(e) => info
                    .unread
                    .push(unread("Index sizes ($collStats)", "collStats", &e)),
            }
        }
        if let Some(sql) = mongo::index_uses_statement(path) {
            match rows(conn, &sql).await {
                Ok(uses) => {
                    for index in &mut info.indexes {
                        index.uses = by_name(&uses, &index.name).map(|r| IndexUses {
                            ops: count(r.get(1)).unwrap_or(0),
                            since: text(r.get(2).map(Value::plain)),
                        });
                    }
                }
                Err(e) => info
                    .unread
                    .push(unread("Index uses ($indexStats)", "indexStats", &e)),
            }
        }
    }
    if let Some(sql) = mongo::fields_statement(path) {
        match columns_and_rows(conn, &sql).await {
            Ok((names, found)) => {
                let mut sample = crate::sample::Sample::from_rows(found.iter().map(|r| {
                    let cell = |name: &str| column(&names, r, name);
                    (
                        text(cell("path").as_ref()).unwrap_or_default(),
                        text(cell("type").as_ref()).unwrap_or_default(),
                        count(cell("n").as_ref()).unwrap_or(0),
                    )
                }));
                if let Some(sql) = mongo::estimate_statement(path) {
                    sample.estimate = rows(conn, &sql)
                        .await
                        .ok()
                        .and_then(|r| r.first().and_then(|r| count(r.first())));
                }
                info.sample = Some(Box::new(sample));
            }
            Err(e) => info.unread.push(unread("Fields", "find", &e)),
        }
    }
    Ok(Some(info))
}

/// Foreign keys of other tables that reference the table at `path` ("who
/// points here"), for opening a row's referencing rows. Empty where the
/// dialect has no query here. Rows: name, schema, table, column, referenced
/// column.
pub async fn referencing(
    conn: &dyn Connection,
    dialect: Dialect,
    path: &ObjectPath,
) -> Result<Vec<IncomingKey>> {
    let Some(rel) = path.relation() else {
        return Ok(Vec::new());
    };
    let q = |s: &str| quote_literal(dialect, s);
    let table = q(&rel.name)?;
    let sql = match dialect {
        // No keys between collections.
        Dialect::MongoDb => return Ok(Vec::new()),
        Dialect::SqlServer => {
            let Some((sys, object)) = sql_server_object(path) else {
                return Ok(Vec::new());
            };
            format!(
                "SELECT fk.name, ps.name, pt.name, pc.name, rc.name \
                 FROM {sys}.foreign_keys fk \
                 JOIN {sys}.foreign_key_columns fkc ON fkc.constraint_object_id = fk.object_id \
                 JOIN {sys}.columns pc ON pc.object_id = fkc.parent_object_id \
                  AND pc.column_id = fkc.parent_column_id \
                 JOIN {sys}.columns rc ON rc.object_id = fkc.referenced_object_id \
                  AND rc.column_id = fkc.referenced_column_id \
                 JOIN {sys}.objects pt ON pt.object_id = fk.parent_object_id \
                 JOIN {sys}.schemas ps ON ps.schema_id = pt.schema_id \
                 WHERE fk.referenced_object_id = {object} \
                 ORDER BY ps.name, pt.name, fk.name, fkc.constraint_column_id"
            )
        }
        Dialect::Sqlite => {
            let db = dialect.quote_ident(path.find(ObjectKind::Database).unwrap_or("main"));
            let db_lit = q(path.find(ObjectKind::Database).unwrap_or("main"))?;
            format!(
                "SELECT m.name || ':' || p.id, NULL, m.name, p.\"from\", p.\"to\" \
                 FROM {db}.sqlite_master m, pragma_foreign_key_list(m.name, {db_lit}) p \
                 WHERE m.type = 'table' AND p.\"table\" = {table} COLLATE NOCASE \
                 ORDER BY m.name, p.id, p.seq"
            )
        }
        Dialect::Postgres => {
            let schema = path.find(ObjectKind::Schema).unwrap_or("public");
            let rel_lit = q(&format!(
                "{}.{}",
                dialect.quote_ident(schema),
                dialect.quote_ident(&rel.name)
            ))?;
            format!(
                "SELECT c.conname, n.nspname, cl.relname, a.attname, fa.attname \
                 FROM pg_constraint c \
                 JOIN pg_class cl ON cl.oid = c.conrelid \
                 JOIN pg_namespace n ON n.oid = cl.relnamespace \
                 CROSS JOIN LATERAL unnest(c.conkey, c.confkey) WITH ORDINALITY k(col, ref, o) \
                 JOIN pg_attribute a ON a.attrelid = c.conrelid AND a.attnum = k.col \
                 JOIN pg_attribute fa ON fa.attrelid = c.confrelid AND fa.attnum = k.ref \
                 WHERE c.confrelid = to_regclass({rel_lit}) AND c.contype = 'f' \
                 ORDER BY n.nspname, cl.relname, c.conname, k.o"
            )
        }
        Dialect::MySql => {
            let schema = path
                .find(ObjectKind::Database)
                .map_or_else(|| Ok("DATABASE()".to_owned()), q)?;
            format!(
                "SELECT CONSTRAINT_NAME, TABLE_SCHEMA, TABLE_NAME, COLUMN_NAME, \
                 REFERENCED_COLUMN_NAME FROM information_schema.KEY_COLUMN_USAGE \
                 WHERE REFERENCED_TABLE_SCHEMA = {schema} AND REFERENCED_TABLE_NAME = {table} \
                 ORDER BY TABLE_SCHEMA, TABLE_NAME, CONSTRAINT_NAME, ORDINAL_POSITION"
            )
        }
        // No foreign keys.
        Dialect::ClickHouse => return Ok(Vec::new()),
        Dialect::DuckDb | Dialect::Ansi => {
            let mut filter = format!("r.table_name = {table}");
            if let Some(s) = path.find(ObjectKind::Schema) {
                filter.push_str(&format!(" AND r.table_schema = {}", q(s)?));
            }
            let catalog = match path.find(ObjectKind::Database) {
                Some(db) => format!(" AND r.table_catalog = {}", q(db)?),
                None => String::new(),
            };
            let sql = |by_catalog: bool| {
                let catalog = if by_catalog { catalog.as_str() } else { "" };
                format!(
                    "SELECT tc.constraint_name, k.table_schema, k.table_name, k.column_name, \
                     r.column_name {} WHERE {filter}{catalog} \
                     AND tc.constraint_type = 'FOREIGN KEY' \
                     ORDER BY k.table_schema, k.table_name, tc.constraint_name, k.ordinal_position",
                    foreign_key_joins(by_catalog)
                )
            };
            return Ok(group_incoming(&key_rows(conn, dialect, sql).await?));
        }
    };
    Ok(group_incoming(&rows(conn, &sql).await?))
}

/// Groups rows `(name, schema, table, column, ref column)` into incoming
/// keys, in order.
fn group_incoming(rows: &[Vec<Value>]) -> Vec<IncomingKey> {
    let mut out: Vec<(Option<String>, IncomingKey)> = Vec::new();
    for r in rows {
        let name = text(r.first());
        let Some(table) = text(r.get(2)) else {
            continue;
        };
        let schema = text(r.get(1));
        let column = text(r.get(3)).unwrap_or_default();
        let ref_column = text(r.get(4));
        match out.last_mut() {
            Some((n, last)) if *n == name && last.table == table && last.schema == schema => {
                last.columns.push(column);
                last.ref_columns.extend(ref_column);
            }
            _ => out.push((
                name,
                IncomingKey {
                    schema,
                    table,
                    columns: vec![column],
                    ref_columns: ref_column.into_iter().collect(),
                },
            )),
        }
    }
    out.into_iter().map(|(_, k)| k).collect()
}

/// `FROM … JOIN …` from a foreign key (`tc`) to its columns (`k`), its
/// referential constraint (`rc`) and the referenced key's columns (`r`),
/// in `information_schema`. Names are unique within a schema of one
/// catalog only: `by_catalog` matches the catalogs too, without which a
/// second database (DuckDB's `ATTACH`) with the same schema and table names
/// multiplies every column of a key.
fn foreign_key_joins(by_catalog: bool) -> String {
    let [k, rc, r] = if by_catalog {
        [
            " AND k.table_catalog = tc.table_catalog",
            " AND rc.constraint_catalog = tc.constraint_catalog",
            " AND r.constraint_catalog = rc.unique_constraint_catalog",
        ]
    } else {
        ["", "", ""]
    };
    format!(
        "FROM information_schema.table_constraints tc \
         JOIN information_schema.key_column_usage k \
           ON k.constraint_name = tc.constraint_name \
          AND k.table_schema = tc.table_schema AND k.table_name = tc.table_name{k} \
         JOIN information_schema.referential_constraints rc \
           ON rc.constraint_name = tc.constraint_name \
          AND rc.constraint_schema = tc.table_schema{rc} \
         JOIN information_schema.key_column_usage r \
           ON r.constraint_name = rc.unique_constraint_name \
          AND r.table_schema = rc.unique_constraint_schema{r} \
          AND r.ordinal_position = k.position_in_unique_constraint"
    )
}

/// Runs a key query of `information_schema` built by `sql`, matching
/// catalogs. DuckDB has them; another database (through ODBC, or a plugin
/// without a dialect) may lack those columns, and is asked again without
/// them; if it refuses that too, it has no keys to show (not an error).
async fn key_rows(
    conn: &dyn Connection,
    dialect: Dialect,
    sql: impl Fn(bool) -> String,
) -> Result<Vec<Vec<Value>>> {
    match rows(conn, &sql(true)).await {
        Ok(rows) => Ok(rows),
        Err(e) if dialect == Dialect::DuckDb => Err(e),
        Err(_) => Ok(rows(conn, &sql(false)).await.unwrap_or_default()),
    }
}

/// Standard `information_schema` queries (DuckDB, ODBC databases).
async fn information_schema(
    conn: &dyn Connection,
    dialect: Dialect,
    path: &ObjectPath,
    name: &str,
) -> Result<TableInfo> {
    let q = |s: &str| quote_literal(dialect, s);
    let mut filter = format!("c.table_name = {}", q(name)?);
    let schema = path.find(ObjectKind::Schema);
    if let Some(s) = schema {
        filter.push_str(&format!(" AND c.table_schema = {}", q(s)?));
    }
    if let Some(db) = path.find(ObjectKind::Database) {
        filter.push_str(&format!(" AND c.table_catalog = {}", q(db)?));
    }
    let columns = rows(
        conn,
        &format!(
            "SELECT c.column_name, c.data_type, c.is_nullable, c.column_default \
             FROM information_schema.columns c WHERE {filter} ORDER BY c.ordinal_position"
        ),
    )
    .await?;
    let key_filter = filter.replace("c.", "tc.");
    let pk = key_rows(conn, dialect, |by_catalog| {
        let catalog = if by_catalog {
            " AND k.table_catalog = tc.table_catalog"
        } else {
            ""
        };
        format!(
            "SELECT tc.constraint_name, true, true, k.column_name \
             FROM information_schema.table_constraints tc \
             JOIN information_schema.key_column_usage k \
               ON k.constraint_name = tc.constraint_name \
              AND k.table_schema = tc.table_schema AND k.table_name = tc.table_name{catalog} \
             WHERE {key_filter} AND tc.constraint_type = 'PRIMARY KEY' \
             ORDER BY k.ordinal_position"
        )
    })
    .await
    .unwrap_or_default();
    let fks = key_rows(conn, dialect, |by_catalog| {
        format!(
            "SELECT tc.constraint_name, r.table_schema, r.table_name, k.column_name, r.column_name \
             {} WHERE {key_filter} AND tc.constraint_type = 'FOREIGN KEY' \
             ORDER BY tc.constraint_name, k.ordinal_position",
            foreign_key_joins(by_catalog)
        )
    })
    .await
    .unwrap_or_default();
    let mut pk_index = group_indexes(&pk);
    if dialect == Dialect::DuckDb {
        // DuckDB lists an index's expressions as one string: `['"a"', b]`.
        let mut where_ = format!("table_name = {}", q(name)?);
        if let Some(s) = schema {
            where_.push_str(&format!(" AND schema_name = {}", q(s)?));
        }
        if let Some(db) = path.find(ObjectKind::Database) {
            where_.push_str(&format!(" AND database_name = {}", q(db)?));
        }
        let more = rows(
            conn,
            &format!(
                "SELECT index_name, is_unique, expressions FROM duckdb_indexes() \
                 WHERE {where_} ORDER BY index_name"
            ),
        )
        .await
        .unwrap_or_default();
        pk_index.extend(more.iter().filter_map(|r| {
            Some(IndexInfo {
                name: text(r.first())?,
                columns: vec![
                    text(r.get(2))
                        .unwrap_or_default()
                        .trim_matches(['[', ']'])
                        .to_owned(),
                ],
                unique: truthy(r.get(1)),
                primary: false,
                ..IndexInfo::default()
            })
        }));
    }
    let pk_cols: Vec<String> = pk_index
        .iter()
        .find(|i| i.primary)
        .map(|i| i.columns.clone())
        .unwrap_or_default();
    Ok(TableInfo {
        properties: Vec::new(),
        comments: Vec::new(),
        checks: Vec::new(),
        triggers: Vec::new(),
        columns: columns
            .iter()
            .map(|r| {
                let name = text(r.first()).unwrap_or_default();
                ColumnInfo {
                    primary_key: pk_cols.contains(&name),
                    name,
                    type_name: text(r.get(1)).unwrap_or_default(),
                    nullable: truthy(r.get(2)),
                    default: text(r.get(3)),
                }
            })
            .collect(),
        indexes: pk_index,
        foreign_keys: group_foreign_keys(&fks, schema),
        rowid: false,
        ..TableInfo::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_say_their_kind() {
        let col = |d: Option<&str>| ColumnInfo {
            name: "c".into(),
            type_name: "Date".into(),
            nullable: false,
            default: d.map(str::to_owned),
            primary_key: false,
        };
        assert_eq!(col(None).default_note(), None);
        assert_eq!(
            col(Some("now()")).default_note().as_deref(),
            Some("default now()")
        );
        assert_eq!(
            col(Some("MATERIALIZED toDate(ts)"))
                .default_note()
                .as_deref(),
            Some("materialized toDate(ts)")
        );
        assert_eq!(
            col(Some("EPHEMERAL")).default_note().as_deref(),
            Some("ephemeral")
        );
        // A plain default that happens to start with the word.
        assert_eq!(
            col(Some("ALIASED()")).default_note().as_deref(),
            Some("default ALIASED()")
        );
    }

    #[test]
    fn a_primary_key_that_is_not_unique_identifies_no_row() {
        let index = |unique| IndexInfo {
            name: "pk".into(),
            columns: vec!["k".into()],
            unique,
            primary: true,
            ..IndexInfo::default()
        };
        let mut info = TableInfo {
            indexes: vec![index(true)],
            ..TableInfo::default()
        };
        assert_eq!(info.row_key(), ["k"]);
        info.indexes = vec![index(false)];
        assert_eq!(info.primary_key(), ["k"], "still the primary key");
        assert!(info.row_key().is_empty());
        assert!(info.primary_key_not_unique());
    }

    #[test]
    fn literals_escape_quotes() {
        let q = |d, s| quote_literal(d, s).expect("a literal");
        assert_eq!(q(Dialect::Postgres, "it's"), "'it''s'");
        assert_eq!(q(Dialect::MySql, r"a\b'"), r"'a\\b'''");
        assert_eq!(q(Dialect::Sqlite, r"a\b"), r"'a\b'");
        assert_eq!(q(Dialect::SqlServer, r"a\b'"), r"N'a\b'''");
        assert_eq!(q(Dialect::Ansi, "it's"), "'it''s'");
    }

    /// The text that used to end the string early on a server that reads
    /// a backslash as an escape: `\' OR 1=1 -- `.
    #[test]
    fn a_backslash_before_a_quote_cant_end_the_string() {
        let hostile = r"\' OR 1=1 -- ";
        // ClickHouse and MySQL: the backslash is doubled, so the quote
        // after it is still inside the string.
        assert_eq!(
            quote_literal(Dialect::ClickHouse, hostile),
            Ok(r"'\\\' OR 1=1 -- '".to_owned())
        );
        assert_eq!(
            quote_literal(Dialect::MySql, hostile),
            Ok(r"'\\'' OR 1=1 -- '".to_owned())
        );
        // Postgres: an escape string, read the same way whatever
        // `standard_conforming_strings` says; a plain one without backslash.
        assert_eq!(
            quote_literal(Dialect::Postgres, hostile),
            Ok(r"E'\\'' OR 1=1 -- '".to_owned())
        );
        assert_eq!(
            quote_literal(Dialect::Postgres, r"a\"),
            Ok(r"E'a\\'".to_owned())
        );
        // A dialect that doesn't say how it reads a backslash: refused,
        // in a value as in a bare text; anything without one is fine.
        assert_eq!(quote_literal(Dialect::Ansi, hostile), Err(UnsafeLiteral));
        assert_eq!(quote_literal(Dialect::Ansi, r"C:\dir"), Err(UnsafeLiteral));
        assert_eq!(
            sql_literal(Dialect::Ansi, &Value::text(r"a\")),
            Err(UnsafeLiteral)
        );
        assert_eq!(
            sql_literal(Dialect::Ansi, &Value::Int(7)),
            Ok("7".to_owned())
        );
        // Each literal, read back by the splitter for its own dialect, is
        // one string that ends where the literal ends.
        for dialect in [Dialect::ClickHouse, Dialect::MySql, Dialect::Postgres] {
            let sql = format!(
                "select {}; select 2",
                quote_literal(dialect, hostile).expect("a literal")
            );
            assert_eq!(
                crate::split_statements(&sql, dialect).len(),
                2,
                "{dialect:?}: {sql}"
            );
        }
    }

    #[test]
    fn clickhouse_names_escape_with_a_backslash() {
        assert_eq!(Dialect::ClickHouse.quote_ident("plain"), "`plain`");
        assert_eq!(Dialect::ClickHouse.quote_ident(r"a`b\c"), r"`a\`b\\c`");
    }

    #[test]
    fn values_become_literals() {
        let l = |d, v: &Value| sql_literal(d, v).expect("a literal");
        assert_eq!(l(Dialect::Sqlite, &Value::Int(-3)), "-3");
        assert_eq!(l(Dialect::Sqlite, &Value::text("o'k")), "'o''k'");
        assert_eq!(l(Dialect::Sqlite, &Value::Null), "NULL");
        assert_eq!(
            l(Dialect::Postgres, &Value::Bytes(vec![1, 255].into())),
            r"'\x01ff'::bytea"
        );
        assert_eq!(l(Dialect::MySql, &Value::Bytes(vec![1].into())), "X'01'");
    }

    /// An `information_schema` without catalog columns (as some databases
    /// reached through ODBC have): keys are read without matching catalogs.
    struct NoCatalogs;

    #[async_trait::async_trait]
    impl Connection for NoCatalogs {
        async fn execute(&self, sql: &str, mut sink: RowSink) -> Result<crate::ExecSummary> {
            if sql.contains("_catalog") {
                return Err(crate::Error::query("no such column"));
            }
            let t = |s: &str| Value::text(s);
            let rows = if sql.contains("'FOREIGN KEY'") && sql.contains("WHERE r.") {
                vec![vec![t("f"), t("s"), t("lines"), t("sku"), t("sku")]]
            } else if sql.contains("'FOREIGN KEY'") {
                vec![
                    vec![t("f"), t("s"), t("products"), t("sku"), t("sku")],
                    vec![t("f"), t("s"), t("products"), t("region"), t("region")],
                ]
            } else if sql.contains("'PRIMARY KEY'") {
                vec![vec![t("pk"), Value::Bool(true), Value::Bool(true), t("id")]]
            } else {
                vec![vec![t("id"), t("int"), t("NO"), Value::Null]]
            };
            for row in rows {
                let _ = sink.push(row).await;
            }
            Ok(sink.finish(None).await)
        }

        async fn children(&self, _: &ObjectPath) -> Result<Vec<crate::CatalogEntry>> {
            Ok(Vec::new())
        }
    }

    #[tokio::test]
    async fn keys_are_read_without_catalog_columns() {
        let lines = ObjectPath::root()
            .child(ObjectKind::Schema, "s")
            .child(ObjectKind::Table, "lines");
        let info = table_info(&NoCatalogs, Dialect::Ansi, &lines)
            .await
            .expect("structure")
            .expect("a table");
        assert_eq!(info.primary_key(), ["id"]);
        assert_eq!(info.foreign_keys.len(), 1);
        assert_eq!(info.foreign_keys[0].columns, ["sku", "region"]);
        let incoming = referencing(&NoCatalogs, Dialect::Ansi, &lines)
            .await
            .expect("incoming");
        assert_eq!(incoming.len(), 1);
        assert_eq!(incoming[0].table, "lines");
        // DuckDB has the columns: an error there is an error.
        assert!(
            referencing(&NoCatalogs, Dialect::DuckDb, &lines)
                .await
                .is_err()
        );
    }

    /// A refusal is said in a line, without the command the server
    /// quotes back, naming the privilege.
    #[test]
    fn what_was_not_read_says_why_in_a_line() {
        let e = crate::Error::Query(
            "Command failed (Unauthorized): not authorized on shop to execute command \
             { aggregate: \"orders\", pipeline: [ { $indexStats: {} } ] }"
                .into(),
        );
        assert_eq!(
            unread("Index uses ($indexStats)", "indexStats", &e),
            "Index uses ($indexStats): Command failed (Unauthorized): not authorized on shop \
             (the user lacks the indexStats privilege)"
        );
        let other = crate::Error::Query("Namespace shop.v is a view {x: 1}".into());
        assert_eq!(
            unread("Index sizes", "collStats", &other),
            "Index sizes: Namespace shop.v is a view"
        );
        // Cells as JSON, absent ones left out.
        let names = [
            "a".to_owned(),
            "b".to_owned(),
            "c".to_owned(),
            "d".to_owned(),
        ];
        let row = [
            Value::Int(1),
            Value::Absent,
            Value::exact(Value::Int(2), r#"{"$numberLong": "2"}"#),
            Value::text("x\"y"),
        ];
        assert_eq!(
            row_document(&names, &row),
            r#"{"a": 1, "c": {"$numberLong": "2"}, "d": "x\"y"}"#
        );
        assert_eq!(json_of(&Value::Float(2.0)).as_deref(), Some("2.0"));
    }

    #[test]
    fn index_specs_as_the_structure_page_shows_them() {
        let i = |spec: &str| IndexInfo {
            name: "Odd \"one\"".into(),
            spec: Some(spec.into()),
            ..IndexInfo::default()
        };
        let def = i("CREATE INDEX o ON public.orders USING btree (placed_at DESC)");
        assert!(def.spec_is_definition() && def.constraint_spec().is_none());
        assert_eq!(def.spec_note(), Some("USING btree (placed_at DESC)"));
        let u = i("CREATE UNIQUE INDEX o ON s.t USING gin (tags) WHERE (x IS NULL)");
        assert_eq!(u.spec_note(), Some("USING gin (tags) WHERE (x IS NULL)"));
        let c = i("CONSTRAINT t_sku_key UNIQUE (sku)");
        assert!(c.spec_is_definition() && c.create_index_spec().is_none());
        assert_eq!(c.spec_note(), Some("UNIQUE (sku)"));
        let quoted = i(r#"CONSTRAINT "Odd ""one""" EXCLUDE USING gist (r WITH &&)"#);
        assert_eq!(quoted.spec_note(), Some("EXCLUDE USING gist (r WITH &&)"));
        // Other specs are shown as they are.
        let other = i("skip index minmax, granularity 4");
        assert!(!other.spec_is_definition());
        assert_eq!(other.spec_note(), Some("skip index minmax, granularity 4"));
        assert_eq!(IndexInfo::default().spec_note(), None);
    }

    #[test]
    fn mysql_indexes_say_prefixes_order_and_type() {
        let t = |s: &str| Value::text(s);
        let row = |name: &str, col: Option<&str>, len: Value, coll: &str, kind: &str| {
            vec![
                t(name),
                Value::Int(0),
                Value::Int(0),
                col.map_or(Value::Null, t),
                Value::Null,
                len,
                t(coll),
                t(kind),
            ]
        };
        let rows = [
            row("both", Some("name"), Value::Int(10), "A", "BTREE"),
            row("both", Some("at"), Value::Null, "D", "BTREE"),
            row("plain", Some("at"), Value::Null, "A", "BTREE"),
            row("words", Some("body"), Value::Null, "A", "FULLTEXT"),
            row("expr", None, Value::Null, "D", "BTREE"),
        ];
        let idx = mysql_index_specs(group_indexes(&rows), &rows);
        let specs: Vec<Option<&str>> = idx.iter().map(|i| i.spec.as_deref()).collect();
        assert_eq!(
            specs,
            [
                Some("BTREE (`name`(10), `at` DESC)"),
                None,
                Some("FULLTEXT (`body`)"),
                None
            ]
        );
    }

    #[test]
    fn groups_keys_in_order() {
        let t = |s: &str| Value::text(s);
        let idx = group_indexes(&[
            vec![t("pk"), Value::Bool(true), Value::Bool(true), t("a")],
            vec![t("pk"), Value::Bool(true), Value::Bool(true), t("b")],
            vec![
                t("ix"),
                Value::Int(0),
                Value::Int(0),
                Value::Null,
                t("CREATE INDEX ix ON s.t USING btree (lower(a))"),
            ],
        ]);
        assert_eq!(idx.len(), 2);
        assert_eq!(idx[0].spec, None);
        assert_eq!(
            idx[1].spec.as_deref(),
            Some("CREATE INDEX ix ON s.t USING btree (lower(a))")
        );
        assert_eq!(idx[0].columns, ["a", "b"]);
        assert!(idx[0].primary && !idx[1].unique);
        assert_eq!(idx[1].columns, ["(expression)"]);
        let fks = group_foreign_keys(
            &[
                vec![t("f"), t("public"), t("users"), t("user_id"), t("id")],
                vec![t("g"), t("other"), t("orgs"), t("org"), t("id")],
            ],
            Some("public"),
        );
        assert_eq!(fks[0].ref_schema, None, "same schema");
        assert_eq!(fks[1].ref_schema.as_deref(), Some("other"));
        let info = TableInfo {
            comments: Vec::new(),
            checks: Vec::new(),
            triggers: Vec::new(),
            foreign_keys: fks,
            indexes: idx,
            ..TableInfo::default()
        };
        assert_eq!(info.primary_key(), ["a", "b"]);
        assert_eq!(
            info.foreign_key_of("org").map(|f| f.ref_table.as_str()),
            Some("orgs")
        );
    }
}
