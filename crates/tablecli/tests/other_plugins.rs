//! Plugins that aren't ours: the Python reference plugin (proves the
//! protocol works from another language) and deliberately broken plugins
//! (the host must fail cleanly, never hang or panic).

#![cfg(unix)]

use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use tablecli_core::{
    Adapter, ConnectConfig, Connection, Error, ObjectPath, OptionValues, ResultEvent, RowSink,
    Value,
};
use tablecli_plugin::host::PluginAdapter;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("tablecli-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    dir
}

fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, body).expect("write script");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    path
}

fn has_python() -> bool {
    std::process::Command::new("python3")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

fn csv_plugin() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/plugins/tablecli-csv")
}

async fn rows(conn: &dyn Connection, sql: &str, limit: Option<u64>) -> (bool, Vec<Vec<Value>>) {
    let (sink, mut rx) = RowSink::channel(limit);
    let collect = tokio::spawn(async move {
        let mut out = Vec::new();
        while let Some(ev) = rx.recv().await {
            if let ResultEvent::Rows(r) = ev {
                out.extend(r.into_iter().map(Vec::from));
            }
        }
        out
    });
    let summary = conn.execute(sql, sink).await.expect("query");
    (summary.truncated, collect.await.expect("collect"))
}

#[tokio::test(flavor = "multi_thread")]
async fn python_reference_plugin() {
    if !has_python() {
        eprintln!("python3 not found: skipping");
        return;
    }
    let plugin = PluginAdapter::probe(&csv_plugin()).expect("python plugin answers hello");
    assert_eq!(plugin.info().id, "csv");
    assert!(plugin.parse_target("sales.csv").is_some());

    let dir = temp_dir("csv");
    let mut lines = String::from("id,name\n");
    for i in 0..1500 {
        lines.push_str(&format!("{i},name {i}\n"));
    }
    std::fs::write(dir.join("people.csv"), lines).expect("csv");
    let mut values = OptionValues::new();
    values.insert("path".into(), dir.to_string_lossy().into_owned());
    let config = ConnectConfig::new(plugin.options(), values, BTreeMap::new()).expect("config");
    let conn = plugin.connect(config).await.expect("connect");

    let (_, r) = rows(&*conn, "select count(*), max(name) from people", None).await;
    assert_eq!(r, vec![vec![Value::Int(1500), Value::text("name 999")]]);
    let (truncated, r) = rows(&*conn, "select * from people", Some(100)).await;
    assert_eq!(
        (r.len(), truncated),
        (100, true),
        "limit across 512-row batches"
    );
    let tables = conn.children(&ObjectPath::root()).await.expect("tables");
    assert_eq!(tables[0].name, "people");
    let err = conn
        .execute("select nope from people", RowSink::channel(None).0)
        .await
        .expect_err("bad column");
    assert!(
        matches!(err, Error::Query(ref m) if m.contains("nope")),
        "{err:?}"
    );
    conn.close().await.expect("close");
    let _ = std::fs::remove_dir_all(dir);
}

const HELLO: &str = r#"{"protocol":1,"adapter":{"id":"broken","name":"Broken","options":[]}}"#;

#[test]
fn junk_output_is_ignored_and_bad_plugins_are_rejected() {
    let dir = temp_dir("broken");
    // Prints junk before a valid reply: the junk is skipped.
    let noisy = script(
        &dir,
        "tablecli-noisy",
        &format!(
            "#!/bin/sh\necho 'starting up...'\nread line\necho '{{\"id\":0,\"result\":{HELLO}}}'\n"
        ),
    );
    assert_eq!(
        PluginAdapter::probe(&noisy)
            .expect("noisy but valid")
            .info()
            .id,
        "broken"
    );

    // Exits without answering.
    let quits = script(&dir, "tablecli-quits", "#!/bin/sh\nexit 1\n");
    assert!(PluginAdapter::probe(&quits).is_err());

    // Answers with an invalid adapter id.
    let bad_id = script(
        &dir,
        "tablecli-badid",
        "#!/bin/sh\nread line\necho '{\"id\":0,\"result\":{\"protocol\":1,\"adapter\":{\"id\":\"../Bad\"}}}'\n",
    );
    assert!(
        PluginAdapter::probe(&bad_id)
            .expect_err("invalid id")
            .contains("id")
    );

    // Never answers: gives up after the probe timeout and its one retry
    // (for a slow first start) instead of hanging.
    let hangs = script(&dir, "tablecli-hangs", "#!/bin/sh\nsleep 60\n");
    let started = Instant::now();
    assert!(
        PluginAdapter::probe(&hangs)
            .expect_err("hangs")
            .contains("in time")
    );
    assert!(
        started.elapsed()
            < tablecli_plugin::host::PROBE_TIMEOUT
                + tablecli_plugin::host::SLOW_START_TIMEOUT
                + Duration::from_secs(2)
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plugin_that_dies_fails_requests_instead_of_hanging() {
    let dir = temp_dir("dies");
    // Answers `hello` and `connect`, then exits on the next request.
    let body = format!(
        "#!/bin/sh\n\
         read line; id=$(echo \"$line\" | sed 's/.*\"id\":\\([0-9]*\\).*/\\1/'); echo \"{{\\\"id\\\":$id,\\\"result\\\":{hello}}}\"\n\
         read line; id=$(echo \"$line\" | sed 's/.*\"id\":\\([0-9]*\\).*/\\1/'); echo \"{{\\\"id\\\":$id,\\\"result\\\":{{}}}}\"\n\
         read line; exit 3\n",
        hello = HELLO.replace('"', "\\\"")
    );
    let dies = script(&dir, "tablecli-dies", &body);
    let plugin = PluginAdapter::probe(&dies).expect("probe");
    let config =
        ConnectConfig::new(plugin.options(), OptionValues::new(), BTreeMap::new()).expect("config");
    let conn = plugin.connect(config).await.expect("connect");
    let outcome = tokio::time::timeout(
        Duration::from_secs(5),
        conn.execute("select 1", RowSink::channel(None).0),
    )
    .await
    .expect("doesn't hang");
    assert!(matches!(outcome, Err(Error::Closed)), "{outcome:?}");
    // Later requests fail straight away too.
    assert!(matches!(
        conn.children(&ObjectPath::root()).await,
        Err(Error::Closed)
    ));
    let _ = std::fs::remove_dir_all(dir);
}

/// A plugin sends `message` events only to a host that said in `hello`
/// that it takes them (a host of 0.1.0 doesn't); the host passes them on
/// in the statement's result, with the count the plugin didn't send.
#[tokio::test(flavor = "multi_thread")]
async fn a_plugin_sends_messages_to_a_host_that_takes_them() {
    let dir = temp_dir("messages");
    let id = "id=$(echo \"$line\" | sed 's/.*\"id\":\\([0-9]*\\).*/\\1/')";
    let body = format!(
        "#!/bin/sh\n\
         read line; {id}; case \"$line\" in *'\"messages\":true'*) m=1;; *) m=0;; esac\n\
         echo \"{{\\\"id\\\":$id,\\\"result\\\":{hello}}}\"\n\
         read line; {id}; echo \"{{\\\"id\\\":$id,\\\"result\\\":{{}}}}\"\n\
         read line; {id}\n\
         if [ $m = 1 ]; then echo \"{{\\\"id\\\":$id,\\\"event\\\":\\\"message\\\",\\\"severity\\\":\\\"NOTICE\\\",\\\"text\\\":\\\"from the plugin\\\"}}\"; fi\n\
         echo \"{{\\\"id\\\":$id,\\\"result\\\":{{\\\"has_result_set\\\":false,\\\"rows\\\":0,\\\"truncated\\\":false,\\\"rows_affected\\\":null,\\\"messages_dropped\\\":4}}}}\"\n\
         read line\n",
        hello = HELLO.replace('"', "\\\"")
    );
    let talks = script(&dir, "tablecli-talks", &body);
    let plugin = PluginAdapter::probe(&talks).expect("probe");
    let config =
        ConnectConfig::new(plugin.options(), OptionValues::new(), BTreeMap::new()).expect("config");
    let conn = plugin.connect(config).await.expect("connect");
    let (sink, mut rx) = RowSink::channel(None);
    let collect = tokio::spawn(async move {
        let mut messages = Vec::new();
        while let Some(ev) = rx.recv().await {
            if let ResultEvent::Message(m) = ev {
                messages.push(m);
            }
        }
        messages
    });
    let summary = tokio::time::timeout(Duration::from_secs(10), conn.execute("vacuum", sink))
        .await
        .expect("doesn't hang")
        .expect("ran");
    let messages = collect.await.expect("collect");
    assert_eq!(
        messages,
        vec![tablecli_core::Message::new("NOTICE", "from the plugin")]
    );
    assert_eq!(summary.messages_dropped, 4);
    let _ = std::fs::remove_dir_all(dir);
}
