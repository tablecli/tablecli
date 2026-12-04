//! Tests against real servers: a container when Docker is running, or
//! `TABLECLI_TEST_POSTGRES_URL` / `TABLECLI_TEST_MYSQL_URL` /
//! `TABLECLI_TEST_SQLSERVER_URL` / `TABLECLI_TEST_CLICKHOUSE_URL` (see
//! `tablecli-testdb`).

use std::sync::Arc;

use tablecli_core::{ConnectConfig, Connection};
pub(crate) use tablecli_testdb::TestDb;

/// A connection to a test Postgres, or `None` to skip. Keep the `TestDb`
/// alive while connected: dropping it removes the container.
#[cfg(feature = "postgres")]
pub(crate) async fn postgres() -> Option<(TestDb, Arc<dyn Connection>)> {
    let db = tablecli_testdb::postgres().await?;
    connect(db, "postgres").await
}

/// A connection to a test MySQL (or MariaDB), or `None` to skip.
#[cfg(feature = "mysql")]
pub(crate) async fn mysql() -> Option<(TestDb, Arc<dyn Connection>)> {
    let db = tablecli_testdb::mysql().await?;
    connect(db, "mysql").await
}

/// A connection to a test ClickHouse, or `None` to skip.
#[cfg(feature = "clickhouse")]
pub(crate) async fn clickhouse() -> Option<(TestDb, Arc<dyn Connection>)> {
    let db = tablecli_testdb::clickhouse().await?;
    connect(db, "clickhouse").await
}

/// A connection to a test SQL Server, or `None` to skip.
#[cfg(feature = "sqlserver")]
pub(crate) async fn sqlserver() -> Option<(TestDb, Arc<dyn Connection>)> {
    let db = tablecli_testdb::sqlserver().await?;
    connect(db, "sqlserver").await
}

async fn connect(db: TestDb, adapter: &str) -> Option<(TestDb, Arc<dyn Connection>)> {
    let adapter = crate::registry::by_id(adapter).expect("adapter built in");
    let conn = tablecli_testdb::eventually(|| async {
        let parsed = adapter.parse_target(&db.url).expect("valid test URL");
        let config =
            ConnectConfig::new(adapter.options(), parsed.values, parsed.secrets).expect("config");
        adapter.connect(config).await
    })
    .await;
    Some((db, conn))
}
