//! Read-only mode on a real SQL Server, where tablecli's check is the only
//! protection outside an availability group: T-SQL runs a statement that
//! follows another without `;`, so one hidden after a read must be refused.
//! A container when Docker is running (amd64 image, emulated on Apple
//! Silicon: slow to start), or `TABLECLI_TEST_SQLSERVER_URL`; skipped
//! otherwise.

use std::sync::Arc;

use tablecli_core::{
    Adapter, ConnectConfig, Connection, Dialect, Error, ResultEvent, RowSink, Value,
};
use tablecli_sqlserver::SqlServerAdapter;

async fn connect(url: &str, read_only: bool) -> Result<Arc<dyn Connection>, Error> {
    let mut parsed = SqlServerAdapter.parse_target(url).expect("valid test URL");
    if read_only {
        parsed
            .values
            .insert(tablecli_core::READ_ONLY_OPTION.into(), "true".into());
    }
    let config = ConnectConfig::new(SqlServerAdapter.options(), parsed.values, parsed.secrets)?;
    SqlServerAdapter.connect(config).await
}

/// The rows of one batch.
async fn rows(conn: &Arc<dyn Connection>, sql: &str) -> Vec<Vec<Value>> {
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
    conn.execute(sql, sink)
        .await
        .unwrap_or_else(|e| panic!("{sql}: {e}"));
    collector.await.expect("collector")
}

/// What `-e` does with a text under read-only: split it, refuse it whole if
/// one statement may not run, else run the statements one by one.
async fn run_read_only(conn: &Arc<dyn Connection>, sql: &str) -> Result<(), String> {
    let statements: Vec<&str> = tablecli_core::split_statements(sql, Dialect::SqlServer)
        .iter()
        .map(|s| s.text(sql))
        .collect();
    if let Some(why) = statements
        .iter()
        .find_map(|s| tablecli_core::read_only_violation(s, Dialect::SqlServer))
    {
        return Err(why);
    }
    for s in statements {
        rows(conn, s).await;
    }
    Ok(())
}

async fn next_identity(conn: &Arc<dyn Connection>, table: &str) -> String {
    let rows = rows(
        conn,
        &format!("SELECT CAST(IDENT_CURRENT('{table}') + IDENT_INCR('{table}') AS varchar(20))"),
    )
    .await;
    rows[0][0].to_string()
}

#[tokio::test]
async fn a_statement_after_a_read_without_semicolon_is_refused() {
    let Some(db) = tablecli_testdb::sqlserver().await else {
        return;
    };
    let conn = tablecli_testdb::eventually(|| connect(&db.url, false)).await;
    let name = format!("tablecli_ro_{}", std::process::id());
    rows(&conn, &format!("DROP DATABASE IF EXISTS [{name}]")).await;
    rows(&conn, &format!("CREATE DATABASE [{name}]")).await;
    let table = format!("[{name}].dbo.r2");
    rows(
        &conn,
        &format!("CREATE TABLE {table} (id int IDENTITY(1,1) PRIMARY KEY, a int)"),
    )
    .await;
    rows(&conn, &format!("INSERT INTO {table} (a) VALUES (1)")).await;
    assert_eq!(next_identity(&conn, &table).await, "2");

    let ro = tablecli_testdb::eventually(|| connect(&db.url, true)).await;
    for sql in [
        format!("select 1 dbcc checkident('{table}', reseed, 500)"),
        format!("set nocount on dbcc checkident('{table}', reseed, 500)"),
    ] {
        let why = run_read_only(&ro, &sql).await.expect_err("refused");
        assert_eq!(why, "read-only connection: DBCC isn't allowed", "{sql}");
    }
    assert_eq!(
        next_identity(&conn, &table).await,
        "2",
        "identity unchanged"
    );
    // `EXEC('…')` runs its string as a batch: no function call.
    for (sql, word) in [
        (format!("select 1 exec('delete from {table}')"), "EXEC"),
        (
            format!("select 1 execute ('delete from {table}')"),
            "EXECUTE",
        ),
    ] {
        let why = run_read_only(&ro, &sql).await.expect_err("refused");
        assert_eq!(
            why,
            format!("read-only connection: {word} isn't allowed"),
            "{sql}"
        );
    }
    let left = rows(&conn, &format!("SELECT count(*) FROM {table}")).await;
    assert_eq!(left[0][0], Value::Int(1), "the row is still there");
    // A read still runs.
    run_read_only(&ro, &format!("select count(*) as [backup] from {table}"))
        .await
        .expect("a read");
    rows(&conn, &format!("DROP DATABASE [{name}]")).await;
}
