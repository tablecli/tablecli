//! DuckDB adapter for tablecli.
//!
//! Like SQLite, DuckDB's driver is blocking, so the connection is a
//! [`BlockingConnection`] on its own thread. Results are read with DuckDB's
//! *streaming* execution, so `SELECT * FROM 'huge.parquet'` stops reading as
//! soon as the row limit is reached instead of materialising everything.

use std::path::Path;
use std::sync::Arc;

mod files;
mod s3;
pub use files::FilesAdapter;

use duckdb::core::LogicalTypeId;
use duckdb::types::{TimeUnit, Value as DuckValue};
use duckdb::{AccessMode, Config};
use tablecli_core::{
    Adapter, AdapterInfo, BlockingConnection, BlockingRowSink, Canceller, Capabilities,
    CatalogEntry, Column, ConnectConfig, Connection, Dialect, Error, ExecSummary, ObjectKind,
    ObjectPath, OptionKind, OptionSpec, OptionValues, ParsedTarget, Result, Value, async_trait,
    spawn_blocking_connection, temporal,
};

/// The DuckDB adapter.
#[derive(Debug, Clone, Copy, Default)]
pub struct DuckDbAdapter;

static INFO: AdapterInfo = AdapterInfo {
    id: "duckdb",
    name: "DuckDB",
    dialect: Dialect::DuckDb,
    capabilities: Capabilities {
        cancel: true,
        ddl: true,
        transactions: true,
    },
    url_schemes: &["duckdb"],
    file_extensions: &["duckdb", "ddb"],
};

const PATH: &str = "path";
const READ_ONLY: &str = tablecli_core::READ_ONLY_OPTION;

static OPTIONS: &[OptionSpec] = &[
    OptionSpec::new(PATH, "File", OptionKind::Path)
        .default(":memory:")
        .placeholder("./analytics.duckdb or :memory:")
        .help("Database file; :memory: for an in-memory database (query files with SQL)"),
    OptionSpec::new(READ_ONLY, "Read only", OptionKind::Bool)
        .default("false")
        .help("Open read-only (allows several processes to read the same file)"),
];

#[async_trait]
impl Adapter for DuckDbAdapter {
    fn info(&self) -> &'static AdapterInfo {
        &INFO
    }

    fn options(&self) -> &'static [OptionSpec] {
        OPTIONS
    }

    /// Accepts `duckdb::memory:`, `duckdb://path`, `duckdb:path` and files
    /// ending in `.duckdb` / `.ddb`.
    fn parse_target(&self, target: &str) -> Option<ParsedTarget> {
        let path = target
            .strip_prefix("duckdb:")
            .map(|rest| rest.strip_prefix("//").unwrap_or(rest))
            .or_else(|| {
                Path::new(target)
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| {
                        INFO.file_extensions
                            .iter()
                            .any(|x| x.eq_ignore_ascii_case(e))
                    })
                    .then_some(target)
            })?;
        let mut values = OptionValues::new();
        values.insert(
            PATH.to_owned(),
            if path.is_empty() { ":memory:" } else { path }.to_owned(),
        );
        Some(ParsedTarget {
            values,
            ..ParsedTarget::default()
        })
    }

    fn describe(&self, values: &OptionValues) -> String {
        let path = values.get(PATH).map_or(":memory:", String::as_str);
        Path::new(path)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(path)
            .to_owned()
    }

    async fn connect(&self, config: ConnectConfig) -> Result<Arc<dyn Connection>> {
        let path = config.require(PATH)?.to_owned();
        let read_only = config.flag(READ_ONLY);
        spawn_blocking_connection("duckdb", move || DuckConnection::open(&path, read_only)).await
    }
}

pub(crate) struct DuckConnection {
    conn: duckdb::Connection,
}

impl DuckConnection {
    pub(crate) fn open(path: &str, read_only: bool) -> Result<Self> {
        let mut config = Config::default();
        if read_only {
            config = config
                .access_mode(AccessMode::ReadOnly)
                .map_err(Error::connect)?;
        }
        let conn = if path == ":memory:" {
            duckdb::Connection::open_in_memory_with_flags(config)
        } else {
            duckdb::Connection::open_with_flags(path, config)
        }
        .map_err(Error::connect)?;
        Ok(Self { conn })
    }

    /// Runs statements without results (settings, extensions, secrets).
    pub(crate) fn batch(&self, sql: &str) -> Result<()> {
        self.conn.execute_batch(sql).map_err(query_error)
    }

    pub(crate) fn strings(&self, sql: &str, args: &[&str]) -> Result<Vec<Vec<String>>> {
        let mut stmt = self.conn.prepare(sql).map_err(query_error)?;
        let width = stmt.column_count();
        let mut rows = stmt
            .query(duckdb::params_from_iter(args.iter()))
            .map_err(query_error)?;
        let mut out = Vec::new();
        while let Some(row) = rows.next().map_err(query_error)? {
            let mut cells = Vec::with_capacity(width);
            for i in 0..width {
                let v: Option<String> = row.get(i).map_err(query_error)?;
                cells.push(v.unwrap_or_default());
            }
            out.push(cells);
        }
        Ok(out)
    }

    fn databases(&self) -> Result<Vec<CatalogEntry>> {
        let rows = self.strings(
            "SELECT database_name, coalesce(path, 'memory') FROM duckdb_databases() \
             WHERE NOT internal ORDER BY database_name = current_database() DESC, database_name",
            &[],
        )?;
        Ok(rows
            .into_iter()
            .map(|r| {
                let file = Path::new(&r[1])
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or(&r[1])
                    .to_owned();
                CatalogEntry::branch(ObjectKind::Database, r[0].clone()).with_detail(file)
            })
            .collect())
    }

    fn schemas(&self, db: &str) -> Result<Vec<CatalogEntry>> {
        let rows = self.strings(
            "SELECT schema_name, internal::VARCHAR FROM duckdb_schemas() \
             WHERE database_name = ? ORDER BY internal, schema_name",
            &[db],
        )?;
        Ok(rows
            .into_iter()
            .map(|r| {
                let e = CatalogEntry::branch(ObjectKind::Schema, r[0].clone());
                if r[1] == "true" {
                    e.with_detail("system")
                } else {
                    e
                }
            })
            .collect())
    }

    fn relations(&self, db: &str, schema: &str) -> Result<Vec<CatalogEntry>> {
        let rows = self.strings(
            "SELECT table_name, 'table' FROM duckdb_tables() \
               WHERE database_name = ? AND schema_name = ? \
             UNION ALL \
             SELECT view_name, 'view' FROM duckdb_views() \
               WHERE database_name = ? AND schema_name = ? AND NOT internal \
             ORDER BY 2, 1",
            &[db, schema, db, schema],
        )?;
        Ok(rows
            .into_iter()
            .map(|r| {
                let kind = if r[1] == "view" {
                    ObjectKind::View
                } else {
                    ObjectKind::Table
                };
                CatalogEntry::branch(kind, r[0].clone())
            })
            .collect())
    }

    fn columns(&self, db: &str, schema: &str, table: &str) -> Result<Vec<CatalogEntry>> {
        let rows = self.strings(
            "SELECT c.column_name, lower(c.data_type), (NOT c.is_nullable)::VARCHAR, \
                    (EXISTS (SELECT 1 FROM duckdb_constraints() k \
                       WHERE k.database_name = c.database_name AND k.schema_name = c.schema_name \
                         AND k.table_name = c.table_name AND k.constraint_type = 'PRIMARY KEY' \
                         AND list_contains(k.constraint_column_names, c.column_name)))::VARCHAR \
             FROM duckdb_columns() c \
             WHERE c.database_name = ? AND c.schema_name = ? AND c.table_name = ? \
             ORDER BY c.column_index",
            &[db, schema, table],
        )?;
        Ok(rows
            .into_iter()
            .map(|r| {
                let mut detail = r[1].clone();
                if r[3] == "true" {
                    detail.push_str(" pk");
                }
                if r[2] == "true" {
                    detail.push_str(" not null");
                }
                CatalogEntry::leaf(ObjectKind::Column, r[0].clone()).with_detail(detail)
            })
            .collect())
    }
}

impl BlockingConnection for DuckConnection {
    fn execute(&mut self, sql: &str, mut sink: BlockingRowSink) -> Result<ExecSummary> {
        let mut stmt = self.conn.prepare(sql).map_err(query_error)?;
        if stmt.column_count() == 0 {
            // DDL and other statements without a result.
            let changed = stmt.raw_execute().map_err(query_error)? as u64;
            return Ok(sink.finish((changed > 0).then_some(changed)));
        }

        // Start DuckDB's *streaming* execution, then read it through `Rows`,
        // which steps the executed result chunk by chunk. `stream_arrow` is
        // the public entry point that executes in streaming mode; we drop its
        // Arrow iterator immediately and use the row API for typed values.
        drop(stmt.stream_arrow([]).map_err(query_error)?);

        let names = stmt.column_names();
        let kinds: Vec<LogicalTypeId> = (0..names.len())
            .map(|i| stmt.column_logical_type(i).id())
            .collect();
        // INSERT/UPDATE/DELETE without RETURNING produce a single BIGINT
        // "Count" column holding the number of affected rows.
        let is_dml_count =
            names.len() == 1 && names[0] == "Count" && kinds[0] == LogicalTypeId::Bigint;

        let mut rows = stmt.raw_query();
        if is_dml_count {
            let affected = match rows.next().map_err(query_error)? {
                Some(row) => row.get::<_, Option<i64>>(0).map_err(query_error)?,
                None => None,
            };
            return Ok(sink.finish(
                affected
                    .and_then(|n| u64::try_from(n).ok())
                    .filter(|&n| n > 0),
            ));
        }

        sink.set_columns(
            names
                .iter()
                .zip(&kinds)
                .map(|(n, &k)| Column::new(n.clone(), type_label(k)))
                .collect(),
        );
        while let Some(row) = rows.next().map_err(query_error)? {
            let mut values = Vec::with_capacity(names.len());
            for (i, &kind) in kinds.iter().enumerate() {
                // An untyped NULL column (`select null`) has no Arrow
                // representation duckdb-rs can read: it panics instead of
                // erroring, so never ask it.
                if kind == LogicalTypeId::SqlNull {
                    values.push(Value::Null);
                    continue;
                }
                let v: DuckValue = row.get(i).map_err(query_error)?;
                values.push(convert(v, kind));
            }
            if sink.push(values).is_break() {
                break;
            }
        }
        Ok(sink.finish(None))
    }

    fn children(&mut self, parent: &ObjectPath) -> Result<Vec<CatalogEntry>> {
        use ObjectKind::{Database, Schema};
        match parent.segments() {
            [] => self.databases(),
            [d] if d.kind == Database => self.schemas(&d.name),
            [d, s] if d.kind == Database && s.kind == Schema => self.relations(&d.name, &s.name),
            [d, s, r] if d.kind == Database && s.kind == Schema && r.kind.is_relation() => {
                self.columns(&d.name, &s.name, &r.name)
            }
            _ => Ok(Vec::new()),
        }
    }

    fn ddl(&mut self, path: &ObjectPath) -> Result<Option<String>> {
        let (Some(db), Some(schema), Some(rel)) = (
            path.find(ObjectKind::Database),
            path.find(ObjectKind::Schema),
            path.relation(),
        ) else {
            return Ok(None);
        };
        let sql = if rel.kind == ObjectKind::View {
            "SELECT sql FROM duckdb_views() WHERE database_name = ? AND schema_name = ? AND view_name = ?"
        } else {
            "SELECT sql FROM duckdb_tables() WHERE database_name = ? AND schema_name = ? AND table_name = ?"
        };
        let rows = self.strings(sql, &[db, schema, &rel.name])?;
        Ok(rows
            .into_iter()
            .next()
            .and_then(|r| r.into_iter().next())
            .filter(|s| !s.is_empty()))
    }

    fn canceller(&self) -> Option<Canceller> {
        let handle = self.conn.interrupt_handle();
        Some(Canceller::from_fn(move || handle.interrupt()))
    }
}

/// SQL type name for a column header.
fn type_label(kind: LogicalTypeId) -> String {
    use LogicalTypeId as L;
    match kind {
        L::Boolean => "boolean",
        L::Tinyint => "tinyint",
        L::Smallint => "smallint",
        L::Integer => "integer",
        L::Bigint => "bigint",
        L::Hugeint => "hugeint",
        L::UTinyint => "utinyint",
        L::USmallint => "usmallint",
        L::UInteger => "uinteger",
        L::UBigint => "ubigint",
        L::UHugeint => "uhugeint",
        L::Float => "float",
        L::Double => "double",
        L::Decimal => "decimal",
        L::Varchar => "varchar",
        L::Blob => "blob",
        L::Date => "date",
        L::Time | L::TimeNs => "time",
        L::TimeTZ => "timetz",
        L::Timestamp | L::TimestampS | L::TimestampMs | L::TimestampNs => "timestamp",
        L::TimestampTZ => "timestamptz",
        L::Interval => "interval",
        L::Uuid => "uuid",
        L::Enum => "enum",
        L::List => "list",
        L::Array => "array",
        L::Struct => "struct",
        L::Map => "map",
        L::Union => "union",
        L::Bit => "bit",
        L::Geometry => "geometry",
        other => return format!("{other:?}").to_lowercase(),
    }
    .to_owned()
}

fn micros(unit: TimeUnit, v: i64) -> i64 {
    match unit {
        TimeUnit::Second => v.saturating_mul(1_000_000),
        TimeUnit::Millisecond => v.saturating_mul(1_000),
        TimeUnit::Microsecond => v,
        TimeUnit::Nanosecond => v / 1_000,
    }
}

fn convert(v: DuckValue, kind: LogicalTypeId) -> Value {
    let tz = kind == LogicalTypeId::TimestampTZ;
    match v {
        DuckValue::Null => Value::Null,
        DuckValue::Boolean(b) => Value::Bool(b),
        DuckValue::TinyInt(i) => Value::Int(i64::from(i)),
        DuckValue::SmallInt(i) => Value::Int(i64::from(i)),
        DuckValue::Int(i) => Value::Int(i64::from(i)),
        DuckValue::BigInt(i) => Value::Int(i),
        DuckValue::HugeInt(i) => {
            i64::try_from(i).map_or_else(|_| Value::Decimal(i.to_string().into()), Value::Int)
        }
        DuckValue::UTinyInt(i) => Value::Int(i64::from(i)),
        DuckValue::USmallInt(i) => Value::Int(i64::from(i)),
        DuckValue::UInt(i) => Value::Int(i64::from(i)),
        DuckValue::UBigInt(i) => Value::UInt(i),
        DuckValue::UHugeInt(i) => {
            u64::try_from(i).map_or_else(|_| Value::Decimal(i.to_string().into()), Value::UInt)
        }
        DuckValue::Float(f) => Value::Float(f64::from(f)),
        DuckValue::Double(f) => Value::Float(f),
        DuckValue::Decimal(d) => Value::Decimal(d.to_string().into()),
        DuckValue::Timestamp(unit, v) => {
            let s = temporal::format_timestamp(micros(unit, v), tz);
            if tz {
                Value::TimestampTz(s.into())
            } else {
                Value::Timestamp(s.into())
            }
        }
        DuckValue::Text(s) if kind == LogicalTypeId::Uuid => Value::Uuid(s.into_boxed_str()),
        DuckValue::Text(s) => Value::Text(s.into_boxed_str()),
        DuckValue::Blob(b) | DuckValue::Geometry(b) => Value::Bytes(b.into_boxed_slice()),
        DuckValue::Date32(d) => Value::Date(temporal::format_date(i64::from(d)).into()),
        DuckValue::Time64(unit, v) => Value::Time(temporal::format_time(micros(unit, v)).into()),
        DuckValue::Interval {
            months,
            days,
            nanos,
        } => Value::Interval(temporal::format_interval(months, days, nanos / 1_000).into()),
        DuckValue::List(items) | DuckValue::Array(items) => Value::List(
            items
                .into_iter()
                .map(|i| convert(i, LogicalTypeId::Any))
                .collect::<Vec<_>>()
                .into_boxed_slice(),
        ),
        DuckValue::Enum(s) => Value::Text(s.into_boxed_str()),
        DuckValue::Struct(fields) => {
            let parts: Vec<String> = fields
                .iter()
                .map(|(k, v)| format!("{k}: {}", convert(v.clone(), LogicalTypeId::Any)))
                .collect();
            Value::Other(format!("{{{}}}", parts.join(", ")).into())
        }
        DuckValue::Map(entries) => {
            let parts: Vec<String> = entries
                .iter()
                .map(|(k, v)| {
                    format!(
                        "{}={}",
                        convert(k.clone(), LogicalTypeId::Any),
                        convert(v.clone(), LogicalTypeId::Any)
                    )
                })
                .collect();
            Value::Other(format!("{{{}}}", parts.join(", ")).into())
        }
        DuckValue::Union(inner) => convert(*inner, LogicalTypeId::Any),
        // `Value` is non-exhaustive: show future variants instead of failing.
        other => Value::Other(format!("{other:?}").into()),
    }
}

fn query_error(e: duckdb::Error) -> Error {
    let msg = e.to_string();
    if msg.contains("Interrupted") || msg.contains("INTERRUPT") {
        Error::Cancelled
    } else {
        Error::Query(msg)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_targets() {
        let path = |t: &str| {
            DuckDbAdapter
                .parse_target(t)
                .and_then(|p| p.values.get(PATH).cloned())
        };
        assert_eq!(path("duckdb::memory:").as_deref(), Some(":memory:"));
        assert_eq!(path("duckdb:").as_deref(), Some(":memory:"));
        assert_eq!(
            path("duckdb:///tmp/a.duckdb").as_deref(),
            Some("/tmp/a.duckdb")
        );
        assert_eq!(path("data/x.DDB").as_deref(), Some("data/x.DDB"));
        assert_eq!(path("x.db"), None);
    }

    #[test]
    fn type_labels() {
        assert_eq!(type_label(LogicalTypeId::Bigint), "bigint");
        assert_eq!(type_label(LogicalTypeId::TimestampTZ), "timestamptz");
        assert_eq!(type_label(LogicalTypeId::TimestampMs), "timestamp");
    }
}
