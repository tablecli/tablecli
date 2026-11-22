//! A row-limited `SELECT` inside a transaction must not commit it: after
//! every form of `ROLLBACK … TO SAVEPOINT`, and after `COMMIT AND CHAIN`,
//! the transaction is still open. A Postgres container when Docker is
//! running, or `TABLECLI_TEST_POSTGRES_URL`; skipped otherwise.

use std::sync::Arc;

use tablecli_core::{Adapter, ConnectConfig, Connection, ResultEvent, RowSink, Value};
use tablecli_postgres::PostgresAdapter;

/// Runs one statement with a row limit, as the editor and `--limit` do
/// (which takes the cursor path for a `SELECT`); its rows.
async fn run(conn: &Arc<dyn Connection>, sql: &str) -> Vec<Vec<Value>> {
    let (sink, mut rx) = RowSink::channel(Some(5));
    let collector = tokio::spawn(async move {
        let mut rows = Vec::new();
        while let Some(ev) = rx.recv().await {
            if let ResultEvent::Rows(r) = ev {
                rows.extend(r.into_iter().map(Vec::from));
            }
        }
        rows
    });
    conn.execute(sql, sink)
        .await
        .unwrap_or_else(|e| panic!("{sql}: {e}"));
    collector.await.expect("collector")
}

#[tokio::test]
async fn a_limited_select_after_a_savepoint_rollback_commits_nothing() {
    let Some(db) = tablecli_testdb::postgres().await else {
        return;
    };
    let conn = tablecli_testdb::eventually(|| async {
        let parsed = PostgresAdapter
            .parse_target(&db.url)
            .expect("valid test URL");
        let config = ConnectConfig::new(PostgresAdapter.options(), parsed.values, parsed.secrets)
            .expect("config");
        PostgresAdapter.connect(config).await
    })
    .await;
    let table = format!("tablecli_sp_{}", std::process::id());
    run(&conn, &format!("DROP TABLE IF EXISTS {table}")).await;
    run(&conn, &format!("CREATE TABLE {table} (a int)")).await;
    let count = |conn: Arc<dyn Connection>| {
        let sql = format!("SELECT count(*)::int FROM {table}");
        async move { run(&conn, &sql).await[0][0].clone() }
    };

    for rollback_to in [
        "ROLLBACK TO SAVEPOINT a",
        "ROLLBACK TRANSACTION TO SAVEPOINT a",
        "ROLLBACK WORK TO SAVEPOINT a",
        "ROLLBACK TRANSACTION TO a",
    ] {
        for sql in [
            "BEGIN".to_owned(),
            format!("INSERT INTO {table} VALUES (1)"),
            "SAVEPOINT a".to_owned(),
            format!("INSERT INTO {table} VALUES (2)"),
            rollback_to.to_owned(),
            format!("SELECT * FROM {table}"),
            "ROLLBACK".to_owned(),
        ] {
            run(&conn, &sql).await;
        }
        assert_eq!(count(conn.clone()).await, Value::Int(0), "{rollback_to}");
    }

    // The transaction `AND CHAIN` opens is one too.
    for sql in [
        "BEGIN".to_owned(),
        "COMMIT AND CHAIN".to_owned(),
        format!("INSERT INTO {table} VALUES (3)"),
        format!("SELECT * FROM {table}"),
        "ROLLBACK".to_owned(),
    ] {
        run(&conn, &sql).await;
    }
    assert_eq!(count(conn.clone()).await, Value::Int(0), "AND CHAIN");

    run(&conn, &format!("DROP TABLE {table}")).await;
}
