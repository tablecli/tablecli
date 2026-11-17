//! The Files adapter on S3 (ADR 0016), against an S3-compatible server in a
//! container (or `TABLECLI_TEST_S3_ENDPOINT`); skipped without Docker.

use std::collections::BTreeMap;
use std::sync::Arc;

use tablecli_core::secrecy::SecretString;
use tablecli_core::{
    Adapter, ConnectConfig, Connection, Dialect, Error, ObjectKind, ObjectPath, OptionValues,
    ResultEvent, Row, RowSink, Value,
};
use tablecli_duckdb::FilesAdapter;

fn config(path: &str, endpoint: &str) -> ConnectConfig {
    let mut values = OptionValues::new();
    values.insert("path".into(), path.into());
    values.insert("endpoint".into(), endpoint.into());
    values.insert("region".into(), "us-east-1".into());
    values.insert("access_key_id".into(), "test".into());
    let mut secrets = BTreeMap::new();
    secrets.insert("secret_access_key".into(), SecretString::from("test"));
    ConnectConfig::new(FilesAdapter.options(), values, secrets).expect("config")
}

async fn run(conn: &dyn Connection, sql: &str) -> (Result<(), Error>, Vec<Row>) {
    let (tx, mut rx) = tokio::sync::mpsc::channel(8);
    let collect = tokio::spawn(async move {
        let mut rows = Vec::new();
        while let Some(ev) = rx.recv().await {
            if let ResultEvent::Rows(r) = ev {
                rows.extend(r);
            }
        }
        rows
    });
    let r = conn.execute(sql, RowSink::new(tx, None)).await.map(|_| ());
    (r, collect.await.expect("rows"))
}

async fn create_bucket(endpoint: &str, name: &str) {
    let http = aws_smithy_http_client::Builder::new()
        .tls_provider(aws_smithy_http_client::tls::Provider::Rustls(
            aws_smithy_http_client::tls::rustls_provider::CryptoMode::Ring,
        ))
        .build_https();
    let conf = aws_sdk_s3::Config::builder()
        .behavior_version(aws_sdk_s3::config::BehaviorVersion::latest())
        .http_client(http)
        .region(aws_sdk_s3::config::Region::new("us-east-1"))
        .endpoint_url(endpoint)
        .force_path_style(true)
        .credentials_provider(aws_sdk_s3::config::Credentials::new(
            "test", "test", None, None, "test",
        ))
        .build();
    let client = aws_sdk_s3::Client::from_conf(conf);
    // SeaweedFS may need a moment after it says it's listening.
    tablecli_testdb::eventually(|| async {
        client.create_bucket().bucket(name).send().await.map(|_| ())
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn lists_reads_and_explains_a_bucket() {
    let Some(server) = tablecli_testdb::s3().await else {
        return;
    };
    let endpoint = server.url.clone();
    create_bucket(&endpoint, "tablecli-test").await;

    // The whole bucket; DuckDB writes the files through the same secret.
    let conn: Arc<dyn Connection> = FilesAdapter
        .connect(config("s3://tablecli-test/", &endpoint))
        .await
        .expect("connects");
    for sql in [
        "COPY (SELECT 1 AS id, 10 AS amount UNION ALL SELECT 2, 20) TO 's3://tablecli-test/data/jan.csv'",
        "COPY (SELECT 3 AS id, 30 AS amount) TO 's3://tablecli-test/data/feb.csv'",
        "COPY (SELECT range AS id, range % 3 AS k FROM range(9)) TO 's3://tablecli-test/data/sales' (FORMAT parquet, PARTITION_BY k)",
        "COPY (SELECT 'x' AS note) TO 's3://tablecli-test/data/readme.txt' (FORMAT csv)",
    ] {
        let (r, _) = run(conn.as_ref(), sql).await;
        r.unwrap_or_else(|e| panic!("{sql}: {e}"));
    }
    let root = conn.children(&ObjectPath::root()).await.expect("lists");
    let shown: Vec<(ObjectKind, &str)> = root.iter().map(|e| (e.kind, e.display())).collect();
    assert_eq!(shown, vec![(ObjectKind::Folder, "data")]);
    let data = ObjectPath::root().child(ObjectKind::Folder, "data");
    let inside = conn.children(&data).await.expect("lists data");
    let shown: Vec<&str> = inside.iter().map(|e| e.display()).collect();
    assert_eq!(
        shown,
        vec!["*.csv", "sales", "feb.csv", "jan.csv"],
        "no .txt"
    );
    assert_eq!(inside[3].name, "s3://tablecli-test/data/jan.csv");
    assert!(
        inside[3]
            .detail
            .as_deref()
            .is_some_and(|d| d.starts_with("csv · "))
    );

    // Opening a file, and every CSV as one table.
    let jan = data.child(ObjectKind::File, &inside[3].name);
    let (r, rows) = run(
        conn.as_ref(),
        &FilesAdapter.preview_sql(&jan, 10).expect("sql"),
    )
    .await;
    r.expect("previews");
    assert_eq!(rows.len(), 2);
    let all = data.child(ObjectKind::File, &inside[0].name);
    let sql = format!(
        "SELECT sum(amount) FROM {}",
        Dialect::DuckDb.qualified_name(&all).expect("literal")
    );
    let (r, rows) = run(conn.as_ref(), &sql).await;
    r.expect("sums");
    assert_eq!(rows[0][0], Value::Int(60));

    // Partitions, one table.
    let sales = data.child(ObjectKind::Folder, "sales");
    let parts = conn.children(&sales).await.expect("lists sales");
    assert_eq!(parts[0].display(), "**/*.parquet");
    let sql = format!(
        "SELECT count(*), count(DISTINCT k) FROM {}",
        Dialect::DuckDb
            .qualified_name(&sales.child(ObjectKind::File, &parts[0].name))
            .expect("literal")
    );
    let (r, rows) = run(conn.as_ref(), &sql).await;
    r.expect("reads partitions");
    assert_eq!(&rows[0][..], &[Value::Int(9), Value::Int(3)]);

    // A prefix as the root: names stay full locations.
    let prefixed = FilesAdapter
        .connect(config("s3://tablecli-test/data", &endpoint))
        .await
        .expect("connects to a prefix");
    let inside = prefixed.children(&ObjectPath::root()).await.expect("lists");
    assert!(
        inside
            .iter()
            .any(|e| e.name == "s3://tablecli-test/data/feb.csv")
    );
    assert_eq!(
        FilesAdapter.describe(
            &config("s3://tablecli-test/data", &endpoint)
                .values()
                .clone()
        ),
        "tablecli-test/data/"
    );

    // A missing file: DuckDB's error, with what to do.
    let (r, _) = run(
        conn.as_ref(),
        "SELECT * FROM 's3://tablecli-test/nope.parquet'",
    )
    .await;
    let message = r.expect_err("missing").to_string();
    assert!(message.contains("nope.parquet"), "{message}");

    // Errors on connect say what's wrong.
    let missing = FilesAdapter
        .connect(config("s3://no-such-bucket-here/", &endpoint))
        .await
        .err()
        .map(|e| e.to_string())
        .unwrap_or_default();
    assert!(
        missing.contains("No bucket named no-such-bucket-here"),
        "{missing}"
    );
    let unreachable = FilesAdapter
        .connect(config("s3://tablecli-test/", "http://127.0.0.1:9"))
        .await
        .err()
        .map(|e| e.to_string())
        .unwrap_or_default();
    assert!(unreachable.contains("Couldn't reach S3"), "{unreachable}");
}

#[test]
fn s3_targets_parse_with_their_options() {
    let parsed = FilesAdapter
        .parse_target("s3://data/sales/2026?region=eu-west-1&endpoint=http://localhost:9000&nope=1")
        .expect("an S3 URL");
    let v = |k: &str| parsed.values.get(k).map(String::as_str);
    assert_eq!(v("path"), Some("s3://data/sales/2026/"));
    assert_eq!(v("region"), Some("eu-west-1"));
    assert_eq!(v("endpoint"), Some("http://localhost:9000"));
    assert_eq!(v("nope"), None);
    assert!(FilesAdapter.parse_target("s3://").is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn big_listings_and_big_files_stay_quick() {
    let Some(server) = tablecli_testdb::s3().await else {
        return;
    };
    let endpoint = server.url.clone();
    create_bucket(&endpoint, "tablecli-big").await;
    let conn = FilesAdapter
        .connect(config("s3://tablecli-big/", &endpoint))
        .await
        .expect("connects");
    // 1,100 folders at one level (one small file in each), and a
    // 2-million-row Parquet file.
    for sql in [
        "COPY (SELECT range AS id, 1 AS v FROM range(1100)) TO 's3://tablecli-big/many' (FORMAT csv, PARTITION_BY id)",
        "COPY (SELECT range AS id, md5(range::VARCHAR) AS h FROM range(2000000)) TO 's3://tablecli-big/big.parquet'",
    ] {
        let (r, _) = run(conn.as_ref(), sql).await;
        r.unwrap_or_else(|e| panic!("{sql}: {e}"));
    }
    // 1,000 shown; the second page ended the listing, so the rest is
    // counted (past it, "more" isn't: see the unit tests).
    let many = ObjectPath::root().child(ObjectKind::Folder, "many");
    let started = std::time::Instant::now();
    let entries = conn.children(&many).await.expect("lists");
    let listed = started.elapsed();
    // `id=N` folders are partitions: one table for all of them first.
    assert_eq!(entries[0].display(), "**/*.csv");
    assert_eq!(entries.len(), 1 + 1000 + 1, "{} entries", entries.len());
    assert_eq!(entries[1001].display(), "… 100 more");
    assert!(listed < std::time::Duration::from_secs(5), "{listed:?}");
    // The first page of the big file, as the app opens it: only what it
    // needs is read, so it's quick however big the file is.
    let root = conn.children(&ObjectPath::root()).await.expect("lists");
    let big = root
        .iter()
        .find(|e| e.display() == "big.parquet")
        .expect("listed");
    let path = ObjectPath::root().child(ObjectKind::File, &big.name);
    let started = std::time::Instant::now();
    let (r, rows) = run(
        conn.as_ref(),
        &FilesAdapter.preview_sql(&path, 1001).expect("sql"),
    )
    .await;
    let first_page = started.elapsed();
    r.expect("previews");
    assert_eq!(rows.len(), 1001);
    assert!(
        first_page < std::time::Duration::from_secs(5),
        "{first_page:?}"
    );
    // Its row count comes from the metadata.
    let (r, rows) = run(
        conn.as_ref(),
        &format!(
            "SELECT sum(num_rows) FROM parquet_file_metadata('{}')",
            big.name
        ),
    )
    .await;
    r.expect("metadata");
    assert_eq!(rows[0][0], Value::Int(2_000_000));
    eprintln!("S3 timings: listing 1,100 folders {listed:?}, first page of 2M rows {first_page:?}");
}
