//! A folder of SQL files (or one `.sql` file) as a side of `:diff` and
//! `--diff`: the files are applied, in name order, to a new in-memory
//! database of the other side's kind, whose schema is then read and the
//! database thrown away. SQLite and DuckDB only so far: they need no other
//! program (a server in a throwaway container for Postgres and MySQL is
//! a later step of milestone 33.6).
//!
//! Nothing is written anywhere: the database lives in memory, SQLite's
//! `ATTACH` and `VACUUM` (which may create files) are refused, and DuckDB
//! is told to reach nothing outside itself (`enable_external_access`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use tablecli_core::{Connection, Dialect, OptionValues, RowSink};

/// Whether a side as typed (`raw`, its quotes taken off, a colon outside
/// quotes kept) names SQL files rather than a schema: it starts like a
/// path (`/`, `./`, `../`, `~/`, on Windows also `\`, `.\`, `..\` or a
/// drive, `C:\`), is `.`, `..` or `~`, or, with no colon between a
/// connection and a schema (`colon`), holds a `/` or `\` or ends in
/// `.sql`.
pub(crate) fn is_path(raw: &str, colon: bool) -> bool {
    let b = raw.as_bytes();
    let drive =
        b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'\\' | b'/');
    drive
        || matches!(raw, "." | ".." | "~")
        || ["/", "\\", "./", "../", ".\\", "..\\", "~/", "~\\"]
            .iter()
            .any(|p| raw.starts_with(p))
        || (!colon
            && (raw.contains(['/', '\\'])
                || raw
                    .get(raw.len().saturating_sub(4)..)
                    .is_some_and(|end| end.eq_ignore_ascii_case(".sql"))))
}

/// The adapter whose in-memory database SQL files are applied to, for a
/// side compared with one in `dialect`; why not where there is none.
pub(crate) fn scratch_adapter(
    dialect: Dialect,
) -> Result<&'static dyn tablecli_core::Adapter, String> {
    let id = match dialect {
        Dialect::Sqlite => "sqlite",
        Dialect::DuckDb => "duckdb",
        other => {
            return Err(format!(
                "SQL files as a side are supported for SQLite and DuckDB so far, not {}",
                super::dialect_name(other)
            ));
        }
    };
    crate::registry::by_id(id).ok_or_else(|| {
        format!(
            "SQL files as a side need the `{id}` adapter here, which isn't available \
             (`tablecli --adapters` shows what was found)"
        )
    })
}

/// `~/…` from the home directory, as typed otherwise (relative to where
/// tablecli runs).
pub(crate) fn resolve(typed: &str) -> PathBuf {
    if typed == "~" {
        return std::env::var_os("HOME").map_or_else(|| PathBuf::from(typed), PathBuf::from);
    }
    crate::files::expand_home(&typed.replace("~\\", "~/"))
}

/// The files of `path`: a `.sql` file itself, or a folder's `.sql` files
/// (not those of its subfolders), sorted by name.
fn sql_files(path: &Path) -> Result<Vec<PathBuf>, String> {
    let shown = path.display();
    let meta = std::fs::metadata(path).map_err(|e| format!("{shown}: {e}"))?;
    if meta.is_file() {
        return Ok(vec![path.to_owned()]);
    }
    let entries = std::fs::read_dir(path).map_err(|e| format!("{shown}: {e}"))?;
    let mut files = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| format!("{shown}: {e}"))?;
        let file = entry.path();
        let sql = file
            .extension()
            .is_some_and(|x| x.eq_ignore_ascii_case("sql"));
        if sql && entry.file_type().is_ok_and(|t| !t.is_dir()) {
            files.push(file);
        }
    }
    if files.is_empty() {
        return Err(format!("{shown}: no .sql files in this folder"));
    }
    files.sort_by(|a, b| a.file_name().cmp(&b.file_name()));
    Ok(files)
}

/// The files' text, each as UTF-8 (a byte-order mark dropped).
fn read_files(files: Vec<PathBuf>) -> Result<Vec<(PathBuf, String)>, String> {
    files
        .into_iter()
        .map(|f| {
            let bytes = std::fs::read(&f).map_err(|e| format!("{}: {e}", f.display()))?;
            let text =
                String::from_utf8(bytes).map_err(|_| format!("{}: not UTF-8 text", f.display()))?;
            let text = text
                .strip_prefix('\u{feff}')
                .map(str::to_owned)
                .unwrap_or(text);
            Ok((f, text))
        })
        .collect()
}

/// The first word of `sql`, comments before it skipped, in upper case.
fn first_word(sql: &str) -> String {
    let mut rest = sql.trim_start();
    loop {
        if let Some(r) = rest.strip_prefix("--") {
            rest = r.split_once('\n').map_or("", |(_, r)| r).trim_start();
        } else if let Some(r) = rest.strip_prefix("/*") {
            rest = r.split_once("*/").map_or("", |(_, r)| r).trim_start();
        } else {
            break;
        }
    }
    rest.chars()
        .take_while(|c| c.is_ascii_alphabetic())
        .collect::<String>()
        .to_ascii_uppercase()
}

/// Why `statement` isn't applied to the in-memory database: it could
/// write a file.
fn refused(statement: &str, dialect: Dialect) -> Option<&'static str> {
    let word = first_word(statement);
    match (dialect, word.as_str()) {
        (Dialect::Sqlite, "ATTACH") => Some("ATTACH may create a file"),
        (Dialect::Sqlite, "VACUUM") => Some("VACUUM INTO writes a file"),
        _ => None,
    }
}

/// What makes the in-memory database reach nothing outside itself, run
/// before the files.
fn guard(dialect: Dialect) -> &'static [&'static str] {
    match dialect {
        Dialect::DuckDb => &[
            "SET enable_external_access = false",
            "SET lock_configuration = true",
        ],
        _ => &[],
    }
}

/// Runs one statement, its rows thrown away.
async fn execute(conn: &dyn Connection, sql: &str) -> Result<(), String> {
    let (sink, mut rx) = RowSink::channel(None);
    let drain = async { while rx.recv().await.is_some() {} };
    let (result, ()) = tokio::join!(conn.execute(sql, sink), drain);
    result.map(|_| ()).map_err(|e| e.to_string())
}

/// A new in-memory database of `adapter`'s, with the SQL files at `path`
/// applied in name order. A statement that fails is named by its file,
/// its place in the file and its line. Close it after.
pub(crate) async fn apply(
    adapter: &'static dyn tablecli_core::Adapter,
    path: &Path,
) -> Result<Arc<dyn Connection>, String> {
    let dialect = adapter.info().dialect;
    let path = path.to_owned();
    let files = tokio::task::spawn_blocking(move || sql_files(&path).and_then(read_files))
        .await
        .map_err(|e| e.to_string())??;
    let mut statements = Vec::new();
    for (file, text) in &files {
        for (i, s) in tablecli_core::split_statements(text, dialect)
            .iter()
            .enumerate()
        {
            let sql = s.text(text);
            let line = text[..s.range.start].matches('\n').count() + 1;
            let at = format!("{}: statement {} (line {line})", file.display(), i + 1);
            if let Some(why) = refused(sql, dialect) {
                return Err(format!("{at}: not applied: {why}"));
            }
            statements.push((at, sql.to_owned()));
        }
    }
    let mut values = OptionValues::new();
    values.insert("path".into(), ":memory:".into());
    let config = tablecli_core::ConnectConfig::new(adapter.options(), values, BTreeMap::new())
        .map_err(|e| e.to_string())?;
    let conn = adapter.connect(config).await.map_err(|e| e.to_string())?;
    let mut result = Ok(());
    for sql in guard(dialect) {
        result = execute(conn.as_ref(), sql).await;
        if result.is_err() {
            break;
        }
    }
    if result.is_ok() {
        for (at, sql) in &statements {
            if let Err(e) = execute(conn.as_ref(), sql).await {
                result = Err(format!("{at}: {e}"));
                break;
            }
        }
    }
    match result {
        Ok(()) => Ok(conn),
        Err(e) => {
            let _ = conn.close().await;
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tablecli_core::schema_diff::{only_schema, read_snapshot};

    fn dir(name: &str) -> PathBuf {
        let d =
            std::env::temp_dir().join(format!("tablecli-diff-files-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).expect("dir");
        d
    }

    /// The tables of `conn`'s only schema, each with its columns' names.
    async fn tables(conn: &dyn Connection, dialect: Dialect) -> Vec<(String, Vec<String>)> {
        let at = only_schema(conn).await.expect("a schema");
        let read = read_snapshot(conn, dialect, &at, &Default::default(), |_, _| {})
            .await
            .expect("read");
        read.snapshot
            .tables
            .into_iter()
            .map(|(n, t)| (n, t.columns.into_iter().map(|c| c.name).collect()))
            .collect()
    }

    #[test]
    fn paths_are_told_from_schemas() {
        for path in [
            "./schema/",
            "../x",
            "/abs",
            "~/s",
            "~",
            ".",
            "schema/",
            "a\\b",
            "init.sql",
            "INIT.SQL",
            "C:\\schema",
            "./a:b",
        ] {
            assert!(is_path(path, path.contains(':')), "{path}");
        }
        for schema in ["public", "main", "sql", "my.schema", "staging:public"] {
            assert!(!is_path(schema, schema.contains(':')), "{schema}");
        }
        // With a colon, a `/` inside is a name: a connection's or a schema's.
        assert!(!is_path("team/dev:public", true));
        assert!(!is_path("staging:x.sql", true));
    }

    #[test]
    fn servers_are_refused_with_a_line_saying_so() {
        for d in [Dialect::Postgres, Dialect::MySql, Dialect::ClickHouse] {
            let e = scratch_adapter(d).map(|_| ()).expect_err("refused");
            assert!(
                e.starts_with("SQL files as a side are supported for SQLite and DuckDB so far"),
                "{e}"
            );
        }
    }

    /// A folder in name order (the later file alters a table the earlier
    /// one creates), one file, and the errors: a failing statement named
    /// by its file and place, a file that isn't UTF-8, an empty folder,
    /// a statement that could write a file.
    async fn files_on(adapter: &'static dyn tablecli_core::Adapter, name: &str) {
        let d = dir(name);
        std::fs::write(
            d.join("02_more.sql"),
            "-- later\nalter table users add column name text;\n",
        )
        .expect("write");
        std::fs::write(
            d.join("01_base.sql"),
            "create table users(id integer primary key, email text not null);\n\
             create table orders(id integer);",
        )
        .expect("write");
        std::fs::write(d.join("notes.txt"), "not sql").expect("write");
        let conn = apply(adapter, &d).await.expect("applied");
        assert_eq!(
            tables(conn.as_ref(), adapter.info().dialect).await,
            vec![
                ("orders".to_owned(), vec!["id".to_owned()]),
                (
                    "users".to_owned(),
                    vec!["id".to_owned(), "email".to_owned(), "name".to_owned()]
                ),
            ]
        );
        conn.close().await.expect("closed");

        // One file: just it.
        let conn = apply(adapter, &d.join("01_base.sql"))
            .await
            .expect("applied");
        let t = tables(conn.as_ref(), adapter.info().dialect).await;
        assert_eq!(t[1].1, vec!["id".to_owned(), "email".to_owned()]);
        conn.close().await.expect("closed");

        // A statement that fails.
        let bad = d.join("bad");
        std::fs::create_dir_all(&bad).expect("dir");
        std::fs::write(
            bad.join("a.sql"),
            "create table t(id integer);\n\ncreate table t(id integer);",
        )
        .expect("write");
        let e = apply(adapter, &bad).await.map(|_| ()).expect_err("fails");
        assert!(
            e.contains("a.sql: statement 2 (line 3): "),
            "names the file and the statement: {e}"
        );

        // Not UTF-8.
        std::fs::write(bad.join("b.sql"), b"create table \xff();").expect("write");
        let e = apply(adapter, &bad.join("b.sql"))
            .await
            .map(|_| ())
            .expect_err("not text");
        assert!(e.ends_with("b.sql: not UTF-8 text"), "{e}");

        // An empty folder, and one that isn't there.
        let empty = d.join("empty");
        std::fs::create_dir_all(&empty).expect("dir");
        let e = apply(adapter, &empty).await.map(|_| ()).expect_err("empty");
        assert!(e.ends_with("no .sql files in this folder"), "{e}");
        assert!(apply(adapter, &d.join("nowhere")).await.is_err());

        let _ = std::fs::remove_dir_all(&d);
    }

    #[tokio::test]
    async fn sql_files_on_sqlite() {
        let adapter = scratch_adapter(Dialect::Sqlite).expect("sqlite");
        files_on(adapter, "sqlite").await;
        // What could write a file is refused before anything runs.
        let d = dir("sqlite-attach");
        let target = d.join("made.db");
        std::fs::write(
            d.join("a.sql"),
            format!(
                "/* x */ attach database '{}' as m;",
                target.display().to_string().replace('\'', "''")
            ),
        )
        .expect("write");
        let e = apply(adapter, &d).await.map(|_| ()).expect_err("refused");
        assert!(e.contains("not applied: ATTACH may create a file"), "{e}");
        std::fs::write(d.join("a.sql"), "vacuum into 'x.db'").expect("write");
        assert!(apply(adapter, &d).await.is_err());
        assert!(!target.exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[cfg(any(feature = "duckdb", feature = "duckdb-plugin"))]
    #[tokio::test]
    async fn sql_files_on_duckdb() {
        static DUCKDB: tablecli_duckdb::DuckDbAdapter = tablecli_duckdb::DuckDbAdapter;
        files_on(&DUCKDB, "duckdb").await;
        // DuckDB reaches no file.
        let d = dir("duckdb-copy");
        let target = d.join("out.csv");
        std::fs::write(
            d.join("a.sql"),
            format!(
                "copy (select 1) to '{}';",
                target.display().to_string().replace('\'', "''")
            ),
        )
        .expect("write");
        let e = apply(&DUCKDB, &d).await.map(|_| ()).expect_err("refused");
        assert!(e.contains("a.sql: statement 1 (line 1)"), "{e}");
        assert!(!target.exists());
        let _ = std::fs::remove_dir_all(&d);
    }
}
