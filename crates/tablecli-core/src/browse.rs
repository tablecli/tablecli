//! Browsing a relation on the server: the statements that show its rows
//! filtered, sorted and a page at a time, that count them, and that
//! estimate their number, as the connection's dialect writes them
//! ([ADR 0025]).
//!
//! The application asks; each dialect answers through a [`Browser`]
//! ([`Dialect::browser`]): the SQL dialects with `SELECT … WHERE … ORDER
//! BY … LIMIT n`, MongoDB with shell statements
//! (`db.orders.find({status: "open"}).sort({total: -1}).limit(1001)`). A
//! statement is text, written to the editor so that what ran is visible
//! and can be edited; the adapter reads it as it reads a statement typed
//! there. Core needs no driver for it: what a filter compares with is
//! said by a [`Kind`] the application reads off the rows it shows.
//!
//! [ADR 0025]: https://github.com/tablecli/tablecli/blob/main/docs/decisions/0025-the-dialect-writes-browsing-statements.md

use crate::catalog::{ObjectKind, ObjectPath};
use crate::dialect::Dialect;
use crate::structure::quote_literal;
use crate::value::Value;

/// A comparison in a filter (`total > 100`, `name ~ ada`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    /// Contains the text, ignoring case.
    Contains,
}

/// The type a field's values have in the rows shown, which says how a
/// value typed in a filter is written (`5`, `NumberLong("5")`,
/// `ObjectId("…")`, `"5"`). `Unknown` when no row shown has a value
/// there.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Kind {
    #[default]
    Unknown,
    /// A 32-bit (or any) integer.
    Int,
    Double,
    /// A 64-bit integer that a plain number in a statement wouldn't keep
    /// exactly (MongoDB's long).
    Long,
    Decimal,
    Bool,
    /// A date and time.
    Date,
    /// MongoDB's ObjectId.
    ObjectId,
    Text,
    /// A nested document (not an array, whose elements a comparison
    /// reaches): a regular expression never matches it.
    Document,
}

impl Kind {
    /// The kind of `value`: a [`Value::Exact`] by its JSON
    /// (`{"$oid": …}` is an ObjectId, `{"$numberLong": …}` a long,
    /// `{"$numberDecimal": …}` a decimal, `{"$date": …}` a date), else
    /// by its variant; JSON holding an object is a document. Null,
    /// absent, other JSON and the rest are `Unknown`.
    pub fn of_value(value: &Value) -> Self {
        match value {
            Value::Exact(e) => match extended_json_key(&e.json) {
                Some("$oid") => Self::ObjectId,
                Some("$numberLong") => Self::Long,
                Some("$numberDecimal") => Self::Decimal,
                Some("$date") => Self::Date,
                Some("$numberDouble") => Self::Double,
                _ => Self::of_value(&e.shown),
            },
            Value::Int(_) | Value::UInt(_) => Self::Int,
            Value::Float(_) => Self::Double,
            Value::Decimal(_) => Self::Decimal,
            Value::Bool(_) => Self::Bool,
            Value::Text(_) => Self::Text,
            Value::Date(_) | Value::Timestamp(_) | Value::TimestampTz(_) => Self::Date,
            Value::Json(j) if j.trim_start().starts_with('{') => Self::Document,
            _ => Self::Unknown,
        }
    }

    /// The kind of a column whose type is named so, as MongoDB's `$type`
    /// names them (the MongoDB adapter's column types): `int`, `long`,
    /// `double`, `decimal`, `bool`, `date`, `objectId`, `string`,
    /// `object`.
    pub fn of_type_name(name: &str) -> Self {
        match name {
            "int" => Self::Int,
            "long" => Self::Long,
            "double" => Self::Double,
            "decimal" => Self::Decimal,
            "bool" => Self::Bool,
            "date" => Self::Date,
            "objectId" => Self::ObjectId,
            "string" => Self::Text,
            "object" => Self::Document,
            _ => Self::Unknown,
        }
    }
}

/// The first key of an Extended JSON document (`{"$oid": "…"}`), if it
/// is one.
fn extended_json_key(json: &str) -> Option<&str> {
    let rest = json.trim_start().strip_prefix('{')?.trim_start();
    let rest = rest.strip_prefix('"')?;
    let key = &rest[..rest.find('"')?];
    key.starts_with('$').then_some(key)
}

/// A field a filter names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field {
    /// A column's name, or a path into nested documents
    /// (`customer.name`) where the dialect has them
    /// ([`Browser::nested_fields`]).
    pub name: String,
    /// The column's type holds one number: a SQL dialect compares it with
    /// a number unquoted.
    pub numeric: bool,
    /// The type of its values in the rows shown.
    pub kind: Kind,
}

impl Field {
    /// A field named `name`, of no known type.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            numeric: false,
            kind: Kind::Unknown,
        }
    }
}

/// A filter, as the application read it from what was typed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Condition {
    /// Any of `fields` contains `needle` (lower case), ignoring case.
    AnyContains { fields: Vec<Field>, needle: String },
    /// `field op value` (`total > 100`).
    Compare { field: Field, op: Op, value: String },
    /// `field is [not] null`.
    Null { field: Field, negate: bool },
    /// The dialect's own filter, as typed (MongoDB's `{status: "open"}`):
    /// see [`Browser::native_filter`].
    Native(String),
}

/// What a browsed relation shows.
#[derive(Debug, Clone, Copy)]
pub struct View<'a> {
    /// The relation.
    pub path: &'a ObjectPath,
    /// The database a statement runs in when it doesn't name one, if
    /// known (MongoDB's `use` changes it): a statement on a relation in
    /// another database names it.
    pub database: Option<&'a str>,
    pub filter: Option<&'a Condition>,
    /// Field and descending.
    pub sort: Option<(&'a str, bool)>,
    /// Rows shown: the statement asks for one more, which says whether
    /// there are more.
    pub limit: u64,
}

impl<'a> View<'a> {
    /// All of the relation at `path`, `limit` rows.
    pub fn new(path: &'a ObjectPath, limit: u64) -> Self {
        Self {
            path,
            database: None,
            filter: None,
            sort: None,
            limit,
        }
    }
}

/// A count that reads no rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuickCount {
    pub statement: String,
    /// Exact (from a file's metadata), not an estimate.
    pub exact: bool,
}

/// How a dialect writes the statements that browse a relation. The
/// application asks [`Dialect::browser`] for one and never writes these
/// statements itself; a new dialect (Redis, say) answers the same
/// questions.
pub trait Browser: Send + Sync {
    /// The statement showing `view`: the relation opened (no filter, no
    /// sort), filtered, sorted, or with more rows. It asks for
    /// `view.limit + 1` rows. `None`: the path isn't a relation this
    /// dialect browses, or a value of the filter can't be written safely.
    fn select(&self, view: &View) -> Option<String>;

    /// The statement counting the rows `view`'s filter keeps (one row,
    /// one number).
    fn count(&self, view: &View) -> Option<String>;

    /// A statement that counts the relation's rows without reading them,
    /// if there is one (a catalog's estimate, a file's metadata).
    fn quick_count(&self, view: &View) -> Option<QuickCount>;

    /// Whether filter text is the dialect's own filter, run as typed
    /// ([`Condition::Native`]): MongoDB's text that starts with `{`.
    fn native_filter(&self, _text: &str) -> bool {
        false
    }

    /// Whether a filter may name a field inside a nested document with
    /// a dot (`customer.name = Ada`).
    fn nested_fields(&self) -> bool {
        false
    }

    /// Whether the header marks a column that leads an index (a filter or
    /// a sort on it is answered from the index), where there is no
    /// primary key to show beside it (MongoDB).
    fn marks_index_fields(&self) -> bool {
        false
    }

    /// Whether rows edited in the grid are written as statements of this
    /// dialect (and copied as such, `INSERT`). MongoDB's (milestone 35)
    /// aren't yet.
    fn edits_rows(&self) -> bool {
        true
    }

    /// What the results' title calls a filter the server applies
    /// (`WHERE / status = open`): the word of this dialect's statements.
    fn filter_label(&self) -> &'static str {
        "WHERE"
    }
}

impl Dialect {
    /// How this dialect writes the statements that browse a relation.
    pub fn browser(self) -> &'static dyn Browser {
        static ANSI: Sql = Sql(Dialect::Ansi);
        static POSTGRES: Sql = Sql(Dialect::Postgres);
        static MYSQL: Sql = Sql(Dialect::MySql);
        static SQLITE: Sql = Sql(Dialect::Sqlite);
        static DUCKDB: Sql = Sql(Dialect::DuckDb);
        static SQLSERVER: Sql = Sql(Dialect::SqlServer);
        static CLICKHOUSE: Sql = Sql(Dialect::ClickHouse);
        static MONGODB: crate::mongo::Browse = crate::mongo::Browse;
        match self {
            Self::Ansi => &ANSI,
            Self::Postgres => &POSTGRES,
            Self::MySql => &MYSQL,
            Self::Sqlite => &SQLITE,
            Self::DuckDb => &DUCKDB,
            Self::SqlServer => &SQLSERVER,
            Self::ClickHouse => &CLICKHOUSE,
            Self::MongoDb => &MONGODB,
        }
    }
}

// ----- SQL --------------------------------------------------------------------------

/// The SQL dialects' statements: `SELECT * FROM … WHERE … ORDER BY …
/// LIMIT n`.
struct Sql(Dialect);

impl Sql {
    /// `col` contains `needle` (lower case), ignoring case.
    fn contains(&self, col: &str, needle: &str) -> Option<String> {
        let pattern = quote_literal(self.0, &format!("%{needle}%")).ok()?;
        Some(match self.0 {
            Dialect::Postgres => format!("{col}::text ILIKE {pattern}"),
            Dialect::DuckDb => format!("CAST({col} AS VARCHAR) ILIKE {pattern}"),
            // Case-insensitive with the default collations.
            Dialect::MySql => format!("CAST({col} AS CHAR) LIKE {pattern}"),
            Dialect::Sqlite => format!("CAST({col} AS TEXT) LIKE {pattern}"),
            // Case-insensitive with the default (`_CI_`) collations.
            Dialect::SqlServer => format!("CAST({col} AS NVARCHAR(MAX)) LIKE {pattern}"),
            Dialect::ClickHouse => format!("toString({col}) ILIKE {pattern}"),
            Dialect::Ansi | Dialect::MongoDb => {
                format!("LOWER(CAST({col} AS VARCHAR)) LIKE {pattern}")
            }
        })
    }

    /// The `WHERE` condition for `filter` (`Some(None)`: none, as for a
    /// text filter on no columns); `None` when a text of the filter
    /// can't be written as a literal for the dialect.
    fn condition(&self, filter: &Condition) -> Option<Option<String>> {
        let d = self.0;
        Some(Some(match filter {
            Condition::AnyContains { fields, needle } => {
                let parts = fields
                    .iter()
                    .map(|f| self.contains(&d.quote_ident(&f.name), needle))
                    .collect::<Option<Vec<String>>>()?;
                if parts.is_empty() {
                    return Some(None);
                }
                format!("({})", parts.join(" OR "))
            }
            Condition::Null { field, negate } => format!(
                "{} IS {}NULL",
                d.quote_ident(&field.name),
                if *negate { "NOT " } else { "" }
            ),
            Condition::Compare { field, op, value } => {
                let name = d.quote_ident(&field.name);
                if *op == Op::Contains {
                    return self.contains(&name, &value.to_lowercase()).map(Some);
                }
                let literal = if field.numeric && value.parse::<f64>().is_ok() {
                    value.clone()
                } else {
                    quote_literal(d, value).ok()?
                };
                let op = match op {
                    Op::Eq => "=",
                    Op::Ne => "<>",
                    Op::Lt => "<",
                    Op::Le => "<=",
                    Op::Gt => ">",
                    Op::Ge => ">=",
                    Op::Contains => return None,
                };
                format!("{name} {op} {literal}")
            }
            // SQL has no filter of its own beside these.
            Condition::Native(_) => return None,
        }))
    }

    /// `FROM … [WHERE …]` for `view`.
    fn source_and_filter(&self, view: &View) -> Option<String> {
        let table = self.0.qualified_name(view.path)?;
        let mut sql = format!("FROM {table}");
        if let Some(filter) = view.filter {
            // A filter that can't be written safely gives no query at all:
            // showing every row as if they matched would be worse.
            if let Some(cond) = self.condition(filter)? {
                sql.push_str(&format!(" WHERE {cond}"));
            }
        }
        Some(sql)
    }

    /// The exact row count of a Parquet file (or glob of them) from its
    /// metadata.
    fn parquet_count(&self, path: &ObjectPath) -> Option<String> {
        let file = path.relation().filter(|r| r.kind == ObjectKind::File)?;
        if !file.name.to_ascii_lowercase().ends_with(".parquet") {
            return None;
        }
        Some(format!(
            "SELECT sum(num_rows) FROM parquet_file_metadata({})",
            self.0.qualified_name(path)?
        ))
    }

    /// The catalog's row estimate for a table, where there is a cheap one.
    fn estimate(&self, path: &ObjectPath) -> Option<String> {
        let d = self.0;
        let table = path.relation()?;
        match d {
            Dialect::Postgres => {
                let qualified = d.qualified_name(path)?;
                Some(format!(
                    "SELECT GREATEST(reltuples, 0)::bigint FROM pg_class WHERE oid = to_regclass({})",
                    quote_literal(d, &qualified).ok()?
                ))
            }
            Dialect::MySql => {
                let db = path.find(ObjectKind::Database).map_or_else(
                    || Some("DATABASE()".to_owned()),
                    |db| quote_literal(d, db).ok(),
                )?;
                Some(format!(
                    "SELECT TABLE_ROWS FROM information_schema.TABLES \
                     WHERE TABLE_SCHEMA = {db} AND TABLE_NAME = {}",
                    quote_literal(d, &table.name).ok()?
                ))
            }
            Dialect::SqlServer => {
                // Rows of the heap or clustered index, from the partition stats.
                let qualified = d.qualified_name(path)?;
                let sys = path.find(ObjectKind::Database).map_or_else(
                    || "sys".to_owned(),
                    |db| format!("{}.sys", d.quote_ident(db)),
                );
                Some(format!(
                    "SELECT CAST(SUM(rows) AS bigint) FROM {sys}.partitions \
                     WHERE object_id = OBJECT_ID({}) AND index_id IN (0, 1)",
                    quote_literal(d, &qualified).ok()?
                ))
            }
            _ => None,
        }
    }
}

impl Browser for Sql {
    fn select(&self, view: &View) -> Option<String> {
        let mut body = format!("* {}", self.source_and_filter(view)?);
        if let Some((col, desc)) = view.sort {
            body.push_str(&format!(
                " ORDER BY {}{}",
                self.0.quote_ident(col),
                if desc { " DESC" } else { "" }
            ));
        }
        // One row more than shown says whether there are more.
        Some(self.0.limited_select(&body, view.limit + 1))
    }

    fn count(&self, view: &View) -> Option<String> {
        Some(format!("SELECT COUNT(*) {}", self.source_and_filter(view)?))
    }

    fn quick_count(&self, view: &View) -> Option<QuickCount> {
        if let Some(statement) = self.parquet_count(view.path) {
            // Exact, from the files' metadata: no rows are read.
            return Some(QuickCount {
                statement,
                exact: true,
            });
        }
        self.estimate(view.path).map(|statement| QuickCount {
            statement,
            exact: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path() -> ObjectPath {
        ObjectPath::root()
            .child(ObjectKind::Schema, "public")
            .child(ObjectKind::Table, "users")
    }

    fn numeric(name: &str) -> Field {
        Field {
            numeric: true,
            ..Field::new(name)
        }
    }

    #[test]
    fn sql_selects_counts_and_estimates() {
        let p = path();
        let pg = Dialect::Postgres.browser();
        assert_eq!(
            pg.select(&View::new(&p, 1000)).as_deref(),
            Some("SELECT * FROM \"public\".\"users\" LIMIT 1001")
        );
        let filter = Condition::Compare {
            field: numeric("id"),
            op: Op::Gt,
            value: "5".into(),
        };
        let view = View {
            filter: Some(&filter),
            sort: Some(("order", true)),
            ..View::new(&p, 1000)
        };
        assert_eq!(
            pg.select(&view).as_deref(),
            Some(
                "SELECT * FROM \"public\".\"users\" WHERE \"id\" > 5 ORDER BY \"order\" DESC LIMIT 1001"
            )
        );
        assert_eq!(
            pg.count(&view).as_deref(),
            Some("SELECT COUNT(*) FROM \"public\".\"users\" WHERE \"id\" > 5")
        );
        assert!(pg.quick_count(&view).is_some_and(|q| !q.exact));
        // A text the dialect can't write safely: no statement at all.
        let unsafe_text = Condition::Compare {
            field: Field::new("name"),
            op: Op::Eq,
            value: "a\\b".into(),
        };
        let view = View {
            filter: Some(&unsafe_text),
            ..View::new(&p, 10)
        };
        assert_eq!(Dialect::Ansi.browser().select(&view), None);
        // A text filter on no columns filters nothing.
        let none = Condition::AnyContains {
            fields: Vec::new(),
            needle: "x".into(),
        };
        let view = View {
            filter: Some(&none),
            ..View::new(&p, 10)
        };
        assert_eq!(
            Dialect::Sqlite.browser().select(&view).as_deref(),
            Some("SELECT * FROM \"public\".\"users\" LIMIT 11")
        );
        // SQL has no filter of its own.
        assert!(!pg.native_filter("{a: 1}"));
        let native = Condition::Native("1 = 1".into());
        let view = View {
            filter: Some(&native),
            ..View::new(&p, 10)
        };
        assert_eq!(pg.select(&view), None);
    }

    #[test]
    fn parquet_files_are_counted_exactly() {
        let file = ObjectPath::root().child(ObjectKind::File, "s3://b/x.parquet");
        assert_eq!(
            Dialect::DuckDb.browser().quick_count(&View::new(&file, 10)),
            Some(QuickCount {
                statement: "SELECT sum(num_rows) FROM parquet_file_metadata('s3://b/x.parquet')"
                    .into(),
                exact: true
            })
        );
    }

    #[test]
    fn kinds_of_values() {
        use crate::value::Value;
        assert_eq!(Kind::of_value(&Value::Int(1)), Kind::Int);
        assert_eq!(Kind::of_value(&Value::text("x")), Kind::Text);
        assert_eq!(Kind::of_value(&Value::Null), Kind::Unknown);
        let oid = Value::exact(Value::Other("65a1".into()), r#"{"$oid": "65a1"}"#);
        assert_eq!(Kind::of_value(&oid), Kind::ObjectId);
        let long = Value::exact(Value::Int(5), r#"{"$numberLong": "5"}"#);
        assert_eq!(Kind::of_value(&long), Kind::Long);
        let date = Value::exact(
            Value::TimestampTz("2026-12-08 10:30:00+00".into()),
            r#"{"$date": "2026-12-08T10:30:00Z"}"#,
        );
        assert_eq!(Kind::of_value(&date), Kind::Date);
        let whole = Value::exact(Value::Float(2.0), "2.0");
        assert_eq!(Kind::of_value(&whole), Kind::Double);
        assert_eq!(Kind::of_type_name("objectId"), Kind::ObjectId);
        assert_eq!(Kind::of_type_name("object"), Kind::Document);
        assert_eq!(
            Kind::of_value(&Value::Json(r#"{"a": 1}"#.into())),
            Kind::Document
        );
        assert_eq!(Kind::of_value(&Value::Json("[1]".into())), Kind::Unknown);
    }
}
