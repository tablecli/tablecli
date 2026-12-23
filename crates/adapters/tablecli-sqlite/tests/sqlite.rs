//! Integration tests for the SQLite adapter, against temporary databases.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use tablecli_core::{
    Adapter, Column, ConnectConfig, Connection, Error, ExecSummary, ObjectKind, ObjectPath,
    OptionValues, ResultEvent, RowSink, Value,
};
use tablecli_sqlite::SqliteAdapter;

async fn open(path: &str) -> Arc<dyn Connection> {
    let mut values = OptionValues::new();
    values.insert("path".into(), path.into());
    let config =
        ConnectConfig::new(SqliteAdapter.options(), values, BTreeMap::new()).expect("config");
    SqliteAdapter.connect(config).await.expect("connect")
}

async fn memory() -> Arc<dyn Connection> {
    let conn = open(":memory:").await;
    for sql in [
        "CREATE TABLE users (id INTEGER PRIMARY KEY, email TEXT NOT NULL, active BOOLEAN, \
         born DATE, avatar BLOB)",
        "CREATE INDEX users_email ON users(email)",
        "CREATE VIEW active_users AS SELECT * FROM users WHERE active",
        "INSERT INTO users (email, active, born, avatar) VALUES \
         ('a@x.dev', 1, '1990-01-02', x'cafe'), ('b@x.dev', 0, NULL, NULL), \
         ('c@x.dev', 1, NULL, NULL)",
    ] {
        run(&conn, sql, None).await.expect(sql);
    }
    conn
}

/// Runs `sql`, collecting everything the sink delivered.
async fn run(
    conn: &Arc<dyn Connection>,
    sql: &str,
    limit: Option<u64>,
) -> Result<(ExecSummary, Vec<Column>, Vec<Vec<Value>>), Error> {
    let (sink, mut rx) = RowSink::channel(limit);
    let collector = tokio::spawn(async move {
        let (mut cols, mut rows) = (Vec::new(), Vec::new());
        while let Some(ev) = rx.recv().await {
            match ev {
                ResultEvent::Columns(c) => cols = c,
                ResultEvent::Rows(r) => rows.extend(r.into_iter().map(Vec::from)),
                ResultEvent::ColumnsAdded(_) | ResultEvent::Message(_) => {}
            }
        }
        (cols, rows)
    });
    let summary = conn.execute(sql, sink).await?;
    let (cols, rows) = collector.await.expect("collector");
    Ok((summary, cols, rows))
}

#[tokio::test]
async fn select_streams_typed_values() {
    let conn = memory().await;
    let (summary, cols, rows) = run(&conn, "SELECT * FROM users ORDER BY id", None)
        .await
        .expect("select");
    assert!(summary.has_result_set);
    assert_eq!(summary.rows, 3);
    assert_eq!(cols[0], Column::new("id", "INTEGER"));
    assert_eq!(cols[2].type_name, "BOOLEAN");
    assert_eq!(rows[0][0], Value::Int(1));
    assert_eq!(rows[0][1], Value::text("a@x.dev"));
    assert_eq!(rows[0][2], Value::Bool(true));
    assert_eq!(rows[0][3], Value::Date("1990-01-02".into()));
    assert_eq!(rows[0][4], Value::Bytes(vec![0xca, 0xfe].into()));
    assert_eq!(rows[1][3], Value::Null);
}

#[tokio::test]
async fn limit_truncates() {
    let conn = memory().await;
    let (summary, _, rows) = run(&conn, "SELECT * FROM users", Some(2))
        .await
        .expect("select");
    assert!(summary.truncated);
    assert_eq!(rows.len(), 2);
}

#[tokio::test]
async fn dml_reports_affected_rows() {
    let conn = memory().await;
    let (summary, _, _) = run(&conn, "UPDATE users SET active = 1", None)
        .await
        .expect("update");
    assert!(!summary.has_result_set);
    assert_eq!(summary.rows_affected, Some(3));

    let (summary, cols, rows) = run(
        &conn,
        "INSERT INTO users (email) VALUES ('d@x.dev') RETURNING id",
        None,
    )
    .await
    .expect("insert returning");
    assert_eq!(cols[0].name, "id");
    assert_eq!(rows, vec![vec![Value::Int(4)]]);
    assert_eq!(summary.rows_affected, Some(1));
}

#[tokio::test]
async fn errors_are_reported() {
    let conn = memory().await;
    let err = run(&conn, "SELECT * FROM nope", None)
        .await
        .expect_err("missing table");
    assert!(err.to_string().contains("no such table"), "{err}");
}

#[tokio::test]
async fn catalog_tree() {
    let conn = memory().await;
    let root = conn.children(&ObjectPath::root()).await.expect("root");
    assert_eq!(root[0].name, "main");
    assert_eq!(root[0].kind, ObjectKind::Database);

    let main = ObjectPath::root().child(ObjectKind::Database, "main");
    let relations = conn.children(&main).await.expect("relations");
    let names: Vec<_> = relations
        .iter()
        .map(|e| (e.kind, e.name.as_str()))
        .collect();
    assert_eq!(
        names,
        vec![
            (ObjectKind::Table, "users"),
            (ObjectKind::View, "active_users")
        ]
    );

    let users = main.child(ObjectKind::Table, "users");
    let cols = conn.children(&users).await.expect("columns");
    assert_eq!(cols[0].name, "id");
    assert_eq!(cols[0].detail.as_deref(), Some("integer pk"));
    assert_eq!(cols[1].detail.as_deref(), Some("text not null"));
    let folder = cols.last().expect("indexes folder");
    assert_eq!(
        (folder.kind, folder.name.as_str()),
        (ObjectKind::Folder, "Indexes")
    );

    let idx = conn
        .children(&users.child(ObjectKind::Folder, "Indexes"))
        .await
        .expect("indexes");
    assert_eq!(idx[0].name, "users_email");
}

#[tokio::test]
async fn ddl_and_preview() {
    let conn = memory().await;
    let users = ObjectPath::root()
        .child(ObjectKind::Database, "main")
        .child(ObjectKind::Table, "users");
    let ddl = conn.ddl(&users).await.expect("ddl").expect("some ddl");
    assert!(ddl.starts_with("CREATE TABLE users"), "{ddl}");
    assert!(ddl.ends_with(';'));

    let preview = SqliteAdapter.preview_sql(&users, 10).expect("preview");
    let (_, _, rows) = run(&conn, &preview, None).await.expect("preview runs");
    assert_eq!(rows.len(), 3);
}

#[tokio::test]
async fn cancel_interrupts_long_query() {
    let conn = memory().await;
    let canceller = conn.canceller().expect("sqlite can cancel");
    let long = "WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM c) \
                SELECT count(*) FROM c";
    let task = {
        let conn = conn.clone();
        tokio::spawn(async move { run(&conn, long, None).await })
    };
    tokio::time::sleep(Duration::from_millis(100)).await;
    canceller.cancel().await.expect("cancel");
    let result = tokio::time::timeout(Duration::from_secs(5), task)
        .await
        .expect("query stops after cancel")
        .expect("task");
    assert!(matches!(result, Err(Error::Cancelled)), "{result:?}");
    // The connection is still usable afterwards.
    run(&conn, "SELECT 1", None)
        .await
        .expect("usable after cancel");
}

#[tokio::test]
async fn missing_file_is_not_created_by_default() {
    let dir = std::env::temp_dir().join(format!("tablecli-test-{}", std::process::id()));
    let path = dir.join("missing.db");
    let mut values = OptionValues::new();
    values.insert("path".into(), path.to_string_lossy().into_owned());
    let config =
        ConnectConfig::new(SqliteAdapter.options(), values, BTreeMap::new()).expect("config");
    let err = SqliteAdapter.connect(config).await.expect_err("missing");
    assert!(err.to_string().contains("does not exist"));
    assert!(!path.exists());
}

/// Rows affected is the statement's own count: not what its triggers or
/// foreign-key actions changed, and nothing carried over from an earlier
/// statement.
#[tokio::test]
async fn rows_affected_is_the_statements_own_count() {
    let conn = open(":memory:").await;
    for sql in [
        "PRAGMA foreign_keys = ON",
        "CREATE TABLE t (id INTEGER PRIMARY KEY, v TEXT)",
        "CREATE TABLE log (what TEXT)",
        "CREATE TRIGGER t_upd AFTER UPDATE ON t BEGIN \
           INSERT INTO log VALUES ('a'), ('b'); END",
        "CREATE TRIGGER t_ins AFTER INSERT ON t BEGIN \
           INSERT INTO log VALUES ('i'); END",
        "CREATE TABLE parent (id INTEGER PRIMARY KEY)",
        "CREATE TABLE child (pid INTEGER REFERENCES parent(id) ON DELETE CASCADE)",
        "INSERT INTO parent VALUES (1), (2)",
        "INSERT INTO child VALUES (1), (1), (1), (2)",
    ] {
        run(&conn, sql, None).await.expect(sql);
    }
    let affected = |sql: &'static str| {
        let conn = conn.clone();
        async move {
            let (s, _, _) = run(&conn, sql, None).await.expect(sql);
            s.rows_affected
        }
    };
    // Each inserted row also inserts one into `log`.
    assert_eq!(
        affected("INSERT INTO t VALUES (1, 'x'), (2, 'y')").await,
        Some(2)
    );
    // The trigger inserts two rows elsewhere.
    assert_eq!(affected("UPDATE t SET v = 'z' WHERE id = 1").await, Some(1));
    // The cascade deletes three children.
    assert_eq!(affected("DELETE FROM parent WHERE id = 1").await, Some(1));
    assert_eq!(affected("DELETE FROM parent WHERE id = 99").await, None);
    // Statements that change nothing don't repeat an earlier count.
    assert_eq!(affected("CREATE TABLE other (x)").await, None);
    let (s, _, rows) = run(&conn, "SELECT count(*) FROM log", None)
        .await
        .expect("select");
    assert_eq!(rows, vec![vec![Value::Int(4)]]);
    assert_eq!(s.rows_affected, None);

    // RETURNING: the rows it returns, and its own count.
    let (s, _, rows) = run(
        &conn,
        "INSERT INTO t VALUES (3, 'r'), (4, 's') RETURNING id",
        None,
    )
    .await
    .expect("returning");
    assert_eq!(rows, vec![vec![Value::Int(3)], vec![Value::Int(4)]]);
    assert_eq!(s.rows_affected, Some(2));
    // Stopped at the row limit: SQLite makes every change on the first step.
    let (s, _, rows) = run(
        &conn,
        "INSERT INTO t VALUES (5, 'r'), (6, 's'), (7, 't') RETURNING id",
        Some(1),
    )
    .await
    .expect("returning, limited");
    assert_eq!(rows.len(), 1);
    assert!(s.truncated);
    assert_eq!(s.rows_affected, Some(3));
}

/// The connection says whether a transaction is open after each statement,
/// also when SQLite ended one by itself: a cancelled INSERT inside a
/// transaction rolls all of it back (26.2).
#[tokio::test]
async fn says_whether_a_transaction_is_open() {
    let conn = memory().await;
    let open = || conn.transaction_open();
    run(&conn, "SELECT 1", None).await.expect("select");
    assert_eq!(open(), Some(false));
    run(&conn, "BEGIN", None).await.expect("begin");
    assert_eq!(open(), Some(true));
    run(&conn, "SELECT * FROM nope", None)
        .await
        .expect_err("an error keeps the transaction");
    assert_eq!(open(), Some(true));
    run(&conn, "COMMIT", None).await.expect("commit");
    assert_eq!(open(), Some(false));
    // A savepoint outside a transaction opens one; its release ends it.
    run(&conn, "SAVEPOINT a", None).await.expect("savepoint");
    assert_eq!(open(), Some(true));
    run(&conn, "RELEASE a", None).await.expect("release");
    assert_eq!(open(), Some(false));

    run(&conn, "BEGIN IMMEDIATE", None).await.expect("begin");
    run(&conn, "INSERT INTO users (email) VALUES ('d@x.dev')", None)
        .await
        .expect("insert");
    let canceller = conn.canceller().expect("sqlite can cancel");
    let long = "INSERT INTO users (email) WITH RECURSIVE c(x) AS \
                (SELECT 1 UNION ALL SELECT x + 1 FROM c) SELECT 'e' || x FROM c";
    let task = {
        let conn = conn.clone();
        tokio::spawn(async move { run(&conn, long, None).await })
    };
    tokio::time::sleep(Duration::from_millis(200)).await;
    canceller.cancel().await.expect("cancel");
    let result = tokio::time::timeout(Duration::from_secs(5), task)
        .await
        .expect("stops after cancel")
        .expect("task");
    assert!(matches!(result, Err(Error::Cancelled)), "{result:?}");
    assert_eq!(open(), Some(false), "SQLite rolled the transaction back");
    let (_, _, rows) = run(&conn, "SELECT count(*) FROM users", None)
        .await
        .expect("count");
    assert_eq!(rows, vec![vec![Value::Int(3)]], "nothing of it is left");
}

/// Keys as the core reads them: a key of two columns declared in another
/// order than the primary key it references, the same key written
/// `REFERENCES t` without columns (the primary key, in its order, not the
/// columns' order), and a database attached with tables of the same names
/// but other keys, which are not mixed in.
#[tokio::test]
async fn keys_of_several_columns() {
    use tablecli_core::{Dialect, IncomingKey, referencing, table_info};
    let conn = open(":memory:").await;
    for sql in [
        // Columns in one order, the primary key in the other.
        "CREATE TABLE products (sku TEXT, region TEXT, name TEXT, PRIMARY KEY (region, sku))",
        "CREATE TABLE order_lines (id INTEGER PRIMARY KEY, sku TEXT, region TEXT, \
         FOREIGN KEY (sku, region) REFERENCES products (sku, region))",
        "CREATE TABLE returns (id INTEGER PRIMARY KEY, region TEXT, sku TEXT, \
         FOREIGN KEY (region, sku) REFERENCES products)",
        "ATTACH ':memory:' AS other",
        "CREATE TABLE other.products (sku TEXT PRIMARY KEY, name TEXT)",
        "CREATE TABLE other.order_lines (id INTEGER PRIMARY KEY, \
         sku TEXT REFERENCES products (sku), region TEXT)",
    ] {
        run(&conn, sql, None).await.expect(sql);
    }
    let table = |db: &str, name: &str| {
        ObjectPath::root()
            .child(ObjectKind::Database, db)
            .child(ObjectKind::Table, name)
    };
    let keys = async |db: &str, name: &str| -> Vec<String> {
        table_info(conn.as_ref(), Dialect::Sqlite, &table(db, name))
            .await
            .expect("structure")
            .expect("a table")
            .foreign_keys
            .iter()
            .map(|k| {
                assert_eq!(k.ref_schema, None);
                format!(
                    "({}) -> {}({})",
                    k.columns.join(", "),
                    k.ref_table,
                    k.ref_columns.join(", ")
                )
            })
            .collect()
    };
    assert_eq!(
        keys("main", "order_lines").await,
        ["(sku, region) -> products(sku, region)"]
    );
    assert_eq!(
        keys("main", "returns").await,
        ["(region, sku) -> products(region, sku)"]
    );
    assert_eq!(
        keys("other", "order_lines").await,
        ["(sku) -> products(sku)"]
    );

    let incoming = async |db: &str, name: &str| -> Vec<IncomingKey> {
        referencing(conn.as_ref(), Dialect::Sqlite, &table(db, name))
            .await
            .expect("incoming")
    };
    let key = |table: &str, columns: &[&str], refs: &[&str]| IncomingKey {
        schema: None,
        table: table.to_owned(),
        columns: columns.iter().map(|c| (*c).to_owned()).collect(),
        ref_columns: refs.iter().map(|c| (*c).to_owned()).collect(),
    };
    assert_eq!(
        incoming("main", "products").await,
        [
            key("order_lines", &["sku", "region"], &["sku", "region"]),
            // Without columns: the primary key, filled in when the row is known.
            key("returns", &["region", "sku"], &[]),
        ]
    );
    assert_eq!(
        incoming("other", "products").await,
        [key("order_lines", &["sku"], &["sku"])]
    );
}

/// A schema diff's script, run: two databases read as core reads them
/// (`table_info`), compared, and the script run on the left one makes it
/// the right one, but for what it leaves commented out (data it would
/// lose); running those too leaves nothing to tell them apart.
#[tokio::test]
async fn a_schema_diff_script_makes_one_database_the_other() {
    use tablecli_core::schema_diff::{Snapshot, StepKind, diff, script};
    use tablecli_core::{Dialect, split_statements, table_info};
    let conn = open(":memory:").await;
    for sql in [
        "ATTACH ':memory:' AS r",
        // The left side.
        "CREATE TABLE users (id INTEGER PRIMARY KEY, email TEXT, legacy TEXT)",
        "CREATE INDEX users_email ON users(email)",
        "CREATE TABLE orders (id INTEGER PRIMARY KEY, total INT)",
        "CREATE TABLE old_table (x INT)",
        "INSERT INTO users (email, legacy) VALUES ('a@x.dev', 'l')",
        // The right side.
        "CREATE TABLE r.users (id INTEGER PRIMARY KEY, email TEXT, name TEXT DEFAULT 'anon')",
        "CREATE UNIQUE INDEX r.users_email ON users(email)",
        "CREATE INDEX r.users_name ON users(name)",
        "CREATE TRIGGER r.users_touch AFTER INSERT ON users BEGIN SELECT 1; END",
        "CREATE TABLE r.orders (id INTEGER PRIMARY KEY, total INT)",
        // Named so that it sorts before the table its key points to.
        "CREATE TABLE r.a_tags (id INTEGER PRIMARY KEY, item_id INT REFERENCES items(id))",
        "CREATE TABLE r.items (id INTEGER PRIMARY KEY, \
         order_id INT REFERENCES orders(id), sku TEXT NOT NULL UNIQUE)",
        "CREATE TABLE r.kv (k TEXT PRIMARY KEY, v TEXT) WITHOUT ROWID",
    ] {
        run(&conn, sql, None).await.expect(sql);
    }
    let snapshot = async |db: &str| -> Snapshot {
        let (_, _, rows) = run(
            &conn,
            &format!(
                "SELECT name FROM {db}.sqlite_master WHERE type = 'table' \
                 AND name NOT LIKE 'sqlite_%' ORDER BY name"
            ),
            None,
        )
        .await
        .expect("tables");
        let mut tables = Vec::new();
        for r in rows {
            let name = r[0].to_string();
            let path = ObjectPath::root()
                .child(ObjectKind::Database, db)
                .child(ObjectKind::Table, &name);
            let info = table_info(conn.as_ref(), Dialect::Sqlite, &path)
                .await
                .expect("structure")
                .expect("a table");
            tables.push((name, info));
        }
        Snapshot::new(db, tables)
    };
    let right = snapshot("r").await;
    let d = diff(&snapshot("main").await, &right);
    assert_eq!(d.counts().total(), 5, "{d:#?}");
    let s = script(&d, Dialect::Sqlite).expect("a script");
    assert_eq!(s.counts().cannot, 0, "{:#?}", s.steps);
    // The rendered text, as the editor would run it.
    let text = s.render();
    for st in split_statements(&text, Dialect::Sqlite) {
        run(&conn, st.text(&text), None)
            .await
            .unwrap_or_else(|e| panic!("{}: {e}", st.text(&text)));
    }
    let after = diff(&snapshot("main").await, &right);
    let left_over: Vec<(String, usize)> = after
        .tables
        .iter()
        .map(|t| (t.name.clone(), t.counts().total()))
        .collect();
    assert_eq!(
        left_over,
        [("old_table".to_owned(), 0), ("users".to_owned(), 1)],
        "{after:#?}"
    );
    // The rows are still there.
    let (_, _, rows) = run(&conn, "SELECT email, legacy, name FROM users", None)
        .await
        .expect("rows");
    assert_eq!(
        rows,
        [vec![
            Value::text("a@x.dev"),
            Value::text("l"),
            Value::text("anon")
        ]]
    );
    // What was left commented out finishes it.
    for st in &s.steps {
        if let StepKind::Commented { sql, .. } = &st.kind {
            run(&conn, sql, None).await.expect(sql);
        }
    }
    assert!(diff(&snapshot("main").await, &right).is_empty());
}

/// A schema diff's side read off SQLite: `main` and an attached database
/// found by name, their tables read with their structure, and the two
/// compared.
#[tokio::test]
async fn schema_diff_sides_of_attached_databases() {
    use std::sync::atomic::AtomicBool;
    use tablecli_core::Dialect;
    use tablecli_core::schema_diff::{Status, diff, find_schema, only_schema, read_snapshot};
    let conn = open(":memory:").await;
    for sql in [
        "CREATE TABLE users (id INTEGER PRIMARY KEY, email TEXT NOT NULL)",
        "CREATE TABLE legacy (id INTEGER)",
        "ATTACH ':memory:' AS next",
        "CREATE TABLE next.users (id INTEGER PRIMARY KEY, email TEXT, name TEXT)",
        "CREATE INDEX next.users_name ON users(name)",
        "CREATE TABLE next.audit (at TEXT)",
    ] {
        run(&conn, sql, None).await.expect(sql);
    }
    let d = Dialect::Sqlite;
    let main = find_schema(conn.as_ref(), d, "main").await.expect("main");
    let next = find_schema(conn.as_ref(), d, "NEXT")
        .await
        .expect("case folded");
    assert_eq!(next.find(ObjectKind::Database), Some("next"));
    let e = find_schema(conn.as_ref(), d, "nope")
        .await
        .expect_err("unknown");
    assert!(e.to_string().contains("there are: main, next"), "{e}");
    let e = only_schema(conn.as_ref()).await.expect_err("two");
    assert!(e.to_string().contains("main, next"), "{e}");
    let never = AtomicBool::new(false);
    let mut seen = Vec::new();
    let left = read_snapshot(conn.as_ref(), d, &main, &never, |a, b| seen.push((a, b)))
        .await
        .expect("main read");
    assert_eq!(seen, [(0, 2), (1, 2), (2, 2)]);
    assert!(left.problems.is_empty());
    let right = read_snapshot(conn.as_ref(), d, &next, &never, |_, _| {})
        .await
        .expect("next read");
    assert_eq!(left.snapshot.schema, "main");
    assert_eq!(right.snapshot.schema, "next");
    let out = diff(&left.snapshot, &right.snapshot);
    let marks: Vec<(&str, Status)> = out
        .tables
        .iter()
        .map(|t| (t.name.as_str(), t.status()))
        .collect();
    assert_eq!(
        marks,
        [
            ("audit", Status::Added),
            ("legacy", Status::Removed),
            ("users", Status::Changed)
        ]
    );
    let users = out.table("users").expect("users");
    assert_eq!(users.changes.columns.len(), 2, "{:?}", users.changes);
    assert_eq!(users.changes.indexes.len(), 1);
}
