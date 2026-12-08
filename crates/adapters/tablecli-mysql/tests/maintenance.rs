//! The MySQL and MariaDB maintenance actions against a real server
//! (skipped without one, as `mysql.rs`): each runs on a table whose
//! database and name need quoting and answers with its rows, and each
//! commits an open transaction, which is why it says it runs outside one.
//!
//! `TABLECLI_TEST_MYSQL_IMAGE` picks the server, as for `dashboard.rs`.

use std::sync::Arc;

use tablecli_core::dashboard::{ActionScope, Content, Maintenance};
use tablecli_core::{
    Adapter, ConnectConfig, Connection, Dialect, ObjectKind, ObjectPath, ResultEvent, RowSink,
    Value,
};
use tablecli_mysql::MySqlAdapter;

async fn connect(url: &str) -> Arc<dyn Connection> {
    tablecli_testdb::eventually(|| async {
        let parsed = MySqlAdapter.parse_target(url).expect("valid test URL");
        let config = ConnectConfig::new(MySqlAdapter.options(), parsed.values, parsed.secrets)
            .expect("config");
        MySqlAdapter.connect(config).await
    })
    .await
}

/// Runs `sql` as a tab does: its column names and rows.
async fn run(conn: &Arc<dyn Connection>, sql: &str) -> (Vec<String>, Vec<Vec<Value>>) {
    let (sink, mut rx) = RowSink::channel(None);
    let collect = async move {
        let (mut columns, mut rows) = (Vec::new(), Vec::new());
        while let Some(ev) = rx.recv().await {
            match ev {
                ResultEvent::Columns(c) => columns = c.into_iter().map(|c| c.name).collect(),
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

async fn actions(conn: &Arc<dyn Connection>) -> Vec<Maintenance> {
    let d = conn
        .dashboard()
        .await
        .expect("read")
        .expect("MySQL has one");
    d.pages
        .into_iter()
        .filter_map(|p| match p.content {
            Content::Actions(a) => Some(a),
            _ => None,
        })
        .flatten()
        .collect()
}

async fn count(conn: &Arc<dyn Connection>) -> Value {
    let (_, rows) = run(conn, "SELECT COUNT(*) FROM `sales data`.`Odd Name`").await;
    rows[0][0].clone()
}

#[tokio::test]
async fn every_action_runs_on_a_table_and_would_commit_a_transaction() {
    let Some(db) = tablecli_testdb::mysql().await else {
        return;
    };
    let conn = connect(&db.url).await;
    run(&conn, "CREATE DATABASE `sales data`").await;
    run(
        &conn,
        "CREATE TABLE `sales data`.`Odd Name` (id INT PRIMARY KEY, note TEXT)",
    )
    .await;
    run(
        &conn,
        "INSERT INTO `sales data`.`Odd Name` VALUES (1, 'a'), (2, 'b')",
    )
    .await;
    let all = actions(&conn).await;
    assert!(
        all.iter().all(|a| a.scope == ActionScope::Table),
        "only table actions: {all:?}"
    );
    let names: Vec<&str> = all.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, ["Analyze", "Optimize", "Check"]);
    let table = ObjectPath::root()
        .child(ObjectKind::Database, "sales data")
        .child(ObjectKind::Table, "Odd Name");
    for (i, a) in all.iter().enumerate() {
        let sql = a
            .for_object(&a.statement, Dialect::MySql, &table)
            .expect("named");
        assert!(sql.contains("`sales data`.`Odd Name`"), "{sql}");
        let (columns, rows) = run(&conn, &sql).await;
        assert!(columns.iter().any(|c| c == "Msg_text"), "{columns:?}");
        let last = rows.last().expect("a row");
        assert_eq!(
            last.last(),
            Some(&Value::text("OK")),
            "{}: {rows:?}",
            a.name
        );
        // Inside a transaction it commits it: a rollback after it undoes
        // nothing.
        assert!(a.outside_transaction, "{}", a.name);
        run(&conn, "BEGIN").await;
        let id = 10 + i64::try_from(i).expect("small");
        run(
            &conn,
            &format!("INSERT INTO `sales data`.`Odd Name` VALUES ({id}, 'in a transaction')"),
        )
        .await;
        let before = count(&conn).await;
        run(&conn, &sql).await;
        run(&conn, "ROLLBACK").await;
        assert_eq!(count(&conn).await, before, "{} committed it", a.name);
    }
}
