//! The DuckDB dashboard in process, on a new file, a file whose changes are
//! still in its write-ahead log, an empty in-memory database, and a Files
//! connection. (Through the plugin binary: `crates/tablecli/tests/
//! duckdb_plugin.rs`.)

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use tablecli_core::dashboard::{Content, Dashboard, Page};
use tablecli_core::{
    Adapter, Column, ConnectConfig, Connection, OptionValues, ResultEvent, RowSink, Value,
};
use tablecli_duckdb::{DuckDbAdapter, FilesAdapter};

async fn connect(adapter: &dyn Adapter, path: &str) -> Arc<dyn Connection> {
    let mut values = OptionValues::new();
    values.insert("path".into(), path.into());
    let config = ConnectConfig::new(adapter.options(), values, BTreeMap::new()).expect("config");
    adapter.connect(config).await.expect("connect")
}

/// A path of its own for one test, removed (with its log) when dropped.
struct TempPath(PathBuf);

impl TempPath {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "tablecli-dashboard-{name}-{}.duckdb",
            std::process::id()
        ));
        let p = Self(path);
        p.remove();
        p
    }

    fn path(&self) -> &str {
        self.0.to_str().expect("a UTF-8 temporary path")
    }

    fn remove(&self) {
        let _ = std::fs::remove_file(&self.0);
        let _ = std::fs::remove_file(format!("{}.wal", self.path()));
    }
}

impl Drop for TempPath {
    fn drop(&mut self) {
        self.remove();
    }
}

async fn try_read(
    conn: &Arc<dyn Connection>,
    sql: &str,
) -> Result<(Vec<Column>, Vec<Vec<Value>>), String> {
    let (sink, mut rx) = RowSink::channel(Some(1000));
    let collect = async move {
        let (mut columns, mut rows) = (Vec::new(), Vec::new());
        while let Some(ev) = rx.recv().await {
            match ev {
                ResultEvent::Columns(c) => columns = c,
                ResultEvent::Rows(r) => rows.extend(r.into_iter().map(|r| r.into_vec())),
                ResultEvent::ColumnsAdded(_) | ResultEvent::Message(_) => {}
            }
        }
        (columns, rows)
    };
    let (done, got) = tokio::join!(conn.execute(sql, sink), collect);
    done.map_err(|e| e.to_string())?;
    Ok(got)
}

async fn read(conn: &Arc<dyn Connection>, sql: &str) -> (Vec<Column>, Vec<Vec<Value>>) {
    try_read(conn, sql)
        .await
        .unwrap_or_else(|e| panic!("{e}\n{sql}"))
}

async fn dashboard(conn: &Arc<dyn Connection>) -> Dashboard {
    conn.dashboard()
        .await
        .expect("the dashboard is read")
        .expect("DuckDB has one")
}

fn page<'a>(d: &'a Dashboard, name: &str) -> &'a Page {
    d.pages
        .iter()
        .find(|p| p.name == name)
        .unwrap_or_else(|| panic!("no page {name}"))
}

fn cell<'a>(columns: &[Column], row: &'a [Value], name: &str) -> &'a Value {
    let i = columns
        .iter()
        .position(|c| c.name == name)
        .unwrap_or_else(|| panic!("no column {name}"));
    &row[i]
}

/// Every page reads; the overview's figures are all there; the names of
/// the settings that differ from their defaults.
async fn every_page_reads(conn: &Arc<dyn Connection>, d: &Dashboard) -> Vec<String> {
    for p in &d.pages {
        let Some(sql) = p.sql() else { continue };
        let (columns, rows) = read(conn, sql).await;
        if let Content::Figures(f) = &p.content {
            assert_eq!(rows.len(), 1, "one row");
            for fig in &f.figures {
                assert_ne!(
                    *cell(&columns, &rows[0], &fig.column),
                    Value::Null,
                    "{}",
                    fig.column
                );
            }
        }
    }
    let (columns, rows) = read(conn, page(d, "Extensions").sql().unwrap_or_default()).await;
    assert!(
        rows.iter()
            .any(|r| cell(&columns, r, "extension").to_string() == "parquet"),
        "{rows:?}"
    );
    let (columns, rows) = read(conn, page(d, "Settings").sql().unwrap_or_default()).await;
    rows.iter()
        .map(|r| cell(&columns, r, "name").to_string())
        .collect()
}

fn names(d: &Dashboard) -> Vec<&str> {
    d.pages.iter().map(|p| p.name.as_str()).collect()
}

#[tokio::test]
async fn every_page_reads_on_a_new_file() {
    let file = TempPath::new("new");
    let conn = connect(&DuckDbAdapter, file.path()).await;
    let d = dashboard(&conn).await;
    assert_eq!(
        names(&d),
        ["Overview", "Extensions", "Settings", "Maintenance"]
    );
    let changed = every_page_reads(&conn, &d).await;
    assert!(changed.is_empty(), "nothing changed yet: {changed:?}");
    read(&conn, "SET default_null_order = 'nulls_first'").await;
    let changed = every_page_reads(&conn, &d).await;
    assert_eq!(changed, ["default_null_order"]);
}

/// The changes are in the write-ahead log until Checkpoint writes them
/// into the file, which the overview shows.
#[tokio::test]
async fn with_changes_in_the_log_checkpoint_writes_them_into_the_file() {
    let file = TempPath::new("wal");
    let conn = connect(&DuckDbAdapter, file.path()).await;
    read(&conn, "SET checkpoint_threshold = '1GB'").await;
    read(
        &conn,
        "CREATE TABLE numbers AS SELECT range AS n FROM range(200000)",
    )
    .await;
    let d = dashboard(&conn).await;
    every_page_reads(&conn, &d).await;
    let overview = |conn: Arc<dyn Connection>, sql: String| async move {
        let (columns, rows) = read(&conn, &sql).await;
        (
            cell(&columns, &rows[0], "wal_size").to_string(),
            cell(&columns, &rows[0], "size").clone(),
        )
    };
    let sql = page(&d, "Overview").sql().unwrap_or_default().to_owned();
    let (wal, size) = overview(conn.clone(), sql.clone()).await;
    assert_ne!(wal, "0 bytes");
    let Content::Actions(actions) = &page(&d, "Maintenance").content else {
        panic!("actions");
    };
    let name = format!("tablecli-dashboard-wal-{}", std::process::id());
    assert_eq!(actions[0].statement, format!("CHECKPOINT \"{name}\""));
    assert!(page(&d, "Maintenance").about.contains(file.path()));
    // Refused in a transaction that has changed something, as it says.
    assert!(actions[0].outside_transaction);
    read(&conn, "BEGIN").await;
    read(&conn, "INSERT INTO numbers VALUES (-1)").await;
    let refused = try_read(&conn, &actions[0].statement).await;
    assert!(refused.is_err(), "{refused:?}");
    let _ = try_read(&conn, "ROLLBACK").await;
    read(&conn, &actions[0].statement).await;
    let (wal_after, size_after) = overview(conn.clone(), sql).await;
    assert_eq!(wal_after, "0 bytes");
    assert_ne!(size_after, size, "written into the file");
}

#[tokio::test]
async fn every_page_reads_on_an_empty_database_in_memory() {
    let conn = connect(&DuckDbAdapter, ":memory:").await;
    let d = dashboard(&conn).await;
    assert_eq!(names(&d), ["Overview", "Extensions", "Settings"]);
    let changed = every_page_reads(&conn, &d).await;
    assert!(changed.is_empty(), "{changed:?}");
}

/// A Files connection is DuckDB in memory: the engine's pages.
#[tokio::test]
async fn a_files_connection_has_the_engine_pages() {
    let dir = std::env::temp_dir().join(format!("tablecli-dashboard-files-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("dir");
    std::fs::write(dir.join("a.csv"), "n\n1\n").expect("file");
    let conn = connect(&FilesAdapter, &dir.display().to_string()).await;
    let d = dashboard(&conn).await;
    assert_eq!(names(&d), ["Overview", "Extensions", "Settings"]);
    every_page_reads(&conn, &d).await;
    let _ = std::fs::remove_dir_all(dir);
}
