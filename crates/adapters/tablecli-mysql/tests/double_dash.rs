//! `--` on a real MySQL or MariaDB server: a comment only before whitespace,
//! a control character or the end of the text, so `5--3` is 8. tablecli's
//! splitter and read-only check must read SQL the way the server does.
//! A container when Docker is running (`TABLECLI_TEST_MYSQL_IMAGE=mariadb:11`
//! for MariaDB), or `TABLECLI_TEST_MYSQL_URL`; skipped otherwise.

use std::sync::Arc;

use tablecli_core::{
    Adapter, ConnectConfig, Connection, Dialect, Error, ResultEvent, RowSink, Value,
};
use tablecli_mysql::MySqlAdapter;

async fn connect(url: &str, read_only: bool) -> Arc<dyn Connection> {
    tablecli_testdb::eventually(|| async {
        let mut parsed = MySqlAdapter.parse_target(url).expect("valid test URL");
        if read_only {
            parsed
                .values
                .insert(tablecli_core::READ_ONLY_OPTION.into(), "true".into());
        }
        let config = ConnectConfig::new(MySqlAdapter.options(), parsed.values, parsed.secrets)
            .expect("config");
        MySqlAdapter.connect(config).await
    })
    .await
}

/// The rows of one statement.
async fn rows(conn: &Arc<dyn Connection>, sql: &str) -> Result<Vec<Vec<Value>>, Error> {
    let (sink, mut rx) = RowSink::channel(None);
    let collector = tokio::spawn(async move {
        let mut rows = Vec::new();
        while let Some(ev) = rx.recv().await {
            if let ResultEvent::Rows(r) = ev {
                rows.extend(r.into_iter().map(Vec::from));
            }
        }
        rows
    });
    conn.execute(sql, sink).await?;
    Ok(collector.await.expect("collector"))
}

/// What `-e` does with a text: split it, refuse it whole under read-only if
/// one statement may not run, else run the statements one by one. The
/// rows of each statement.
async fn script(
    conn: &Arc<dyn Connection>,
    sql: &str,
    read_only: bool,
) -> Result<Vec<Vec<Vec<Value>>>, String> {
    let statements: Vec<&str> = tablecli_core::split_statements(sql, Dialect::MySql)
        .iter()
        .map(|s| s.text(sql))
        .collect();
    if read_only
        && let Some(why) = statements
            .iter()
            .find_map(|s| tablecli_core::read_only_violation(s, Dialect::MySql))
    {
        return Err(why);
    }
    let mut out = Vec::new();
    for s in statements {
        out.push(rows(conn, s).await.map_err(|e| e.to_string())?);
    }
    Ok(out)
}

fn int(rows: &[Vec<Value>]) -> i64 {
    match rows.first().and_then(|r| r.first()) {
        Some(Value::Int(n)) => *n,
        Some(Value::UInt(n)) => i64::try_from(*n).expect("small"),
        other => panic!("not an integer: {other:?}"),
    }
}

#[tokio::test]
async fn double_dash_before_a_digit_is_two_minus_signs() {
    let Some(db) = tablecli_testdb::mysql().await else {
        return;
    };
    let conn = connect(&db.url, false).await;
    // The server's reading, which tablecli must share.
    assert_eq!(int(&rows(&conn, "select 5--3").await.expect("5--3")), 8);
    assert_eq!(int(&rows(&conn, "select 1 --1").await.expect("1 --1")), 2);
    assert_eq!(
        int(&rows(&conn, "select 1 -- 1").await.expect("comment")),
        1
    );

    // Both statements run, and the first is 8.
    let results = script(&conn, "select 5--3; select 2", false)
        .await
        .expect("runs");
    assert_eq!(results.len(), 2, "{results:?}");
    assert_eq!(int(&results[0]), 8);
    assert_eq!(int(&results[1]), 2);

    // Under read-only, a write after `--1` is seen and refused, and the
    // table keeps its rows.
    let name = format!("tablecli_dd_{}", std::process::id());
    script(
        &conn,
        &format!(
            "drop database if exists {name}; create database {name}; \
             create table {name}.t (a int); insert into {name}.t values (1), (2), (3)"
        ),
        false,
    )
    .await
    .expect("setup");
    let ro = connect(&db.url, true).await;
    let sql = format!(
        "select 1 --1; set session transaction read write; delete from {name}.t where 1\n or 1"
    );
    let why = script(&ro, &sql, true).await.expect_err("refused");
    assert!(why.contains("isn't allowed"), "{why}");
    let left = rows(&conn, &format!("select count(*) from {name}.t"))
        .await
        .expect("count");
    assert_eq!(int(&left), 3);
    rows(&conn, &format!("drop database {name}"))
        .await
        .expect("cleanup");
}
