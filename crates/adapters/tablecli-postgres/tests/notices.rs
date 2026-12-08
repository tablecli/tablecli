//! The server's notices reach the statement that raised them, as messages
//! in its result. Against a real server, as `postgres.rs` (skipped
//! without one).

use std::sync::Arc;

use tablecli_core::{
    Adapter, ConnectConfig, Connection, Error, ExecSummary, MAX_MESSAGES, Message, ResultEvent,
    RowSink,
};
use tablecli_postgres::PostgresAdapter;
use tablecli_testdb::TestDb;

async fn connect() -> Option<(TestDb, Arc<dyn Connection>)> {
    let db = tablecli_testdb::postgres().await?;
    let conn = tablecli_testdb::eventually(|| async {
        let parsed = PostgresAdapter
            .parse_target(&db.url)
            .expect("valid test URL");
        let config = ConnectConfig::new(PostgresAdapter.options(), parsed.values, parsed.secrets)
            .expect("config");
        PostgresAdapter.connect(config).await
    })
    .await;
    Some((db, conn))
}

/// What a statement sent, in order: `M` for a message, `R` for a row
/// (one per row), `C` for the columns.
#[derive(Debug, Default)]
struct Got {
    order: String,
    messages: Vec<Message>,
}

async fn run(
    conn: &Arc<dyn Connection>,
    sql: &str,
    limit: Option<u64>,
) -> (Result<ExecSummary, Error>, Got) {
    let (sink, mut rx) = RowSink::channel(limit);
    let collector = tokio::spawn(async move {
        let mut got = Got::default();
        while let Some(ev) = rx.recv().await {
            match ev {
                ResultEvent::Columns(_) | ResultEvent::ColumnsAdded(_) => got.order.push('C'),
                ResultEvent::Rows(r) => got.order.extend(r.iter().map(|_| 'R')),
                ResultEvent::Message(m) => {
                    got.order.push('M');
                    got.messages.push(m);
                }
            }
        }
        got
    });
    let result = conn.execute(sql, sink).await;
    (result, collector.await.expect("collector"))
}

#[tokio::test]
async fn a_do_block_that_raises_a_notice_shows_it_with_its_detail_and_hint() {
    let Some((_db, conn)) = connect().await else {
        return;
    };
    let (result, got) = run(
        &conn,
        "DO $$ BEGIN RAISE NOTICE 'hello %', 42 USING DETAIL = 'the detail', HINT = 'a hint'; \
         RAISE WARNING 'careful'; END $$",
        None,
    )
    .await;
    let summary = result.expect("ran");
    assert!(!summary.has_result_set);
    assert_eq!(summary.messages_dropped, 0);
    assert_eq!(
        got.messages,
        vec![
            Message::new("NOTICE", "hello 42\nDETAIL: the detail\nHINT: a hint"),
            Message::new("WARNING", "careful"),
        ]
    );
    // The next statement has none of them.
    let (_, got) = run(&conn, "SELECT 1", None).await;
    assert!(got.messages.is_empty(), "{:?}", got.messages);
}

#[tokio::test]
async fn notices_before_an_error_still_come() {
    let Some((_db, conn)) = connect().await else {
        return;
    };
    let (result, got) = run(
        &conn,
        "DO $$ BEGIN RAISE NOTICE 'first'; RAISE EXCEPTION 'then this'; END $$",
        None,
    )
    .await;
    assert!(result.is_err());
    assert_eq!(got.messages, vec![Message::new("NOTICE", "first")]);
}

#[tokio::test]
async fn vacuum_verbose_shows_its_lines() {
    let Some((_db, conn)) = connect().await else {
        return;
    };
    let name = format!("tablecli_vacuum_{}", std::process::id());
    let (r, _) = run(&conn, &format!("DROP TABLE IF EXISTS {name}"), None).await;
    r.expect("drop");
    let (r, _) = run(
        &conn,
        &format!("CREATE TABLE {name} AS SELECT generate_series(1, 100) AS n"),
        None,
    )
    .await;
    r.expect("create");
    let (result, got) = run(&conn, &format!("VACUUM VERBOSE {name}"), None).await;
    let _ = run(&conn, &format!("DROP TABLE {name}"), None).await;
    result.expect("vacuumed");
    assert!(!got.messages.is_empty());
    assert!(
        got.messages
            .iter()
            .all(|m| m.severity == "INFO" && !m.text.is_empty()),
        "{:?}",
        got.messages
    );
    assert!(
        got.messages.iter().any(|m| m.text.contains(&name)),
        "names the table: {:?}",
        got.messages
    );
}

/// A query whose rows raise notices: both arrive, each notice before the
/// rows that came after it; through a cursor (a row limit) as without.
#[tokio::test]
async fn a_statement_with_rows_and_notices_has_both() {
    let Some((_db, conn)) = connect().await else {
        return;
    };
    let name = format!("tablecli_noisy_{}", std::process::id());
    let (r, _) = run(
        &conn,
        &format!(
            "CREATE OR REPLACE FUNCTION {name}(i int) RETURNS int LANGUAGE plpgsql AS \
             $$ BEGIN RAISE NOTICE 'row %', i; RETURN i; END $$"
        ),
        None,
    )
    .await;
    r.expect("function");
    for limit in [None, Some(100)] {
        let (result, got) = run(
            &conn,
            &format!("SELECT {name}(i) FROM generate_series(1, 3) AS i"),
            limit,
        )
        .await;
        let summary = result.expect("ran");
        assert_eq!(summary.rows, 3);
        let texts: Vec<&str> = got.messages.iter().map(|m| m.text.as_str()).collect();
        assert_eq!(texts, ["row 1", "row 2", "row 3"], "limit {limit:?}");
        assert_eq!(got.order.matches('R').count(), 3);
        assert!(
            got.order.starts_with("CM"),
            "{} (limit {limit:?})",
            got.order
        );
    }
    let _ = run(&conn, &format!("DROP FUNCTION {name}(int)"), None).await;
}

/// A loop of 100,000 notices: the statement keeps the first 1,000 and
/// says how many more came, and the rest are never held.
#[tokio::test]
async fn a_hundred_thousand_notices_end_with_the_count() {
    let Some((_db, conn)) = connect().await else {
        return;
    };
    let (result, got) = run(
        &conn,
        "DO $$ BEGIN FOR i IN 1..100000 LOOP RAISE NOTICE 'notice %', i; END LOOP; END $$",
        None,
    )
    .await;
    let summary = result.expect("ran");
    assert_eq!(got.messages.len(), MAX_MESSAGES);
    assert_eq!(got.messages[0].text, "notice 1");
    assert_eq!(got.messages[MAX_MESSAGES - 1].text, "notice 1000");
    assert_eq!(summary.messages_dropped, 99_000);
}

/// What tablecli sends for its own purposes around the user's statement
/// (the cursor's `BEGIN`, `SAVEPOINT`, `ROLLBACK`…) never shows as the
/// user's: a syntax error through the cursor path gives the error alone,
/// outside a transaction and inside one (the savepoint path). The user's
/// own notices through the cursor still come: see
/// `a_statement_with_rows_and_notices_has_both`.
#[tokio::test]
async fn the_adapters_own_statements_say_nothing() {
    let Some((_db, conn)) = connect().await else {
        return;
    };
    let (result, got) = run(&conn, "select 1 fro x", Some(10)).await;
    assert!(result.is_err());
    assert!(got.messages.is_empty(), "{:?}", got.messages);
    let (r, _) = run(&conn, "BEGIN", None).await;
    r.expect("begin");
    let (result, got) = run(&conn, "select 1 fro x", Some(10)).await;
    assert!(result.is_err());
    assert!(got.messages.is_empty(), "{:?}", got.messages);
    let (r, got) = run(&conn, "ROLLBACK", None).await;
    r.expect("rollback");
    assert!(got.messages.is_empty(), "{:?}", got.messages);
}

/// A notice longer than what a statement keeps shows its beginning, cut
/// and marked; the budget is then spent, and the next is only counted.
#[tokio::test]
async fn a_notice_too_long_is_cut() {
    let Some((_db, conn)) = connect().await else {
        return;
    };
    let (result, got) = run(
        &conn,
        "DO $$ BEGIN RAISE NOTICE '%', repeat('x', 3000000); RAISE NOTICE 'after'; END $$",
        None,
    )
    .await;
    let summary = result.expect("ran");
    assert_eq!(got.messages.len(), 1);
    let text = &got.messages[0].text;
    assert!(text.starts_with("xxxx"));
    assert!(
        text.ends_with("x … (cut: 2.9 MiB)"),
        "{}",
        &text[text.len() - 30..]
    );
    assert!(got.messages[0].size() <= tablecli_core::MAX_MESSAGE_BYTES);
    assert_eq!(summary.messages_dropped, 1, "'after'");
}
