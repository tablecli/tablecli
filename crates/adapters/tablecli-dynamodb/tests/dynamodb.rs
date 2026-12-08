//! Integration tests against DynamoDB Local: a container when Docker is
//! running, or `TABLECLI_TEST_DYNAMODB_ENDPOINT` (e.g.
//! `http://localhost:8000`); skipped otherwise. See `tablecli-testdb`. Uses
//! dummy static credentials.

use std::collections::BTreeMap;
use std::sync::Arc;

use aws_sdk_dynamodb::types::{
    AttributeDefinition, BillingMode, GlobalSecondaryIndex, KeySchemaElement, KeyType, Projection,
    ProjectionType, ScalarAttributeType,
};
use tablecli_core::{
    Adapter, Column, ConnectConfig, Connection, Error, ExecSummary, ObjectKind, ObjectPath,
    OptionValues, ResultEvent, RowSink, Value, secrecy::SecretString,
};
use tablecli_dynamodb::DynamoDbAdapter;

async fn connect(endpoint: &str) -> Arc<dyn Connection> {
    let mut values = OptionValues::new();
    values.insert("region".into(), "us-east-1".into());
    values.insert("endpoint".into(), endpoint.into());
    values.insert("access_key_id".into(), "test".into());
    let mut secrets = BTreeMap::new();
    secrets.insert("secret_access_key".into(), SecretString::from("test"));
    let config = ConnectConfig::new(DynamoDbAdapter.options(), values, secrets).expect("config");
    DynamoDbAdapter.connect(config).await.expect("connect")
}

async fn sdk(endpoint: &str) -> aws_sdk_dynamodb::Client {
    let config = aws_sdk_dynamodb::Config::builder()
        .behavior_version_latest()
        .region(aws_sdk_dynamodb::config::Region::new("us-east-1"))
        .endpoint_url(endpoint)
        .credentials_provider(aws_sdk_dynamodb::config::Credentials::new(
            "test", "test", None, None, "tests",
        ))
        .http_client(
            aws_smithy_http_client::Builder::new()
                .tls_provider(aws_smithy_http_client::tls::Provider::Rustls(
                    aws_smithy_http_client::tls::rustls_provider::CryptoMode::Ring,
                ))
                .build_https(),
        )
        .build();
    aws_sdk_dynamodb::Client::from_conf(config)
}

async fn run(
    conn: &Arc<dyn Connection>,
    sql: &str,
    limit: Option<u64>,
) -> Result<(ExecSummary, Vec<Column>, Vec<Vec<Value>>), Error> {
    let (sink, mut rx) = RowSink::channel(limit);
    let collector = tokio::spawn(async move {
        let (mut cols, mut rows) = (Vec::new(), Vec::new());
        while let Some(ev) = rx.recv().await {
            match ev {
                ResultEvent::Columns(c) => cols = c,
                ResultEvent::ColumnsAdded(c) => cols.extend(c),
                ResultEvent::Rows(r) => rows.extend(r.into_iter().map(Vec::from)),
                ResultEvent::Message(_) => {}
            }
        }
        // Rows sent before a column was added lack it, as the grid reads.
        for row in &mut rows {
            row.resize(cols.len(), Value::Absent);
        }
        (cols, rows)
    });
    let summary = conn.execute(sql, sink).await?;
    let (cols, rows) = collector.await.expect("collector");
    Ok((summary, cols, rows))
}

#[tokio::test]
async fn queries_catalog_and_ddl() {
    let Some(db) = tablecli_testdb::dynamodb().await else {
        return;
    };
    let endpoint = db.url.clone();
    let table = format!("tablecli_test_{}", std::process::id());
    let client = sdk(&endpoint).await;
    tablecli_testdb::eventually(|| client.list_tables().send()).await;
    let attr = |n: &str, t| {
        AttributeDefinition::builder()
            .attribute_name(n)
            .attribute_type(t)
            .build()
            .expect("attr")
    };
    let key = |n: &str, t| {
        KeySchemaElement::builder()
            .attribute_name(n)
            .key_type(t)
            .build()
            .expect("key")
    };
    client
        .create_table()
        .table_name(&table)
        .billing_mode(BillingMode::PayPerRequest)
        .attribute_definitions(attr("pk", ScalarAttributeType::S))
        .attribute_definitions(attr("sk", ScalarAttributeType::N))
        .attribute_definitions(attr("email", ScalarAttributeType::S))
        .key_schema(key("pk", KeyType::Hash))
        .key_schema(key("sk", KeyType::Range))
        .global_secondary_indexes(
            GlobalSecondaryIndex::builder()
                .index_name("byEmail")
                .key_schema(key("email", KeyType::Hash))
                .projection(
                    Projection::builder()
                        .projection_type(ProjectionType::All)
                        .build(),
                )
                .build()
                .expect("gsi"),
        )
        .send()
        .await
        .expect("create table");

    let conn = connect(&endpoint).await;
    for i in 0..30 {
        let sql = format!(
            "INSERT INTO \"{table}\" VALUE {{'pk': 'user#{}', 'sk': {i}, 'email': 'u{i}@x.dev', \
             'active': {}, 'tags': ['a', 'b'], 'meta': {{'n': {i}}}}}",
            i % 3,
            i % 2 == 0
        );
        let (s, _, _) = run(&conn, &sql, None).await.expect("insert");
        assert!(!s.has_result_set);
    }

    let (s, cols, rows) = run(&conn, &format!("SELECT * FROM \"{table}\""), None)
        .await
        .expect("select");
    assert!(s.has_result_set);
    assert_eq!(rows.len(), 30);
    let names: Vec<_> = cols.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(
        &names[..2],
        &["pk", "sk"],
        "key attributes first: {names:?}"
    );
    assert!(names.contains(&"meta"));
    let meta = names.iter().position(|n| *n == "meta").expect("meta");
    assert!(matches!(rows[0][meta], Value::Json(_)));
    assert!(matches!(rows[0][1], Value::Decimal(_)));

    let (s, _, rows) = run(&conn, &format!("SELECT * FROM \"{table}\""), Some(5))
        .await
        .expect("limited");
    assert!(s.truncated);
    assert_eq!(rows.len(), 5);

    let (_, _, rows) = run(
        &conn,
        &format!("SELECT email FROM \"{table}\".\"byEmail\" WHERE email = 'u7@x.dev'"),
        None,
    )
    .await
    .expect("index query");
    assert_eq!(rows, vec![vec![Value::text("u7@x.dev")]]);

    let err = run(&conn, "SELECT * FROM \"no_such_table\"", None)
        .await
        .expect_err("missing table");
    assert!(err.to_string().to_lowercase().contains("resource"), "{err}");

    let root = conn.children(&ObjectPath::root()).await.expect("tables");
    assert!(
        root.iter()
            .any(|e| e.name == table && e.kind == ObjectKind::Collection)
    );
    let tp = ObjectPath::root().child(ObjectKind::Collection, table.clone());
    let keys = conn.children(&tp).await.expect("keys");
    assert_eq!(keys[0].name, "pk");
    assert_eq!(keys[0].detail.as_deref(), Some("S partition key"));
    assert_eq!(keys[1].detail.as_deref(), Some("N sort key"));
    let idx = conn
        .children(&tp.child(ObjectKind::Folder, "Indexes"))
        .await
        .expect("indexes");
    assert_eq!(idx[0].name, "byEmail");
    let ddl = conn.ddl(&tp).await.expect("ddl").expect("some");
    assert!(ddl.contains("global index byEmail"), "{ddl}");

    let preview = DynamoDbAdapter.preview_sql(&tp, 10).expect("preview");
    run(&conn, &preview, Some(10)).await.expect("preview runs");

    client
        .delete_table()
        .table_name(&table)
        .send()
        .await
        .expect("cleanup");
}

/// A filtered scan reads a megabyte per page: when the first megabyte
/// matches nothing, the first page is empty but has a token. The columns
/// come from the page that has the item, not from the empty one.
#[tokio::test]
async fn a_first_page_without_items() {
    use aws_sdk_dynamodb::types::AttributeValue;
    let Some(db) = tablecli_testdb::dynamodb().await else {
        return;
    };
    let endpoint = db.url.clone();
    let table = format!("tablecli_pages_{}", std::process::id());
    let client = sdk(&endpoint).await;
    tablecli_testdb::eventually(|| client.list_tables().send()).await;
    client
        .create_table()
        .table_name(&table)
        .billing_mode(BillingMode::PayPerRequest)
        .attribute_definitions(
            AttributeDefinition::builder()
                .attribute_name("pk")
                .attribute_type(ScalarAttributeType::S)
                .build()
                .expect("attr"),
        )
        .key_schema(
            KeySchemaElement::builder()
                .attribute_name("pk")
                .key_type(KeyType::Hash)
                .build()
                .expect("key"),
        )
        .send()
        .await
        .expect("create table");

    // 1.5 MB of items that won't match.
    let filler = "x".repeat(50_000);
    for i in 0..30 {
        client
            .put_item()
            .table_name(&table)
            .item("pk", AttributeValue::S(format!("item{i:02}")))
            .item("filler", AttributeValue::S(filler.clone()))
            .send()
            .await
            .expect("put");
    }
    // The item a scan reads last becomes the one that matches, whatever
    // order the store keeps: then the first megabyte has no match.
    let mut last = None;
    let mut start = None;
    loop {
        let page = client
            .scan()
            .table_name(&table)
            .projection_expression("pk")
            .set_exclusive_start_key(start.take())
            .send()
            .await
            .expect("scan");
        if let Some(item) = page.items().last() {
            last = item.get("pk").cloned();
        }
        match page.last_evaluated_key {
            Some(key) if !key.is_empty() => start = Some(key),
            _ => break,
        }
    }
    let last = last.expect("items");
    client
        .update_item()
        .table_name(&table)
        .key("pk", last.clone())
        .update_expression("SET #k = :k, #f = :f")
        .expression_attribute_names("#k", "kind")
        .expression_attribute_names("#f", "filler")
        .expression_attribute_values(":k", AttributeValue::S("match".into()))
        .expression_attribute_values(":f", AttributeValue::S("short".into()))
        .send()
        .await
        .expect("update");
    let sql = format!("SELECT * FROM \"{table}\" WHERE kind = 'match'");
    let first = client
        .execute_statement()
        .statement(&sql)
        .send()
        .await
        .expect("first page");
    assert!(
        first.items().is_empty() && first.next_token.is_some(),
        "the first page is empty with a token"
    );

    let conn = connect(&endpoint).await;
    let (s, cols, rows) = run(&conn, &sql, None).await.expect("select");
    assert!(s.has_result_set);
    let names: Vec<_> = cols.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["pk", "filler", "kind"]);
    let AttributeValue::S(last) = last else {
        panic!("a string key");
    };
    assert_eq!(
        rows,
        vec![vec![
            Value::text(last),
            Value::text("short"),
            Value::text("match")
        ]]
    );

    // Nothing matches: a result without columns or rows.
    let (s, cols, rows) = run(
        &conn,
        &format!("SELECT * FROM \"{table}\" WHERE kind = 'none'"),
        None,
    )
    .await
    .expect("no match");
    assert!(s.has_result_set);
    assert!(cols.is_empty() && rows.is_empty());

    client
        .delete_table()
        .table_name(&table)
        .send()
        .await
        .expect("cleanup");
}
