//! The SQLite dashboard on real databases: a new file, one in WAL mode,
//! and an empty one in memory. Every page reads, and every maintenance
//! statement runs and does what its sentence says.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use tablecli_core::dashboard::{Content, Dashboard, Page};
use tablecli_core::{
    Adapter, Column, ConnectConfig, Connection, OptionValues, ResultEvent, RowSink, Value,
};
use tablecli_sqlite::SqliteAdapter;

async fn open(path: &str) -> Arc<dyn Connection> {
    let mut values = OptionValues::new();
    values.insert("path".into(), path.into());
    values.insert("create".into(), "true".into());
    let config =
        ConnectConfig::new(SqliteAdapter.options(), values, BTreeMap::new()).expect("config");
    SqliteAdapter.connect(config).await.expect("connect")
}

/// A file of its own for one test, removed (with its WAL) when dropped.
struct TempFile(PathBuf);

impl TempFile {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "tablecli-dashboard-{name}-{}.db",
            std::process::id()
        ));
        let file = Self(path);
        file.remove();
        file
    }

    fn path(&self) -> &str {
        self.0.to_str().expect("a UTF-8 temporary path")
    }

    fn remove(&self) {
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", self.path()));
        }
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        self.remove();
    }
}

async fn read(conn: &Arc<dyn Connection>, sql: &str) -> (Vec<Column>, Vec<Vec<Value>>) {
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
    done.unwrap_or_else(|e| panic!("{e}\n{sql}"));
    got
}

async fn dashboard(conn: &Arc<dyn Connection>) -> Dashboard {
    conn.dashboard()
        .await
        .expect("the dashboard is read")
        .expect("SQLite has one")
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

/// The overview's one row, as (column, value).
async fn overview(conn: &Arc<dyn Connection>, d: &Dashboard) -> Vec<(String, Value)> {
    let p = page(d, "Overview");
    let Content::Figures(f) = &p.content else {
        panic!("figures");
    };
    let (columns, rows) = read(conn, &f.sql).await;
    assert_eq!(rows.len(), 1);
    for fig in &f.figures {
        assert_ne!(
            *cell(&columns, &rows[0], &fig.column),
            Value::Null,
            "{}",
            fig.column
        );
    }
    columns
        .iter()
        .map(|c| c.name.clone())
        .zip(rows[0].clone())
        .collect()
}

fn get<'a>(row: &'a [(String, Value)], name: &str) -> &'a Value {
    &row.iter().find(|(c, _)| c == name).expect("a figure").1
}

async fn fill(conn: &Arc<dyn Connection>) {
    for sql in [
        "CREATE TABLE parents (id INTEGER PRIMARY KEY, name TEXT)",
        "CREATE TABLE children (id INTEGER PRIMARY KEY, parent INTEGER REFERENCES parents(id), \
         note TEXT)",
        "CREATE INDEX children_parent ON children(parent)",
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 2000) \
         INSERT INTO children (parent, note) SELECT NULL, printf('%.200c', 'x') FROM n",
    ] {
        read(conn, sql).await;
    }
}

/// Every page reads, and Tables measures the tables with their indexes.
async fn every_page_reads(conn: &Arc<dyn Connection>) -> Dashboard {
    let d = dashboard(conn).await;
    let names: Vec<&str> = d.pages.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["Overview", "Tables", "Maintenance"]);
    overview(conn, &d).await;
    let (columns, rows) = read(conn, page(&d, "Tables").sql().expect("dbstat")).await;
    for row in &rows {
        assert!(matches!(cell(&columns, row, "bytes"), Value::Int(n) if *n > 0));
        // A share of the file to one decimal, not to fifteen.
        let share = cell(&columns, row, "percent_of_file").to_string();
        let decimals = share.split_once('.').map_or(0, |(_, d)| d.len());
        assert!(decimals <= 1, "percent_of_file reads {share}");
    }
    d
}

#[tokio::test]
async fn every_page_reads_on_a_new_file() {
    let file = TempFile::new("new");
    let conn = open(file.path()).await;
    let d = every_page_reads(&conn).await;
    let row = overview(&conn, &d).await;
    assert_eq!(get(&row, "journal_mode").to_string(), "delete");
    assert!(
        get(&row, "file")
            .to_string()
            .contains("tablecli-dashboard-new")
    );
    fill(&conn).await;
    let (columns, rows) = read(&conn, page(&d, "Tables").sql().expect("dbstat")).await;
    let children = rows
        .iter()
        .find(|r| cell(&columns, r, "table").to_string() == "children")
        .expect("children is measured");
    assert_eq!(*cell(&columns, children, "indexes"), Value::Int(1));
    assert!(matches!(cell(&columns, children, "index_bytes"), Value::Int(n) if *n > 0));
    assert_eq!(
        cell(&columns, &rows[0], "table").to_string(),
        "children",
        "the largest first"
    );
}

#[tokio::test]
async fn every_page_reads_in_wal_mode() {
    let file = TempFile::new("wal");
    let conn = open(file.path()).await;
    read(&conn, "PRAGMA journal_mode = WAL").await;
    fill(&conn).await;
    let d = every_page_reads(&conn).await;
    let row = overview(&conn, &d).await;
    assert_eq!(get(&row, "journal_mode").to_string(), "wal");
}

#[tokio::test]
async fn every_page_reads_on_an_empty_database_in_memory() {
    let conn = open(":memory:").await;
    let d = every_page_reads(&conn).await;
    let row = overview(&conn, &d).await;
    assert_eq!(get(&row, "file").to_string(), "(in memory)");
    let (_, rows) = read(&conn, page(&d, "Tables").sql().expect("dbstat")).await;
    assert!(rows.is_empty(), "{rows:?}");
}

fn statement<'a>(d: &'a Dashboard, name: &str) -> &'a str {
    let Content::Actions(actions) = &page(d, "Maintenance").content else {
        panic!("actions");
    };
    &actions
        .iter()
        .find(|a| a.name == name)
        .unwrap_or_else(|| panic!("no action {name}"))
        .statement
}

/// Each maintenance statement runs, in both journal modes, and does what
/// it says: the checks answer, the foreign key check finds a dangling
/// row also with enforcement off, Analyze writes `sqlite_stat1`, the
/// checkpoint empties the log, and Vacuum gives the free pages back.
#[tokio::test]
async fn every_maintenance_statement_does_what_it_says() {
    for wal in [false, true] {
        let file = TempFile::new(if wal { "maint-wal" } else { "maint" });
        let conn = open(file.path()).await;
        if wal {
            read(&conn, "PRAGMA journal_mode = WAL").await;
        }
        fill(&conn).await;
        let d = dashboard(&conn).await;
        let (_, rows) = read(&conn, statement(&d, "Integrity check")).await;
        assert_eq!(rows, vec![vec![Value::text("ok")]]);
        read(&conn, "PRAGMA foreign_keys = OFF").await;
        read(&conn, "INSERT INTO children (parent) VALUES (42)").await;
        let (_, rows) = read(&conn, statement(&d, "Foreign key check")).await;
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(rows[0][0], Value::text("children"));
        read(&conn, statement(&d, "Analyze")).await;
        let (_, rows) = read(&conn, "SELECT count(*) FROM sqlite_stat1").await;
        assert_ne!(rows[0][0], Value::Int(0));
        read(&conn, statement(&d, "Optimize")).await;
        let (_, rows) = read(&conn, statement(&d, "WAL checkpoint")).await;
        if wal {
            assert_eq!(rows[0][0], Value::Int(0), "not blocked");
            let log = std::fs::metadata(format!("{}-wal", file.path())).expect("a log");
            assert_eq!(log.len(), 0, "truncated");
        } else {
            assert_eq!(rows[0][1], Value::Int(-1), "no log: nothing to do");
        }
        read(&conn, "DELETE FROM children").await;
        let free = |row: Vec<(String, Value)>| get(&row, "free_pages").clone();
        assert_ne!(free(overview(&conn, &d).await), Value::Int(0));
        read(&conn, statement(&d, "Vacuum")).await;
        assert_eq!(free(overview(&conn, &d).await), Value::Int(0));
    }
}

/// A table's own Analyze runs on a table whose name needs quoting; the
/// actions that say they run outside a transaction are refused by SQLite
/// inside one that has written, and the others aren't.
#[tokio::test]
async fn table_actions_are_quoted_and_transactions_are_respected() {
    use tablecli_core::dashboard::ActionScope;
    use tablecli_core::{Dialect, ObjectKind, ObjectPath};

    let file = TempFile::new("actions");
    let conn = open(file.path()).await;
    read(&conn, "PRAGMA journal_mode = WAL").await;
    read(
        &conn,
        r#"CREATE TABLE "Odd Name" (id INTEGER PRIMARY KEY, note TEXT)"#,
    )
    .await;
    read(&conn, r#"CREATE INDEX "odd note" ON "Odd Name"(note)"#).await;
    read(
        &conn,
        r#"INSERT INTO "Odd Name" (note) VALUES ('a'), ('b')"#,
    )
    .await;
    let d = dashboard(&conn).await;
    let Content::Actions(actions) = &page(&d, "Maintenance").content else {
        panic!("actions");
    };
    assert!(page(&d, "Maintenance").about.contains(file.path()));
    let table = ObjectPath::root()
        .child(ObjectKind::Database, "main")
        .child(ObjectKind::Table, "Odd Name");
    let analyze = actions
        .iter()
        .find(|a| a.scope == ActionScope::Table)
        .expect("a table action");
    let sql = analyze
        .for_object(&analyze.statement, Dialect::Sqlite, &table)
        .expect("named");
    assert_eq!(sql, r#"ANALYZE "main"."Odd Name""#);
    read(&conn, &sql).await;
    let (_, rows) = read(
        &conn,
        "SELECT count(*) FROM sqlite_stat1 WHERE tbl = 'Odd Name'",
    )
    .await;
    assert_ne!(rows[0][0], Value::Int(0));
    let outside: Vec<&str> = actions
        .iter()
        .filter(|a| a.outside_transaction)
        .map(|a| a.name.as_str())
        .collect();
    assert_eq!(outside, ["WAL checkpoint", "Vacuum"]);
    for a in actions.iter().filter(|a| a.scope == ActionScope::Database) {
        read(&conn, "BEGIN").await;
        read(&conn, r#"INSERT INTO "Odd Name" (note) VALUES ('c')"#).await;
        let (sink, rx) = RowSink::channel(None);
        drop(rx);
        let done = conn.execute(&a.statement, sink).await;
        assert_eq!(done.is_err(), a.outside_transaction, "{}: {done:?}", a.name);
        read(&conn, "ROLLBACK").await;
    }
}
