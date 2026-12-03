//! SQLite adapter for tablecli.
//!
//! This crate is the **reference adapter**: it is deliberately small and
//! commented so it can be copied as a template. See `docs/adapters.md`.
//!
//! SQLite's driver is blocking, so the connection implements
//! [`BlockingConnection`] and runs on its own thread via
//! [`spawn_blocking_connection`].
//!
//! Its dashboard ([`dashboard`]) is about the file, on the tab's
//! connection.

mod dashboard;

use std::io::Read;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use rusqlite::types::ValueRef;
use rusqlite::{OpenFlags, params};
use tablecli_core::{
    Adapter, AdapterInfo, BlockingConnection, BlockingRowSink, Canceller, Capabilities,
    CatalogEntry, Column, ConnectConfig, Connection, Dialect, Error, ExecSummary, ObjectKind,
    ObjectPath, OptionKind, OptionSpec, OptionValues, ParsedTarget, Result, Value, async_trait,
    spawn_blocking_connection,
};

/// The SQLite adapter. Register `&SqliteAdapter` in the application registry.
#[derive(Debug, Clone, Copy, Default)]
pub struct SqliteAdapter;

static INFO: AdapterInfo = AdapterInfo {
    id: "sqlite",
    name: "SQLite",
    dialect: Dialect::Sqlite,
    capabilities: Capabilities {
        cancel: true,
        ddl: true,
        transactions: true,
        dashboard: tablecli_core::DashboardSupport::SameConnection,
        diagram: true,
    },
    url_schemes: &["sqlite", "sqlite3"],
    file_extensions: &["db", "sqlite", "sqlite3", "db3"],
};

const PATH: &str = "path";
const READ_ONLY: &str = tablecli_core::READ_ONLY_OPTION;
const CREATE: &str = "create";

static OPTIONS: &[OptionSpec] = &[
    OptionSpec::new(PATH, "File", OptionKind::Path)
        .required()
        .placeholder("./app.db or :memory:")
        .help("Path to the database file, or :memory: for a temporary database"),
    OptionSpec::new(READ_ONLY, "Read only", OptionKind::Bool)
        .default("false")
        .help("Open the file read-only"),
    OptionSpec::new(CREATE, "Create if missing", OptionKind::Bool)
        .default("false")
        .help("Create the file when it does not exist"),
];

/// The 16-byte header every SQLite 3 database file starts with.
const SQLITE_MAGIC: &[u8; 16] = b"SQLite format 3\0";

#[async_trait]
impl Adapter for SqliteAdapter {
    fn info(&self) -> &'static AdapterInfo {
        &INFO
    }

    fn options(&self) -> &'static [OptionSpec] {
        OPTIONS
    }

    /// Accepts `sqlite::memory:`, `sqlite://path`, `sqlite:path`, files with a
    /// known extension, and existing files with the SQLite header.
    fn parse_target(&self, target: &str) -> Option<ParsedTarget> {
        let path = INFO
            .url_schemes
            .iter()
            .find_map(|scheme| {
                let rest = target.strip_prefix(scheme)?.strip_prefix(':')?;
                Some(rest.strip_prefix("//").unwrap_or(rest))
            })
            .or_else(|| looks_like_sqlite_file(target).then_some(target))?;
        let mut values = OptionValues::new();
        values.insert(PATH.to_owned(), path.to_owned());
        Some(ParsedTarget {
            values,
            ..ParsedTarget::default()
        })
    }

    fn describe(&self, values: &OptionValues) -> String {
        let path = values.get(PATH).map_or("", String::as_str);
        Path::new(path)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(path)
            .to_owned()
    }

    async fn connect(&self, config: ConnectConfig) -> Result<Arc<dyn Connection>> {
        let path = config.require(PATH)?.to_owned();
        let read_only = config.flag(READ_ONLY);
        let create = config.flag(CREATE);
        spawn_blocking_connection("sqlite", move || {
            SqliteConnection::open(&path, read_only, create)
        })
        .await
    }
}

fn looks_like_sqlite_file(target: &str) -> bool {
    let path = Path::new(target);
    let known_ext = path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        INFO.file_extensions
            .iter()
            .any(|x| x.eq_ignore_ascii_case(e))
    });
    known_ext || has_sqlite_header(path)
}

fn has_sqlite_header(path: &Path) -> bool {
    let mut header = [0u8; 16];
    std::fs::File::open(path)
        .and_then(|mut f| f.read_exact(&mut header))
        .is_ok_and(|()| &header == SQLITE_MAGIC)
}

/// A connection owned by the worker thread.
struct SqliteConnection {
    conn: rusqlite::Connection,
}

impl SqliteConnection {
    fn open(path: &str, read_only: bool, create: bool) -> Result<Self> {
        let in_memory = path == ":memory:";
        if !in_memory && !create && !Path::new(path).exists() {
            return Err(Error::Connect(format!(
                "{path} does not exist (enable \"Create if missing\" to create it)"
            )));
        }
        // NO_MUTEX: the connection is only ever used from its worker thread.
        let mut flags = OpenFlags::SQLITE_OPEN_URI | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        if read_only {
            flags |= OpenFlags::SQLITE_OPEN_READ_ONLY;
        } else {
            flags |= OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE;
        }
        let conn = rusqlite::Connection::open_with_flags(path, flags).map_err(Error::connect)?;
        // Wait for locks held by other processes instead of failing instantly.
        conn.busy_timeout(Duration::from_secs(5))
            .map_err(Error::connect)?;
        Ok(Self { conn })
    }

    fn quote(name: &str) -> String {
        Dialect::Sqlite.quote_ident(name)
    }

    fn databases(&self) -> Result<Vec<CatalogEntry>> {
        let mut stmt = self
            .conn
            .prepare("SELECT name, file FROM pragma_database_list ORDER BY seq")
            .map_err(query_error)?;
        let rows = stmt
            .query_map([], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
            })
            .map_err(query_error)?;
        rows.map(|row| {
            let (name, file) = row.map_err(query_error)?;
            let file = file
                .filter(|f| !f.is_empty())
                .unwrap_or_else(|| "memory".into());
            Ok(CatalogEntry::branch(ObjectKind::Database, name).with_detail(file))
        })
        .collect()
    }

    fn relations(&self, db: &str) -> Result<Vec<CatalogEntry>> {
        // `<db>.sqlite_master` also works for `temp` (aliases sqlite_temp_master).
        let sql = format!(
            "SELECT name, type FROM {}.sqlite_master \
             WHERE type IN ('table', 'view') AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\' \
             ORDER BY type, name",
            Self::quote(db)
        );
        let mut stmt = self.conn.prepare(&sql).map_err(query_error)?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .map_err(query_error)?;
        rows.map(|row| {
            let (name, kind) = row.map_err(query_error)?;
            let kind = if kind == "view" {
                ObjectKind::View
            } else {
                ObjectKind::Table
            };
            Ok(CatalogEntry::branch(kind, name))
        })
        .collect()
    }

    fn columns(&self, db: &str, table: &str) -> Result<Vec<CatalogEntry>> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT name, type, \"notnull\", pk FROM pragma_table_xinfo(?1, ?2) \
                 WHERE hidden IN (0, 2, 3) ORDER BY cid",
            )
            .map_err(query_error)?;
        let rows = stmt
            .query_map(params![table, db], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, bool>(2)?,
                    r.get::<_, i64>(3)?,
                ))
            })
            .map_err(query_error)?;
        let mut out: Vec<CatalogEntry> = rows
            .map(|row| {
                let (name, ty, not_null, pk) = row.map_err(query_error)?;
                let mut detail = ty.to_lowercase();
                if pk > 0 {
                    detail.push_str(" pk");
                }
                if not_null {
                    detail.push_str(" not null");
                }
                Ok(CatalogEntry::leaf(ObjectKind::Column, name).with_detail(detail.trim()))
            })
            .collect::<Result<_>>()?;
        if self.index_names(db, table)?.next().is_some() {
            out.push(CatalogEntry::branch(ObjectKind::Folder, "Indexes"));
        }
        Ok(out)
    }

    fn index_names(&self, db: &str, table: &str) -> Result<std::vec::IntoIter<(String, bool)>> {
        let mut stmt = self
            .conn
            .prepare("SELECT name, \"unique\" FROM pragma_index_list(?1, ?2) ORDER BY name")
            .map_err(query_error)?;
        let rows = stmt
            .query_map(params![table, db], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(query_error)?;
        Ok(rows
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(query_error)?
            .into_iter())
    }

    fn indexes(&self, db: &str, table: &str) -> Result<Vec<CatalogEntry>> {
        Ok(self
            .index_names(db, table)?
            .map(|(name, unique)| {
                CatalogEntry::leaf(ObjectKind::Index, name).with_detail(if unique {
                    "unique"
                } else {
                    ""
                })
            })
            .collect())
    }
}

impl SqliteConnection {
    /// The rows the statement that just finished changed itself, given
    /// `total_changes()` from before it. `total_changes()` also counts what
    /// triggers and foreign-key actions changed; `changes()` doesn't, but it
    /// keeps the count of the last INSERT, UPDATE or DELETE through
    /// statements that change nothing. So: the statement's own count when it
    /// changed anything, and nothing otherwise.
    fn affected(&self, total_before: u64) -> Option<u64> {
        let total = self.conn.total_changes().saturating_sub(total_before);
        // A statement's own rows are among all it changed: the minimum only
        // matters if `changes()` were left from an earlier statement.
        (total > 0).then(|| self.conn.changes().min(total))
    }
}

impl BlockingConnection for SqliteConnection {
    fn execute(&mut self, sql: &str, mut sink: BlockingRowSink) -> Result<ExecSummary> {
        let changes_before = self.conn.total_changes();
        let mut stmt = self.conn.prepare(sql).map_err(query_error)?;

        if stmt.column_count() == 0 {
            // DDL / DML without RETURNING.
            stmt.raw_execute().map_err(query_error)?;
            drop(stmt);
            return Ok(sink.finish(self.affected(changes_before)));
        }

        let columns: Vec<Column> = stmt
            .columns()
            .map(|c| Column::new(c.name(), c.decl_type().unwrap_or_default()))
            .collect();
        let decl: Vec<DeclaredType> = columns
            .iter()
            .map(|c| DeclaredType::of(&c.type_name))
            .collect();
        sink.set_columns(columns);

        let mut rows = stmt.raw_query();
        while let Some(row) = rows.next().map_err(query_error)? {
            let values = (0..decl.len())
                .map(|i| row.get_ref(i).map(|v| to_value(v, decl[i])))
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(query_error)?;
            if sink.push(values).is_break() {
                break;
            }
        }
        drop(rows);
        drop(stmt);
        Ok(sink.finish(self.affected(changes_before)))
    }

    fn children(&mut self, parent: &ObjectPath) -> Result<Vec<CatalogEntry>> {
        use ObjectKind::{Database, Folder, Table, View};
        match parent.segments() {
            [] => self.databases(),
            [db] if db.kind == Database => self.relations(&db.name),
            [db, rel] if db.kind == Database && matches!(rel.kind, Table | View) => {
                self.columns(&db.name, &rel.name)
            }
            [db, rel, folder] if folder.kind == Folder && folder.name == "Indexes" => {
                self.indexes(&db.name, &rel.name)
            }
            _ => Ok(Vec::new()),
        }
    }

    fn ddl(&mut self, path: &ObjectPath) -> Result<Option<String>> {
        let Some(db) = path.find(ObjectKind::Database) else {
            return Ok(None);
        };
        let Some(object) = path.segments().iter().rev().find(|s| {
            matches!(
                s.kind,
                ObjectKind::Table | ObjectKind::View | ObjectKind::Index
            )
        }) else {
            return Ok(None);
        };
        let sql = format!(
            "SELECT sql FROM {}.sqlite_master WHERE name = ?1",
            Self::quote(db)
        );
        let ddl: Option<String> = self
            .conn
            .query_row(&sql, [&object.name], |r| r.get(0))
            .or_else(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => Ok(None),
                e => Err(e),
            })
            .map_err(query_error)?;
        Ok(ddl.map(|s| format!("{s};")))
    }

    /// SQLite knows without asking: outside a transaction a connection is
    /// in autocommit mode. That also covers a transaction SQLite ended by
    /// itself (a cancelled `INSERT`, `UPDATE` or `DELETE`, some errors such
    /// as `SQLITE_FULL`, roll the whole of it back).
    fn transaction_open(&self) -> Option<bool> {
        Some(!self.conn.is_autocommit())
    }

    fn canceller(&self) -> Option<Canceller> {
        let handle = self.conn.get_interrupt_handle();
        Some(Canceller::from_fn(move || handle.interrupt()))
    }

    /// Whether this SQLite has `dbstat` decides the Tables page: preparing
    /// a statement that names it reads nothing.
    fn dashboard(&mut self) -> Result<Option<tablecli_core::dashboard::Dashboard>> {
        let dbstat = self.conn.prepare("SELECT 1 FROM dbstat LIMIT 1").is_ok();
        let file: Option<String> = self
            .conn
            .query_row(
                "SELECT file FROM pragma_database_list WHERE name = 'main'",
                [],
                |r| r.get(0),
            )
            .map_err(query_error)?;
        Ok(Some(dashboard::pages(dbstat, &file.unwrap_or_default())))
    }
}

/// How a column's *declared* type refines SQLite's dynamic storage classes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DeclaredType {
    Plain,
    Bool,
    Date,
    Timestamp,
    Json,
}

impl DeclaredType {
    fn of(decl: &str) -> Self {
        let d = decl.to_ascii_uppercase();
        if d.contains("BOOL") {
            Self::Bool
        } else if d.contains("TIMESTAMP") || d.contains("DATETIME") {
            Self::Timestamp
        } else if d == "DATE" {
            Self::Date
        } else if d.contains("JSON") {
            Self::Json
        } else {
            Self::Plain
        }
    }
}

fn to_value(v: ValueRef<'_>, decl: DeclaredType) -> Value {
    match (v, decl) {
        (ValueRef::Null, _) => Value::Null,
        (ValueRef::Integer(i @ (0 | 1)), DeclaredType::Bool) => Value::Bool(i == 1),
        (ValueRef::Integer(i), _) => Value::Int(i),
        (ValueRef::Real(f), _) => Value::Float(f),
        (ValueRef::Text(t), decl) => {
            let s: Box<str> = String::from_utf8_lossy(t).into();
            match decl {
                DeclaredType::Date => Value::Date(s),
                DeclaredType::Timestamp => Value::Timestamp(s),
                DeclaredType::Json => Value::Json(s),
                DeclaredType::Plain | DeclaredType::Bool => Value::Text(s),
            }
        }
        (ValueRef::Blob(b), _) => Value::Bytes(b.into()),
    }
}

fn query_error(e: rusqlite::Error) -> Error {
    if e.sqlite_error_code() == Some(rusqlite::ErrorCode::OperationInterrupted) {
        Error::Cancelled
    } else {
        Error::query(e)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_targets() {
        let a = SqliteAdapter;
        let path = |t: &str| a.parse_target(t).and_then(|p| p.values.get(PATH).cloned());
        assert_eq!(path("sqlite::memory:").as_deref(), Some(":memory:"));
        assert_eq!(path("sqlite:///tmp/x.db").as_deref(), Some("/tmp/x.db"));
        assert_eq!(path("sqlite:rel.db").as_deref(), Some("rel.db"));
        assert_eq!(
            path("data/app.SQLITE3").as_deref(),
            Some("data/app.SQLITE3")
        );
        assert_eq!(path("postgres://x"), None);
        assert_eq!(path("notes.txt"), None);
    }

    #[test]
    fn describes_by_file_name() {
        let mut v = OptionValues::new();
        v.insert(PATH.into(), "/a/b/app.db".into());
        assert_eq!(SqliteAdapter.describe(&v), "app.db");
    }

    #[test]
    fn declared_types_refine_values() {
        assert_eq!(
            to_value(ValueRef::Integer(1), DeclaredType::of("BOOLEAN")),
            Value::Bool(true)
        );
        assert_eq!(
            to_value(ValueRef::Integer(5), DeclaredType::of("boolean")),
            Value::Int(5)
        );
        assert!(matches!(
            to_value(ValueRef::Text(b"2026-01-01"), DeclaredType::of("DATE")),
            Value::Date(_)
        ));
        assert!(matches!(
            to_value(ValueRef::Text(b"x"), DeclaredType::of("varchar(10)")),
            Value::Text(_)
        ));
    }
}
