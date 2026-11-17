//! The Files adapter on a local folder: big folders stay quick to list.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use tablecli_core::{Adapter, ConnectConfig, ObjectKind, ObjectPath, OptionValues};
use tablecli_duckdb::FilesAdapter;

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_of_ten_thousand_files_lists_its_first_thousand_quickly() {
    let dir = std::env::temp_dir().join(format!("tablecli-big-folder-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("dir");
    for i in 0..10_000 {
        std::fs::write(dir.join(format!("part-{i:05}.csv")), "a\n1\n").expect("file");
    }
    let mut values = OptionValues::new();
    values.insert("path".into(), dir.display().to_string());
    let conn = FilesAdapter
        .connect(
            ConnectConfig::new(FilesAdapter.options(), values, BTreeMap::new()).expect("config"),
        )
        .await
        .expect("connects");
    let started = Instant::now();
    let entries = conn.children(&ObjectPath::root()).await.expect("lists");
    let took = started.elapsed();
    // `*.csv`, the first 1,000 files, and the count of the rest.
    assert_eq!(entries.len(), 1 + 1000 + 1);
    assert_eq!(entries[0].display(), "*.csv");
    assert_eq!(entries[0].detail.as_deref(), Some("all 10000"));
    assert_eq!(entries[1].display(), "part-00000.csv");
    assert_eq!(entries[1001].kind, ObjectKind::Other);
    assert_eq!(entries[1001].display(), "… 9000 more");
    // Listing, sorting and building entries; generous for a debug build.
    assert!(took < Duration::from_secs(2), "{took:?}");
    let _ = conn.close().await;
    let _ = std::fs::remove_dir_all(dir);
}
