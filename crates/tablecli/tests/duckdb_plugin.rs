//! The DuckDB plugin, driven through the plugin host exactly as tablecli does,
//! checked against the in-process DuckDB adapter: same values, same catalog,
//! same errors. Also covers limits, the memory cap, cancellation and how the
//! host copes with broken plugins.

#![cfg(feature = "duckdb-plugin")]

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use tablecli_core::{
    Adapter, ConnectConfig, Connection, Dialect, Error, ExecSummary, ObjectKind, ObjectPath,
    OptionValues, ResultEvent, Row, RowSink,
};
use tablecli_plugin::host::PluginAdapter;

fn plugin() -> &'static PluginAdapter {
    PluginAdapter::probe(Path::new(env!("CARGO_BIN_EXE_tablecli-duckdb")))
        .expect("plugin answers hello")
}

fn config(adapter: &dyn Adapter, path: &str) -> ConnectConfig {
    let mut values = OptionValues::new();
    values.insert("path".into(), path.into());
    // Files are opened by two processes at once (plugin and in-process):
    // DuckDB allows that read-only.
    if path != ":memory:" {
        values.insert("read_only".into(), "true".into());
    }
    ConnectConfig::new(adapter.options(), values, BTreeMap::new()).expect("config")
}

async fn connect_both(path: &str) -> (Arc<dyn Connection>, Arc<dyn Connection>) {
    let plugin = plugin();
    let via_plugin = plugin
        .connect(config(plugin, path))
        .await
        .expect("plugin connects");
    let local = tablecli_duckdb::DuckDbAdapter;
    let in_process = local
        .connect(config(&local, path))
        .await
        .expect("in-process connects");
    (via_plugin, in_process)
}

/// Runs `sql`, returning the summary, the column names and the rows.
async fn run(
    conn: &dyn Connection,
    sql: &str,
    limit: Option<u64>,
    max_bytes: Option<usize>,
) -> (Result<ExecSummary, Error>, Vec<String>, Vec<Row>) {
    let (tx, mut rx) = tokio::sync::mpsc::channel(8);
    let sink = RowSink::new(tx, limit).with_max_bytes(max_bytes);
    let collect = tokio::spawn(async move {
        let (mut cols, mut rows) = (Vec::new(), Vec::new());
        while let Some(ev) = rx.recv().await {
            match ev {
                ResultEvent::Columns(c) => cols = c.into_iter().map(|c| c.name).collect(),
                ResultEvent::Rows(r) => rows.extend(r),
                ResultEvent::ColumnsAdded(_) | ResultEvent::Message(_) => {}
            }
        }
        (cols, rows)
    });
    let summary = conn.execute(sql, sink).await;
    let (cols, rows) = collect.await.expect("collector");
    (summary, cols, rows)
}

#[test]
fn describes_itself_and_parses_targets() {
    let p = plugin();
    let info = p.info();
    assert_eq!((info.id, info.name), ("duckdb", "DuckDB"));
    assert!(info.file_extensions.contains(&"duckdb"));
    assert!(info.capabilities.cancel && info.capabilities.ddl);
    assert_eq!(
        p.options().iter().map(|o| o.key).collect::<Vec<_>>(),
        tablecli_duckdb::DuckDbAdapter
            .options()
            .iter()
            .map(|o| o.key)
            .collect::<Vec<_>>()
    );
    let parsed = p
        .parse_target("data/sales.duckdb")
        .expect("a .duckdb file is ours");
    assert_eq!(
        parsed.values.get("path").map(String::as_str),
        Some("data/sales.duckdb")
    );
    assert!(
        p.parse_target("notes.txt").is_none(),
        "not started for foreign targets"
    );
    // Connection labels match the in-process adapter's.
    for path in ["/data/sales.duckdb", ":memory:"] {
        let mut v = OptionValues::new();
        v.insert("path".into(), path.into());
        assert_eq!(p.describe(&v), tablecli_duckdb::DuckDbAdapter.describe(&v));
    }
    assert_eq!(
        p.describe(&OptionValues::new()),
        tablecli_duckdb::DuckDbAdapter.describe(&OptionValues::new())
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn values_match_the_in_process_adapter() {
    let (plugin, local) = connect_both(":memory:").await;
    let sql = "select 1::integer as i, 9007199254740993::bigint as big, 18446744073709551615::ubigint as u, \
               2.5::double as d, 'NaN'::double as nan, 12.50::decimal(10,2) as dec, 'héllo\n\"x\"' as s, \
               date '2026-11-09' as day, timestamp '2026-11-09 16:15:00' as ts, '\\x00\\xff'::blob as b, \
               [1, null, 3] as list, null as nothing, true as flag, \
               '00000000-0000-0000-0000-000000000001'::uuid as id, interval 3 day as span";
    let (sp, cp, rp) = run(&*plugin, sql, None, None).await;
    let (sl, cl, rl) = run(&*local, sql, None, None).await;
    assert_eq!(cp, cl, "same columns");
    assert_eq!(rp.len(), 1);
    // NaN != NaN: compare the debug forms, which spell it out.
    assert_eq!(format!("{rp:?}"), format!("{rl:?}"), "same typed values");
    assert_eq!(sp.expect("plugin ok"), sl.expect("local ok"));
}

#[tokio::test(flavor = "multi_thread")]
async fn writes_files_catalog_and_ddl() {
    let dir = std::env::temp_dir().join(format!("tablecli-plugin-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("dir");
    let file = dir.join("t.duckdb");
    let _ = std::fs::remove_file(&file);
    {
        let p = plugin();
        let mut values = OptionValues::new();
        values.insert("path".into(), file.to_string_lossy().into_owned());
        let rw = ConnectConfig::new(p.options(), values, BTreeMap::new()).expect("config");
        let conn = p.connect(rw).await.expect("connect");
        for sql in [
            "create table users (id integer primary key, email varchar not null)",
            "insert into users values (1, 'a@example.com'), (2, 'b@example.com')",
            "create view emails as select email from users",
        ] {
            run(&*conn, sql, None, None).await.0.expect(sql);
        }
        let (summary, _, rows) = run(&*conn, "select * from users order by id", None, None).await;
        assert_eq!(summary.expect("select").rows, 2);
        assert_eq!(rows.len(), 2);
        conn.close().await.expect("close");
    }
    // Reopen in-process and through the plugin: same catalog at every level.
    let (plugin, local) = connect_both(&file.to_string_lossy()).await;
    let mut path = ObjectPath::root();
    loop {
        let a = plugin.children(&path).await.expect("plugin children");
        let b = local.children(&path).await.expect("local children");
        assert_eq!(a, b, "catalog at {path}");
        let Some(next) = a
            .iter()
            .find(|e| e.has_children && e.kind != ObjectKind::Column)
        else {
            break;
        };
        path = path.child(next.kind, next.name.clone());
    }
    let view = ObjectPath::root()
        .child(ObjectKind::Database, "t")
        .child(ObjectKind::Schema, "main")
        .child(ObjectKind::View, "emails");
    assert_eq!(
        plugin.ddl(&view).await.expect("plugin ddl"),
        local.ddl(&view).await.expect("local ddl")
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn errors_match_the_in_process_adapter() {
    let (plugin, local) = connect_both(":memory:").await;
    let a = run(&*plugin, "select * from missing_table", None, None)
        .await
        .0;
    let b = run(&*local, "select * from missing_table", None, None)
        .await
        .0;
    match (a, b) {
        (Err(Error::Query(a)), Err(Error::Query(b))) => assert_eq!(a, b),
        other => panic!("expected two query errors, got {other:?}"),
    }
    // The connection still works after an error.
    assert_eq!(run(&*plugin, "select 42", None, None).await.2.len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn row_limit_and_memory_cap_stop_early() {
    let (plugin, _) = connect_both(":memory:").await;
    let (summary, _, rows) = run(&*plugin, "select * from range(100000)", Some(10), None).await;
    let summary = summary.expect("limited");
    assert_eq!(
        (rows.len(), summary.rows, summary.truncated),
        (10, 10, true)
    );

    // ~1 KB per row, 64 KiB cap: stops after a few dozen rows, quickly.
    let started = std::time::Instant::now();
    let (summary, _, rows) = run(
        &*plugin,
        "select repeat('x', 1000) from range(10000000)",
        None,
        Some(64 * 1024),
    )
    .await;
    let summary = summary.expect("capped");
    assert!(summary.memory_capped && summary.truncated, "{summary:?}");
    assert!(rows.len() < 200, "{} rows", rows.len());
    assert!(started.elapsed() < Duration::from_secs(10), "stopped early");
    // And the plugin is still usable afterwards.
    assert_eq!(run(&*plugin, "select 1", None, None).await.2.len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn running_statements_can_be_cancelled() {
    let (plugin, _) = connect_both(":memory:").await;
    let canceller = plugin.canceller().expect("cancel supported");
    let conn = Arc::clone(&plugin);
    let running = tokio::spawn(async move {
        run(
            &*conn,
            "select count(*) from range(1000000000000)",
            None,
            None,
        )
        .await
        .0
    });
    tokio::time::sleep(Duration::from_millis(500)).await;
    canceller.cancel().await.expect("cancel sent");
    let outcome = tokio::time::timeout(Duration::from_secs(10), running)
        .await
        .expect("finishes soon after cancel")
        .expect("task");
    assert!(
        matches!(&outcome, Err(Error::Cancelled) | Err(Error::Query(_))),
        "cancelled: {outcome:?}"
    );
    assert_eq!(
        run(&*plugin, "select 1", None, None).await.2.len(),
        1,
        "still usable"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn concurrent_catalog_while_a_query_runs() {
    let (plugin, _) = connect_both(":memory:").await;
    let conn = Arc::clone(&plugin);
    let long = tokio::spawn(async move {
        run(&*conn, "select count(*) from range(300000000)", None, None)
            .await
            .0
    });
    tokio::time::sleep(Duration::from_millis(100)).await;
    let started = std::time::Instant::now();
    plugin
        .children(&ObjectPath::root())
        .await
        .expect("catalog while busy");
    let catalog_took = started.elapsed();
    long.await.expect("task").expect("long query");
    assert!(
        catalog_took < Duration::from_secs(5),
        "catalog waited {catalog_took:?}"
    );
}

/// Parquet export: JSON Lines (as tablecli's exporter writes them) turned
/// into Parquet by the plugin, with the statement `export.rs` sends.
#[tokio::test]
async fn writes_parquet_from_json_lines() {
    let dir = std::env::temp_dir().join(format!("tablecli-parquet-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("dir");
    let jsonl = dir.join("rows.jsonl");
    let target = dir.join("rows.parquet");
    let _ = std::fs::remove_file(&target);
    std::fs::write(
        &jsonl,
        "{\"id\":1,\"name\":\"ada\",\"ts\":\"2026-11-16 10:00:00\",\"ok\":true}\n\
         {\"id\":2,\"name\":null,\"ts\":\"2026-11-17 11:30:00\",\"ok\":false}\n",
    )
    .expect("jsonl");
    let plugin = plugin();
    let conn = plugin
        .connect(config(plugin, ":memory:"))
        .await
        .expect("connect");
    let sql = format!(
        "COPY (SELECT * FROM read_json_auto('{}', format = 'newline_delimited')) TO '{}' (FORMAT parquet)",
        jsonl.display(),
        target.display()
    );
    let (result, _, _) = run(conn.as_ref(), &sql, None, None).await;
    result.expect("copy");
    let (result, cols, rows) = run(
        conn.as_ref(),
        &format!(
            "SELECT id, name, typeof(ts) AS ts_type, ok FROM '{}' ORDER BY id",
            target.display()
        ),
        None,
        None,
    )
    .await;
    result.expect("read back");
    assert_eq!(cols, ["id", "name", "ts_type", "ok"]);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0][0].to_string(), "1");
    assert_eq!(
        rows[0][2].to_string(),
        "TIMESTAMP",
        "timestamps are detected"
    );
    assert!(rows[1][1].is_null());
    let _ = std::fs::remove_dir_all(&dir);
}

/// The plugin's second adapter, Files: a folder whose data files open like
/// tables, read by DuckDB (ADR 0016).
#[tokio::test]
async fn the_files_adapter_lists_a_folder_and_reads_its_files() {
    let dir = std::env::temp_dir().join(format!("tablecli-files-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("raw")).expect("dir");
    std::fs::create_dir_all(dir.join(".hidden")).expect("dir");
    std::fs::write(dir.join("jan.csv"), "id,amount\n1,10\n2,20\n").expect("csv");
    std::fs::write(dir.join("feb.csv"), "id,amount\n3,30\n").expect("csv");
    std::fs::write(dir.join("notes.txt"), "not data").expect("txt");
    std::fs::write(
        dir.join("raw").join("events.jsonl"),
        "{\"e\":1}\n{\"e\":2}\n",
    )
    .expect("jsonl");
    // Hive partitions, written by DuckDB itself.
    let duck = tablecli_duckdb::DuckDbAdapter;
    let mem = duck
        .connect(config(&duck, ":memory:"))
        .await
        .expect("duckdb");
    let sales = dir.join("sales");
    let (r, _, _) = run(
        mem.as_ref(),
        &format!(
            "COPY (SELECT range AS id, range % 3 AS k FROM range(9)) TO '{}' (FORMAT parquet, PARTITION_BY k)",
            sales.display()
        ),
        None,
        None,
    )
    .await;
    r.expect("partitioned parquet written");

    // One plugin, two adapters.
    let all =
        PluginAdapter::probe_all(Path::new(env!("CARGO_BIN_EXE_tablecli-duckdb"))).expect("probe");
    let ids: Vec<&str> = all.iter().map(|a| a.info().id).collect();
    assert_eq!(ids, vec!["duckdb", "files"]);
    let files = all[1];
    assert_eq!(files.info().name, "Files");

    // A folder target goes to Files; the DuckDB adapter doesn't take it.
    let target = dir.display().to_string();
    let parsed = files.parse_target(&target).expect("a folder");
    assert!(all[0].parse_target(&target).is_none());
    let canonical = dir.canonicalize().expect("canonical");
    assert_eq!(
        parsed.values.get("path").map(String::as_str),
        canonical.to_str()
    );
    // The label is the plugin's answer to `describe`, which the host waits
    // 500 ms for before it uses a generic one; an answer that comes later
    // is used from then on. A debug build of the plugin on a busy machine
    // can take longer to start, so look until it has come.
    let label = format!(
        "{}/",
        dir.file_name().and_then(|n| n.to_str()).unwrap_or("")
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(25);
    let mut described = files.describe(&parsed.values);
    while described != label && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(50));
        described = files.describe(&parsed.values);
    }
    assert_eq!(described, label);

    let conn = files
        .connect(
            ConnectConfig::new(files.options(), parsed.values.clone(), BTreeMap::new())
                .expect("config"),
        )
        .await
        .expect("connects");
    let root = conn.children(&ObjectPath::root()).await.expect("lists");
    let shown: Vec<(ObjectKind, &str)> = root.iter().map(|e| (e.kind, e.display())).collect();
    assert_eq!(
        shown,
        vec![
            (ObjectKind::File, "*.csv"),
            (ObjectKind::Folder, "raw"),
            (ObjectKind::Folder, "sales"),
            (ObjectKind::File, "feb.csv"),
            (ObjectKind::File, "jan.csv"),
        ],
        "hidden folders and other files left out"
    );

    // Opening a file: the preview the app runs, then a filter and sort in SQL.
    let jan = ObjectPath::root().child(ObjectKind::File, &root[4].name);
    let preview = files.preview_sql(&jan, 100).expect("a relation");
    let (r, cols, rows) = run(conn.as_ref(), &preview, None, None).await;
    r.expect("previews");
    assert_eq!(cols, vec!["id", "amount"]);
    assert_eq!(rows.len(), 2);
    // Every CSV as one table.
    let all_csv = ObjectPath::root().child(ObjectKind::File, &root[0].name);
    let sql = format!(
        "SELECT sum(amount) FROM {}",
        Dialect::DuckDb.qualified_name(&all_csv).expect("literal")
    );
    let (r, _, rows) = run(conn.as_ref(), &sql, None, None).await;
    r.expect("sums");
    assert_eq!(rows[0][0], tablecli_core::Value::Int(60));

    // Partitions: one table with the partition column.
    let sales_path = ObjectPath::root().child(ObjectKind::Folder, "sales");
    let inside = conn.children(&sales_path).await.expect("lists sales");
    assert_eq!(inside[0].display(), "**/*.parquet");
    assert_eq!(inside[0].detail.as_deref(), Some("all partitions"));
    assert!(
        inside
            .iter()
            .any(|e| e.kind == ObjectKind::Folder && e.name == "k=0")
    );
    let sql = format!(
        "SELECT count(*), count(DISTINCT k) FROM {}",
        Dialect::DuckDb
            .qualified_name(&sales_path.child(ObjectKind::File, &inside[0].name))
            .expect("literal")
    );
    let (r, _, rows) = run(conn.as_ref(), &sql, None, None).await;
    r.expect("reads partitions");
    assert_eq!(
        &rows[0][..],
        &[tablecli_core::Value::Int(9), tablecli_core::Value::Int(3)]
    );

    // A file expands to its columns; its structure comes from DESCRIBE and,
    // for Parquet, from the metadata (no rows read).
    let cols = conn.children(&jan).await.expect("columns");
    let cols: Vec<(&str, Option<&str>)> = cols
        .iter()
        .map(|e| (e.name.as_str(), e.detail.as_deref()))
        .collect();
    assert_eq!(
        cols,
        vec![("id", Some("bigint")), ("amount", Some("bigint"))]
    );
    let info = tablecli_core::table_info(conn.as_ref(), Dialect::DuckDb, &jan)
        .await
        .expect("structure")
        .expect("a file has one");
    assert_eq!(info.columns.len(), 2);
    assert_eq!(info.properties[0], ("Format".to_owned(), "csv".to_owned()));
    let all_parts = sales_path.child(ObjectKind::File, &inside[0].name);
    let info = tablecli_core::table_info(conn.as_ref(), Dialect::DuckDb, &all_parts)
        .await
        .expect("structure")
        .expect("partitions have one");
    let prop = |k: &str| {
        info.properties
            .iter()
            .find(|(label, _)| label == k)
            .map(|(_, v)| v.as_str())
    };
    assert_eq!(prop("Format"), Some("parquet"));
    assert_eq!(prop("Files"), Some("3"));
    assert_eq!(prop("Rows"), Some("9"));
    assert!(prop("Compression").is_some());
    assert!(
        info.columns.iter().any(|c| c.name == "k"),
        "the partition column"
    );

    // A sub-folder; nothing outside the root.
    let raw = conn
        .children(&ObjectPath::root().child(ObjectKind::Folder, "raw"))
        .await
        .expect("lists raw");
    assert_eq!(raw.len(), 1);
    assert_eq!(
        raw[0].detail.as_deref().map(|d| d.starts_with("jsonl")),
        Some(true)
    );
    let escape = conn
        .children(&ObjectPath::root().child(ObjectKind::Folder, ".."))
        .await
        .expect("no error");
    assert!(escape.is_empty(), "no way out of the root");
    let _ = conn.close().await;
    let _ = std::fs::remove_dir_all(dir);
}

/// The dashboard through the real plugin: DuckDB on a file (with its
/// Checkpoint, run through the plugin), DuckDB in memory and Files, each
/// on the tab's connection, every page read through the protocol.
#[tokio::test(flavor = "multi_thread")]
async fn the_dashboard_comes_through_the_plugin() {
    use tablecli_core::DashboardSupport;
    use tablecli_core::dashboard::Content;

    let all =
        PluginAdapter::probe_all(Path::new(env!("CARGO_BIN_EXE_tablecli-duckdb"))).expect("probe");
    for a in &all {
        assert_eq!(
            a.info().capabilities.dashboard,
            DashboardSupport::SameConnection,
            "{}",
            a.info().id
        );
    }
    let dir = std::env::temp_dir().join(format!("tablecli-plugin-dash-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("dir");
    std::fs::write(dir.join("a.csv"), "n\n1\n").expect("csv");
    let file = dir.join("dash.duckdb").display().to_string();
    // Written to by the plugin alone, so not read-only.
    let writable = |adapter: &dyn Adapter, path: &str| {
        let mut values = OptionValues::new();
        values.insert("path".into(), path.into());
        ConnectConfig::new(adapter.options(), values, BTreeMap::new()).expect("config")
    };
    let cases = [
        (
            all[0],
            file.as_str(),
            vec!["Overview", "Extensions", "Settings", "Maintenance"],
        ),
        (
            all[0],
            ":memory:",
            vec!["Overview", "Extensions", "Settings"],
        ),
        (
            all[1],
            dir.to_str().expect("UTF-8"),
            vec!["Overview", "Extensions", "Settings"],
        ),
    ];
    for (adapter, path, pages) in cases {
        let conn = adapter
            .connect(writable(adapter, path))
            .await
            .expect("plugin connects");
        let d = conn
            .dashboard()
            .await
            .expect("answered")
            .expect("a dashboard");
        let names: Vec<&str> = d.pages.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, pages, "{path}");
        for p in &d.pages {
            if let Some(sql) = p.sql() {
                let (r, _, rows) = run(conn.as_ref(), sql, Some(1000), None).await;
                r.unwrap_or_else(|e| panic!("{}: {e}", p.name));
                if matches!(p.content, Content::Figures(_)) {
                    assert_eq!(rows.len(), 1, "{}", p.name);
                }
            }
            if let Content::Actions(actions) = &p.content {
                for action in actions {
                    // What it says about transactions comes through.
                    assert!(action.outside_transaction, "{}", action.name);
                    let (r, _, _) = run(conn.as_ref(), &action.statement, None, None).await;
                    r.unwrap_or_else(|e| panic!("{}: {e}", action.name));
                }
            }
        }
        let _ = conn.close().await;
    }
    let _ = std::fs::remove_dir_all(&dir);
}
