//! Tests against a real Postgres: a container when Docker is running, or
//! `TABLECLI_TEST_POSTGRES_URL` (see `tablecli-testdb`).

use std::sync::Arc;

use tablecli_core::{ConnectConfig, Connection};
pub(crate) use tablecli_testdb::TestDb;

/// A connection to a test Postgres, or `None` to skip. Keep the `TestDb`
/// alive while connected: dropping it removes the container.
pub(crate) async fn postgres() -> Option<(TestDb, Arc<dyn Connection>)> {
    let db = tablecli_testdb::postgres().await?;
    let adapter = crate::registry::by_id("postgres").expect("built with postgres");
    let conn = tablecli_testdb::eventually(|| async {
        let parsed = adapter.parse_target(&db.url).expect("valid test URL");
        let config =
            ConnectConfig::new(adapter.options(), parsed.values, parsed.secrets).expect("config");
        adapter.connect(config).await
    })
    .await;
    Some((db, conn))
}
