//! A statement's warnings come as messages in its result. Against a real
//! server, as `mysql.rs` (skipped without one).

use std::sync::Arc;

use tablecli_core::{
    Adapter, ConnectConfig, Connection, ExecSummary, Message, ResultEvent, RowSink, Value,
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

/// The summary, the messages, and the rows.
async fn run(
    conn: &Arc<dyn Connection>,
    sql: &str,
    limit: Option<u64>,
) -> (ExecSummary, Vec<Message>, Vec<Vec<Value>>) {
    let (sink, mut rx) = RowSink::channel(limit);
    let collector = tokio::spawn(async move {
        let (mut messages, mut rows) = (Vec::new(), Vec::new());
        while let Some(ev) = rx.recv().await {
            match ev {
                ResultEvent::Message(m) => messages.push(m),
                ResultEvent::Rows(r) => rows.extend(r.into_iter().map(Vec::from)),
                ResultEvent::Columns(_) => {}
            }
        }
        (messages, rows)
    });
    let summary = conn.execute(sql, sink).await.expect(sql);
    let (messages, rows) = collector.await.expect("collector");
    (summary, messages, rows)
}

/// A statement with warnings gets one message with their count, and
/// nothing runs on the user's behalf after it: `ROW_COUNT()` is still
/// about the user's statement, and the user's `SHOW WARNINGS` lists them.
/// Without a row limit: with one, the adapter's own
/// `SET SESSION sql_select_limit` (ADR 0019) runs before a statement when
/// the cap changes, and does that itself (a backlog item, not this one).
#[tokio::test]
async fn warnings_are_counted_and_left_for_the_users_show_warnings() {
    let Some((_db, conn)) = connect().await else {
        return;
    };
    let table = format!("tablecli_warned_{}", std::process::id());
    run(&conn, &format!("DROP TABLE IF EXISTS {table}"), None).await;
    run(&conn, &format!("CREATE TABLE {table} (a TINYINT)"), None).await;
    run(&conn, "SET SESSION sql_mode = ''", None).await;
    let insert = format!("INSERT INTO {table} VALUES (1000), (2000)");
    let (_, messages, _) = run(&conn, &insert, None).await;
    assert_eq!(
        messages,
        vec![Message::new(
            "Warning",
            "2 warnings; SHOW WARNINGS lists them"
        )]
    );
    let (_, _, rows) = run(&conn, "SELECT ROW_COUNT()", None).await;
    assert_eq!(rows, vec![vec![Value::Int(2)]]);
    run(&conn, &insert, None).await;
    let (_, messages, rows) = run(&conn, "SHOW WARNINGS", None).await;
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert!(messages.is_empty(), "{messages:?}");
    // None on a statement without warnings.
    let (_, messages, _) = run(&conn, "SELECT 1", Some(1000)).await;
    assert!(messages.is_empty(), "{messages:?}");
    run(&conn, &format!("DROP TABLE {table}"), None).await;
}
