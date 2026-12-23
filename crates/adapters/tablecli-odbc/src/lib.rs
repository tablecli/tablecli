//! ODBC adapter for tablecli: any database with an ODBC driver (SQL Server,
//! Oracle, Db2, Snowflake, Databricks, PostgreSQL via psqlODBC, …).
//!
//! Built on [`odbc_api`]. Rows are read one at a time with typed getters per
//! column (integers, floats, decimals as exact text, dates, binary), so
//! values keep their kind instead of all becoming text. Needs an ODBC driver
//! manager at run time (unixODBC on Linux and macOS, built into Windows); it
//! is shipped as the `tablecli-odbc` plugin so tablecli itself never depends
//! on it.
//!
//! The password is never part of the stored connection string: it comes from
//! the keychain (a `secret` option) and is appended as `PWD={…}` only when
//! connecting. Connection strings that contain `PWD=` are refused.

use std::sync::{Arc, OnceLock};

use odbc_api::handles::DataType;
use odbc_api::{ConnectionOptions, Cursor, CursorRow, Environment, Nullable, ResultSetMetadata};
use tablecli_core::{
    Adapter, AdapterInfo, BlockingConnection, BlockingRowSink, Capabilities, CatalogEntry, Column,
    ConnectConfig, Connection, Dialect, Error, ExecSummary, ObjectKind, ObjectPath, OptionKind,
    OptionSpec, OptionValues, ParsedTarget, Result, Value, async_trait, spawn_blocking_connection,
};

const CONNECTION: &str = "connection_string";
const PASSWORD: &str = "password";

static INFO: AdapterInfo = AdapterInfo {
    id: "odbc",
    name: "ODBC",
    dialect: Dialect::Ansi,
    capabilities: Capabilities {
        cancel: false,
        ddl: false,
        transactions: false,
        dashboard: tablecli_core::DashboardSupport::None,
        diagram: false,
    },
    url_schemes: &["odbc"],
    file_extensions: &[],
};

static OPTIONS: &[OptionSpec] = &[
    OptionSpec::new(CONNECTION, "Connection string", OptionKind::Text)
        .required()
        .placeholder("DSN=warehouse  or  Driver={PostgreSQL Unicode};Server=…;Database=…;Uid=…")
        .help("ODBC connection string or DSN, without the password"),
    OptionSpec::new(PASSWORD, "Password", OptionKind::Secret)
        .help("Stored in the keychain and added as PWD when connecting"),
];

/// The ODBC adapter.
#[derive(Debug, Clone, Copy, Default)]
pub struct OdbcAdapter;

/// One ODBC environment per process (the driver manager's root handle).
fn environment() -> Result<&'static Environment> {
    static ENV: OnceLock<std::result::Result<Environment, String>> = OnceLock::new();
    ENV.get_or_init(|| Environment::new().map_err(|e| e.to_string()))
        .as_ref()
        .map_err(|e| Error::Connect(format!("ODBC driver manager unavailable: {e}")))
}

/// Refuses a password typed into the connection string: it would end up in
/// `connections.toml`. The password option goes to the keychain instead.
fn check_no_password(conn_str: &str) -> Result<()> {
    let has_pwd = conn_str.split(';').any(|part| {
        let key = part
            .split('=')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_uppercase();
        key == "PWD" || key == "PASSWORD"
    });
    if has_pwd {
        return Err(Error::config(
            "remove PWD= from the connection string and use the Password field \
             (it is stored in the keychain, not in connections.toml)",
        ));
    }
    Ok(())
}

/// The connection string with the password appended, braced so `;` and `}`
/// in it are safe (ODBC escapes `}` as `}}` inside braces).
fn with_password(conn_str: &str, password: Option<&str>) -> String {
    let base = conn_str.trim().trim_end_matches(';');
    match password.filter(|p| !p.is_empty()) {
        Some(p) => format!("{base};PWD={{{}}};", p.replace('}', "}}")),
        None => base.to_owned(),
    }
}

#[async_trait]
impl Adapter for OdbcAdapter {
    fn info(&self) -> &'static AdapterInfo {
        &INFO
    }

    fn options(&self) -> &'static [OptionSpec] {
        OPTIONS
    }

    /// `odbc:DSN=warehouse` or `odbc:Driver=…;Server=…`.
    fn parse_target(&self, target: &str) -> Option<ParsedTarget> {
        let rest = target.strip_prefix("odbc:")?;
        let rest = rest.strip_prefix("//").unwrap_or(rest);
        if rest.is_empty() {
            return None;
        }
        let mut values = OptionValues::new();
        values.insert(CONNECTION.into(), rest.to_owned());
        Some(ParsedTarget {
            values,
            ..ParsedTarget::default()
        })
    }

    /// The DSN, or the server and database, rather than the whole string.
    fn describe(&self, values: &OptionValues) -> String {
        let conn = values.get(CONNECTION).map_or("", String::as_str);
        let field = |name: &str| {
            conn.split(';').find_map(|part| {
                let (k, v) = part.split_once('=')?;
                k.trim()
                    .eq_ignore_ascii_case(name)
                    .then(|| v.trim().trim_matches(['{', '}']).to_owned())
            })
        };
        if let Some(dsn) = field("DSN") {
            return dsn;
        }
        match (field("Server").or_else(|| field("Host")), field("Database")) {
            (Some(s), Some(d)) => format!("{s}/{d}"),
            (Some(s), None) => s,
            _ => "ODBC".to_owned(),
        }
    }

    async fn connect(&self, config: ConnectConfig) -> Result<Arc<dyn Connection>> {
        let conn_str = config.require(CONNECTION)?.to_owned();
        check_no_password(&conn_str)?;
        let full = with_password(&conn_str, config.secret_str(PASSWORD));
        spawn_blocking_connection("odbc", move || OdbcConnection::open(&full)).await
    }
}

/// How a column's values are read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Int,
    Float,
    Decimal,
    Bool,
    Text,
    Bytes,
    Date,
    Time,
    Timestamp,
}

fn kind_of(t: DataType) -> Kind {
    match t {
        DataType::Integer | DataType::SmallInt | DataType::TinyInt | DataType::BigInt => Kind::Int,
        DataType::Float { .. } | DataType::Real | DataType::Double => Kind::Float,
        // Exact numerics as text: no rounding through f64.
        DataType::Numeric { .. } | DataType::Decimal { .. } => Kind::Decimal,
        DataType::Bit => Kind::Bool,
        DataType::Binary { .. } | DataType::Varbinary { .. } | DataType::LongVarbinary { .. } => {
            Kind::Bytes
        }
        DataType::Date => Kind::Date,
        DataType::Time { .. } => Kind::Time,
        DataType::Timestamp { .. } => Kind::Timestamp,
        _ => Kind::Text,
    }
}

fn type_name(t: DataType) -> String {
    match t {
        DataType::Integer => "integer".into(),
        DataType::SmallInt => "smallint".into(),
        DataType::TinyInt => "tinyint".into(),
        DataType::BigInt => "bigint".into(),
        DataType::Real => "real".into(),
        DataType::Float { .. } | DataType::Double => "double".into(),
        DataType::Numeric { precision, scale } | DataType::Decimal { precision, scale } => {
            format!("numeric({precision},{scale})")
        }
        DataType::Bit => "bit".into(),
        DataType::Date => "date".into(),
        DataType::Time { .. } => "time".into(),
        DataType::Timestamp { .. } => "timestamp".into(),
        DataType::Binary { .. } | DataType::Varbinary { .. } | DataType::LongVarbinary { .. } => {
            "binary".into()
        }
        DataType::Char { .. } | DataType::WChar { .. } => "char".into(),
        DataType::Varchar { .. }
        | DataType::WVarchar { .. }
        | DataType::LongVarchar { .. }
        | DataType::WLongVarchar { .. } => "varchar".into(),
        _ => String::new(),
    }
}

fn query_error(e: odbc_api::Error) -> Error {
    Error::Query(e.to_string())
}

/// Reads one cell. `buf` is reused across cells to avoid allocations.
fn read(row: &mut CursorRow<'_>, col: u16, kind: Kind, buf: &mut Vec<u8>) -> Result<Value> {
    let text = |buf: &Vec<u8>| String::from_utf8_lossy(buf).into_owned().into_boxed_str();
    Ok(match kind {
        Kind::Int => {
            let mut v = Nullable::<i64>::null();
            row.get_data(col, &mut v).map_err(query_error)?;
            v.into_opt().map_or(Value::Null, Value::Int)
        }
        Kind::Float => {
            let mut v = Nullable::<f64>::null();
            row.get_data(col, &mut v).map_err(query_error)?;
            v.into_opt().map_or(Value::Null, Value::Float)
        }
        Kind::Bytes => {
            if row.get_binary(col, buf).map_err(query_error)? {
                Value::Bytes(buf.clone().into_boxed_slice())
            } else {
                Value::Null
            }
        }
        _ => {
            if !row.get_text(col, buf).map_err(query_error)? {
                return Ok(Value::Null);
            }
            match kind {
                Kind::Bool => Value::Bool(matches!(
                    buf.as_slice(),
                    b"1" | b"t" | b"T" | b"true" | b"TRUE" | b"True"
                )),
                Kind::Decimal => Value::Decimal(text(buf)),
                Kind::Date => Value::Date(text(buf)),
                Kind::Time => Value::Time(text(buf)),
                Kind::Timestamp => Value::Timestamp(text(buf)),
                _ => Value::Text(text(buf)),
            }
        }
    })
}

/// An open ODBC connection, owned by its worker thread.
struct OdbcConnection {
    conn: odbc_api::Connection<'static>,
}

impl OdbcConnection {
    fn open(conn_str: &str) -> Result<Self> {
        let conn = environment()?
            .connect_with_connection_string(conn_str, ConnectionOptions::default())
            .map_err(|e| Error::Connect(e.to_string()))?;
        Ok(Self { conn })
    }

    /// Tables and views (`TABLE_TYPE` other than these, e.g. system tables,
    /// are skipped) as `(schema, name, is_view)`.
    fn relations(&self, schema: &str) -> Result<Vec<(String, String, bool)>> {
        let mut out = Vec::new();
        for row in self
            .conn
            .tables("", schema, "%", "TABLE,VIEW")
            .map_err(query_error)?
        {
            let row = row.map_err(query_error)?;
            let schema = row.schema.as_str().ok().flatten().unwrap_or("").to_owned();
            let name = row.table.as_str().ok().flatten().unwrap_or("").to_owned();
            let kind = row
                .table_type
                .as_str()
                .ok()
                .flatten()
                .unwrap_or("")
                .to_ascii_uppercase();
            if !name.is_empty() {
                out.push((schema, name, kind.contains("VIEW")));
            }
        }
        Ok(out)
    }
}

impl BlockingConnection for OdbcConnection {
    fn execute(&mut self, sql: &str, mut sink: BlockingRowSink) -> Result<ExecSummary> {
        let mut stmt = self.conn.preallocate().map_err(query_error)?;
        let Some(mut cursor) = stmt.execute(sql, ()).map_err(query_error)? else {
            let affected = stmt.row_count().map_err(query_error)?;
            return Ok(sink.finish(affected.map(|n| n as u64)));
        };
        let count = u16::try_from(cursor.num_result_cols().map_err(query_error)?).unwrap_or(0);
        let mut kinds = Vec::with_capacity(count.into());
        let mut columns = Vec::with_capacity(count.into());
        for i in 1..=count {
            let t = cursor.col_data_type(i).map_err(query_error)?;
            columns.push(Column::new(
                cursor.col_name(i).map_err(query_error)?,
                type_name(t),
            ));
            kinds.push(kind_of(t));
        }
        sink.set_columns(columns);
        let mut buf = Vec::new();
        while let Some(mut row) = cursor.next_row().map_err(query_error)? {
            let mut values = Vec::with_capacity(kinds.len());
            for (i, &kind) in kinds.iter().enumerate() {
                // `count` fits in u16, so does every index below it.
                values.push(read(&mut row, (i + 1) as u16, kind, &mut buf)?);
            }
            if sink.push(values).is_break() {
                break;
            }
        }
        Ok(sink.finish(None))
    }

    fn children(&mut self, parent: &ObjectPath) -> Result<Vec<CatalogEntry>> {
        let leaf = |schema: &str, name: &str, view: bool| {
            CatalogEntry {
                name: name.to_owned(),
                label: None,
                kind: if view {
                    ObjectKind::View
                } else {
                    ObjectKind::Table
                },
                detail: None,
                has_children: true,
                open: false,
            }
            .with_schema_hint(schema)
        };
        match parent.segments() {
            [] => {
                // Schemas if the source has them, else its tables directly.
                let all = self.relations("%")?;
                let mut schemas: Vec<String> = all.iter().map(|r| r.0.clone()).collect();
                schemas.sort();
                schemas.dedup();
                if schemas.iter().all(String::is_empty) {
                    return Ok(all.iter().map(|(s, n, v)| leaf(s, n, *v)).collect());
                }
                Ok(schemas
                    .into_iter()
                    .filter(|s| !s.is_empty())
                    .map(|s| CatalogEntry::branch(ObjectKind::Schema, s))
                    .collect())
            }
            [s] if s.kind == ObjectKind::Schema => Ok(self
                .relations(&s.name)?
                .iter()
                .map(|(sc, n, v)| leaf(sc, n, *v))
                .collect()),
            [.., t] if t.kind.is_relation() => {
                let schema = parent.find(ObjectKind::Schema).unwrap_or("");
                let mut out = Vec::new();
                for row in self
                    .conn
                    .columns("", schema, &t.name, "%")
                    .map_err(query_error)?
                {
                    let row = row.map_err(query_error)?;
                    let name = row
                        .column_name
                        .as_str()
                        .ok()
                        .flatten()
                        .unwrap_or("")
                        .to_owned();
                    let ty = row
                        .type_name
                        .as_str()
                        .ok()
                        .flatten()
                        .unwrap_or("")
                        .to_lowercase();
                    out.push(CatalogEntry {
                        name,
                        label: None,
                        kind: ObjectKind::Column,
                        detail: Some(ty),
                        has_children: false,
                        open: false,
                    });
                }
                Ok(out)
            }
            _ => Ok(Vec::new()),
        }
    }
}

/// Extension used above only to keep the closure readable.
trait SchemaHint {
    fn with_schema_hint(self, schema: &str) -> Self;
}

impl SchemaHint for CatalogEntry {
    /// Shows the schema as detail when tables are listed at the root.
    fn with_schema_hint(mut self, schema: &str) -> Self {
        if !schema.is_empty() {
            self.detail = Some(schema.to_owned());
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passwords_stay_out_of_connection_strings() {
        assert!(check_no_password("DSN=x;Uid=bob").is_ok());
        assert!(check_no_password("DSN=x;PWD=secret").is_err());
        assert!(check_no_password("Driver={X}; password = s").is_err());
        assert_eq!(
            with_password("DSN=x;", Some("p;w}d")),
            "DSN=x;PWD={p;w}}d};"
        );
        assert_eq!(with_password("DSN=x", None), "DSN=x");
    }

    #[test]
    fn targets_and_labels() {
        let p = OdbcAdapter
            .parse_target("odbc:DSN=warehouse")
            .expect("odbc target");
        assert_eq!(
            p.values.get(CONNECTION).map(String::as_str),
            Some("DSN=warehouse")
        );
        assert_eq!(OdbcAdapter.describe(&p.values), "warehouse");
        let mut v = OptionValues::new();
        v.insert(
            CONNECTION.into(),
            "Driver={PostgreSQL Unicode};Server=db;Database=app".into(),
        );
        assert_eq!(OdbcAdapter.describe(&v), "db/app");
        assert!(OdbcAdapter.parse_target("postgres://x").is_none());
    }

    #[test]
    fn column_kinds() {
        assert_eq!(kind_of(DataType::BigInt), Kind::Int);
        assert_eq!(
            kind_of(DataType::Decimal {
                precision: 10,
                scale: 2
            }),
            Kind::Decimal
        );
        assert_eq!(kind_of(DataType::Double), Kind::Float);
        assert_eq!(kind_of(DataType::Varbinary { length: None }), Kind::Bytes);
        assert_eq!(kind_of(DataType::Unknown), Kind::Text);
    }
}
