//! Amazon DynamoDB adapter for tablecli.
//!
//! Statements are [PartiQL](https://docs.aws.amazon.com/amazondynamodb/latest/developerguide/ql-reference.html)
//! (`SELECT * FROM "users" WHERE pk = 'a'`), run with `ExecuteStatement` and
//! paginated until the row limit. Items are schemaless maps, so result columns
//! are the table's key attributes first (from `DescribeTable`), then the other
//! attributes of the first page that has items, alphabetically; an attribute
//! first seen on a later page joins them then (`RowSink::add_columns`). An
//! attribute an item doesn't have is `Value::Absent`, not null.
//!
//! Credentials and region follow the standard AWS chain (environment,
//! `~/.aws` profiles, SSO, process credentials, instance metadata) unless
//! given explicitly. TLS uses rustls with the `ring` provider, like the other
//! adapters.

use std::collections::{BTreeSet, HashMap};
use std::fmt::Write as _;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use aws_sdk_dynamodb::Client;
use aws_sdk_dynamodb::error::DisplayErrorContext;
use aws_sdk_dynamodb::types::{AttributeValue, KeyType, TableDescription};
use tablecli_core::{
    Adapter, AdapterInfo, Cancel, Canceller, Capabilities, CatalogEntry, Column, ConnectConfig,
    Connection, Dialect, Error, ExecSummary, ObjectKind, ObjectPath, OptionKind, OptionSpec,
    OptionValues, ParsedTarget, Result, RowSink, ServerUrl, Value, async_trait,
    secrecy::SecretString,
};
use tokio::sync::Notify;

/// The DynamoDB adapter.
#[derive(Debug, Clone, Copy, Default)]
pub struct DynamoDbAdapter;

static INFO: AdapterInfo = AdapterInfo {
    id: "dynamodb",
    name: "DynamoDB",
    dialect: Dialect::Ansi,
    capabilities: Capabilities {
        cancel: true,
        ddl: true,
        transactions: false,
        dashboard: tablecli_core::DashboardSupport::None,
        diagram: false,
    },
    url_schemes: &["dynamodb"],
    file_extensions: &[],
};

const REGION: &str = "region";
const PROFILE: &str = "profile";
const ENDPOINT: &str = "endpoint";
const ACCESS_KEY: &str = "access_key_id";
const SECRET_KEY: &str = "secret_access_key";
const INDEXES: &str = "Indexes";

static OPTIONS: &[OptionSpec] = &[
    OptionSpec::new(REGION, "Region", OptionKind::Text)
        .placeholder("us-east-1")
        .help("Empty: the AWS default (AWS_REGION, profile config)"),
    OptionSpec::new(PROFILE, "AWS profile", OptionKind::Text)
        .placeholder("default")
        .help("Named profile from ~/.aws/config; empty: the default chain"),
    OptionSpec::new(ENDPOINT, "Endpoint URL", OptionKind::Text)
        .placeholder("http://localhost:8000")
        .help("Custom endpoint, e.g. DynamoDB Local"),
    OptionSpec::new(ACCESS_KEY, "Access key ID", OptionKind::Text)
        .help("Static credentials; empty: the AWS credential chain"),
    OptionSpec::new(SECRET_KEY, "Secret access key", OptionKind::Secret),
];

#[async_trait]
impl Adapter for DynamoDbAdapter {
    fn info(&self) -> &'static AdapterInfo {
        &INFO
    }

    fn options(&self) -> &'static [OptionSpec] {
        OPTIONS
    }

    /// `dynamodb:` (defaults), `dynamodb://<region>?profile=…&endpoint=…`.
    fn parse_target(&self, target: &str) -> Option<ParsedTarget> {
        if target.eq_ignore_ascii_case("dynamodb:") {
            return Some(ParsedTarget::default());
        }
        let url = ServerUrl::parse(target).ok()?;
        if url.scheme != "dynamodb" {
            return None;
        }
        let mut values = OptionValues::new();
        if let Some(region) = url.host.clone() {
            values.insert(REGION.into(), region);
        }
        for key in [PROFILE, ENDPOINT, ACCESS_KEY] {
            if let Some(v) = url.param(key) {
                values.insert(key.into(), v.to_owned());
            }
        }
        let mut parsed = ParsedTarget {
            values,
            ..ParsedTarget::default()
        };
        if let Some(secret) = url.param(SECRET_KEY) {
            parsed
                .secrets
                .insert(SECRET_KEY.into(), SecretString::from(secret.to_owned()));
        }
        Some(parsed)
    }

    fn describe(&self, values: &OptionValues) -> String {
        match (values.get(ENDPOINT), values.get(REGION)) {
            (Some(e), _) => format!("dynamodb @ {e}"),
            (None, Some(r)) => format!("dynamodb {r}"),
            (None, None) => "dynamodb".into(),
        }
    }

    /// PartiQL has no `LIMIT`; the app's row limit caps the result instead.
    fn preview_sql(&self, path: &ObjectPath, _limit: u64) -> Option<String> {
        let table = path.find(ObjectKind::Collection)?;
        let q = |n: &str| Dialect::Ansi.quote_ident(n);
        Some(match path.last().filter(|s| s.kind == ObjectKind::Index) {
            Some(index) => format!("SELECT * FROM {}.{}", q(table), q(&index.name)),
            None => format!("SELECT * FROM {}", q(table)),
        })
    }

    async fn connect(&self, config: ConnectConfig) -> Result<Arc<dyn Connection>> {
        // rustls + ring instead of the SDK's default aws-lc-rs provider.
        let http = aws_smithy_http_client::Builder::new()
            .tls_provider(aws_smithy_http_client::tls::Provider::Rustls(
                aws_smithy_http_client::tls::rustls_provider::CryptoMode::Ring,
            ))
            .build_https();
        let mut loader =
            aws_config::defaults(aws_config::BehaviorVersion::latest()).http_client(http);
        if let Some(region) = config.get(REGION) {
            loader = loader.region(aws_config::Region::new(region.to_owned()));
        }
        if let Some(profile) = config.get(PROFILE) {
            loader = loader.profile_name(profile);
        }
        if let Some(endpoint) = config.get(ENDPOINT) {
            loader = loader.endpoint_url(endpoint);
        }
        if let (Some(id), Some(secret)) = (config.get(ACCESS_KEY), config.secret_str(SECRET_KEY)) {
            loader = loader.credentials_provider(aws_sdk_dynamodb::config::Credentials::new(
                id, secret, None, None, "tablecli",
            ));
        }
        let sdk = loader.load().await;
        if sdk.region().is_none() {
            return Err(Error::config(
                "no AWS region: set Region, AWS_REGION or a region in your AWS profile",
            ));
        }
        let client = Client::new(&sdk);
        // Fail early with a clear message (bad credentials, wrong endpoint).
        client
            .list_tables()
            .limit(1)
            .send()
            .await
            .map_err(|e| Error::Connect(DisplayErrorContext(&e).to_string()))?;
        Ok(Arc::new(DynConnection {
            client,
            keys: Mutex::new(HashMap::new()),
            cancel: Arc::new(CancelSignal::default()),
        }))
    }
}

/// Cooperative cancellation: DynamoDB has no server-side cancel, so the
/// running statement stops between (or while awaiting) pages.
#[derive(Default)]
struct CancelSignal {
    requested: AtomicBool,
    notify: Notify,
}

#[async_trait]
impl Cancel for SharedCancel {
    async fn cancel(&self) -> Result<()> {
        self.0.requested.store(true, Ordering::SeqCst);
        self.0.notify.notify_one();
        Ok(())
    }
}

struct SharedCancel(Arc<CancelSignal>);

struct DynConnection {
    client: Client,
    /// Key attribute names per table (partition key, then sort key).
    keys: Mutex<HashMap<String, Vec<String>>>,
    cancel: Arc<CancelSignal>,
}

fn sdk_error<E: std::error::Error + 'static>(e: E) -> Error {
    Error::Query(DisplayErrorContext(&e).to_string())
}

impl DynConnection {
    async fn describe(&self, table: &str) -> Result<TableDescription> {
        let out = self
            .client
            .describe_table()
            .table_name(table)
            .send()
            .await
            .map_err(sdk_error)?;
        out.table
            .ok_or_else(|| Error::Query(format!("table {table} not found")))
    }

    /// Key attribute names of `table` (cached).
    async fn key_names(&self, table: &str) -> Vec<String> {
        if let Some(k) = self.keys.lock().ok().and_then(|m| m.get(table).cloned()) {
            return k;
        }
        let Ok(desc) = self.describe(table).await else {
            return Vec::new();
        };
        let mut keys: Vec<(bool, String)> = desc
            .key_schema()
            .iter()
            .map(|k| {
                (
                    k.key_type() == &KeyType::Range,
                    k.attribute_name().to_owned(),
                )
            })
            .collect();
        keys.sort();
        let names: Vec<String> = keys.into_iter().map(|(_, n)| n).collect();
        if let Ok(mut m) = self.keys.lock() {
            m.insert(table.to_owned(), names.clone());
        }
        names
    }
}

/// Table name after the first `FROM` (bare or double-quoted), ignoring an
/// `."index"` suffix.
fn table_from_statement(sql: &str) -> Option<String> {
    let lower = sql.to_ascii_lowercase();
    let pos = lower
        .match_indices("from")
        .find(|(i, _)| {
            let before = lower[..*i].chars().last();
            let after = lower[i + 4..].chars().next();
            before.is_none_or(|c| !c.is_alphanumeric()) && after.is_some_and(char::is_whitespace)
        })
        .map(|(i, _)| i + 4)?;
    let rest = sql[pos..].trim_start();
    if let Some(quoted) = rest.strip_prefix('"') {
        quoted.split('"').next().map(str::to_owned)
    } else {
        let name: String = rest
            .chars()
            .take_while(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'))
            .collect();
        let name = name.split('.').next().unwrap_or("").to_owned();
        (!name.is_empty()).then_some(name)
    }
}

/// One page of a statement's result.
struct Page {
    items: Vec<HashMap<String, AttributeValue>>,
    next_token: Option<String>,
}

/// Streams the pages of `sql`'s result into `sink`: `fetch` gets the page
/// after a token (the first with none), `keys` the table's key attribute
/// names, asked when the columns are chosen.
async fn stream_pages<F, K>(
    sql: &str,
    mut fetch: impl FnMut(Option<String>) -> F,
    keys: impl FnOnce() -> K,
    mut sink: RowSink,
) -> Result<ExecSummary>
where
    F: Future<Output = Result<Page>>,
    K: Future<Output = Vec<String>>,
{
    let mut next: Option<String> = None;
    let mut columns: Option<Vec<String>> = None;
    let mut first_page = true;
    let mut keys = Some(keys);
    loop {
        let page = fetch(next.take()).await?;
        let items = page.items;
        if first_page {
            first_page = false;
            if items.is_empty() && page.next_token.is_none() {
                // A write (INSERT/UPDATE/DELETE) or an empty SELECT.
                let is_select = sql
                    .trim_start()
                    .get(..6)
                    .is_some_and(|s| s.eq_ignore_ascii_case("select"));
                if is_select {
                    sink.set_columns(Vec::new());
                }
                return Ok(sink.finish(None).await);
            }
        }
        // The columns come from the first page that has items: a filtered
        // scan's first pages (a megabyte read each) may match nothing and
        // come back empty, with a token for the next.
        if columns.is_none() && !items.is_empty() {
            let keys = match keys.take() {
                Some(k) => k().await,
                None => Vec::new(),
            };
            let cols = columns_of(&keys, &items);
            sink.set_columns(cols.iter().map(|c| Column::new(c, "")).collect());
            columns = Some(cols);
        }
        // Attributes first seen on a later page join the columns, after
        // the others (alphabetically among themselves); the rows already
        // sent lack them.
        if let Some(cols) = columns.as_mut() {
            let new: BTreeSet<&String> = items
                .iter()
                .flat_map(|i| i.keys())
                .filter(|k| !cols.contains(k))
                .collect();
            if !new.is_empty() {
                let new: Vec<String> = new.into_iter().cloned().collect();
                sink.add_columns(new.iter().map(|c| Column::new(c, "")).collect())
                    .await;
                cols.extend(new);
            }
        }
        let cols = columns.as_deref().unwrap_or(&[]);
        for item in &items {
            // An attribute the item doesn't have is absent, not null.
            let row = cols
                .iter()
                .map(|c| item.get(c).map_or(Value::Absent, convert))
                .collect();
            if sink.push(row).await.is_break() {
                return Ok(sink.finish(None).await);
            }
        }
        match page.next_token {
            Some(token) => next = Some(token),
            None => break,
        }
    }
    if columns.is_none() {
        // Pages, but none with items: a read that matched nothing.
        sink.set_columns(Vec::new());
    }
    Ok(sink.finish(None).await)
}

/// The key attributes the items have, then their other attributes,
/// alphabetically.
fn columns_of(keys: &[String], items: &[HashMap<String, AttributeValue>]) -> Vec<String> {
    let others: BTreeSet<&String> = items
        .iter()
        .flat_map(|i| i.keys())
        .filter(|k| !keys.contains(k))
        .collect();
    keys.iter()
        .filter(|k| items.iter().any(|i| i.contains_key(*k)))
        .cloned()
        .chain(others.into_iter().cloned())
        .collect()
}

#[async_trait]
impl Connection for DynConnection {
    async fn execute(&self, sql: &str, sink: RowSink) -> Result<ExecSummary> {
        self.cancel.requested.store(false, Ordering::SeqCst);
        let fetch = |token: Option<String>| async move {
            let request = self
                .client
                .execute_statement()
                .statement(sql)
                .set_next_token(token)
                .send();
            let out = tokio::select! {
                out = request => out.map_err(sdk_error)?,
                () = self.cancel.notify.notified() => return Err(Error::Cancelled),
            };
            if self.cancel.requested.load(Ordering::SeqCst) {
                return Err(Error::Cancelled);
            }
            Ok(Page {
                items: out.items.unwrap_or_default(),
                next_token: out.next_token,
            })
        };
        let keys = || async move {
            match table_from_statement(sql) {
                Some(t) => self.key_names(&t).await,
                None => Vec::new(),
            }
        };
        stream_pages(sql, fetch, keys, sink).await
    }

    async fn children(&self, parent: &ObjectPath) -> Result<Vec<CatalogEntry>> {
        match parent.segments() {
            [] => {
                let mut out = Vec::new();
                let mut start: Option<String> = None;
                loop {
                    let page = self
                        .client
                        .list_tables()
                        .set_exclusive_start_table_name(start.take())
                        .send()
                        .await
                        .map_err(sdk_error)?;
                    out.extend(
                        page.table_names()
                            .iter()
                            .map(|t| CatalogEntry::branch(ObjectKind::Collection, t)),
                    );
                    match page.last_evaluated_table_name {
                        Some(last) => start = Some(last),
                        None => break,
                    }
                }
                Ok(out)
            }
            [t] if t.kind == ObjectKind::Collection => {
                let desc = self.describe(&t.name).await?;
                let types: HashMap<&str, String> = desc
                    .attribute_definitions()
                    .iter()
                    .map(|a| (a.attribute_name(), a.attribute_type().as_str().to_owned()))
                    .collect();
                let mut out: Vec<CatalogEntry> = desc
                    .key_schema()
                    .iter()
                    .map(|k| {
                        let role = if k.key_type() == &KeyType::Hash {
                            "partition key"
                        } else {
                            "sort key"
                        };
                        let ty = types.get(k.attribute_name()).cloned().unwrap_or_default();
                        CatalogEntry::leaf(ObjectKind::Column, k.attribute_name())
                            .with_detail(format!("{ty} {role}"))
                    })
                    .collect();
                if !desc.global_secondary_indexes().is_empty()
                    || !desc.local_secondary_indexes().is_empty()
                {
                    out.push(CatalogEntry::branch(ObjectKind::Folder, INDEXES));
                }
                Ok(out)
            }
            [t, f] if t.kind == ObjectKind::Collection && f.kind == ObjectKind::Folder => {
                let desc = self.describe(&t.name).await?;
                let global = desc.global_secondary_indexes().iter().map(|i| {
                    CatalogEntry::leaf(ObjectKind::Index, i.index_name().unwrap_or_default())
                        .with_detail(format!("global · {}", key_list(i.key_schema())))
                });
                let local = desc.local_secondary_indexes().iter().map(|i| {
                    CatalogEntry::leaf(ObjectKind::Index, i.index_name().unwrap_or_default())
                        .with_detail(format!("local · {}", key_list(i.key_schema())))
                });
                Ok(global.chain(local).collect())
            }
            _ => Ok(Vec::new()),
        }
    }

    async fn ddl(&self, path: &ObjectPath) -> Result<Option<String>> {
        let Some(table) = path.find(ObjectKind::Collection) else {
            return Ok(None);
        };
        let d = self.describe(table).await?;
        let types: HashMap<&str, &str> = d
            .attribute_definitions()
            .iter()
            .map(|a| (a.attribute_name(), a.attribute_type().as_str()))
            .collect();
        let key = |schema: &[aws_sdk_dynamodb::types::KeySchemaElement]| {
            schema
                .iter()
                .map(|k| {
                    let role = if k.key_type() == &KeyType::Hash {
                        "partition"
                    } else {
                        "sort"
                    };
                    format!(
                        "{} ({}, {role})",
                        k.attribute_name(),
                        types.get(k.attribute_name()).unwrap_or(&"?")
                    )
                })
                .collect::<Vec<_>>()
                .join(", ")
        };
        let mut s = format!(
            "Table {table}\n  status: {}\n  items: ~{}\n  size: ~{} bytes\n  key: {}\n  billing: {}\n",
            d.table_status().map_or("?", |s| s.as_str()),
            d.item_count().unwrap_or(0),
            d.table_size_bytes().unwrap_or(0),
            key(d.key_schema()),
            d.billing_mode_summary()
                .and_then(|b| b.billing_mode())
                .map_or("PROVISIONED", |b| b.as_str()),
        );
        for i in d.global_secondary_indexes() {
            let _ = writeln!(
                s,
                "  global index {}: {} · projection {}",
                i.index_name().unwrap_or_default(),
                key(i.key_schema()),
                i.projection()
                    .and_then(|p| p.projection_type())
                    .map_or("?", |p| p.as_str())
            );
        }
        for i in d.local_secondary_indexes() {
            let _ = writeln!(
                s,
                "  local index {}: {}",
                i.index_name().unwrap_or_default(),
                key(i.key_schema())
            );
        }
        Ok(Some(s))
    }

    fn canceller(&self) -> Option<Canceller> {
        Some(Canceller::new(SharedCancel(self.cancel.clone())))
    }
}

fn key_list(schema: &[aws_sdk_dynamodb::types::KeySchemaElement]) -> String {
    schema
        .iter()
        .map(|k| k.attribute_name())
        .collect::<Vec<_>>()
        .join(", ")
}

/// Converts an attribute to a cell. Numbers stay exact (`Decimal`); maps
/// become JSON.
fn convert(v: &AttributeValue) -> Value {
    match v {
        AttributeValue::S(s) => Value::Text(s.as_str().into()),
        AttributeValue::N(n) => Value::Decimal(n.as_str().into()),
        AttributeValue::Bool(b) => Value::Bool(*b),
        AttributeValue::Null(_) => Value::Null,
        AttributeValue::B(b) => Value::Bytes(b.as_ref().into()),
        AttributeValue::Ss(v) => {
            Value::List(v.iter().map(|s| Value::Text(s.as_str().into())).collect())
        }
        AttributeValue::Ns(v) => Value::List(
            v.iter()
                .map(|n| Value::Decimal(n.as_str().into()))
                .collect(),
        ),
        AttributeValue::Bs(v) => {
            Value::List(v.iter().map(|b| Value::Bytes(b.as_ref().into())).collect())
        }
        AttributeValue::L(items) => Value::List(items.iter().map(convert).collect()),
        AttributeValue::M(_) => {
            let mut s = String::new();
            json(v, &mut s);
            Value::Json(s.into())
        }
        other => Value::Other(format!("{other:?}").into()),
    }
}

/// Writes an attribute as JSON.
fn json(v: &AttributeValue, out: &mut String) {
    match v {
        AttributeValue::S(s) => json_string(s, out),
        AttributeValue::N(n) => out.push_str(n),
        AttributeValue::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        AttributeValue::Null(_) => out.push_str("null"),
        AttributeValue::B(b) => json_string(&Value::Bytes(b.as_ref().into()).to_string(), out),
        AttributeValue::Ss(v) => json_array(v.iter().map(|s| AttributeValue::S(s.clone())), out),
        AttributeValue::Ns(v) => json_array(v.iter().map(|n| AttributeValue::N(n.clone())), out),
        AttributeValue::Bs(v) => json_array(v.iter().map(|b| AttributeValue::B(b.clone())), out),
        AttributeValue::L(items) => json_array(items.iter().cloned(), out),
        AttributeValue::M(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            out.push('{');
            for (i, k) in keys.into_iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                json_string(k, out);
                out.push_str(": ");
                if let Some(v) = map.get(k) {
                    json(v, out);
                }
            }
            out.push('}');
        }
        _ => out.push_str("null"),
    }
}

fn json_array(items: impl Iterator<Item = AttributeValue>, out: &mut String) {
    out.push('[');
    for (i, item) in items.enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        json(&item, out);
    }
    out.push(']');
}

fn json_string(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_targets() {
        let p = DynamoDbAdapter
            .parse_target("dynamodb://eu-west-1?profile=dev&endpoint=http://localhost:8000")
            .expect("parsed");
        assert_eq!(p.values.get(REGION).map(String::as_str), Some("eu-west-1"));
        assert_eq!(p.values.get(PROFILE).map(String::as_str), Some("dev"));
        assert_eq!(
            p.values.get(ENDPOINT).map(String::as_str),
            Some("http://localhost:8000")
        );
        assert!(DynamoDbAdapter.parse_target("dynamodb:").is_some());
        assert!(DynamoDbAdapter.parse_target("postgres://x").is_none());
    }

    #[test]
    fn finds_table_names() {
        assert_eq!(
            table_from_statement("SELECT * FROM \"Users\" WHERE pk='a'").as_deref(),
            Some("Users")
        );
        assert_eq!(
            table_from_statement("select a from orders.byDate").as_deref(),
            Some("orders")
        );
        assert_eq!(
            table_from_statement("SELECT fromage FROM t").as_deref(),
            Some("t")
        );
        assert_eq!(table_from_statement("INSERT INTO t VALUE {'a': 1}"), None);
    }

    #[test]
    fn converts_values() {
        assert_eq!(
            convert(&AttributeValue::N("12.50".into())),
            Value::Decimal("12.50".into())
        );
        let mut m = HashMap::new();
        m.insert("b".to_owned(), AttributeValue::S("x\"y".into()));
        m.insert(
            "a".to_owned(),
            AttributeValue::L(vec![
                AttributeValue::N("1".into()),
                AttributeValue::Null(true),
            ]),
        );
        assert_eq!(
            convert(&AttributeValue::M(m)).to_string(),
            r#"{"a": [1, null], "b": "x\"y"}"#
        );
        assert_eq!(
            convert(&AttributeValue::Ss(vec!["a".into(), "b".into()])).to_string(),
            "[a, b]"
        );
    }

    /// Runs `stream_pages` on scripted pages; the columns, the rows, and
    /// how many times the keys were asked for.
    async fn paged(
        sql: &str,
        pages: Vec<Page>,
    ) -> (ExecSummary, Option<Vec<String>>, Vec<Vec<String>>, usize) {
        let (sink, mut rx) = RowSink::channel(None);
        let collector = tokio::spawn(async move {
            let (mut cols, mut rows): (Option<Vec<String>>, Vec<Vec<String>>) = (None, Vec::new());
            while let Some(ev) = rx.recv().await {
                match ev {
                    tablecli_core::ResultEvent::Columns(c) => {
                        cols = Some(c.into_iter().map(|c| c.name).collect());
                    }
                    tablecli_core::ResultEvent::ColumnsAdded(c) => {
                        if let Some(cols) = cols.as_mut() {
                            cols.extend(c.into_iter().map(|c| c.name));
                        }
                    }
                    tablecli_core::ResultEvent::Rows(r) => rows.extend(r.into_iter().map(|row| {
                        row.iter()
                            .map(|v| {
                                if v.is_absent() {
                                    "-".to_owned()
                                } else {
                                    v.to_string()
                                }
                            })
                            .collect::<Vec<_>>()
                    })),
                    tablecli_core::ResultEvent::Message(_) => {}
                }
            }
            // Rows sent before a column was added lack it.
            let width = cols.as_ref().map_or(0, Vec::len);
            for row in &mut rows {
                row.resize(width, "-".to_owned());
            }
            (cols, rows)
        });
        let mut pages = pages.into_iter();
        let mut tokens = Vec::new();
        let mut asked = 0;
        let summary = stream_pages(
            sql,
            |token| {
                tokens.push(token);
                let page = pages.next().expect("asked for a page after the last");
                async { Ok(page) }
            },
            || {
                asked += 1;
                async { vec!["pk".to_owned()] }
            },
            sink,
        )
        .await
        .expect("pages");
        let (cols, rows) = collector.await.expect("collector");
        // Each page after the first was asked for with the previous token.
        assert_eq!(tokens.first(), Some(&None));
        assert!(tokens[1..].iter().all(Option::is_some), "{tokens:?}");
        (summary, cols, rows, asked)
    }

    fn page(items: &[&[(&str, &str)]], next: Option<&str>) -> Page {
        Page {
            items: items
                .iter()
                .map(|item| {
                    item.iter()
                        .map(|(k, v)| ((*k).to_owned(), AttributeValue::S((*v).to_owned())))
                        .collect()
                })
                .collect(),
            next_token: next.map(str::to_owned),
        }
    }

    /// A filtered scan whose first pages match nothing come back empty with
    /// a token; the columns come from the first page that has items.
    #[tokio::test]
    async fn columns_come_from_the_first_page_with_items() {
        let (summary, cols, rows, asked) = paged(
            "SELECT * FROM t WHERE x = 'y'",
            vec![
                page(&[], Some("1")),
                page(&[], Some("2")),
                page(&[&[("pk", "a"), ("name", "n")]], Some("3")),
                page(&[&[("pk", "b"), ("other", "o")]], None),
            ],
        )
        .await;
        assert!(summary.has_result_set);
        // `other`, first seen on the last page, joins the columns then;
        // a missing attribute is absent, not NULL.
        assert_eq!(
            cols.as_deref(),
            Some(&["pk".to_owned(), "name".to_owned(), "other".to_owned()][..])
        );
        assert_eq!(rows, [["a", "n", "-"], ["b", "-", "o"]]);
        assert_eq!(asked, 1);
    }

    #[tokio::test]
    async fn pages_without_items_are_an_empty_result() {
        let (summary, cols, rows, asked) = paged(
            "SELECT * FROM t WHERE x = 'y'",
            vec![page(&[], Some("1")), page(&[], None)],
        )
        .await;
        assert!(summary.has_result_set);
        assert_eq!(cols, Some(Vec::new()));
        assert!(rows.is_empty());
        assert_eq!(asked, 0);

        // One page, no items, no token: an empty SELECT, or a write.
        let (summary, _, _, _) = paged("select * FROM t", vec![page(&[], None)]).await;
        assert!(summary.has_result_set);
        let (summary, cols, _, asked) =
            paged("UPDATE t SET a = 1 WHERE pk = 'a'", vec![page(&[], None)]).await;
        assert!(!summary.has_result_set);
        assert_eq!(cols, None);
        assert_eq!(asked, 0);
    }

    #[test]
    fn preview_has_no_limit_clause() {
        let p = ObjectPath::root().child(ObjectKind::Collection, "users");
        assert_eq!(
            DynamoDbAdapter.preview_sql(&p, 100).as_deref(),
            Some("SELECT * FROM \"users\"")
        );
        let i = p
            .child(ObjectKind::Folder, INDEXES)
            .child(ObjectKind::Index, "byEmail");
        assert_eq!(
            DynamoDbAdapter.preview_sql(&i, 100).as_deref(),
            Some("SELECT * FROM \"users\".\"byEmail\"")
        );
    }
}
