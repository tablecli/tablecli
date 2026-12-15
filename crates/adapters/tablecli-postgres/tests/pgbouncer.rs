//! Through PgBouncer in transaction pooling mode with protocol-level
//! prepared statements (as hosted poolers run it), which shares a server's
//! prepared statements by their text: a PgBouncer container in front of a
//! Postgres one when Docker is running, or `TABLECLI_TEST_PGBOUNCER_URL`;
//! skipped otherwise. See `tablecli-testdb`.

use std::sync::Arc;

use tablecli_core::{Adapter, ConnectConfig, Connection, ResultEvent, RowSink, Value};
use tablecli_postgres::PostgresAdapter;

/// Runs one statement with a row limit, as opening a table does (which
/// takes the cursor path for a `SELECT`); its column names and rows.
async fn run(conn: &Arc<dyn Connection>, sql: &str) -> (Vec<String>, Vec<Vec<Value>>) {
    let (sink, mut rx) = RowSink::channel(Some(100));
    let collector = tokio::spawn(async move {
        let (mut cols, mut rows) = (Vec::new(), Vec::new());
        while let Some(ev) = rx.recv().await {
            match ev {
                ResultEvent::Columns(c) => cols = c.into_iter().map(|c| c.name).collect(),
                ResultEvent::Rows(r) => rows.extend(r.into_iter().map(Vec::from)),
                ResultEvent::ColumnsAdded(_) | ResultEvent::Message(_) => {}
            }
        }
        (cols, rows)
    });
    conn.execute(sql, sink)
        .await
        .unwrap_or_else(|e| panic!("{sql}: {e}"));
    collector.await.expect("collector")
}

/// Each statement's `FETCH` must be described afresh: one the pooler had
/// already parsed for an earlier cursor would describe that cursor's
/// columns, so a different number of them failed ("DataRow field count
/// does not match") and the same number of other types read wrong values.
#[tokio::test]
async fn statements_of_different_shapes_follow_each_other_through_pgbouncer() {
    let Some(db) = tablecli_testdb::pgbouncer().await else {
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

    let three = "SELECT 1::int4 AS a, 'one'::text AS b, true AS c";
    let three_rows = vec![vec![
        Value::Int(1),
        Value::Text("one".into()),
        Value::Bool(true),
    ]];
    for _ in 0..2 {
        // A type without a decoder: the cursor is declared again with it
        // cast to text and fetched by a second prepared `FETCH`, of the
        // same number of columns as the first but other types.
        assert_eq!(
            run(&conn, "SELECT '(1,2)'::point AS p, 7::int4 AS n").await,
            (
                vec!["p".into(), "n".into()],
                vec![vec![Value::Other("(1,2)".into()), Value::Int(7)]]
            )
        );
        assert_eq!(
            run(&conn, three).await,
            (vec!["a".into(), "b".into(), "c".into()], three_rows.clone())
        );
        // Fewer columns.
        assert_eq!(
            run(&conn, "SELECT 'only'::text AS x").await,
            (vec!["x".into()], vec![vec![Value::Text("only".into())]])
        );
        // As many, of another type: read by the last one's, it would be
        // text made of the number's bytes.
        assert_eq!(
            run(&conn, "SELECT 42::int8 AS y").await,
            (vec!["y".into()], vec![vec![Value::Int(42)]])
        );
    }
}
