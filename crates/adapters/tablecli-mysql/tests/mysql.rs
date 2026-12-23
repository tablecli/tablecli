//! Integration tests against a real MySQL or MariaDB server: a container when
//! Docker is running (`TABLECLI_TEST_MYSQL_IMAGE=mariadb:11` for MariaDB), or
//! `TABLECLI_TEST_MYSQL_URL` (e.g. `mysql://root:pw@127.0.0.1:3306/test`);
//! skipped otherwise. See `tablecli-testdb`. Each test uses its own database.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use tablecli_core::{
    Adapter, Column, ConnectConfig, Connection, Error, ExecSummary, ObjectKind, ObjectPath,
    ResultEvent, RowSink, Value,
};
use tablecli_mysql::MySqlAdapter;
use tablecli_testdb::TestDb;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;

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
                ResultEvent::ColumnsAdded(_) | ResultEvent::Message(_) => {}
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

/// Bytes the server has sent on the session that runs statements.
async fn bytes_sent(conn: &Arc<dyn Connection>) -> u64 {
    let (_, _, rows) = run(conn, "SHOW SESSION STATUS LIKE 'Bytes_sent'", None)
        .await
        .expect("status");
    match &rows[0][1] {
        Value::Text(v) => v.parse().expect("a number"),
        other => panic!("Bytes_sent: {other:?}"),
    }
}

/// The number in a one-row, one-column result.
async fn number(conn: &Arc<dyn Connection>, sql: &str, limit: Option<u64>) -> i64 {
    let (_, _, rows) = run(conn, sql, limit).await.expect(sql);
    match &rows[0][0] {
        Value::Int(n) => *n,
        Value::UInt(n) => i64::try_from(*n).expect("small"),
        Value::Decimal(n) | Value::Text(n) => n.parse().expect("a number"),
        other => panic!("{sql}: {other:?}"),
    }
}

#[tokio::test]
async fn a_row_limit_stops_the_server_and_changes_no_answer() {
    let Some((_db, conn)) = connect().await else {
        return;
    };
    let db = fresh_db(&conn, "limit").await;
    for sql in [
        format!("CREATE TABLE {db}.d (n INT)"),
        format!("INSERT INTO {db}.d VALUES (0),(1),(2),(3),(4),(5),(6),(7),(8),(9)"),
        format!("CREATE TABLE {db}.big (id INT PRIMARY KEY, pad CHAR(50) NOT NULL)"),
        format!(
            "INSERT INTO {db}.big SELECT a.n + 10*b.n + 100*c.n + 1000*e.n + 10000*f.n, 'x' \
             FROM {db}.d a, {db}.d b, {db}.d c, {db}.d e, {db}.d f"
        ),
        format!("CREATE TABLE {db}.t (id INT PRIMARY KEY)"),
        format!("INSERT INTO {db}.t SELECT id + 1 FROM {db}.big WHERE id < 100"),
        format!("CREATE TABLE {db}.t2 (id INT)"),
        format!("CREATE PROCEDURE {db}.p() SELECT id FROM {db}.t"),
        format!(
            "CREATE PROCEDURE {db}.counted() BEGIN \
               DECLARE done INT DEFAULT 0; DECLARE n INT DEFAULT 0; DECLARE x INT; \
               DECLARE c CURSOR FOR SELECT id FROM {db}.t; \
               DECLARE CONTINUE HANDLER FOR NOT FOUND SET done = 1; \
               OPEN c; l: LOOP FETCH c INTO x; IF done THEN LEAVE l; END IF; \
               SET n = n + 1; END LOOP; CLOSE c; SELECT n; END"
        ),
    ] {
        run(&conn, &sql, None).await.expect(&sql);
    }

    // A limited read of 100,000 rows: the server sends the limit plus one,
    // not the table (about 1.2 MB).
    let before = bytes_sent(&conn).await;
    let (s, _, rows) = run(&conn, &format!("SELECT * FROM {db}.big"), Some(100))
        .await
        .expect("limited");
    let sent = bytes_sent(&conn).await - before;
    assert!(s.truncated);
    assert_eq!(rows.len(), 100);
    assert!(sent < 100_000, "{sent} bytes sent for 100 rows");
    // Without a limit, everything (the session's cap is set back).
    let (s, _, rows) = run(&conn, &format!("SELECT * FROM {db}.big"), None)
        .await
        .expect("unlimited");
    assert!(!s.truncated);
    assert_eq!(rows.len(), 100_000);

    // The probe: exactly the limit isn't truncated, one fewer is.
    let all = format!("SELECT id FROM {db}.t");
    let (s, _, rows) = run(&conn, &all, Some(100)).await.expect("exact");
    assert!(!s.truncated);
    assert_eq!(rows.len(), 100);
    let (s, _, rows) = run(&conn, &all, Some(99)).await.expect("one fewer");
    assert!(s.truncated);
    assert_eq!(rows.len(), 99);
    let (s, _, rows) = run(&conn, &format!("{all} UNION ALL {all}"), Some(5))
        .await
        .expect("union");
    assert!(s.truncated);
    assert_eq!(rows.len(), 5);
    // A LIMIT of the statement's own, below and above the row limit.
    let (s, _, rows) = run(&conn, &format!("{all} LIMIT 3"), Some(5))
        .await
        .expect("limit below");
    assert!(!s.truncated);
    assert_eq!(rows.len(), 3);
    let (s, _, rows) = run(&conn, &format!("{all} LIMIT 50"), Some(5))
        .await
        .expect("limit above");
    assert!(s.truncated);
    assert_eq!(rows.len(), 5);

    // Answers don't change: subqueries, aggregates, procedures.
    let count = format!("SELECT COUNT(*) FROM (SELECT id FROM {db}.t) q");
    assert_eq!(number(&conn, &count, Some(5)).await, 100);
    let scalar = format!("SELECT (SELECT COUNT(*) FROM (SELECT id FROM {db}.t) a)");
    assert_eq!(number(&conn, &scalar, Some(5)).await, 100);
    let call = format!("CALL {db}.counted()");
    assert_eq!(number(&conn, &call, Some(5)).await, 100);
    let (s, _, rows) = run(&conn, &format!("CALL {db}.p()"), Some(5))
        .await
        .expect("call limited");
    assert!(s.truncated);
    assert_eq!(rows.len(), 5);
    let (_, _, rows) = run(&conn, &format!("CALL {db}.p()"), None)
        .await
        .expect("call");
    assert_eq!(rows.len(), 100);

    // DML is never limited, also right after a capped read: the session
    // keeps its cap while an `INSERT`, `UPDATE`, `DELETE` or `REPLACE`
    // runs, which it has no effect on.
    for (sql, affected) in [
        (format!("INSERT INTO {db}.t2 SELECT id FROM {db}.t"), 100),
        (format!("UPDATE {db}.t2 SET id = id + 1000"), 100),
        (format!("DELETE FROM {db}.t2 WHERE id > 1000"), 100),
        (format!("REPLACE INTO {db}.t2 SELECT id FROM {db}.t"), 100),
        (
            format!("CREATE TABLE {db}.t3 AS SELECT id FROM {db}.t"),
            100,
        ),
    ] {
        let (s, _, rows) = run(&conn, &all, Some(5)).await.expect("capped");
        assert!(s.truncated);
        assert_eq!(rows.len(), 5);
        let (s, _, _) = run(&conn, &sql, Some(5)).await.expect(&sql);
        assert_eq!(s.rows_affected, Some(affected), "{sql}");
    }
    assert_eq!(
        number(&conn, &format!("SELECT COUNT(*) FROM {db}.t3"), Some(5)).await,
        100
    );

    // The cap is for rows sent to the client. A file the server writes
    // gets every row (with the cap it got the limit plus one), where the
    // server may write files at all.
    let dir = match run(&conn, "SELECT @@secure_file_priv", None).await {
        Ok((_, _, rows)) => match rows.first().and_then(|r| r.first()) {
            Some(Value::Text(d)) if !d.is_empty() => format!("{}/", d.trim_end_matches('/')),
            _ => "/tmp/".to_owned(),
        },
        Err(_) => "/tmp/".to_owned(),
    };
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let file = format!("{dir}{db}_{stamp}.txt");
    run(&conn, &all, Some(5)).await.expect("capped");
    match run(&conn, &format!("{all} INTO OUTFILE '{file}'"), Some(5)).await {
        Ok(_) => {
            run(&conn, &format!("CREATE TABLE {db}.loaded (id INT)"), None)
                .await
                .expect("table");
            let load = format!("LOAD DATA INFILE '{file}' INTO TABLE {db}.loaded");
            let (s, _, _) = run(&conn, &load, None).await.expect("load");
            assert_eq!(s.rows_affected, Some(100), "rows in the server's file");
        }
        Err(e) => eprintln!("the server writes no files here ({e}): not checked"),
    }
    // A plan is the statement's own, without a `Limit` from the row limit
    // (`FORMAT=TREE` is MySQL's; MariaDB doesn't have it).
    run(&conn, &all, Some(5)).await.expect("capped");
    let plan = format!("EXPLAIN FORMAT=TREE {all} ORDER BY id");
    if let Ok((_, _, rows)) = run(&conn, &plan, Some(5)).await {
        let plan = format!("{rows:?}");
        assert!(!plan.contains("Limit"), "{plan}");
    }
    // A locking read is read to its end, so it locks what it says.
    let (s, _, rows) = run(&conn, &format!("{all} FOR UPDATE"), Some(5))
        .await
        .expect("locking read");
    assert!(s.truncated);
    assert_eq!(rows.len(), 5);

    // The variable is the user's once a statement names it.
    run(&conn, "SET SESSION sql_select_limit = 3", Some(5))
        .await
        .expect("user's own");
    let (s, _, rows) = run(&conn, &all, Some(5)).await.expect("user's cap");
    assert!(!s.truncated);
    assert_eq!(rows.len(), 3);
    run(&conn, &format!("DROP DATABASE {db}"), None)
        .await
        .expect("cleanup");
}

/// A read that changes something for each row runs to its end under a row
/// limit, as it did before the limit was enforced on the server. One that
/// calls a function declared not to change anything is still stopped.
#[tokio::test]
async fn a_row_limit_does_not_cut_short_a_read_that_changes_something() {
    let Some((_db, conn)) = connect().await else {
        return;
    };
    let db = fresh_db(&conn, "effects").await;
    for sql in [
        format!("CREATE TABLE {db}.d (n INT)"),
        format!("INSERT INTO {db}.d VALUES (0),(1),(2),(3),(4),(5),(6),(7),(8),(9)"),
        format!("CREATE TABLE {db}.t (id INT PRIMARY KEY)"),
        format!("INSERT INTO {db}.t SELECT a.n + 10*b.n + 1 FROM {db}.d a, {db}.d b"),
        format!("CREATE TABLE {db}.big (id INT PRIMARY KEY, pad CHAR(50) NOT NULL)"),
        format!(
            "INSERT INTO {db}.big SELECT a.n + 10*b.n + 100*c.n + 1000*e.n, 'x' \
             FROM {db}.d a, {db}.d b, {db}.d c, {db}.d e"
        ),
        format!("CREATE TABLE {db}.seen (id INT)"),
        format!("CREATE FUNCTION {db}.twice(x INT) RETURNS INT DETERMINISTIC NO SQL RETURN x * 2"),
    ] {
        run(&conn, &sql, None).await.expect(&sql);
    }

    // A function declared not to change anything: stopped at the limit
    // (10,000 rows would be about 600 kB).
    let pure = format!("SELECT {db}.twice(id), pad FROM {db}.big");
    let before = bytes_sent(&conn).await;
    let (s, _, rows) = run(&conn, &pure, Some(5)).await.expect("pure function");
    let sent = bytes_sent(&conn).await - before;
    assert!(s.truncated);
    assert_eq!(rows.len(), 5);
    assert!(sent < 50_000, "{sent} bytes sent for 5 rows");

    // A function that writes, created after the names were read just above:
    // called for every row, though five are kept. (`DETERMINISTIC` is what
    // a server with a binary log asks for; it says nothing about writing.)
    let noted = format!(
        "CREATE FUNCTION {db}.noted(x INT) RETURNS INT DETERMINISTIC \
         BEGIN INSERT INTO {db}.seen VALUES (x); RETURN x; END"
    );
    run(&conn, &noted, None)
        .await
        .expect("a function that writes");
    let calls = format!("SELECT {db}.noted(id) FROM {db}.t");
    let (s, _, rows) = run(&conn, &calls, Some(5)).await.expect("stored function");
    assert!(s.truncated);
    assert_eq!(rows.len(), 5);
    let count = format!("SELECT COUNT(*) FROM {db}.seen");
    assert_eq!(number(&conn, &count, Some(5)).await, 100, "calls recorded");

    // A user variable assigned for each row.
    run(&conn, "SET @n = 0", Some(5)).await.expect("variable");
    let counting = format!("SELECT @n := @n + 1 FROM {db}.t");
    let (_, _, rows) = run(&conn, &counting, Some(5)).await.expect("assignment");
    assert_eq!(rows.len(), 5);
    assert_eq!(
        number(&conn, "SELECT @n", Some(5)).await,
        100,
        "assignments"
    );

    // A lock taken for each row.
    let locking = format!("SELECT GET_LOCK(CONCAT('tablecli_test_', id), 0) FROM {db}.t");
    let (_, _, rows) = run(&conn, &locking, Some(5)).await.expect("locks");
    assert_eq!(rows.len(), 5);
    let released = number(&conn, "SELECT RELEASE_ALL_LOCKS()", Some(5)).await;
    assert_eq!(released, 100, "locks taken");

    // And a plain read afterwards is stopped again.
    let before = bytes_sent(&conn).await;
    let plain = format!("SELECT * FROM {db}.big");
    let (s, _, rows) = run(&conn, &plain, Some(5)).await.expect("plain read");
    let sent = bytes_sent(&conn).await - before;
    assert!(s.truncated);
    assert_eq!(rows.len(), 5);
    assert!(sent < 50_000, "{sent} bytes sent for 5 rows");

    run(&conn, &format!("DROP DATABASE {db}"), None)
        .await
        .expect("cleanup");
}

/// Stands between the adapter and the server, and can hold back what the
/// server says on the connections opened after [`Forwarder::rest_is_side`]:
/// the adapter's side connection, whether it is open already or still to
/// be opened. The connection that runs statements is left alone.
struct Forwarder {
    port: u16,
    side: Arc<AtomicBool>,
    held: watch::Sender<bool>,
}

impl Forwarder {
    async fn start(host: String, port: u16) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.expect("bind");
        let local = listener.local_addr().expect("address").port();
        let side = Arc::new(AtomicBool::new(false));
        let (held, holding) = watch::channel(false);
        let later = side.clone();
        tokio::spawn(async move {
            while let Ok((client, _)) = listener.accept().await {
                let Ok(server) = TcpStream::connect((host.as_str(), port)).await else {
                    continue;
                };
                let holding = later.load(Ordering::SeqCst).then(|| holding.clone());
                let (from_client, to_client) = client.into_split();
                let (from_server, to_server) = server.into_split();
                tokio::spawn(pump(from_client, to_server, None));
                tokio::spawn(pump(from_server, to_client, holding));
            }
        });
        Forwarder {
            port: local,
            side,
            held,
        }
    }

    /// Connections accepted from now on are side connections.
    fn rest_is_side(&self) {
        self.side.store(true, Ordering::SeqCst);
    }

    fn hold(&self, hold: bool) {
        self.held.send_replace(hold);
    }
}

/// Copies one direction of a forwarded connection, waiting while `holding`
/// says so. Ends, closing its side, when either end is gone.
async fn pump(
    mut from: OwnedReadHalf,
    mut to: OwnedWriteHalf,
    mut holding: Option<watch::Receiver<bool>>,
) {
    let mut buf = vec![0; 16 * 1024];
    loop {
        let n = match from.read(&mut buf).await {
            Ok(n) if n > 0 => n,
            _ => return,
        };
        if let Some(holding) = holding.as_mut()
            && holding.wait_for(|held| !held).await.is_err()
        {
            return;
        }
        if to.write_all(&buf[..n]).await.is_err() {
            return;
        }
    }
}

/// When the stored functions' names don't come (the side connection is
/// stuck), a read that calls something doesn't wait for them: after three
/// seconds it runs without a cap, as if any call could change something.
/// The next one doesn't wait again, and once the side connection answers
/// the names are read again, on a new connection, and reads are capped.
#[tokio::test]
async fn a_read_does_not_wait_for_function_names_that_do_not_come() {
    let Some(server) = tablecli_testdb::mysql().await else {
        return;
    };
    let target = MySqlAdapter
        .parse_target(&server.url)
        .expect("valid test URL");
    let host = target.values.get("host").expect("a host").clone();
    let port = target
        .values
        .get("port")
        .map_or(3306, |p| p.parse().expect("a port"));
    let forwarder = Forwarder::start(host, port).await;
    let conn = tablecli_testdb::eventually(|| async {
        let mut parsed = MySqlAdapter
            .parse_target(&server.url)
            .expect("valid test URL");
        parsed.values.insert("host".into(), "127.0.0.1".into());
        parsed
            .values
            .insert("port".into(), forwarder.port.to_string());
        let config = ConnectConfig::new(MySqlAdapter.options(), parsed.values, parsed.secrets)
            .expect("config");
        MySqlAdapter.connect(config).await
    })
    .await;
    forwarder.rest_is_side();

    let db = fresh_db(&conn, "names").await;
    for sql in [
        format!("CREATE TABLE {db}.d (n INT)"),
        format!("INSERT INTO {db}.d VALUES (0),(1),(2),(3),(4),(5),(6),(7),(8),(9)"),
        format!("CREATE TABLE {db}.t (id INT PRIMARY KEY)"),
        format!("INSERT INTO {db}.t SELECT a.n + 10*b.n + 1 FROM {db}.d a, {db}.d b"),
        format!("CREATE TABLE {db}.seen (id INT)"),
        // Declared to change nothing, so a read that calls it is capped
        // when the names are known. The server doesn't hold a function to
        // what it declares: this one counts its calls.
        format!(
            "CREATE FUNCTION {db}.quiet(x INT) RETURNS INT DETERMINISTIC NO SQL \
             BEGIN INSERT INTO {db}.seen VALUES (x); RETURN x; END"
        ),
    ] {
        run(&conn, &sql, None).await.expect(&sql);
    }
    let calls = format!("SELECT {db}.quiet(id) FROM {db}.t");
    let count = format!("SELECT COUNT(*) FROM {db}.seen");

    // The names are read (this opens the side connection): capped.
    run(&conn, &calls, Some(5)).await.expect("names known");
    let known = number(&conn, &count, None).await;
    assert!(known < 20, "{known} calls with the names known");

    // The names are forgotten, and the side connection stops answering.
    let forget = format!("DROP FUNCTION IF EXISTS {db}.nothing");
    run(&conn, &forget, None).await.expect("forget");
    forwarder.hold(true);
    let started = Instant::now();
    let ran = tokio::time::timeout(Duration::from_secs(20), run(&conn, &calls, Some(5))).await;
    let waited = started.elapsed();
    let (s, _, rows) = ran
        .expect("the statement waited for names that don't come")
        .expect("names unknown");
    assert!(s.truncated);
    assert_eq!(rows.len(), 5);
    assert!(waited >= Duration::from_secs(3), "ran after {waited:?}");
    let unknown = number(&conn, &count, None).await - known;
    assert_eq!(unknown, 100, "calls with the names unknown");

    // Not asked for again right away.
    let started = Instant::now();
    run(&conn, &calls, Some(5)).await.expect("still unknown");
    let waited = started.elapsed();
    assert!(waited < Duration::from_secs(2), "waited again: {waited:?}");
    let again = number(&conn, &count, None).await - known - unknown;
    assert_eq!(again, 100, "calls with the names still unknown");

    // The side connection answers again; ten seconds after the try that
    // failed the names are read again. The connection given up half-way
    // through its answer is not the one used.
    forwarder.hold(false);
    tokio::time::sleep(Duration::from_millis(10_500)).await;
    let before = number(&conn, &count, None).await;
    run(&conn, &calls, Some(5))
        .await
        .expect("names known again");
    let back = number(&conn, &count, None).await - before;
    assert!(back < 20, "{back} calls with the names known again");
    conn.children(&ObjectPath::root())
        .await
        .expect("the catalog on the new side connection");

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
    // The row limit is a session setting, which a read-only session takes.
    let (s, _, _) = run(&conn, "SELECT 1 UNION ALL SELECT 2", Some(1))
        .await
        .expect("limited reads work");
    assert!(s.truncated);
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
    // The server counts a refused attempt a moment after it has answered
    // it: wait for the count to move, then long enough for a second
    // attempt, had there been one, to be counted too (the client returns
    // only after its last attempt).
    let count = || async {
        status(&conn, "SHOW GLOBAL STATUS LIKE 'Aborted_connects'")
            .await
            .parse::<u64>()
            .expect("a count")
    };
    let deadline = Instant::now() + Duration::from_secs(60);
    while count().await == before && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    let after = count().await;
    if expected == Encryption::Unverified {
        // Over TLS, refused, and not tried again in plain text.
        assert_eq!(after - before, 1, "one attempt, no plain-text retry");
    } else {
        // A server without TLS: the TLS attempt itself fails first.
        assert!(after - before <= 2);
    }
}

/// The connection says whether a transaction is open after each statement,
/// from the server's status flags: also after DDL, which commits the open
/// transaction, and after an error, whose warnings stay for the user's
/// `SHOW WARNINGS` (26.2).
#[tokio::test]
async fn says_whether_a_transaction_is_open() {
    let Some((_db, conn)) = connect().await else {
        return;
    };
    let schema = fresh_db(&conn, "tx_state").await;
    let t = format!("{schema}.t");
    let open = || conn.transaction_open();
    run(
        &conn,
        &format!("CREATE TABLE {t} (n INT PRIMARY KEY)"),
        None,
    )
    .await
    .expect("create");
    assert_eq!(open(), Some(false));
    run(&conn, "START TRANSACTION", None).await.expect("begin");
    assert_eq!(open(), Some(true));
    // (Without a row limit: setting `sql_select_limit` back for the
    // `SHOW WARNINGS` below would clear the warnings itself.)
    run(&conn, &format!("SELECT * FROM {t}"), None)
        .await
        .expect("a read");
    assert_eq!(open(), Some(true), "after a result set");
    run(&conn, &format!("INSERT INTO {t} VALUES (1)"), None)
        .await
        .expect("insert");
    let err = run(&conn, &format!("INSERT INTO {t} VALUES (1)"), None)
        .await
        .expect_err("duplicate");
    assert!(err.to_string().contains("1062"), "{err}");
    assert_eq!(open(), Some(true), "an error keeps the transaction");
    let (_, _, warnings) = run(&conn, "SHOW WARNINGS", None).await.expect("warnings");
    assert!(
        warnings.iter().any(|w| w.get(1) == Some(&Value::Int(1062))),
        "the error is still there: {warnings:?}"
    );
    run(&conn, &format!("CREATE TABLE {t}2 (n INT)"), None)
        .await
        .expect("DDL");
    assert_eq!(open(), Some(false), "DDL committed the transaction");
    run(&conn, "BEGIN", None).await.expect("begin");
    run(&conn, "COMMIT AND CHAIN", None).await.expect("chain");
    assert_eq!(open(), Some(true));
    run(&conn, "ROLLBACK", None).await.expect("rollback");
    assert_eq!(open(), Some(false));
    // With autocommit off, a statement that reads a table opens one.
    run(&conn, "SET autocommit = 0", None).await.expect("off");
    run(&conn, &format!("SELECT * FROM {t}"), None)
        .await
        .expect("a read");
    assert_eq!(open(), Some(true));
    run(&conn, "ROLLBACK", None).await.expect("rollback");
    run(&conn, "SET autocommit = 1", None).await.expect("on");
    assert_eq!(open(), Some(false));
    run(&conn, &format!("DROP DATABASE {schema}"), None)
        .await
        .expect("cleanup");
}

/// A deadlock rolls the victim's whole transaction back, and its
/// connection says so; the other one's stays open.
#[tokio::test]
async fn a_deadlock_ends_the_victims_transaction() {
    let Some((db, a)) = connect().await else {
        return;
    };
    let b = try_connect(&db.url).await.expect("second connection");
    let schema = fresh_db(&a, "deadlock").await;
    let t = format!("{schema}.t");
    run(
        &a,
        &format!("CREATE TABLE {t} (id INT PRIMARY KEY, n INT)"),
        None,
    )
    .await
    .expect("create");
    run(&a, &format!("INSERT INTO {t} VALUES (1, 0), (2, 0)"), None)
        .await
        .expect("rows");
    for (conn, id) in [(&a, 1), (&b, 2)] {
        run(conn, "BEGIN", None).await.expect("begin");
        run(conn, &format!("UPDATE {t} SET n = 1 WHERE id = {id}"), None)
            .await
            .expect("lock");
    }
    let waiting = {
        let a = a.clone();
        let sql = format!("UPDATE {t} SET n = 2 WHERE id = 2");
        tokio::spawn(async move { run(&a, &sql, None).await.map(|_| ()) })
    };
    tokio::time::sleep(Duration::from_millis(300)).await;
    let second = run(&b, &format!("UPDATE {t} SET n = 2 WHERE id = 1"), None)
        .await
        .map(|_| ());
    let first = waiting.await.expect("task");
    let (victim, survivor, err) = match (first, second) {
        (Err(e), Ok(())) => (&a, &b, e),
        (Ok(()), Err(e)) => (&b, &a, e),
        other => panic!("one deadlock victim: {other:?}"),
    };
    assert!(err.to_string().contains("1213"), "{err}");
    assert_eq!(victim.transaction_open(), Some(false), "rolled back");
    assert_eq!(survivor.transaction_open(), Some(true));
    run(survivor, "ROLLBACK", None).await.expect("rollback");
    run(&a, &format!("DROP DATABASE {schema}"), None)
        .await
        .expect("cleanup");
}

/// The id of the session that runs statements.
async fn session_id(conn: &Arc<dyn Connection>) -> i64 {
    number(conn, "SELECT CONNECTION_ID()", None).await
}

/// Ends the session `id` from `other` and waits, within a bound, until the
/// server no longer lists it.
async fn kill(other: &Arc<dyn Connection>, id: i64) {
    run(other, &format!("KILL {id}"), None).await.expect("kill");
    let gone = format!("SELECT COUNT(*) FROM information_schema.PROCESSLIST WHERE ID = {id}");
    let deadline = Instant::now() + Duration::from_secs(10);
    while number(other, &gone, None).await != 0 {
        assert!(Instant::now() < deadline, "session {id} still there");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
}

/// The message of a statement that met a session lost inside a transaction.
fn is_transaction_lost(err: &Error) -> bool {
    let msg = err.to_string();
    matches!(err, Error::TransactionLost(_))
        && msg.contains("session was lost")
        && msg.contains("rolled back")
}

/// A session ended inside a transaction (`KILL` here; `wait_timeout` or a
/// restart does the same) is reported by the next statement, which doesn't
/// run; nothing of the transaction is committed, and the statement after
/// runs on a new session outside any transaction.
#[tokio::test]
async fn a_session_lost_inside_a_transaction_is_reported() {
    let Some((db, conn)) = connect().await else {
        return;
    };
    let other = try_connect(&db.url).await.expect("second connection");
    let schema = fresh_db(&conn, "lost_tx").await;
    let t = format!("{schema}.t");
    run(&conn, &format!("CREATE TABLE {t} (n INT)"), None)
        .await
        .expect("create");
    let rows = format!("SELECT n FROM {t} ORDER BY n");

    run(&conn, "BEGIN", None).await.expect("begin");
    run(&conn, &format!("INSERT INTO {t} VALUES (1)"), None)
        .await
        .expect("insert 1");
    let before = session_id(&conn).await;
    kill(&other, before).await;
    let err = run(&conn, &format!("INSERT INTO {t} VALUES (2)"), None)
        .await
        .expect_err("the transaction is gone");
    assert!(is_transaction_lost(&err), "{err}");
    let after = session_id(&conn).await;
    assert_ne!(after, before, "the next statement runs on a new session");
    let (_, _, seen) = run(&other, &rows, None).await.expect("rows");
    assert!(seen.is_empty(), "nothing of the transaction: {seen:?}");
    // Outside a transaction: `COMMIT` commits nothing, an insert commits.
    run(&conn, &format!("INSERT INTO {t} VALUES (3)"), None)
        .await
        .expect("insert 3");
    let (_, _, seen) = run(&other, &rows, None).await.expect("rows");
    assert_eq!(seen, vec![vec![Value::Int(3)]], "autocommit again");

    // Lost during `COMMIT`: whether it committed is not known.
    run(&conn, "BEGIN", None).await.expect("begin");
    run(&conn, &format!("INSERT INTO {t} VALUES (4)"), None)
        .await
        .expect("insert 4");
    kill(&other, session_id(&conn).await).await;
    let err = run(&conn, "COMMIT", None)
        .await
        .expect_err("the session is gone");
    assert!(matches!(err, Error::TransactionLost(_)), "{err:?}");
    assert!(err.to_string().contains("not known"), "{err}");
    let (_, _, seen) = run(&other, &rows, None).await.expect("rows");
    assert_eq!(seen, vec![vec![Value::Int(3)]], "{seen:?}");

    // Lost while a statement inside the transaction runs.
    run(&conn, "START TRANSACTION", None).await.expect("begin");
    run(&conn, &format!("INSERT INTO {t} VALUES (5)"), None)
        .await
        .expect("insert 5");
    let before = session_id(&conn).await;
    let sleeping = {
        let conn = conn.clone();
        tokio::spawn(async move { run(&conn, "SELECT SLEEP(30)", None).await })
    };
    let busy = format!(
        "SELECT COUNT(*) FROM information_schema.PROCESSLIST WHERE ID = {before} \
         AND INFO LIKE '%SLEEP(30)%'"
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    while number(&other, &busy, None).await != 1 {
        assert!(Instant::now() < deadline, "SLEEP never started");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    kill(&other, before).await;
    let err = tokio::time::timeout(Duration::from_secs(10), sleeping)
        .await
        .expect("the statement returned")
        .expect("task")
        .expect_err("its session ended");
    assert!(is_transaction_lost(&err), "{err}");
    assert_ne!(session_id(&conn).await, before);
    let (_, _, seen) = run(&other, &rows, None).await.expect("rows");
    assert_eq!(seen, vec![vec![Value::Int(3)]], "{seen:?}");

    // Outside a transaction the session is replaced without a word: the
    // statement that meets the closed one fails with its own error (it
    // can't be known whether it ran, so it isn't run again), and the next
    // runs on a new session.
    let before = session_id(&conn).await;
    kill(&other, before).await;
    let err = run(&conn, &format!("INSERT INTO {t} VALUES (6)"), None)
        .await
        .expect_err("met the closed session");
    assert!(matches!(err, Error::Query(_)), "{err:?}");
    run(&conn, &format!("INSERT INTO {t} VALUES (7)"), None)
        .await
        .expect("a new session, no transaction lost");
    assert_ne!(session_id(&conn).await, before);
    let (_, _, seen) = run(&other, &rows, None).await.expect("rows");
    assert_eq!(seen, vec![vec![Value::Int(3)], vec![Value::Int(7)]]);
    run(&conn, &format!("DROP DATABASE {schema}"), None)
        .await
        .expect("cleanup");
}

/// More ways to lose the session: a read with a row limit (whose first
/// round trip sets `sql_select_limit`, so the read itself isn't sent),
/// `wait_timeout`, and a cancel after the session was replaced (which must
/// stop the new session's statement, not name the old one).
#[tokio::test]
async fn a_lost_session_in_other_ways() {
    let Some((db, conn)) = connect().await else {
        return;
    };
    let other = try_connect(&db.url).await.expect("second connection");
    let schema = fresh_db(&conn, "lost_more").await;
    let t = format!("{schema}.t");
    run(&conn, &format!("CREATE TABLE {t} (n INT)"), None)
        .await
        .expect("create");
    run(&conn, &format!("INSERT INTO {t} VALUES (1), (2)"), None)
        .await
        .expect("rows");

    // Outside a transaction a limited read that meets the closed session
    // before it is sent runs on a new one, without an error.
    kill(&other, session_id(&conn).await).await;
    let (summary, _, rows) = run(&conn, &format!("SELECT n FROM {t} ORDER BY n"), Some(1))
        .await
        .expect("the read runs on a new session");
    assert!(summary.truncated);
    assert_eq!(rows, vec![vec![Value::Int(1)]]);

    // Inside one, it isn't run, and says so.
    run(&conn, "BEGIN", None).await.expect("begin");
    run(&conn, &format!("DELETE FROM {t}"), None)
        .await
        .expect("delete");
    kill(&other, session_id(&conn).await).await;
    let err = run(&conn, &format!("SELECT n FROM {t}"), Some(10))
        .await
        .expect_err("the transaction is gone");
    assert!(is_transaction_lost(&err), "{err}");
    assert!(err.to_string().contains("was not run"), "{err}");
    let (_, _, rows) = run(&other, &format!("SELECT COUNT(*) FROM {t}"), None)
        .await
        .expect("count");
    assert_eq!(
        rows,
        vec![vec![Value::Int(2)]],
        "the delete was rolled back"
    );

    // The server ends an idle session after `wait_timeout`.
    run(&conn, "SET SESSION wait_timeout = 1", None)
        .await
        .expect("timeout");
    run(&conn, "BEGIN", None).await.expect("begin");
    run(&conn, &format!("DELETE FROM {t}"), None)
        .await
        .expect("delete");
    tokio::time::sleep(Duration::from_secs(3)).await;
    let err = run(&conn, &format!("INSERT INTO {t} VALUES (3)"), None)
        .await
        .expect_err("the transaction is gone");
    assert!(is_transaction_lost(&err), "{err}");
    let (_, _, rows) = run(&other, &format!("SELECT COUNT(*) FROM {t}"), None)
        .await
        .expect("count");
    assert_eq!(rows, vec![vec![Value::Int(2)]], "nothing of it");
    assert_eq!(conn.transaction_open(), Some(false));

    // A cancel reaches the new session's statement.
    let canceller = conn.canceller().expect("cancel");
    let task = {
        let conn = conn.clone();
        tokio::spawn(async move { run(&conn, "SELECT SLEEP(30)", None).await })
    };
    tokio::time::sleep(Duration::from_millis(500)).await;
    canceller.cancel().await.expect("kill query");
    let result = tokio::time::timeout(Duration::from_secs(10), task)
        .await
        .expect("the new session's statement stops")
        .expect("task");
    assert!(
        result.is_ok() || matches!(result, Err(Error::Cancelled)),
        "{result:?}"
    );
    run(&conn, &format!("DROP DATABASE {schema}"), None)
        .await
        .expect("cleanup");
}

/// The diagram of the whole connection spans its databases: not the
/// system ones, each key between the right two tables when both databases
/// hold tables of the same names, and labels that tell them apart.
#[tokio::test]
async fn diagram_across_databases() {
    let Some((_db, conn)) = connect().await else {
        return;
    };
    let crm = fresh_db(&conn, "erd_crm").await;
    let sales = fresh_db(&conn, "erd_sales").await;
    for sql in [
        format!("CREATE TABLE {crm}.customers (id INT PRIMARY KEY, name TEXT)"),
        format!("CREATE TABLE {sales}.customers (id INT PRIMARY KEY, name TEXT)"),
        format!(
            "CREATE TABLE {crm}.products (region VARCHAR(8), sku VARCHAR(8), \
             PRIMARY KEY (region, sku), UNIQUE KEY (sku, region))"
        ),
        format!(
            "CREATE TABLE {sales}.products (region VARCHAR(8), sku VARCHAR(8), \
             PRIMARY KEY (region, sku))"
        ),
        format!(
            "CREATE TABLE {crm}.orders (id INT PRIMARY KEY, customer_id INT, \
             FOREIGN KEY (customer_id) REFERENCES {crm}.customers (id))"
        ),
        format!(
            "CREATE TABLE {sales}.orders (id INT PRIMARY KEY, customer_id INT, \
             FOREIGN KEY (customer_id) REFERENCES {crm}.customers (id))"
        ),
        format!(
            "CREATE TABLE {sales}.order_lines (order_id INT, line INT, sku VARCHAR(8), \
             region VARCHAR(8), PRIMARY KEY (order_id, line), \
             FOREIGN KEY (order_id) REFERENCES {sales}.orders (id), \
             FOREIGN KEY (sku, region) REFERENCES {crm}.products (sku, region))"
        ),
    ] {
        run(&conn, &sql, None).await.expect(&sql);
    }
    let dialect = tablecli_core::Dialect::MySql;
    let root = ObjectPath::root();
    let d = tablecli_core::erd::diagram(conn.as_ref(), dialect, &root, &[])
        .await
        .expect("diagram");
    let system = ["mysql", "sys", "performance_schema", "information_schema"];
    let databases: Vec<&str> = d
        .tables
        .iter()
        .filter_map(|t| t.database.as_deref())
        .collect();
    assert!(
        !databases
            .iter()
            .any(|db| system.contains(&db.to_ascii_lowercase().as_str())),
        "{databases:?}"
    );
    // Other tests' databases may be drawn too: these two's tables.
    let ours = |i: usize| {
        let db = d.tables[i].database.as_deref();
        db == Some(crm.as_str()) || db == Some(sales.as_str())
    };
    let mut drawn: Vec<String> = (0..d.tables.len())
        .filter(|&i| ours(i))
        .map(|i| d.label(i))
        .collect();
    drawn.sort();
    let mut expected = vec![
        format!("{crm}.customers"),
        format!("{crm}.orders"),
        format!("{crm}.products"),
        format!("{sales}.customers"),
        format!("{sales}.order_lines"),
        format!("{sales}.orders"),
        format!("{sales}.products"),
    ];
    expected.sort();
    assert_eq!(drawn, expected);
    let link =
        |from: &str, to: &str, columns: &str| (from.to_owned(), to.to_owned(), columns.to_owned());
    let mut links: Vec<(String, String, String)> = d
        .links()
        .iter()
        .filter(|l| ours(l.from) || ours(l.to))
        .map(|l| (d.label(l.from), d.label(l.to), l.columns.join(", ")))
        .collect();
    links.sort();
    assert_eq!(
        links,
        vec![
            link(
                &format!("{crm}.customers"),
                &format!("{crm}.orders"),
                "customer_id"
            ),
            link(
                &format!("{crm}.customers"),
                &format!("{sales}.orders"),
                "customer_id"
            ),
            link(
                &format!("{crm}.products"),
                &format!("{sales}.order_lines"),
                "sku, region"
            ),
            link(
                &format!("{sales}.orders"),
                &format!("{sales}.order_lines"),
                "order_id"
            ),
        ]
    );
    let text = d.mermaid();
    assert!(
        text.contains(&format!(
            "\"{crm}.customers\" |o--o{{ \"{sales}.orders\" : \"customer_id\""
        )),
        "{text}"
    );

    // A pick names a table by its database where there is no schema.
    let picks = tablecli_core::erd::Pick::parse(&format!("{crm}.customers+"));
    let around = tablecli_core::erd::diagram(conn.as_ref(), dialect, &root, &picks)
        .await
        .expect("around");
    let mut around: Vec<String> = (0..around.tables.len()).map(|i| around.label(i)).collect();
    around.sort();
    assert_eq!(
        around,
        vec![
            format!("{crm}.customers"),
            format!("{crm}.orders"),
            format!("{sales}.orders"),
        ]
    );
    // `sales` references `crm`: dropped first.
    for db in [sales, crm] {
        run(&conn, &format!("DROP DATABASE {db}"), None)
            .await
            .expect("cleanup");
    }
}

/// Keys as the core reads them, across two databases that each hold
/// `customers`, `orders` and `products`: a key into the other database, a
/// key of two columns declared in another order than the primary key of
/// the table it references, and the same-named tables that reference one
/// table told apart by their database. MariaDB reads the same views.
#[tokio::test]
async fn keys_across_databases() {
    use tablecli_core::{Dialect, IncomingKey, referencing, table_info};
    let Some((_db, conn)) = connect().await else {
        return;
    };
    let c = fresh_db(&conn, "keys_crm").await;
    let s = fresh_db(&conn, "keys_sales").await;
    for sql in [
        format!("CREATE TABLE {c}.customers (id int PRIMARY KEY, name text)"),
        format!("CREATE TABLE {s}.customers (id int PRIMARY KEY, name text)"),
        // MySQL 8.4 wants a unique key on exactly the referenced columns.
        format!(
            "CREATE TABLE {c}.products (region varchar(8), sku varchar(8), name text, \
             PRIMARY KEY (region, sku), UNIQUE KEY (sku, region))"
        ),
        format!(
            "CREATE TABLE {s}.products (region varchar(8), sku varchar(8), name text, \
             PRIMARY KEY (region, sku))"
        ),
        format!(
            "CREATE TABLE {c}.orders (id int PRIMARY KEY, customer_id int, \
             FOREIGN KEY (customer_id) REFERENCES {c}.customers (id))"
        ),
        format!(
            "CREATE TABLE {s}.orders (id int PRIMARY KEY, customer_id int, \
             FOREIGN KEY (customer_id) REFERENCES {c}.customers (id))"
        ),
        format!(
            "CREATE TABLE {s}.order_lines (order_id int, line int, sku varchar(8), \
             region varchar(8), PRIMARY KEY (order_id, line), \
             CONSTRAINT lines_order FOREIGN KEY (order_id) REFERENCES {s}.orders (id), \
             CONSTRAINT lines_product FOREIGN KEY (sku, region) \
             REFERENCES {c}.products (sku, region))"
        ),
    ] {
        run(&conn, &sql, None).await.expect(&sql);
    }
    let table = |db: &str, name: &str| {
        ObjectPath::root()
            .child(ObjectKind::Database, db)
            .child(ObjectKind::Table, name)
    };
    let keys = async |db: &str, name: &str| -> Vec<String> {
        table_info(conn.as_ref(), Dialect::MySql, &table(db, name))
            .await
            .expect("structure")
            .expect("a table")
            .foreign_keys
            .iter()
            .map(|k| {
                let schema = k
                    .ref_schema
                    .as_ref()
                    .map_or(String::new(), |s| format!("{s}."));
                format!(
                    "({}) -> {schema}{}({})",
                    k.columns.join(", "),
                    k.ref_table,
                    k.ref_columns.join(", ")
                )
            })
            .collect()
    };
    assert_eq!(
        keys(&s, "order_lines").await,
        [
            "(order_id) -> orders(id)".to_owned(),
            format!("(sku, region) -> {c}.products(sku, region)"),
        ]
    );
    assert_eq!(
        keys(&s, "orders").await,
        [format!("(customer_id) -> {c}.customers(id)")]
    );
    assert_eq!(keys(&c, "orders").await, ["(customer_id) -> customers(id)"]);

    let incoming = async |db: &str, name: &str| -> Vec<IncomingKey> {
        referencing(conn.as_ref(), Dialect::MySql, &table(db, name))
            .await
            .expect("incoming")
    };
    let key = |db: &str, table: &str, columns: &[&str], refs: &[&str]| IncomingKey {
        schema: Some(db.to_owned()),
        table: table.to_owned(),
        columns: columns.iter().map(|c| (*c).to_owned()).collect(),
        ref_columns: refs.iter().map(|c| (*c).to_owned()).collect(),
    };
    assert_eq!(
        incoming(&c, "customers").await,
        [
            key(&c, "orders", &["customer_id"], &["id"]),
            key(&s, "orders", &["customer_id"], &["id"]),
        ]
    );
    assert_eq!(incoming(&s, "customers").await, []);
    assert_eq!(
        incoming(&c, "products").await,
        [key(
            &s,
            "order_lines",
            &["sku", "region"],
            &["sku", "region"]
        )]
    );
    for db in [&s, &c] {
        run(&conn, &format!("DROP DATABASE {db}"), None)
            .await
            .expect("cleanup");
    }
}

/// What a schema diff still lists, a line each: `table: kind name status`.
fn diff_lines(d: &tablecli_core::schema_diff::SchemaDiff) -> Vec<String> {
    use tablecli_core::schema_diff::{Diff, Status};
    fn lines<T>(
        out: &mut Vec<String>,
        t: &str,
        kind: &str,
        ds: &[Diff<T>],
        name: impl Fn(&T) -> String,
    ) {
        for d in ds {
            out.push(format!("{t}: {kind} {} {:?}", name(d.either()), d.status()));
        }
    }
    let mut out = Vec::new();
    for t in &d.tables {
        if t.status() != Status::Changed {
            out.push(format!("{}: table {:?}", t.name, t.status()));
            continue;
        }
        let (c, n) = (&t.changes, t.name.as_str());
        for col in &c.columns {
            let attrs = match col {
                Diff::Changed(ch) => format!(" {:?}", ch.attributes()),
                _ => String::new(),
            };
            out.push(format!(
                "{n}: column {} {:?}{attrs}",
                col.either().name,
                col.status()
            ));
        }
        if c.primary_key.is_some() {
            out.push(format!("{n}: primary key Changed"));
        }
        lines(&mut out, n, "index", &c.indexes, |i| i.name.clone());
        lines(&mut out, n, "key", &c.foreign_keys, |k| {
            format!("{:?}", k.name)
        });
        lines(&mut out, n, "check", &c.checks, |x| x.0.clone());
        lines(&mut out, n, "trigger", &c.triggers, |x| x.0.clone());
        lines(&mut out, n, "comment", &c.comments, |x| x.0.clone());
    }
    out
}

/// A schema diff's script, run on a real server: two databases read with
/// `table_info`, compared; the script's statements run on the left one,
/// which then differs only by the steps left commented out (data they would
/// lose, or a column restated whole) and the trigger MySQL's catalog gives
/// no definition of; the commented ones run too, only that trigger differs.
/// The rows survive.
#[tokio::test]
async fn a_schema_diff_script_makes_one_database_the_other() {
    use tablecli_core::schema_diff::{Snapshot, StepKind, diff, script};
    use tablecli_core::{Dialect, split_statements, table_info};
    let Some((_db, conn)) = connect().await else {
        return;
    };
    let l = fresh_db(&conn, "diff_l").await;
    let r = fresh_db(&conn, "diff_r").await;
    for sql in [
        // The left side.
        format!(
            "CREATE TABLE {l}.users (id INT PRIMARY KEY, email VARCHAR(100), \
             legacy VARCHAR(10), n INT DEFAULT 1, req VARCHAR(10), \
             note VARCHAR(10) COMMENT 'old', INDEX users_email (email), \
             INDEX users_old (legacy), CONSTRAINT users_n_pos CHECK (n > 0))"
        ),
        format!(
            "CREATE TABLE {l}.orders (id INT PRIMARY KEY, user_id INT, \
             CONSTRAINT orders_user FOREIGN KEY (user_id) REFERENCES {l}.users (id))"
        ),
        format!("CREATE TABLE {l}.old_table (x INT)"),
        // Indexes beyond their columns: prefix lengths, order, type.
        format!(
            "CREATE TABLE {l}.posts (id INT PRIMARY KEY, title VARCHAR(200), body TEXT, \
             at DATETIME, INDEX posts_at (at))"
        ),
        format!("INSERT INTO {l}.users VALUES (1, 'a@x.dev', 'l', 5, 'r', 'n')"),
        format!("INSERT INTO {l}.orders VALUES (1, 1)"),
        // The right side.
        format!(
            "CREATE TABLE {r}.users (id INT PRIMARY KEY, email VARCHAR(100), \
             n BIGINT DEFAULT 2, req VARCHAR(10) NOT NULL, \
             note VARCHAR(10) COMMENT 'it''s new', `Name` VARCHAR(20) DEFAULT 'anon', \
             created DATETIME DEFAULT CURRENT_TIMESTAMP, \
             UNIQUE INDEX users_email (email), INDEX users_name (`Name`), \
             CONSTRAINT users_n_nonneg CHECK (n >= 0))"
        ),
        format!(
            "CREATE TRIGGER {r}.users_touch BEFORE UPDATE ON {r}.users \
             FOR EACH ROW SET NEW.n = NEW.n"
        ),
        format!("CREATE TABLE {r}.items (id INT PRIMARY KEY, sku VARCHAR(20) NOT NULL UNIQUE)"),
        format!(
            "CREATE TABLE {r}.posts (id INT PRIMARY KEY, title VARCHAR(200), body TEXT, \
             at DATETIME, INDEX posts_at (at DESC), INDEX posts_title (title(20), at DESC), \
             INDEX posts_body (body(50)), FULLTEXT INDEX posts_words (body))"
        ),
        format!(
            "CREATE TABLE {r}.orders (id INT PRIMARY KEY, user_id INT, item_id INT, \
             CONSTRAINT orders_item FOREIGN KEY (item_id) REFERENCES {r}.items (id))"
        ),
    ] {
        run(&conn, &sql, None).await.expect(&sql);
    }
    let snapshot = async |db: &str| -> Snapshot {
        let (_, _, rows) = run(
            &conn,
            &format!(
                "SELECT TABLE_NAME FROM information_schema.TABLES \
                 WHERE TABLE_SCHEMA = '{db}' AND TABLE_TYPE = 'BASE TABLE' ORDER BY 1"
            ),
            None,
        )
        .await
        .expect("tables");
        let mut tables = Vec::new();
        for row in rows {
            let name = row[0].to_string();
            let path = ObjectPath::root()
                .child(ObjectKind::Database, db)
                .child(ObjectKind::Table, &name);
            let info = table_info(conn.as_ref(), Dialect::MySql, &path)
                .await
                .expect("structure")
                .expect("a table");
            tables.push((name, info));
        }
        Snapshot::new(db, tables)
    };
    let right = snapshot(&r).await;
    let d = diff(&snapshot(&l).await, &right);
    let s = script(&d, Dialect::MySql).expect("a script");
    let text = s.render();
    for st in split_statements(&text, Dialect::MySql) {
        run(&conn, st.text(&text), None)
            .await
            .unwrap_or_else(|e| panic!("{}: {e}\n{text}", st.text(&text)));
    }
    let cannot = "users: trigger users_touch Added";
    let after = diff(&snapshot(&l).await, &right);
    assert_eq!(
        diff_lines(&after),
        [
            "old_table: table Removed",
            "users: column legacy Removed",
            "users: column n Changed [Type, Default]",
            "users: column req Changed [Nullability]",
            cannot,
            "users: comment note Changed",
        ],
        "{text}"
    );
    let (_, _, rows) = run(
        &conn,
        &format!(
            "SELECT u.email, u.legacy, u.n, u.`Name`, o.user_id \
             FROM {l}.users u JOIN {l}.orders o ON o.user_id = u.id"
        ),
        None,
    )
    .await
    .expect("rows");
    assert_eq!(
        rows,
        [vec![
            Value::text("a@x.dev"),
            Value::text("l"),
            Value::Int(5),
            Value::text("anon"),
            Value::Int(1)
        ]]
    );
    for st in &s.steps {
        if let StepKind::Commented { sql, .. } = &st.kind {
            run(&conn, sql, None).await.expect(sql);
        }
    }
    assert_eq!(diff_lines(&diff(&snapshot(&l).await, &right)), [cannot]);
    // The indexes as the right side has them.
    let parts = async |db: &str| {
        let (_, _, rows) = run(
            &conn,
            &format!(
                "SELECT INDEX_NAME, SEQ_IN_INDEX, COLUMN_NAME, SUB_PART, COLLATION, INDEX_TYPE \
                 FROM information_schema.STATISTICS \
                 WHERE TABLE_SCHEMA = '{db}' AND TABLE_NAME = 'posts' ORDER BY 1, 2"
            ),
            None,
        )
        .await
        .expect("indexes");
        rows
    };
    let (lp, rp) = (parts(&l).await, parts(&r).await);
    assert_eq!(lp, rp);
    assert!(
        lp.iter()
            .any(|r| r[0] == Value::text("posts_title") && r[3] == Value::Int(20)),
        "{lp:?}"
    );
    for db in [&l, &r] {
        let _ = run(&conn, &format!("DROP DATABASE {db}"), None).await;
    }
}
