//! The DuckDB dashboard (milestone 28.7), for a DuckDB file, an in-memory
//! database, and the Files adapter (DuckDB in memory, reading files): no
//! server, so it is about the current database and the engine: size,
//! memory, extensions, the settings changed from their defaults, and
//! `CHECKPOINT`.
//!
//! It runs on the tab's connection, which in the plugin is the only one:
//! a second process can't open a DuckDB file that is open for writing.
//!
//! DuckDB doesn't say a setting's default (`duckdb_settings()` has no such
//! column), so the defaults are read from a new in-memory DuckDB of the
//! same build, with the same extensions loaded, when the dashboard is
//! asked for, and the Settings page compares with them, written into its
//! query as literals ([`quote_literal`]). Settings whose default follows
//! the database file (`temp_directory`) are left out.

use tablecli_core::dashboard::{Dashboard, Figure, Maintenance, Page, Unit};
use tablecli_core::{Dialect, Result, quote_literal};

use crate::{DuckConnection, query_error};

/// Settings whose default depends on the database's file, so they always
/// differ from an in-memory database's.
const FOLLOWS_THE_FILE: &[&str] = &["temp_directory"];

/// What the pages depend on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Engine {
    /// The current database's name.
    pub(crate) database: String,
    /// Its file (empty in memory).
    pub(crate) file: String,
    /// The current database has no file.
    pub(crate) in_memory: bool,
    /// Each setting's default (`None`: NULL), by name.
    pub(crate) defaults: Vec<(String, Option<String>)>,
}

/// Learns what [`pages`] depends on.
pub(crate) fn engine(conn: &DuckConnection) -> Result<Engine> {
    let current = conn.strings(
        "SELECT database_name, coalesce(path, '') FROM duckdb_databases() \
         WHERE database_name = current_database()",
        &[],
    )?;
    let (database, file) = current
        .into_iter()
        .next()
        .and_then(|r| {
            let mut r = r.into_iter();
            Some((r.next()?, r.next()?))
        })
        .unwrap_or_default();
    let in_memory = file.is_empty();
    let loaded = conn.strings(
        "SELECT extension_name FROM duckdb_extensions() WHERE loaded",
        &[],
    )?;
    let fresh = duckdb::Connection::open_in_memory().map_err(query_error)?;
    for row in &loaded {
        if let Some(name) = row.first() {
            // An extension that can't be loaded there (not installed for
            // this build) only leaves its settings out.
            let _ = fresh.execute_batch(&format!("LOAD {}", Dialect::DuckDb.quote_ident(name)));
        }
    }
    let mut stmt = fresh
        .prepare("SELECT name, value FROM duckdb_settings() ORDER BY name")
        .map_err(query_error)?;
    let mut rows = stmt.query([]).map_err(query_error)?;
    let mut defaults = Vec::new();
    while let Some(row) = rows.next().map_err(query_error)? {
        let name: Option<String> = row.get(0).map_err(query_error)?;
        let value: Option<String> = row.get(1).map_err(query_error)?;
        if let Some(name) = name
            && !FOLLOWS_THE_FILE.contains(&name.as_str())
        {
            defaults.push((name, value));
        }
    }
    Ok(Engine {
        database,
        file,
        in_memory,
        defaults,
    })
}

/// The pages for `engine`.
pub(crate) fn pages(engine: &Engine) -> Result<Dashboard> {
    let mut pages = vec![overview(engine), extensions(), settings(engine)?];
    if !engine.in_memory {
        pages.push(maintenance(engine));
    }
    Ok(Dashboard { pages })
}

/// Memory in use and spilled to disk, from `duckdb_memory()`.
const MEMORY: &str = "(SELECT sum(memory_usage_bytes)::BIGINT FROM duckdb_memory()) AS memory,
       (SELECT sum(temporary_storage_bytes)::BIGINT FROM duckdb_memory()) AS temporary_storage,
       d.memory_limit AS memory_limit,
       current_setting('threads')::BIGINT AS threads,
       (SELECT count(*) FROM duckdb_extensions() WHERE loaded) AS extensions,
       version() AS version";

fn overview(engine: &Engine) -> Page {
    let engine_figures = || {
        vec![
            Figure::new("memory", "Memory in use", Unit::Bytes),
            Figure::new("temporary_storage", "Spilled to disk", Unit::Bytes),
            Figure::new("memory_limit", "Memory limit", Unit::Text),
            Figure::new("threads", "Threads", Unit::Count),
            Figure::new("extensions", "Extensions loaded", Unit::Count),
            Figure::new("version", "DuckDB", Unit::Text),
        ]
    };
    if engine.in_memory {
        return Page::figures(
            "Overview",
            "The engine",
            "An in-memory database has no file and no size: the memory DuckDB uses, \
             what it spilled to disk, its limits and its extensions.",
            &format!(
                "SELECT {MEMORY}
  FROM pragma_database_size() d
 WHERE d.database_name = current_database()"
            ),
            engine_figures(),
        );
    }
    let mut figures = vec![
        Figure::new("file", "File", Unit::Text),
        Figure::new("size", "Size", Unit::Bytes),
        Figure::new("used_blocks", "Blocks used", Unit::Count).of("total_blocks"),
        Figure::new("free_blocks", "Free blocks", Unit::Count),
        Figure::new("wal_size", "Write-ahead log", Unit::Text),
    ];
    figures.extend(engine_figures());
    Page::figures(
        "Overview",
        "The database file and the engine",
        "The current database's file: its size in blocks and its write-ahead log (which \
         Checkpoint writes into the file); the memory DuckDB uses, its limits and its \
         extensions.",
        &format!(
            "SELECT (SELECT path FROM duckdb_databases()
         WHERE database_name = current_database()) AS file,
       d.used_blocks * d.block_size AS size,
       d.used_blocks,
       d.total_blocks,
       d.free_blocks,
       d.wal_size,
       {MEMORY}
  FROM pragma_database_size() d
 WHERE d.database_name = current_database()"
        ),
        figures,
    )
}

fn extensions() -> Page {
    Page::rows(
        "Extensions",
        "Extensions",
        "The extensions loaded in this session first, then those installed and not \
         loaded.",
        "SELECT extension_name AS extension,
       loaded,
       installed,
       extension_version AS version,
       installed_from,
       description
  FROM duckdb_extensions()
 WHERE loaded OR installed
 ORDER BY loaded DESC, extension_name",
    )
}

fn settings(engine: &Engine) -> Result<Page> {
    let mut values = Vec::with_capacity(engine.defaults.len());
    for (name, value) in &engine.defaults {
        values.push(format!(
            "({}, {})",
            quote_literal(Dialect::DuckDb, name)?,
            match value {
                Some(v) => quote_literal(Dialect::DuckDb, v)?,
                None => "NULL".to_owned(),
            }
        ));
    }
    if values.is_empty() {
        values.push("(NULL, NULL)".into());
    }
    let sql = format!(
        "SELECT s.name,
       s.value,
       d.value AS default_value,
       s.scope,
       s.description
  FROM duckdb_settings() s
  JOIN (VALUES {}) d(name, value) ON d.name = s.name
 WHERE s.value IS DISTINCT FROM d.value
   AND NOT EXISTS (SELECT 1 FROM duckdb_settings() o WHERE list_contains(o.aliases, s.name))
 ORDER BY s.name",
        values.join(",\n               ")
    );
    Ok(Page::rows(
        "Settings",
        "Settings changed from their defaults",
        "Each setting whose value differs from a new DuckDB's (by SET, the connection's \
         options, or an extension), under its own name and not its aliases; \
         temp_directory, whose default follows the file, is left out. No rows: none \
         changed.",
        &sql,
    ))
}

/// Maintenance of the database file, said as DuckDB's documentation says
/// it (the pages are named in the changelog).
fn maintenance(engine: &Engine) -> Page {
    let db = Dialect::DuckDb.quote_ident(&engine.database);
    Page::actions(
        "Maintenance",
        "Maintenance of the file",
        &format!(
            "On the database {db} ({}): each action shows its statement and asks first, \
             then runs in a tab on this connection.",
            engine.file
        ),
        vec![
            Maintenance::new(
                "Checkpoint",
                "Writes the write-ahead log into the database file, and gives back part of the \
             space of deleted rows (where about a quarter of the rows of adjacent row groups \
             are deleted).",
                "Fails if another transaction is running on the database (FORCE CHECKPOINT \
             would wait for them instead).",
                &format!("CHECKPOINT {db}"),
            )
            // DuckDB refuses it in a transaction that has changed something
            // ("the current transaction has transaction local changes"), and
            // the error aborts that transaction.
            .outside_transaction(),
        ],
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use tablecli_core::dashboard::Content;

    fn engine(in_memory: bool) -> Engine {
        Engine {
            database: "odd db".into(),
            file: "/data/odd.duckdb".into(),
            in_memory,
            defaults: vec![
                ("threads".into(), Some("8".into())),
                ("odd'name".into(), Some("it's".into())),
                ("unset".into(), None),
            ],
        }
    }

    #[test]
    fn every_query_passes_the_read_only_guard_as_it_is() {
        for in_memory in [true, false] {
            for p in pages(&engine(in_memory)).expect("pages").pages {
                if let Some(sql) = p.sql() {
                    assert_eq!(
                        tablecli_core::read_only_violation(sql, Dialect::DuckDb),
                        None,
                        "{}: {sql}",
                        p.name
                    );
                }
            }
        }
    }

    #[test]
    fn an_in_memory_database_has_no_size_and_no_maintenance() {
        let names = |d: Dashboard| -> Vec<String> { d.pages.into_iter().map(|p| p.name).collect() };
        assert_eq!(
            names(pages(&engine(false)).expect("pages")),
            ["Overview", "Extensions", "Settings", "Maintenance"]
        );
        let memory = pages(&engine(true)).expect("pages");
        let Content::Figures(f) = &memory.pages[0].content else {
            panic!("figures");
        };
        assert!(!f.figures.iter().any(|f| f.column == "size"));
        assert_eq!(names(memory), ["Overview", "Extensions", "Settings"]);
    }

    #[test]
    fn defaults_go_in_as_literals() {
        let d = pages(&engine(true)).expect("pages");
        let sql = d.pages[2].sql().expect("a query");
        assert!(sql.contains("('odd''name', 'it''s')"), "{sql}");
        assert!(sql.contains("('unset', NULL)"), "{sql}");
    }
}
