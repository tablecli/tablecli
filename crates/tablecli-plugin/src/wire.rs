//! Protocol v1 wire format: JSON, one object per line. See `docs/plugins.md`.
//!
//! The wire types are separate from core's on purpose: the protocol is a
//! public contract for plugins in any language, and must not change when
//! core's Rust types do.

use std::collections::BTreeMap;

use serde_json::{Map, Value as Json, json};
use tablecli_core::dashboard::{
    ActionScope, Content, Dashboard, Figure, Figures, Maintenance, Page, RowAction, Rows, Unit,
};
use tablecli_core::{
    AdapterInfo, CatalogEntry, Column, DashboardSupport, Dialect, Encryption, Error, ExecSummary,
    ObjectKind, ObjectPath, OptionKind, OptionSpec, Transport, Value,
};

/// Protocol version spoken by this crate.
pub const PROTOCOL: u64 = 1;

/// Argument a plugin executable is started with.
pub const PLUGIN_ARG: &str = "--tablecli-plugin";

// ----- values ---------------------------------------------------------------

/// Encodes a cell: plain JSON for null, booleans, integers, finite floats and
/// text; `{"t": kind, "v": …}` for everything else.
pub fn value_to_json(v: &Value) -> Json {
    let tagged = |t: &str, v: Json| json!({ "t": t, "v": v });
    match v {
        Value::Null => Json::Null,
        // Only to a host that takes it (`documents` in `hello`): the
        // server sends others a null.
        Value::Absent => tagged("absent", Json::Null),
        Value::Bool(b) => Json::Bool(*b),
        Value::Int(i) => json!(i),
        Value::UInt(u) => json!(u),
        Value::Float(f) if f.is_finite() => {
            // Keep a fraction so it decodes back as a float, not an integer.
            serde_json::Number::from_f64(*f).map_or(Json::Null, Json::Number)
        }
        Value::Float(f) => tagged("float", json!(f.to_string())),
        Value::Text(s) => json!(s.as_ref()),
        Value::Decimal(s) => tagged("decimal", json!(s.as_ref())),
        Value::Date(s) => tagged("date", json!(s.as_ref())),
        Value::Time(s) => tagged("time", json!(s.as_ref())),
        Value::Timestamp(s) => tagged("timestamp", json!(s.as_ref())),
        Value::TimestampTz(s) => tagged("timestamptz", json!(s.as_ref())),
        Value::Interval(s) => tagged("interval", json!(s.as_ref())),
        Value::Uuid(s) => tagged("uuid", json!(s.as_ref())),
        Value::Json(s) => tagged("json", json!(s.as_ref())),
        Value::Other(s) => tagged("other", json!(s.as_ref())),
        Value::Bytes(b) => tagged("bytes", json!(base64_encode(b))),
        Value::List(items) => tagged("list", items.iter().map(value_to_json).collect()),
        // Only to a host that takes documents; the server sends others
        // the value shown.
        Value::Exact(e) => {
            json!({ "t": "exact", "v": value_to_json(&e.shown), "json": e.json.as_ref() })
        }
    }
}

/// Decodes a cell (see [`value_to_json`]). Unknown tags become
/// [`Value::Other`] so newer plugins still display.
pub fn value_from_json(j: &Json) -> Result<Value, String> {
    Ok(match j {
        Json::Null => Value::Null,
        Json::Bool(b) => Value::Bool(*b),
        Json::Number(n) => {
            if let Some(i) = n.as_i64() {
                Value::Int(i)
            } else if let Some(u) = n.as_u64() {
                Value::UInt(u)
            } else {
                Value::Float(n.as_f64().unwrap_or(f64::NAN))
            }
        }
        Json::String(s) => Value::Text(s.as_str().into()),
        Json::Array(_) => return Err("bare arrays are not values; use {\"t\":\"list\"}".into()),
        Json::Object(o) => {
            let t = o
                .get("t")
                .and_then(Json::as_str)
                .ok_or("value without \"t\"")?;
            let v = o.get("v").ok_or("value without \"v\"")?;
            let text = || {
                v.as_str()
                    .map(Into::into)
                    .ok_or_else(|| format!("\"{t}\" value must be a string"))
            };
            match t {
                "absent" => Value::Absent,
                "exact" => Value::exact(
                    value_from_json(v)?,
                    o.get("json")
                        .and_then(Json::as_str)
                        .ok_or("\"exact\" value without \"json\" text")?,
                ),
                "float" => {
                    Value::Float(v.as_str().and_then(|s| s.parse().ok()).ok_or("bad float")?)
                }
                "decimal" => Value::Decimal(text()?),
                "date" => Value::Date(text()?),
                "time" => Value::Time(text()?),
                "timestamp" => Value::Timestamp(text()?),
                "timestamptz" => Value::TimestampTz(text()?),
                "interval" => Value::Interval(text()?),
                "uuid" => Value::Uuid(text()?),
                "json" => Value::Json(text()?),
                "bytes" => Value::Bytes(
                    base64_decode(v.as_str().ok_or("bytes must be base64 text")?)?.into(),
                ),
                "list" => Value::List(
                    v.as_array()
                        .ok_or("list must be an array")?
                        .iter()
                        .map(value_from_json)
                        .collect::<Result<Vec<_>, _>>()?
                        .into(),
                ),
                _ => Value::Other(
                    v.as_str()
                        .map_or_else(|| v.to_string(), str::to_owned)
                        .into(),
                ),
            }
        }
    })
}

pub(crate) fn row_to_json(row: &[Value]) -> Json {
    Json::Array(row.iter().map(value_to_json).collect())
}

pub(crate) fn row_from_json(j: &Json) -> Result<Vec<Value>, String> {
    j.as_array()
        .ok_or("a row must be an array")?
        .iter()
        .map(value_from_json)
        .collect()
}

pub(crate) fn columns_to_json(cols: &[Column]) -> Json {
    cols.iter()
        .map(|c| json!({ "name": c.name, "type": c.type_name }))
        .collect()
}

pub(crate) fn columns_from_json(j: &Json) -> Result<Vec<Column>, String> {
    j.as_array()
        .ok_or("columns must be an array")?
        .iter()
        .map(|c| {
            Ok(Column::new(
                c.get("name")
                    .and_then(Json::as_str)
                    .ok_or("column without name")?,
                c.get("type").and_then(Json::as_str).unwrap_or(""),
            ))
        })
        .collect()
}

// ----- summaries and errors -----------------------------------------------------

pub(crate) fn summary_to_json(s: &ExecSummary) -> Json {
    let mut j = json!({
        "has_result_set": s.has_result_set,
        "rows": s.rows,
        "truncated": s.truncated,
        "rows_affected": s.rows_affected,
    });
    // Only when there is something to say, so the reply is as before.
    if s.messages_dropped > 0 {
        j["messages_dropped"] = json!(s.messages_dropped);
    }
    j
}

/// The plugin's view of a finished statement.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct WireSummary {
    pub(crate) has_result_set: bool,
    pub(crate) truncated: bool,
    pub(crate) rows_affected: Option<u64>,
    /// Messages the plugin didn't send (`message` events), past its limit.
    pub(crate) messages_dropped: u64,
}

pub(crate) fn summary_from_json(j: &Json) -> WireSummary {
    WireSummary {
        has_result_set: j
            .get("has_result_set")
            .and_then(Json::as_bool)
            .unwrap_or(false),
        truncated: j.get("truncated").and_then(Json::as_bool).unwrap_or(false),
        rows_affected: j.get("rows_affected").and_then(Json::as_u64),
        messages_dropped: j
            .get("messages_dropped")
            .and_then(Json::as_u64)
            .unwrap_or(0),
    }
}

pub(crate) fn error_to_json(e: &Error) -> Json {
    let (kind, message) = match e {
        Error::Config(m) => ("config", m.clone()),
        Error::Connect(m) => ("connect", m.clone()),
        Error::Query(m) => ("query", m.clone()),
        Error::Cancelled => ("cancelled", String::new()),
        Error::Unsupported(m) => ("unsupported", (*m).to_owned()),
        Error::Closed => ("closed", String::new()),
        Error::TransactionLost(m) => ("transaction_lost", m.clone()),
    };
    json!({ "kind": kind, "message": message })
}

pub(crate) fn error_from_json(j: &Json) -> Error {
    let message = j
        .get("message")
        .and_then(Json::as_str)
        .unwrap_or_default()
        .to_owned();
    match j.get("kind").and_then(Json::as_str).unwrap_or("query") {
        "config" => Error::Config(message),
        "connect" => Error::Connect(message),
        "cancelled" => Error::Cancelled,
        "closed" => Error::Closed,
        "transaction_lost" => Error::TransactionLost(message),
        // Unsupported carries a &'static str; keep the plugin's text as a query error.
        _ => Error::Query(message),
    }
}

// ----- catalog --------------------------------------------------------------------

/// The protocol has no `other`: it travels as `folder`.
fn kind_name(k: ObjectKind) -> &'static str {
    match k {
        ObjectKind::Other => "folder",
        k => k.name(),
    }
}

fn kind_from_name(n: &str) -> ObjectKind {
    ObjectKind::from_name(n)
        .filter(|k| *k != ObjectKind::Other)
        .unwrap_or(ObjectKind::Folder)
}

/// A catalog path as JSON (`[[kind, name], …]`), as the protocol sends it.
pub fn path_to_json(p: &ObjectPath) -> Json {
    p.segments()
        .iter()
        .map(|s| json!([kind_name(s.kind), s.name]))
        .collect()
}

pub(crate) fn path_from_json(j: &Json) -> Result<ObjectPath, String> {
    let mut path = ObjectPath::root();
    for seg in j.as_array().ok_or("path must be an array")? {
        let kind = seg
            .get(0)
            .and_then(Json::as_str)
            .ok_or("bad path segment")?;
        let name = seg
            .get(1)
            .and_then(Json::as_str)
            .ok_or("bad path segment")?;
        path = path.child(kind_from_name(kind), name);
    }
    Ok(path)
}

/// Catalog entries as JSON, as the protocol sends them.
pub fn entries_to_json(entries: &[CatalogEntry]) -> Json {
    entries
        .iter()
        .map(|e| {
            json!({
                "name": e.name,
                "label": e.label,
                "kind": kind_name(e.kind),
                "detail": e.detail,
                "has_children": e.has_children,
                "open": e.open,
            })
        })
        .collect()
}

/// Catalog entries from their JSON form ([`entries_to_json`]).
pub fn entries_from_json(j: &Json) -> Result<Vec<CatalogEntry>, String> {
    j.as_array()
        .ok_or("children must be an array")?
        .iter()
        .map(|e| {
            Ok(CatalogEntry {
                name: e
                    .get("name")
                    .and_then(Json::as_str)
                    .ok_or("entry without name")?
                    .to_owned(),
                label: e.get("label").and_then(Json::as_str).map(str::to_owned),
                kind: kind_from_name(e.get("kind").and_then(Json::as_str).unwrap_or("folder")),
                detail: e.get("detail").and_then(Json::as_str).map(str::to_owned),
                has_children: e
                    .get("has_children")
                    .and_then(Json::as_bool)
                    .unwrap_or(false),
                open: e.get("open").and_then(Json::as_bool).unwrap_or(false),
            })
        })
        .collect()
}

// ----- dashboard ------------------------------------------------------------------

/// A dashboard as the protocol sends it: `{"pages": [{name, title, about,
/// and one of figures, rows, actions or note}]}` (see `docs/plugins.md`).
pub(crate) fn dashboard_to_json(d: &Dashboard) -> Json {
    let pages: Vec<Json> = d
        .pages
        .iter()
        .map(|p| {
            let mut j = json!({ "name": p.name, "title": p.title, "about": p.about });
            match &p.content {
                Content::Figures(f) => {
                    let figures: Vec<Json> = f
                        .figures
                        .iter()
                        .map(|f| {
                            json!({
                                "column": f.column,
                                "label": f.label,
                                "unit": f.unit.name(),
                                "max": f.max,
                                "counter": f.counter,
                            })
                        })
                        .collect();
                    j["figures"] = json!({ "sql": f.sql, "figures": figures });
                }
                Content::Rows(r) => {
                    let actions: Vec<Json> = r
                        .actions
                        .iter()
                        .map(|a| {
                            json!({
                                "label": a.label,
                                "about": a.about,
                                "statement": a.statement,
                                "writes": a.writes,
                            })
                        })
                        .collect();
                    j["rows"] = json!({ "sql": r.sql, "actions": actions });
                }
                Content::Actions(list) => {
                    j["actions"] = list
                        .iter()
                        .map(|a| {
                            let mut j = json!({
                                "name": a.name,
                                "about": a.about,
                                "locks": a.locks,
                                "statement": a.statement,
                                "scope": a.scope.name(),
                            });
                            if a.outside_transaction {
                                j["outside_transaction"] = json!(true);
                            }
                            if let Some(sql) = &a.only_if {
                                j["only_if"] = json!(sql);
                            }
                            if let Some(sql) = &a.choices {
                                j["choices"] = json!(sql);
                            }
                            j
                        })
                        .collect();
                }
                Content::Note(text) => j["note"] = json!(text),
            }
            j
        })
        .collect();
    json!({ "pages": pages })
}

/// A dashboard from its JSON form ([`dashboard_to_json`]). A page of a kind
/// this version doesn't know (from a newer plugin) is left out.
pub(crate) fn dashboard_from_json(j: &Json) -> Result<Dashboard, String> {
    fn text(j: &Json, key: &str) -> Option<String> {
        j.get(key).and_then(Json::as_str).map(str::to_owned)
    }
    fn need(j: &Json, key: &str, what: &str) -> Result<String, String> {
        text(j, key).ok_or_else(|| format!("{what} without \"{key}\""))
    }
    fn list(j: Option<&Json>) -> &[Json] {
        j.and_then(Json::as_array).map_or(&[], Vec::as_slice)
    }
    let mut pages = Vec::new();
    for p in j
        .get("pages")
        .and_then(Json::as_array)
        .ok_or("a dashboard needs \"pages\"")?
    {
        let content = if let Some(f) = p.get("figures") {
            let mut figures = Vec::new();
            for f in list(f.get("figures")) {
                figures.push(Figure {
                    column: need(f, "column", "a figure")?,
                    label: text(f, "label").unwrap_or_default(),
                    unit: text(f, "unit")
                        .and_then(|u| Unit::from_name(&u))
                        .unwrap_or(Unit::Count),
                    max: text(f, "max"),
                    counter: f.get("counter").and_then(Json::as_bool).unwrap_or(false),
                });
            }
            Content::Figures(Figures {
                sql: need(f, "sql", "a figures page")?,
                figures,
            })
        } else if let Some(r) = p.get("rows") {
            let mut actions = Vec::new();
            for a in list(r.get("actions")) {
                actions.push(RowAction {
                    label: need(a, "label", "a row action")?,
                    about: text(a, "about").unwrap_or_default(),
                    statement: need(a, "statement", "a row action")?,
                    // Unsaid: it may write, so it isn't offered read-only.
                    writes: a.get("writes").and_then(Json::as_bool).unwrap_or(true),
                });
            }
            Content::Rows(Rows {
                sql: need(r, "sql", "a rows page")?,
                actions,
            })
        } else if let Some(items) = p.get("actions").and_then(Json::as_array) {
            let mut actions = Vec::new();
            for a in items {
                // A scope this version doesn't know: left out, not taken
                // for the whole database.
                let scope = match text(a, "scope") {
                    None => ActionScope::Database,
                    Some(name) => match ActionScope::from_name(&name) {
                        Some(scope) => scope,
                        None => continue,
                    },
                };
                actions.push(Maintenance {
                    name: need(a, "name", "an action")?,
                    about: text(a, "about").unwrap_or_default(),
                    locks: text(a, "locks").unwrap_or_default(),
                    statement: need(a, "statement", "an action")?,
                    scope,
                    outside_transaction: a
                        .get("outside_transaction")
                        .and_then(Json::as_bool)
                        .unwrap_or(false),
                    only_if: text(a, "only_if"),
                    choices: text(a, "choices"),
                });
            }
            Content::Actions(actions)
        } else if let Some(note) = text(p, "note") {
            Content::Note(note)
        } else {
            continue;
        };
        let name = need(p, "name", "a page")?;
        pages.push(Page {
            title: text(p, "title").unwrap_or_else(|| name.clone()),
            about: text(p, "about").unwrap_or_default(),
            name,
            content,
        });
    }
    Ok(Dashboard { pages })
}

// ----- adapter description ----------------------------------------------------------

const DIALECTS: &[(Dialect, &str)] = &[
    (Dialect::Ansi, "ansi"),
    (Dialect::Postgres, "postgres"),
    (Dialect::MySql, "mysql"),
    (Dialect::Sqlite, "sqlite"),
    (Dialect::DuckDb, "duckdb"),
    (Dialect::SqlServer, "sqlserver"),
    (Dialect::ClickHouse, "clickhouse"),
    (Dialect::MongoDb, "mongodb"),
];

/// Describes an adapter for the `hello` result.
pub(crate) fn describe_adapter(info: &AdapterInfo, options: &[OptionSpec]) -> Json {
    let dialect = DIALECTS
        .iter()
        .find(|(d, _)| *d == info.dialect)
        .map_or("ansi", |(_, n)| n);
    let options: Vec<Json> = options
        .iter()
        .map(|o| {
            let kind = match o.kind {
                OptionKind::Text => json!("text"),
                OptionKind::Port => json!("port"),
                OptionKind::Integer => json!("integer"),
                OptionKind::Path => json!("path"),
                OptionKind::Bool => json!("bool"),
                OptionKind::Secret => json!("secret"),
                OptionKind::Select(choices) => json!({
                    "select": choices.iter().map(|(v, l)| json!([v, l])).collect::<Vec<_>>()
                }),
            };
            json!({
                "key": o.key,
                "label": o.label,
                "kind": kind,
                "required": o.required,
                "default": o.default,
                "placeholder": o.placeholder,
                "help": o.help,
            })
        })
        .collect();
    json!({
        "id": info.id,
        "name": info.name,
        "dialect": dialect,
        "capabilities": {
            "cancel": info.capabilities.cancel,
            "ddl": info.capabilities.ddl,
            "transactions": info.capabilities.transactions,
            "dashboard": info.capabilities.dashboard.exists(),
            "dashboard_own_connection":
                info.capabilities.dashboard == DashboardSupport::OwnConnection,
            "diagram": info.capabilities.diagram,
        },
        "url_schemes": info.url_schemes,
        "file_extensions": info.file_extensions,
        "options": options,
        // Rust plugins answer `describe` with the adapter's own labels.
        "describe": true,
    })
}

// ----- transport ---------------------------------------------------------------------

/// The `transport` of a `connect` result: how the connection's traffic is
/// protected, and the setting that would encrypt and verify it.
pub(crate) fn transport_to_json(t: &Transport) -> Json {
    let encryption = match t.encryption {
        Encryption::None => "none",
        Encryption::Unverified => "unverified",
        Encryption::Verified => "verified",
    };
    json!({ "encryption": encryption, "fix": t.fix })
}

/// Reads a `transport` (see [`transport_to_json`]); absent or not
/// understood: `None`, as from a plugin that doesn't say.
pub(crate) fn transport_from_json(j: Option<&Json>) -> Option<Transport> {
    let j = j?;
    let encryption = match j.get("encryption")?.as_str()? {
        "none" => Encryption::None,
        "unverified" => Encryption::Unverified,
        "verified" => Encryption::Verified,
        _ => return None,
    };
    let fix = j.get("fix").and_then(Json::as_str).unwrap_or_default();
    Some(Transport {
        encryption,
        fix: interned(fix),
    })
}

/// `s` as a `'static` string, leaked once per distinct text: a plugin's
/// transport hint is the same at every connect, so this stays a handful.
fn interned(s: &str) -> &'static str {
    static KEPT: std::sync::Mutex<Vec<&'static str>> = std::sync::Mutex::new(Vec::new());
    let mut kept = KEPT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(k) = kept.iter().find(|k| **k == s) {
        return k;
    }
    let k = leak(s);
    kept.push(k);
    k
}

/// Leaks a string: plugin descriptions are read once at startup and live for
/// the whole process, like the built-in adapters' `'static` data.
fn leak(s: &str) -> &'static str {
    Box::leak(s.to_owned().into_boxed_str())
}

fn leak_list(j: Option<&Json>) -> &'static [&'static str] {
    let items: Vec<&'static str> = j
        .and_then(Json::as_array)
        .map(|a| a.iter().filter_map(Json::as_str).map(leak).collect())
        .unwrap_or_default();
    Box::leak(items.into_boxed_slice())
}

/// Parses a `hello` adapter description into `'static` metadata.
pub(crate) fn adapter_from_json(
    j: &Json,
) -> Result<(&'static AdapterInfo, &'static [OptionSpec]), String> {
    let s = |key: &str| j.get(key).and_then(Json::as_str);
    let id = s("id")
        .filter(|id| is_valid_id(id))
        .ok_or("adapter id missing or invalid")?;
    let dialect = s("dialect")
        .and_then(|d| DIALECTS.iter().find(|(_, n)| *n == d))
        .map_or(Dialect::Ansi, |(d, _)| *d);
    let caps = j.get("capabilities");
    let cap = |k: &str| {
        caps.and_then(|c| c.get(k))
            .and_then(Json::as_bool)
            .unwrap_or(false)
    };
    let info = Box::leak(Box::new(AdapterInfo {
        id: leak(id),
        name: leak(s("name").unwrap_or(id)),
        dialect,
        capabilities: tablecli_core::Capabilities {
            cancel: cap("cancel"),
            ddl: cap("ddl"),
            transactions: cap("transactions"),
            dashboard: match (cap("dashboard"), cap("dashboard_own_connection")) {
                (false, _) => DashboardSupport::None,
                (true, false) => DashboardSupport::SameConnection,
                (true, true) => DashboardSupport::OwnConnection,
            },
            // Plugins written before it was a capability had the diagram
            // wherever they had definitions.
            diagram: caps
                .and_then(|c| c.get("diagram"))
                .and_then(Json::as_bool)
                .unwrap_or_else(|| cap("ddl")),
        },
        url_schemes: leak_list(j.get("url_schemes")),
        file_extensions: leak_list(j.get("file_extensions")),
    }));
    let mut options = Vec::new();
    for o in j
        .get("options")
        .and_then(Json::as_array)
        .into_iter()
        .flatten()
    {
        let os = |key: &str| o.get(key).and_then(Json::as_str);
        let key = os("key").ok_or("option without key")?;
        let kind = match o.get("kind") {
            Some(Json::String(k)) => match k.as_str() {
                "port" => OptionKind::Port,
                "integer" => OptionKind::Integer,
                "path" => OptionKind::Path,
                "bool" => OptionKind::Bool,
                "secret" => OptionKind::Secret,
                _ => OptionKind::Text,
            },
            Some(Json::Object(m)) if m.contains_key("select") => {
                let choices: Vec<(&'static str, &'static str)> = m["select"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|c| Some((leak(c.get(0)?.as_str()?), leak(c.get(1)?.as_str()?))))
                    .collect();
                OptionKind::Select(Box::leak(choices.into_boxed_slice()))
            }
            _ => OptionKind::Text,
        };
        options.push(OptionSpec {
            key: leak(key),
            label: leak(os("label").unwrap_or(key)),
            kind,
            required: o.get("required").and_then(Json::as_bool).unwrap_or(false),
            default: os("default").map(leak),
            placeholder: leak(os("placeholder").unwrap_or("")),
            help: leak(os("help").unwrap_or("")),
        });
    }
    Ok((info, Box::leak(options.into_boxed_slice())))
}

/// Adapter ids: lowercase letters, digits, `-` and `_` (they appear in
/// profiles and on the command line).
pub(crate) fn is_valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 32
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

// ----- option maps ----------------------------------------------------------------------

pub(crate) fn string_map_to_json<'a>(
    pairs: impl IntoIterator<Item = (&'a String, &'a str)>,
) -> Json {
    Json::Object(
        pairs
            .into_iter()
            .map(|(k, v)| (k.clone(), Json::String(v.to_owned())))
            .collect::<Map<_, _>>(),
    )
}

/// The strings of a JSON array (others skipped; empty when absent).
pub(crate) fn strings_from_json(j: Option<&Json>) -> Vec<String> {
    j.and_then(Json::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| Some(v.as_str()?.to_owned()))
                .collect()
        })
        .unwrap_or_default()
}

pub(crate) fn string_map_from_json(j: Option<&Json>) -> BTreeMap<String, String> {
    j.and_then(Json::as_object)
        .map(|o| {
            o.iter()
                .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned())))
                .collect()
        })
        .unwrap_or_default()
}

// ----- base64 (bytes values) ---------------------------------------------------------------

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn base64_encode(input: &[u8]) -> String {
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(B64[(n >> (18 - 6 * i) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

fn base64_decode(input: &str) -> Result<Vec<u8>, String> {
    let digit = |c: u8| -> Result<u32, String> {
        B64.iter()
            .position(|&b| b == c)
            .map(|p| p as u32)
            .ok_or_else(|| format!("invalid base64 character {:?}", char::from(c)))
    };
    let bytes = input.trim_end_matches('=').as_bytes();
    let mut out = Vec::with_capacity(bytes.len() * 3 / 4);
    for chunk in bytes.chunks(4) {
        let mut n = 0u32;
        for (i, &c) in chunk.iter().enumerate() {
            n |= digit(c)? << (18 - 6 * i);
        }
        let len = match chunk.len() {
            4 => 3,
            3 => 2,
            2 => 1,
            _ => return Err("truncated base64".into()),
        };
        out.extend_from_slice(&n.to_be_bytes()[1..=len]);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    #[test]
    fn entries_keep_their_label_and_file_kind() {
        let entries = vec![
            CatalogEntry::leaf(ObjectKind::File, "/data/sales.csv").with_label("sales.csv"),
            CatalogEntry::branch(ObjectKind::Folder, "raw"),
        ];
        let back = entries_from_json(&entries_to_json(&entries)).expect("reads back");
        assert_eq!(back, entries);
        assert_eq!(back[0].display(), "sales.csv");
        assert_eq!(back[1].display(), "raw");
    }

    use super::*;

    /// A connection's transport crosses the protocol, so the app warns
    /// about a plugin's plain-text connection as about a built-in one; a
    /// plugin that says nothing (or something unknown) reports `None`.
    #[test]
    fn transports_cross() {
        for encryption in [
            Encryption::None,
            Encryption::Unverified,
            Encryption::Verified,
        ] {
            let t = Transport {
                encryption,
                fix: "TLS: Verify full (tls=true)",
            };
            let j = transport_to_json(&t);
            assert_eq!(transport_from_json(Some(&j)), Some(t));
            assert_eq!(transport_from_json(Some(&j)).map(|t| t.fix), Some(t.fix));
        }
        assert_eq!(transport_from_json(None), None);
        assert_eq!(
            transport_from_json(Some(&json!({"encryption": "quantum"}))),
            None
        );
        let a = transport_from_json(Some(&json!({"encryption": "none", "fix": "x"})));
        let b = transport_from_json(Some(&json!({"encryption": "none", "fix": "x"})));
        assert!(
            std::ptr::eq(a.expect("a").fix, b.expect("b").fix),
            "the same hint is kept once"
        );
    }

    /// A lost transaction keeps its kind across the protocol, so the app
    /// can reset its mark for a plugin's connection too.
    #[test]
    fn a_lost_transaction_keeps_its_kind() {
        let lost = Error::TransactionLost("session gone".into());
        match error_from_json(&error_to_json(&lost)) {
            Error::TransactionLost(m) => assert_eq!(m, "session gone"),
            other => panic!("{other:?}"),
        }
    }

    fn round_trip(v: Value) {
        let j = value_to_json(&v);
        let line = serde_json::to_string(&j).expect("serialise");
        let back = value_from_json(&serde_json::from_str(&line).expect("parse")).expect("decode");
        assert_eq!(back, v, "via {line}");
    }

    #[test]
    fn every_value_kind_round_trips() {
        for v in [
            Value::Null,
            Value::Bool(true),
            Value::Int(-42),
            Value::Int(i64::MIN),
            Value::UInt(u64::MAX),
            Value::Float(1.0),
            Value::Float(-0.25),
            Value::Float(f64::INFINITY),
            Value::text("héllo\n\"quoted\""),
            Value::Decimal("12.50".into()),
            Value::Date("2026-11-09".into()),
            Value::Time("16:15:00".into()),
            Value::Timestamp("2026-11-09 16:15:00".into()),
            Value::TimestampTz("2026-11-09 16:15:00+01".into()),
            Value::Interval("1 day".into()),
            Value::Uuid("00000000-0000-0000-0000-000000000001".into()),
            Value::Json("{\"a\":1}".into()),
            Value::Other("point(1,2)".into()),
            Value::from(vec![0u8, 1, 2, 250, 255]),
            Value::from(Vec::<u8>::new()),
            Value::List(vec![Value::Int(1), Value::Null, Value::text("x")].into()),
            Value::Absent,
            Value::exact(
                Value::Other("65a1b2c3d4e5f60718293a4b".into()),
                r#"{"$oid": "65a1b2c3d4e5f60718293a4b"}"#,
            ),
            Value::exact(Value::Int(5), r#"{"$numberLong": "5"}"#),
            Value::exact(
                Value::Float(f64::INFINITY),
                r#"{"$numberDouble": "Infinity"}"#,
            ),
        ] {
            round_trip(v);
        }
        // NaN != NaN, so check it separately.
        let back = value_from_json(&value_to_json(&Value::Float(f64::NAN))).expect("decode");
        assert!(matches!(back, Value::Float(f) if f.is_nan()));
    }

    #[test]
    fn base64_matches_rfc4648() {
        for (raw, enc) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(base64_encode(raw.as_bytes()), enc);
            assert_eq!(base64_decode(enc).expect("decode"), raw.as_bytes());
        }
        assert!(base64_decode("Zm9v!").is_err());
    }

    #[test]
    fn unknown_tags_still_display() {
        let v = value_from_json(&json!({"t": "geometry", "v": "POINT(1 2)"})).expect("decode");
        assert_eq!(v, Value::Other("POINT(1 2)".into()));
        assert!(value_from_json(&json!([1, 2])).is_err());
    }

    #[test]
    fn adapter_description_round_trips() {
        static OPTS: &[OptionSpec] = &[
            OptionSpec::new("path", "File", OptionKind::Path).required(),
            OptionSpec::new(
                "mode",
                "Mode",
                OptionKind::Select(&[("ro", "Read only"), ("rw", "Read/write")]),
            ),
            OptionSpec::new("password", "Password", OptionKind::Secret),
        ];
        static INFO: AdapterInfo = AdapterInfo {
            id: "demo",
            name: "Demo",
            dialect: Dialect::DuckDb,
            capabilities: tablecli_core::Capabilities {
                cancel: true,
                ddl: false,
                transactions: false,
                dashboard: DashboardSupport::OwnConnection,
                diagram: false,
            },
            url_schemes: &["demo"],
            file_extensions: &["dm"],
        };
        let (info, opts) = adapter_from_json(&describe_adapter(&INFO, OPTS)).expect("parse");
        assert_eq!(*info, INFO);
        assert_eq!(opts, OPTS);
        // `diagram`, said or not: a plugin that doesn't say follows `ddl`.
        let diagram = |caps: Json| {
            let hello = json!({"id": "p", "capabilities": caps});
            adapter_from_json(&hello)
                .expect("parse")
                .0
                .capabilities
                .diagram
        };
        assert!(diagram(json!({"ddl": true})));
        assert!(!diagram(json!({"ddl": false})));
        assert!(!diagram(json!({"ddl": true, "diagram": false})));
        assert!(diagram(json!({"diagram": true})));
    }

    #[test]
    fn dashboards_round_trip_and_unknown_pages_are_left_out() {
        let d = Dashboard {
            pages: vec![
                Page::figures(
                    "Overview",
                    "The server",
                    "How busy",
                    "SELECT 1 AS n, 2 AS m",
                    vec![
                        Figure::new("n", "Connections", Unit::Count).of("m"),
                        Figure::new("x", "Commits", Unit::Count).counter(),
                    ],
                ),
                Page::rows("Sessions", "Sessions", "Who", "SELECT 1").action(
                    "Cancel",
                    "Cancels the query",
                    "SELECT pg_cancel_backend({pid})",
                    true,
                ),
                Page::actions(
                    "Maintenance",
                    "Maintenance",
                    "Upkeep",
                    vec![
                        Maintenance::new(
                            "Analyze",
                            "Refreshes statistics",
                            "Nothing that blocks",
                            "ANALYZE",
                        ),
                        Maintenance::new("Vacuum", "Reuses space", "Nothing", "VACUUM {object}")
                            .for_table()
                            .outside_transaction(),
                        Maintenance::new("Refresh", "Again", "Reads", "REFRESH {object}")
                            .for_materialized_view()
                            .only_if("SELECT true"),
                        Maintenance::new("Drop", "Gone", "Nothing", "DROP {object} {choice}")
                            .for_table()
                            .choices("SELECT 1, 'one'"),
                        Maintenance::new("Reload", "Again", "Nothing", "RELOAD {object}")
                            .for_dictionary(),
                    ],
                ),
                Page::note("Queries", "Queries", "Statements", "CREATE EXTENSION x"),
            ],
        };
        assert_eq!(dashboard_from_json(&dashboard_to_json(&d)), Ok(d));
        let later = json!({"pages": [
            {"name": "Map", "globe": {}},
            {"name": "N", "note": "hi", "about": "a"}
        ]});
        let read = dashboard_from_json(&later).expect("reads");
        // An action of a scope this version doesn't know is left out.
        let scoped = json!({"pages": [{"name": "M", "actions": [
            {"name": "A", "statement": "ANALYZE"},
            {"name": "B", "statement": "X", "scope": "galaxy"}
        ]}]});
        let got = dashboard_from_json(&scoped).expect("reads");
        assert!(matches!(&got.pages[0].content, Content::Actions(a)
            if a.len() == 1 && a[0].scope == ActionScope::Database && !a[0].outside_transaction));
        assert_eq!(read.pages.len(), 1, "the unknown kind is left out");
        assert_eq!(
            read.pages[0].title, "N",
            "the name stands for a missing title"
        );
        // A row action that doesn't say whether it writes is taken to write.
        let unsaid = json!({"pages": [{"name": "S", "rows": {"sql": "SELECT 1",
            "actions": [{"label": "Kill", "statement": "KILL {id}"}]}}]});
        let read = dashboard_from_json(&unsaid).expect("reads");
        assert!(matches!(&read.pages[0].content, Content::Rows(r) if r.actions[0].writes));
        assert!(dashboard_from_json(&json!({})).is_err());
    }

    #[test]
    fn ids_are_restricted() {
        assert!(is_valid_id("duckdb") && is_valid_id("my_db-2"));
        assert!(
            !is_valid_id("") && !is_valid_id("Duck") && !is_valid_id("a b") && !is_valid_id("../x")
        );
    }

    #[test]
    fn paths_and_entries_round_trip() {
        let p = ObjectPath::root()
            .child(ObjectKind::Schema, "main")
            .child(ObjectKind::Table, "t");
        assert_eq!(path_from_json(&path_to_json(&p)).expect("path"), p);
        let e = vec![CatalogEntry::branch(ObjectKind::Table, "users")];
        assert_eq!(entries_from_json(&entries_to_json(&e)).expect("entries"), e);
    }
}
