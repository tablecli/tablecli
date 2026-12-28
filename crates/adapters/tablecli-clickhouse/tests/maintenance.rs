//! The ClickHouse maintenance actions against a real server (skipped
//! without one, as `clickhouse.rs`): which are offered on which engine,
//! the partitions read from `system.parts`, and each run with its effect
//! (a partition dropped is gone, one detached is in `detached_parts` and
//! offered to attach, which brings its rows back; merges stopped refuse
//! an `OPTIMIZE` until they are started, a dictionary reloaded sees its
//! source's new rows). A read-only connection refuses every statement.

use std::sync::Arc;

use tablecli_clickhouse::ClickHouseAdapter;
use tablecli_core::dashboard::{Content, Maintenance, Offered, offered};
use tablecli_core::{
    Adapter, ConnectConfig, Connection, Dialect, ObjectKind, ObjectPath, Value, collect_rows,
};

async fn connect(url: &str, read_only: bool) -> Arc<dyn Connection> {
    tablecli_testdb::eventually(|| async {
        let mut parsed = ClickHouseAdapter.parse_target(url).expect("valid test URL");
        if read_only {
            parsed
                .values
                .insert(tablecli_core::READ_ONLY_OPTION.into(), "true".into());
        }
        let config = ConnectConfig::new(ClickHouseAdapter.options(), parsed.values, parsed.secrets)
            .expect("config");
        ClickHouseAdapter.connect(config).await
    })
    .await
}

async fn ok(conn: &Arc<dyn Connection>, sql: &str) -> Vec<Vec<Value>> {
    collect_rows(conn.as_ref(), sql)
        .await
        .unwrap_or_else(|e| panic!("{e}\n{sql}"))
}

/// The first value of `sql`, as text.
async fn one(conn: &Arc<dyn Connection>, sql: &str) -> String {
    ok(conn, sql)
        .await
        .first()
        .and_then(|r| r.first())
        .map(ToString::to_string)
        .unwrap_or_default()
}

async fn actions(conn: &Arc<dyn Connection>) -> Vec<Maintenance> {
    conn.dashboard()
        .await
        .expect("read")
        .expect("ClickHouse has one")
        .pages
        .into_iter()
        .filter_map(|p| match p.content {
            Content::Actions(a) => Some(a),
            _ => None,
        })
        .flatten()
        .collect()
}

async fn offered_for(
    conn: &Arc<dyn Connection>,
    all: &[Maintenance],
    path: &ObjectPath,
) -> Vec<Offered> {
    offered(
        all.iter().cloned(),
        conn.as_ref(),
        Dialect::ClickHouse,
        path,
    )
    .await
    .expect("listed")
}

fn names(o: &[Offered]) -> Vec<&str> {
    o.iter().map(|o| o.action.name.as_str()).collect()
}

/// The statement of the action whose name starts with `name`.
fn statement(o: &[Offered], name: &str) -> String {
    o.iter()
        .find(|o| o.action.name.starts_with(name))
        .unwrap_or_else(|| panic!("{name} in {:?}", names(o)))
        .sql
        .clone()
}

#[tokio::test]
async fn each_action_is_offered_on_its_engines_and_does_what_it_says() {
    let Some(db) = tablecli_testdb::clickhouse().await else {
        return;
    };
    let conn = connect(&db.url, false).await;
    // A database whose name needs quoting.
    let name = format!("maint db {}", std::process::id());
    let q = format!("`{name}`");
    let u = tablecli_core::ServerUrl::parse(&db.url).expect("test URL");
    let source = format!(
        "SOURCE(CLICKHOUSE(DB '{name}' TABLE 'src' USER '{}' PASSWORD '{}'))",
        u.user.unwrap_or_else(|| "default".into()),
        u.password.unwrap_or_default()
    );
    for sql in [
        format!("DROP DATABASE IF EXISTS {q}"),
        format!("CREATE DATABASE {q}"),
        format!(
            "CREATE TABLE {q}.events (d Date, id UInt32) ENGINE = MergeTree \
             PARTITION BY toYYYYMM(d) ORDER BY id"
        ),
        // Three months, and a second part in January.
        format!(
            "INSERT INTO {q}.events SELECT toDate('2024-01-01') + number, number \
             FROM numbers(90)"
        ),
        format!("INSERT INTO {q}.events VALUES ('2024-01-15', 1000)"),
        format!("CREATE TABLE {q}.plain (id UInt32) ENGINE = ReplacingMergeTree ORDER BY id"),
        format!("INSERT INTO {q}.plain VALUES (1)"),
        format!("CREATE TABLE {q}.logs (id UInt32) ENGINE = Log"),
        format!("CREATE TABLE {q}.src (id UInt64, name String) ENGINE = MergeTree ORDER BY id"),
        format!("INSERT INTO {q}.src VALUES (1, 'one')"),
        format!(
            "CREATE DICTIONARY {q}.names (id UInt64, name String) PRIMARY KEY id {source} \
             LAYOUT(FLAT()) LIFETIME(0)"
        ),
    ] {
        ok(&conn, &sql).await;
    }
    let all = actions(&conn).await;
    let dbp = ObjectPath::root().child(ObjectKind::Database, &name);
    let table = |t: &str| dbp.child(ObjectKind::Table, t);

    // A partitioned MergeTree table: everything, once for each partition;
    // nothing to attach, nothing being detached.
    let events = offered_for(&conn, &all, &table("events")).await;
    let want = [
        "Optimize",
        "Optimize final",
        "Drop partition 202401  (32 rows, ",
        "Drop partition 202402  (29 rows, ",
        "Drop partition 202403  (30 rows, ",
        "Detach partition 202401  (32 rows, ",
        "Detach partition 202402  (29 rows, ",
        "Detach partition 202403  (30 rows, ",
        "Stop merges",
        "Start merges",
    ];
    assert_eq!(events.len(), want.len(), "{:?}", names(&events));
    for (w, o) in want.iter().zip(&events) {
        assert!(o.action.name.starts_with(w), "{w}: {:?}", names(&events));
    }
    assert_eq!(
        statement(&events, "Drop partition 202402"),
        format!("ALTER TABLE {q}.`events` DROP PARTITION ID '202402'")
    );
    // Unpartitioned: no partition to drop (its one partition is the
    // whole table). Not MergeTree: nothing. A dictionary: its reload.
    let plain = offered_for(&conn, &all, &table("plain")).await;
    assert_eq!(
        names(&plain),
        ["Optimize", "Optimize final", "Stop merges", "Start merges"]
    );
    assert!(offered_for(&conn, &all, &table("logs")).await.is_empty());
    let dict = dbp.child(ObjectKind::Dictionary, "names");
    let reload = offered_for(&conn, &all, &dict).await;
    assert_eq!(names(&reload), ["Reload dictionary"]);
    assert_eq!(
        reload[0].sql,
        format!("SYSTEM RELOAD DICTIONARY {q}.`names`")
    );

    // A read-only connection runs none of them.
    let read_only = connect(&db.url, true).await;
    for o in events.iter().chain(&reload) {
        assert!(
            collect_rows(read_only.as_ref(), &o.sql).await.is_err(),
            "{} ran read-only",
            o.sql
        );
    }

    let parts = |p: &str| {
        format!(
            "SELECT count() FROM system.parts WHERE database = '{name}' AND table = 'events' \
             AND active AND partition_id = '{p}'"
        )
    };
    // Optimize final: January's two parts become one.
    assert_eq!(one(&conn, &parts("202401")).await, "2");
    ok(&conn, &statement(&events, "Optimize final")).await;
    assert_eq!(one(&conn, &parts("202401")).await, "1");
    // Merges stopped: an OPTIMIZE is refused until they start again.
    ok(
        &conn,
        &format!("INSERT INTO {q}.events VALUES ('2024-01-20', 1001)"),
    )
    .await;
    ok(&conn, &statement(&events, "Stop merges")).await;
    let refused = collect_rows(conn.as_ref(), &statement(&events, "Optimize final")).await;
    assert!(
        refused
            .as_ref()
            .is_err_and(|e| e.to_string().contains("ABORTED")),
        "{refused:?}"
    );
    assert_eq!(one(&conn, &parts("202401")).await, "2");
    ok(&conn, &statement(&events, "Start merges")).await;
    ok(&conn, &statement(&events, "Optimize final")).await;
    assert_eq!(one(&conn, &parts("202401")).await, "1");
    // Drop: the partition is gone, the others stay.
    ok(&conn, &statement(&events, "Drop partition 202402")).await;
    assert_eq!(one(&conn, &parts("202402")).await, "0");
    let rows = format!("SELECT count() FROM {q}.events");
    assert_eq!(one(&conn, &rows).await, "63");
    // Detach: its rows are no longer read, its parts are detached.
    ok(&conn, &statement(&events, "Detach partition 202403")).await;
    assert_eq!(one(&conn, &parts("202403")).await, "0");
    assert_eq!(one(&conn, &rows).await, "33");
    let detached = format!(
        "SELECT count() FROM system.detached_parts WHERE database = '{name}' \
         AND table = 'events' AND partition_id = '202403'"
    );
    assert_eq!(one(&conn, &detached).await, "1");
    // What is left is offered: the dropped and detached partitions not;
    // the detached one is offered to attach, alone.
    let now = offered_for(&conn, &all, &table("events")).await;
    assert_eq!(
        now.iter()
            .filter(|o| o.action.name.starts_with("Drop partition"))
            .count(),
        1,
        "{:?}",
        names(&now)
    );
    let attach: Vec<&str> = names(&now)
        .into_iter()
        .filter(|n| n.starts_with("Attach"))
        .collect();
    assert_eq!(attach, ["Attach partition 202403  (1 detached part)"]);
    let attach = statement(&now, "Attach partition 202403");
    assert_eq!(
        attach,
        format!("ALTER TABLE {q}.`events` ATTACH PARTITION ID '202403'")
    );
    // Read-only refuses it; run, the rows are back and the offer gone.
    assert!(
        collect_rows(read_only.as_ref(), &attach).await.is_err(),
        "{attach} ran read-only"
    );
    assert_eq!(one(&conn, &detached).await, "1");
    ok(&conn, &attach).await;
    assert_eq!(one(&conn, &rows).await, "63");
    assert_eq!(one(&conn, &parts("202403")).await, "1");
    assert_eq!(one(&conn, &detached).await, "0");
    let after = offered_for(&conn, &all, &table("events")).await;
    assert!(
        !names(&after).iter().any(|n| n.starts_with("Attach")),
        "{:?}",
        names(&after)
    );
    assert_eq!(
        after
            .iter()
            .filter(|o| o.action.name.starts_with("Detach partition"))
            .count(),
        2,
        "{:?}",
        names(&after)
    );
    // Reload: the dictionary sees the source's new row.
    let count = format!("SELECT count() FROM {q}.names");
    assert_eq!(one(&conn, &count).await, "1");
    ok(&conn, &format!("INSERT INTO {q}.src VALUES (2, 'two')")).await;
    assert_eq!(one(&conn, &count).await, "1", "LIFETIME(0): not reloaded");
    ok(&conn, &reload[0].sql).await;
    assert_eq!(one(&conn, &count).await, "2");

    ok(&conn, &format!("DROP DATABASE {q}")).await;
}
