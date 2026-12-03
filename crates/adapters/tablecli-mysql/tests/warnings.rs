//! A statement's warnings come as messages in its result. Against a real
//! server, as `mysql.rs` (skipped without one).

use std::sync::Arc;

use tablecli_core::{
    Adapter, ConnectConfig, Connection, ExecSummary, Message, ResultEvent, RowSink,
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

/// The summary, the messages, and the rows counted.
async fn run(
    conn: &Arc<dyn Connection>,
    sql: &str,
    limit: Option<u64>,
) -> (ExecSummary, Vec<Message>, usize) {
    let (sink, mut rx) = RowSink::channel(limit);
    let collector = tokio::spawn(async move {
        let (mut messages, mut rows) = (Vec::new(), 0);
        while let Some(ev) = rx.recv().await {
            match ev {
                ResultEvent::Message(m) => messages.push(m),
                ResultEvent::Rows(r) => rows += r.len(),
                ResultEvent::Columns(_) => {}
            }
        }
        (messages, rows)
    });
    let summary = conn.execute(sql, sink).await.expect("ran");
    let (messages, rows) = collector.await.expect("collector");
    (summary, messages, rows)
}

#[tokio::test]
async fn warnings_of_a_statement_without_rows_and_of_a_query() {
    let Some((_db, conn)) = connect().await else {
        return;
    };
    // A note, on a statement without a result set.
    let (summary, messages, _) = run(
        &conn,
        "DROP TABLE IF EXISTS tablecli_no_such_table_anywhere",
        None,
    )
    .await;
    assert!(!summary.has_result_set);
    assert_eq!(messages.len(), 1, "{messages:?}");
    assert_eq!(messages[0].severity, "Note");
    assert!(
        messages[0].text.contains("tablecli_no_such_table_anywhere")
            && messages[0].text.contains("(1051)"),
        "{messages:?}"
    );
    // Two warnings on a query with a row limit (`sql_select_limit` is
    // set for it): both come, after the rows.
    let (summary, messages, rows) = run(
        &conn,
        "SELECT CAST('1x' AS SIGNED) AS a UNION ALL SELECT CAST('2y' AS SIGNED)",
        Some(1),
    )
    .await;
    assert!(summary.has_result_set);
    assert_eq!(rows, 1);
    assert_eq!(messages.len(), 2, "{messages:?}");
    assert!(
        messages.iter().all(|m| m.severity == "Warning"),
        "{messages:?}"
    );
    // None on the next statement.
    let (_, messages, _) = run(&conn, "SELECT 1", None).await;
    assert!(messages.is_empty(), "{messages:?}");
}
