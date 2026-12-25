//! DuckDB adapter for tablecli.
//!
//! Like SQLite, DuckDB's driver is blocking, so the connection is a
//! [`BlockingConnection`] on its own thread. Results are read with DuckDB's
//! *streaming* execution, so `SELECT * FROM 'huge.parquet'` stops reading as
//! soon as the row limit is reached instead of materialising everything.

use std::path::Path;
use std::sync::Arc;

mod cells;
mod dashboard;
mod files;
mod s3;
pub use files::FilesAdapter;

use duckdb::arrow::array::Array as _;
use duckdb::core::LogicalTypeId;
use duckdb::{AccessMode, Config};
use tablecli_core::{
    Adapter, AdapterInfo, BlockingConnection, BlockingRowSink, Canceller, Capabilities,
    CatalogEntry, Column, ConnectConfig, Connection, Dialect, Error, ExecSummary, ObjectKind,
    ObjectPath, OptionKind, OptionSpec, OptionValues, ParsedTarget, Result, Value, async_trait,
    spawn_blocking_connection,
};

use cells::Shape;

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
        dashboard: tablecli_core::DashboardSupport::SameConnection,
        diagram: true,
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
        // DuckDB refuses to open an in-memory database read-only, and it has
        // no file to protect: tablecli's own check covers it, as for Files.
        let read_only = config.flag(READ_ONLY) && path != ":memory:";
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

    /// Whether DuckDB parses `sql` as a query (`SELECT`, `FROM`, `VALUES`,
    /// `WITH ... SELECT`, `SHOW`, `DESCRIBE`, ...): it serializes only
    /// those. If it can't be asked, the statement is taken for a query, so
    /// its result is shown as rows rather than as a count.
    fn is_query(&self, sql: &str) -> bool {
        self.strings("SELECT json_serialize_sql(?)::JSON ->> 'error'", &[sql])
            .map_or(true, |rows| {
                rows.first()
                    .and_then(|r| r.first())
                    .is_none_or(|e| e != "true")
            })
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
                // DuckDB marks `main` internal (it cannot be dropped), but
                // it is where a user's tables are by default, so it is
                // not a system schema.
                if r[1] == "true" && r[0] != "main" {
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

        // INSERT, UPDATE, DELETE, MERGE and COPY without RETURNING give one
        // BIGINT column named "Count" holding the rows they changed; a query
        // can give the same shape. DuckDB's parser says which it is.
        let one_bigint =
            stmt.column_count() == 1 && stmt.column_logical_type(0).id() == LogicalTypeId::Bigint;
        let mut first = None;
        if one_bigint && !self.is_query(sql) {
            // Not a query: run it whole (it changes rows, it doesn't stream)
            // and DuckDB reports a count only for a count.
            let changed = stmt.raw_execute().map_err(query_error)? as u64;
            if changed > 0 {
                return Ok(sink.finish(Some(changed)));
            }
            // Nothing changed is a row holding 0, or none for a statement
            // that doesn't change rows (CREATE, SET). RETURNING ... AS "Count"
            // that returns just a 0, or nothing, looks the same and is taken
            // for it.
            first = stmt.step().map_err(query_error)?;
            let shape = Shape::of(&stmt.column_logical_type(0));
            let nothing = first.as_ref().is_none_or(|chunk| match chunk.len() {
                0 => true,
                1 => matches!(
                    cells::cell(chunk.column(0).as_ref(), 0, &shape),
                    Value::Int(0) | Value::Null
                ),
                _ => false,
            });
            if nothing && stmt.column_names() == ["Count"] {
                return Ok(sink.finish(None));
            }
        } else {
            // Start DuckDB's *streaming* execution, then read the executed
            // result chunk by chunk with `step`. `stream_arrow` is the public
            // entry point that executes in streaming mode; we drop its
            // iterator (which panics on a failed fetch) and step the
            // statement ourselves.
            drop(stmt.stream_arrow([]).map_err(query_error)?);
        }

        let names = stmt.column_names();
        let shapes: Vec<Shape> = (0..names.len())
            .map(|i| Shape::of(&stmt.column_logical_type(i)))
            .collect();
        sink.set_columns(
            names
                .iter()
                .zip(&shapes)
                .map(|(n, s)| Column::new(n.clone(), type_label(s.id)))
                .collect(),
        );
        // The values are read from Arrow here, not through the driver's
        // `Row::get`, which panics on types it can't convert (see `cells`).
        let mut chunk = match first {
            Some(chunk) => Some(chunk),
            None => stmt.step().map_err(query_error)?,
        };
        while let Some(c) = chunk {
            for row in 0..c.len() {
                let values = c
                    .columns()
                    .iter()
                    .zip(&shapes)
                    .map(|(column, shape)| cells::cell(column.as_ref(), row, shape))
                    .collect();
                if sink.push(values).is_break() {
                    return Ok(sink.finish(None));
                }
            }
            chunk = stmt.step().map_err(query_error)?;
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

    fn dashboard(&mut self) -> Result<Option<tablecli_core::dashboard::Dashboard>> {
        dashboard::pages(&dashboard::engine(self)?).map(Some)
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
