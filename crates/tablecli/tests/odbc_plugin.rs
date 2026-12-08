//! The ODBC plugin through the plugin host, compared with the in-process
//! ODBC adapter. Needs the `odbc-plugin` feature and a test database:
//! `TABLECLI_TEST_ODBC_CONNECTION` (+ `TABLECLI_TEST_ODBC_PASSWORD`), as for
//! the adapter's own tests. Skipped without them.

#![cfg(feature = "odbc-plugin")]

use std::collections::BTreeMap;
use std::path::Path;

use tablecli_core::secrecy::SecretString;
use tablecli_core::{
    Adapter, ConnectConfig, Connection, ObjectPath, OptionValues, ResultEvent, Row, RowSink,
};
use tablecli_plugin::host::PluginAdapter;

fn config(adapter: &dyn Adapter, conn_str: &str) -> ConnectConfig {
    let mut values = OptionValues::new();
    values.insert("connection_string".into(), conn_str.to_owned());
    let mut secrets = BTreeMap::new();
    if let Ok(pw) = std::env::var("TABLECLI_TEST_ODBC_PASSWORD") {
        secrets.insert("password".into(), SecretString::from(pw));
    }
    ConnectConfig::new(adapter.options(), values, secrets).expect("config")
}

async fn rows(conn: &dyn Connection, sql: &str) -> (Vec<String>, Vec<Row>) {
    let (sink, mut rx) = RowSink::channel(None);
    let collect = tokio::spawn(async move {
        let (mut cols, mut rows) = (Vec::new(), Vec::new());
        while let Some(ev) = rx.recv().await {
            match ev {
                ResultEvent::Columns(c) => {
                    cols = c
                        .into_iter()
                        .map(|c| format!("{}:{}", c.name, c.type_name))
                        .collect()
                }
                ResultEvent::Rows(r) => rows.extend(r),
                ResultEvent::ColumnsAdded(_) | ResultEvent::Message(_) => {}
            }
        }
        (cols, rows)
    });
    conn.execute(sql, sink).await.expect(sql);
    collect.await.expect("collect")
}

#[tokio::test(flavor = "multi_thread")]
async fn plugin_matches_in_process_adapter() {
    let Ok(conn_str) = std::env::var("TABLECLI_TEST_ODBC_CONNECTION") else {
        eprintln!("TABLECLI_TEST_ODBC_CONNECTION not set: skipping");
        return;
    };
    let plugin =
        PluginAdapter::probe(Path::new(env!("CARGO_BIN_EXE_tablecli-odbc"))).expect("probe");
    assert_eq!(plugin.info().id, "odbc");
    let local = tablecli_odbc::OdbcAdapter;
    assert_eq!(
        plugin.describe(&config(plugin, &conn_str).values().clone()),
        local.describe(&config(&local, &conn_str).values().clone())
    );

    let via_plugin = plugin
        .connect(config(plugin, &conn_str))
        .await
        .expect("plugin connects");
    let in_process = local
        .connect(config(&local, &conn_str))
        .await
        .expect("connects");
    let sql = "select 1::int as i, 9007199254740993::bigint as b, 12.50::numeric(10,2) as n, 0.25::float8 as f, \
               'héllo'::varchar as s, true as t, date '2026-11-09' as d, timestamp '2026-11-09 16:15:00' as ts, \
               '\\xcafe'::bytea as bin, null::int as nothing";
    assert_eq!(rows(&*via_plugin, sql).await, rows(&*in_process, sql).await);
    assert_eq!(
        via_plugin
            .children(&ObjectPath::root())
            .await
            .expect("plugin catalog"),
        in_process
            .children(&ObjectPath::root())
            .await
            .expect("catalog")
    );
    via_plugin.close().await.expect("close");
}
