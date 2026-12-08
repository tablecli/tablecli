//! ODBC adapter against a real driver. Runs when
//! `TABLECLI_TEST_ODBC_CONNECTION` is set (a connection string without the
//! password, e.g. psqlODBC to a test PostgreSQL), with the password in
//! `TABLECLI_TEST_ODBC_PASSWORD`. Skipped otherwise.

use std::collections::BTreeMap;
use std::sync::Arc;

use tablecli_core::secrecy::SecretString;
use tablecli_core::{
    Adapter, ConnectConfig, Connection, Error, ObjectKind, ObjectPath, OptionValues, ResultEvent,
    RowSink, Value,
};
use tablecli_odbc::OdbcAdapter;

fn config(conn_str: &str) -> Option<ConnectConfig> {
    let mut values = OptionValues::new();
    values.insert("connection_string".into(), conn_str.to_owned());
    let mut secrets = BTreeMap::new();
    if let Ok(pw) = std::env::var("TABLECLI_TEST_ODBC_PASSWORD") {
        secrets.insert("password".into(), SecretString::from(pw));
    }
    ConnectConfig::new(OdbcAdapter.options(), values, secrets).ok()
}

async fn connect() -> Option<Arc<dyn Connection>> {
    let Ok(conn_str) = std::env::var("TABLECLI_TEST_ODBC_CONNECTION") else {
        eprintln!("TABLECLI_TEST_ODBC_CONNECTION not set: skipping");
        return None;
    };
    Some(
        OdbcAdapter
            .connect(config(&conn_str)?)
            .await
            .expect("connect"),
    )
}

async fn run(
    conn: &dyn Connection,
    sql: &str,
    limit: Option<u64>,
) -> Result<(tablecli_core::ExecSummary, Vec<String>, Vec<Vec<Value>>), Error> {
    let (sink, mut rx) = RowSink::channel(limit);
    let collect = tokio::spawn(async move {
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
    let summary = conn.execute(sql, sink).await?;
    let (cols, rows) = collect.await.expect("collector");
    Ok((summary, cols, rows))
}

#[tokio::test(flavor = "multi_thread")]
async fn typed_values_dml_catalog_and_errors() {
    let Some(conn) = connect().await else { return };
    let table = format!("odbc_test_{}", std::process::id());
    run(&*conn, &format!("drop table if exists {table}"), None)
        .await
        .expect("drop");
    run(
        &*conn,
        &format!(
            "create table {table} (id integer, big bigint, price numeric(10,2), ratio double precision, \
             name varchar(50), ok boolean, day date, at timestamp, data bytea)"
        ),
        None,
    )
    .await
    .expect("create");
    let (summary, _, _) = run(
        &*conn,
        &format!(
            "insert into {table} values (1, 9007199254740993, 12.50, 0.25, 'héllo', true, '2026-11-09', \
             '2026-11-09 16:15:00', '\\xcafe'), (2, null, null, null, null, false, null, null, null)"
        ),
        None,
    )
    .await
    .expect("insert");
    assert_eq!(summary.rows_affected, Some(2), "{summary:?}");

    let (summary, cols, rows) = run(&*conn, &format!("select * from {table} order by id"), None)
        .await
        .expect("select");
    assert_eq!(
        cols,
        [
            "id", "big", "price", "ratio", "name", "ok", "day", "at", "data"
        ]
    );
    assert_eq!((summary.rows, rows.len()), (2, 2));
    let r = &rows[0];
    assert_eq!(r[0], Value::Int(1));
    assert_eq!(
        r[1],
        Value::Int(9_007_199_254_740_993),
        "exact 64-bit integer"
    );
    assert_eq!(r[2], Value::Decimal("12.50".into()), "exact numeric");
    assert_eq!(r[3], Value::Float(0.25));
    assert_eq!(r[4], Value::text("héllo"));
    assert_eq!(r[5], Value::Bool(true));
    assert_eq!(r[6], Value::Date("2026-11-09".into()));
    assert_eq!(r[7], Value::Timestamp("2026-11-09 16:15:00".into()));
    assert_eq!(r[8], Value::Bytes(vec![0xca, 0xfe].into()));
    assert!(rows[1][1..5].iter().all(Value::is_null), "{:?}", rows[1]);
    assert_eq!(rows[1][5], Value::Bool(false));

    // Limit.
    let (summary, _, rows) = run(&*conn, "select generate_series(1, 1000)", Some(10))
        .await
        .expect("series");
    assert_eq!((rows.len(), summary.truncated), (10, true));

    // Catalog: schema → table → columns.
    let root = conn.children(&ObjectPath::root()).await.expect("root");
    let public = root
        .iter()
        .find(|e| e.name == "public")
        .expect("public schema");
    assert_eq!(public.kind, ObjectKind::Schema);
    let path = ObjectPath::root().child(ObjectKind::Schema, "public");
    let tables = conn.children(&path).await.expect("tables");
    assert!(tables.iter().any(|t| t.name == table), "{tables:?}");
    let cols = conn
        .children(&path.child(ObjectKind::Table, table.clone()))
        .await
        .expect("columns");
    assert_eq!(cols.len(), 9);
    assert_eq!(cols[2].detail.as_deref(), Some("numeric"));

    // Errors pass the database's message through.
    let err = run(&*conn, "select * from no_such_table_here", None)
        .await
        .expect_err("missing table");
    assert!(
        matches!(&err, Error::Query(m) if m.contains("no_such_table_here")),
        "{err:?}"
    );

    run(&*conn, &format!("drop table {table}"), None)
        .await
        .expect("cleanup");
}

#[tokio::test]
async fn refuses_passwords_in_the_connection_string() {
    let mut values = OptionValues::new();
    values.insert("connection_string".into(), "DSN=x;PWD=hunter2".into());
    let config =
        ConnectConfig::new(OdbcAdapter.options(), values, BTreeMap::new()).expect("config");
    let err = OdbcAdapter.connect(config).await.expect_err("refused");
    assert!(
        matches!(err, Error::Config(ref m) if m.contains("Password field")),
        "{err:?}"
    );
}
