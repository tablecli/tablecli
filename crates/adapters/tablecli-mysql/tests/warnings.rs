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
                ResultEvent::Columns(_) | ResultEvent::ColumnsAdded(_) => {}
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
/// Without a row limit; with one, see
/// `with_a_row_limit_the_diagnostics_still_answer_about_the_edit`.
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

/// A whole number, however the server typed it.
fn number(v: &Value) -> Option<i64> {
    match v {
        Value::Int(n) => Some(*n),
        Value::UInt(n) => i64::try_from(*n).ok(),
        Value::Decimal(s) | Value::Text(s) => s.parse().ok(),
        Value::Bytes(b) => std::str::from_utf8(b).ok()?.parse().ok(),
        _ => None,
    }
}

/// With a row limit the adapter sets `sql_select_limit` before a statement
/// whose cap differs from the session's (ADR 0019). That `SET` is a
/// statement: it sets `ROW_COUNT()` to 0 and, on MySQL, clears the
/// warnings. So nothing is set before a statement that asks about the one
/// before it, whatever ran before the edit: a capped read, a statement
/// that lifted the cap, or nothing (a new session).
#[tokio::test]
async fn with_a_row_limit_the_diagnostics_still_answer_about_the_edit() {
    let Some((db, conn)) = connect().await else {
        return;
    };
    let limit = Some(1000);
    let table = format!("tablecli_limited_{}", std::process::id());
    run(&conn, &format!("DROP TABLE IF EXISTS {table}"), None).await;
    run(&conn, &format!("CREATE TABLE {table} (a TINYINT)"), None).await;
    run(
        &conn,
        &format!("INSERT INTO {table} VALUES (1), (2), (3), (4), (5)"),
        None,
    )
    .await;
    // Changes all five rows, with a warning for each, every time and
    // whatever the session's `sql_mode`.
    let edit = format!("UPDATE IGNORE {table} SET a = IF(a = 127, -1000, 1000)");
    let read = format!("SELECT * FROM {table}");
    let lift = format!("DROP TABLE IF EXISTS {table}_absent");
    let befores = [
        ("a capped read", Some(&read)),
        ("a lifted cap", Some(&lift)),
        ("nothing", None),
    ];
    // What is asked, then what is read to see the answer.
    let asks = [
        ("SHOW WARNINGS", None),
        ("SHOW COUNT(*) WARNINGS", None),
        ("SELECT ROW_COUNT()", None),
        ("SELECT @@warning_count, @@SESSION.warning_count", None),
        (
            "GET DIAGNOSTICS @n = NUMBER, @r = ROW_COUNT",
            Some("SELECT @n, @r"),
        ),
        (
            "SET @r = ROW_COUNT(), @w = @@warning_count",
            Some("SELECT @r, @w"),
        ),
    ];
    let mut wrong = Vec::new();
    for (name, before) in befores {
        for (ask, then) in asks {
            // A new session for "nothing", so that the edit is its first
            // statement.
            let conn = match before {
                Some(before) => {
                    run(&conn, before, limit).await;
                    conn.clone()
                }
                None => {
                    let parsed = MySqlAdapter.parse_target(&db.url).expect("valid test URL");
                    let config =
                        ConnectConfig::new(MySqlAdapter.options(), parsed.values, parsed.secrets)
                            .expect("config");
                    MySqlAdapter.connect(config).await.expect("connect")
                }
            };
            run(&conn, &edit, limit).await;
            let (_, _, mut rows) = run(&conn, ask, limit).await;
            if let Some(then) = then {
                rows = run(&conn, then, limit).await.2;
            }
            let right = if ask == "SHOW WARNINGS" {
                rows.len() == 5
            } else {
                let numbers: Vec<Option<i64>> = rows.iter().flatten().map(number).collect();
                !numbers.is_empty() && numbers.iter().all(|n| *n == Some(5))
            };
            if !right {
                wrong.push(format!("{ask} after {name}: {rows:?}"));
            }
        }
    }
    run(&conn, &format!("DROP TABLE {table}"), None).await;
    assert!(wrong.is_empty(), "{wrong:#?}");
}
