//! Integration tests against a real MySQL or MariaDB server: a container when
//! Docker is running (`TABLECLI_TEST_MYSQL_IMAGE=mariadb:11` for MariaDB), or
//! `TABLECLI_TEST_MYSQL_URL` (e.g. `mysql://root:pw@127.0.0.1:3306/test`);
//! skipped otherwise. See `tablecli-testdb`. Each test uses its own database.

use std::sync::Arc;
use std::time::Duration;

use tablecli_core::{
    Adapter, Column, ConnectConfig, Connection, Error, ExecSummary, ObjectKind, ObjectPath,
    ResultEvent, RowSink, Value,
};
use tablecli_mysql::MySqlAdapter;
use tablecli_testdb::TestDb;

async fn connect() -> Option<(TestDb, Arc<dyn Connection>)> {
    let db = tablecli_testdb::mysql().await?;
    let conn = tablecli_testdb::eventually(|| async {
        let parsed = MySqlAdapter.parse_target(&db.url).expect("valid test URL");
        let config = ConnectConfig::new(MySqlAdapter.options(), parsed.values, parsed.secrets)
            .expect("config");
        MySqlAdapter.connect(config).await
    })
    .await;
    Some((db, conn))
}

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
            }
        }
        (cols, rows)
    });
    let summary = conn.execute(sql, sink).await?;
    let (cols, rows) = collector.await.expect("collector");
    Ok((summary, cols, rows))
}

async fn fresh_db(conn: &Arc<dyn Connection>, test: &str) -> String {
    let db = format!("tablecli_test_{test}_{}", std::process::id());
    run(conn, &format!("DROP DATABASE IF EXISTS {db}"), None)
        .await
        .expect("drop");
    run(conn, &format!("CREATE DATABASE {db}"), None)
        .await
        .expect("create");
    db
}

#[tokio::test]
async fn types_dml_and_limits() {
    let Some((_db, conn)) = connect().await else {
        return;
    };
    let db = fresh_db(&conn, "types").await;
    run(
        &conn,
        &format!(
            "CREATE TABLE {db}.t (id INT UNSIGNED AUTO_INCREMENT PRIMARY KEY, \
             name VARCHAR(20) NOT NULL, price DECIMAL(10,2), at DATETIME, \
             doc JSON, raw VARBINARY(4))"
        ),
        None,
    )
    .await
    .expect("create table");
    let (s, _, _) = run(
        &conn,
        &format!(
            "INSERT INTO {db}.t (name, price, at, doc, raw) VALUES \
             ('a', 12.50, '2026-11-09 16:15:00', '{{\"k\": 1}}', 0xCAFE), ('b', NULL, NULL, NULL, NULL)"
        ),
        None,
    )
    .await
    .expect("insert");
    assert_eq!(s.rows_affected, Some(2));

    let (_, cols, rows) = run(&conn, &format!("SELECT * FROM {db}.t ORDER BY id"), None)
        .await
        .expect("select");
    assert_eq!(cols[2].type_name, "decimal");
    assert_eq!(rows[0][0], Value::Int(1));
    assert_eq!(rows[0][1], Value::text("a"));
    assert_eq!(rows[0][2], Value::Decimal("12.50".into()));
    assert_eq!(rows[0][3], Value::Timestamp("2026-11-09 16:15:00".into()));
    // MySQL reports a JSON column type; MariaDB's JSON is an alias for
    // LONGTEXT, so its values arrive as text.
    assert!(
        matches!(&rows[0][4], Value::Json(_))
            || matches!(&rows[0][4], Value::Text(t) if t.contains("\"k\"")),
        "{:?}",
        rows[0][4]
    );
    assert_eq!(rows[0][5], Value::Bytes(vec![0xca, 0xfe].into()));
    assert_eq!(rows[1][2], Value::Null);

    let (s, _, rows) = run(&conn, &format!("SELECT * FROM {db}.t"), Some(1))
        .await
        .expect("limit");
    assert!(s.truncated);
    assert_eq!(rows.len(), 1);
    run(&conn, "SELECT 1", None)
        .await
        .expect("usable after early stop");
    run(&conn, &format!("DROP DATABASE {db}"), None)
        .await
        .expect("cleanup");
}

#[tokio::test]
async fn catalog_and_ddl() {
    let Some((_db, conn)) = connect().await else {
        return;
    };
    let db = fresh_db(&conn, "catalog").await;
    run(&conn, &format!("CREATE TABLE {db}.users (id INT PRIMARY KEY, email VARCHAR(50) NOT NULL, UNIQUE KEY email_u (email))"), None)
        .await
        .expect("table");
    run(
        &conn,
        &format!("CREATE VIEW {db}.v AS SELECT id FROM {db}.users"),
        None,
    )
    .await
    .expect("view");

    let root = conn.children(&ObjectPath::root()).await.expect("databases");
    assert!(root.iter().any(|e| e.name == db));
    let dp = ObjectPath::root().child(ObjectKind::Database, db.clone());
    let rels = conn.children(&dp).await.expect("relations");
    let names: Vec<_> = rels.iter().map(|e| (e.kind, e.name.as_str())).collect();
    assert_eq!(
        names,
        vec![(ObjectKind::Table, "users"), (ObjectKind::View, "v")]
    );
    let users = dp.child(ObjectKind::Table, "users");
    let cols = conn.children(&users).await.expect("columns");
    // MariaDB keeps display widths: `int(11)`.
    let detail = cols[0].detail.as_deref().unwrap_or_default();
    assert!(
        detail == "int pk not null" || detail == "int(11) pk not null",
        "{detail}"
    );
    let idx = conn
        .children(&users.child(ObjectKind::Folder, "Indexes"))
        .await
        .expect("indexes");
    let idx: Vec<_> = idx
        .iter()
        .map(|e| (e.name.as_str(), e.detail.as_deref()))
        .collect();
    assert_eq!(
        idx,
        vec![("email_u", Some("unique")), ("PRIMARY", Some("primary"))]
    );
    let ddl = conn.ddl(&users).await.expect("ddl").expect("some");
    assert!(ddl.starts_with("CREATE TABLE `users`"), "{ddl}");
    run(&conn, &format!("DROP DATABASE {db}"), None)
        .await
        .expect("cleanup");
}

#[tokio::test]
async fn cancel_kills_query() {
    let Some((_db, conn)) = connect().await else {
        return;
    };
    let canceller = conn.canceller().expect("cancel");
    let task = {
        let conn = conn.clone();
        tokio::spawn(async move { run(&conn, "SELECT SLEEP(30)", None).await })
    };
    tokio::time::sleep(Duration::from_millis(300)).await;
    canceller.cancel().await.expect("kill");
    let result = tokio::time::timeout(Duration::from_secs(5), task)
        .await
        .expect("stops")
        .expect("task");
    // MySQL reports an interrupted SLEEP() as a normal row with value 1 rather
    // than an error; either outcome means the statement stopped.
    assert!(
        result.is_ok() || matches!(result, Err(Error::Cancelled)),
        "{result:?}"
    );
    run(&conn, "SELECT 1", None)
        .await
        .expect("usable after kill");
}

#[tokio::test]
async fn read_only_option_refuses_writes() {
    let Some(db) = tablecli_testdb::mysql().await else {
        return;
    };
    let conn = tablecli_testdb::eventually(|| async {
        let mut parsed = MySqlAdapter.parse_target(&db.url).expect("valid test URL");
        parsed
            .values
            .insert(tablecli_core::READ_ONLY_OPTION.into(), "true".into());
        let config = ConnectConfig::new(MySqlAdapter.options(), parsed.values, parsed.secrets)
            .expect("config");
        MySqlAdapter.connect(config).await
    })
    .await;
    run(&conn, "SELECT 1", None).await.expect("reads work");
    let err = run(&conn, "CREATE DATABASE tablecli_ro_check", None)
        .await
        .expect_err("read-only");
    assert!(err.to_string().to_lowercase().contains("read"), "{err}");
}

async fn try_connect(url: &str) -> Result<Arc<dyn Connection>, Error> {
    let parsed = MySqlAdapter.parse_target(url).expect("valid test URL");
    let config =
        ConnectConfig::new(MySqlAdapter.options(), parsed.values, parsed.secrets).expect("config");
    MySqlAdapter.connect(config).await
}

/// A one-row `SHOW … LIKE` value as text.
async fn status(conn: &Arc<dyn Connection>, sql: &str) -> String {
    let (_, _, rows) = run(conn, sql, None).await.expect(sql);
    rows.first()
        .and_then(|r| r.get(1))
        .map(ToString::to_string)
        .unwrap_or_default()
}

/// `tls=prefer` reports what it got, and retries in plain text only when
/// TLS itself fails: an authentication error is one attempt, never a
/// second one without encryption.
#[tokio::test]
async fn prefer_reports_tls_and_never_retries_after_an_auth_error() {
    use tablecli_core::Encryption;
    let Some((db, conn)) = connect().await else {
        return;
    };
    let prefer = db.url.replace("tls=disable", "tls=prefer");
    assert_ne!(prefer, db.url, "the test URL sets tls=disable");
    let encrypted = try_connect(&prefer).await.expect("prefer connects");
    let cipher = status(&encrypted, "SHOW SESSION STATUS LIKE 'Ssl_cipher'").await;
    let expected = if cipher.is_empty() || cipher == "NULL" {
        Encryption::None
    } else {
        Encryption::Unverified
    };
    assert_eq!(
        encrypted.transport().map(|t| t.encryption),
        Some(expected),
        "cipher {cipher:?}"
    );
    let plain = try_connect(&db.url).await.expect("disable connects");
    assert_eq!(
        plain.transport().map(|t| t.encryption),
        Some(Encryption::None)
    );

    // Each attempt the server refuses counts once in Aborted_connects.
    let wrong = prefer.replacen(":tablecli@", ":wrong-password@", 1);
    assert_ne!(wrong, prefer);
    let before: u64 = status(&conn, "SHOW GLOBAL STATUS LIKE 'Aborted_connects'")
        .await
        .parse()
        .expect("a count");
    let err = try_connect(&wrong).await.expect_err("refused");
    assert!(err.to_string().contains("Access denied"), "{err}");
    let after: u64 = status(&conn, "SHOW GLOBAL STATUS LIKE 'Aborted_connects'")
        .await
        .parse()
        .expect("a count");
    if expected == Encryption::Unverified {
        // Over TLS, refused, and not tried again in plain text.
        assert_eq!(after - before, 1, "one attempt, no plain-text retry");
    } else {
        // A server without TLS: the TLS attempt itself fails first.
        assert!(after - before <= 2);
    }
}
