//! Serving an [`Adapter`] as a plugin process (protocol v1).
//!
//! A plugin binary is one line: `fn main() -> ExitCode {
//! tablecli_plugin::server::main(&MyAdapter) }`. Requests are handled
//! concurrently (a long `execute` doesn't block catalog loading); responses
//! go through one writer so lines never interleave.

use std::collections::{BTreeMap, HashMap};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{Value as Json, json};
use tablecli_core::secrecy::SecretString;
use tablecli_core::{
    Adapter, ConnectConfig, Connection, DEFAULT_CHANNEL_CAPACITY, Error, ResultEvent, RowSink,
};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::mpsc;

use crate::wire::{self, PLUGIN_ARG, PROTOCOL};

/// Entry point for a plugin binary: serves `adapter` on stdin/stdout when
/// started by tablecli (`--tablecli-plugin`), otherwise explains itself.
pub fn main(adapter: &'static dyn Adapter) -> ExitCode {
    if !std::env::args().any(|a| a == PLUGIN_ARG) {
        eprintln!(
            "This is the {} plugin for tablecli. tablecli starts it when needed;\n\
             install it next to the tablecli binary or in its plugins directory\n\
             (see `tablecli --paths`).",
            adapter.info().name
        );
        return ExitCode::from(2);
    }
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("cannot start the async runtime: {e}");
            return ExitCode::FAILURE;
        }
    };
    let result = runtime.block_on(serve(adapter, tokio::io::stdin(), tokio::io::stdout()));
    // Don't wait for driver threads stuck on I/O.
    runtime.shutdown_background();
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("plugin I/O error: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Shared state of one plugin process (one connection).
struct State {
    adapter: &'static dyn Adapter,
    conn: Mutex<Option<Arc<dyn Connection>>>,
    /// Stop flags of streaming `execute` requests, by request id.
    streams: Mutex<HashMap<u64, Arc<AtomicBool>>>,
    out: mpsc::UnboundedSender<Json>,
}

impl State {
    fn send(&self, msg: Json) {
        // The writer only stops when stdout is gone; then nobody listens.
        let _ = self.out.send(msg);
    }

    fn reply(&self, id: u64, result: Result<Json, Error>) {
        self.send(match result {
            Ok(r) => json!({ "id": id, "result": r }),
            Err(e) => json!({ "id": id, "error": wire::error_to_json(&e) }),
        });
    }

    fn connection(&self) -> Result<Arc<dyn Connection>, Error> {
        lock(&self.conn).clone().ok_or(Error::Closed)
    }
}

/// Locks a mutex; a poisoned lock (a panicking task) still holds valid data.
fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Serves `adapter` until `input` closes or `close` is received.
pub async fn serve<R, W>(adapter: &'static dyn Adapter, input: R, output: W) -> std::io::Result<()>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin + Send + 'static,
{
    let (out, mut out_rx) = mpsc::unbounded_channel::<Json>();
    let writer = tokio::spawn(async move {
        let mut output = output;
        while let Some(msg) = out_rx.recv().await {
            let mut line = msg.to_string();
            line.push('\n');
            output.write_all(line.as_bytes()).await?;
            output.flush().await?;
        }
        Ok::<_, std::io::Error>(())
    });
    let state = Arc::new(State {
        adapter,
        conn: Mutex::new(None),
        streams: Mutex::new(HashMap::new()),
        out,
    });

    let mut lines = BufReader::new(input).lines();
    while let Some(line) = lines.next_line().await? {
        if line.trim().is_empty() {
            continue;
        }
        let msg: Json = match serde_json::from_str(&line) {
            Ok(m) => m,
            Err(e) => {
                state.send(json!({ "error": { "kind": "query", "message": format!("invalid JSON: {e}") } }));
                continue;
            }
        };
        let method = msg
            .get("method")
            .and_then(Json::as_str)
            .unwrap_or("")
            .to_owned();
        let params = msg.get("params").cloned().unwrap_or(Json::Null);
        let id = msg.get("id").and_then(Json::as_u64);
        if method == "close" {
            if let Ok(conn) = state.connection() {
                let _ = conn.close().await;
            }
            if let Some(id) = id {
                state.reply(id, Ok(json!({})));
            }
            break;
        }
        if method == "connect" {
            // In order: requests sent after `connect` must see the connection.
            let result = run(&state, &method, &params, id.unwrap_or(0)).await;
            if let Some(id) = id {
                state.reply(id, result);
            }
            continue;
        }
        handle(&state, &method, params, id);
    }
    // Give queued replies (e.g. to `close`) a moment to be written; tasks
    // still running are abandoned: the host is gone or asked us to stop.
    drop(state);
    match tokio::time::timeout(std::time::Duration::from_millis(500), writer).await {
        Ok(joined) => joined.map_err(std::io::Error::other)?,
        Err(_) => Ok(()),
    }
}

fn handle(state: &Arc<State>, method: &str, params: Json, id: Option<u64>) {
    let Some(id) = id else {
        // Notifications.
        match method {
            "stop" => {
                if let Some(target) = params.get("id").and_then(Json::as_u64)
                    && let Some(flag) = lock(&state.streams).get(&target)
                {
                    flag.store(true, Ordering::SeqCst);
                }
            }
            "cancel" => {
                if let Ok(conn) = state.connection()
                    && let Some(c) = conn.canceller()
                {
                    tokio::spawn(async move {
                        let _ = c.cancel().await;
                    });
                }
            }
            _ => {}
        }
        return;
    };
    match method {
        "hello" => {
            let theirs = params.get("protocol").and_then(Json::as_u64);
            let result = if theirs == Some(PROTOCOL) {
                Ok(json!({
                    "protocol": PROTOCOL,
                    "adapter": wire::describe_adapter(state.adapter.info(), state.adapter.options()),
                }))
            } else {
                Err(Error::Config(format!(
                    "protocol {theirs:?} not supported (this plugin speaks {PROTOCOL})"
                )))
            };
            state.reply(id, result);
        }
        "describe" => {
            let values = wire::string_map_from_json(params.get("values"));
            state.reply(id, Ok(Json::String(state.adapter.describe(&values))));
        }
        "parse_target" => {
            let target = params.get("target").and_then(Json::as_str).unwrap_or("");
            let result = state.adapter.parse_target(target).map_or(Json::Null, |p| {
                json!({
                    "values": wire::string_map_to_json(p.values.iter().map(|(k, v)| (k, v.as_str()))),
                    "secrets": wire::string_map_to_json(p.secrets.iter().map(|(k, v)| {
                        (k, tablecli_core::secrecy::ExposeSecret::expose_secret(v))
                    })),
                })
            });
            state.reply(id, Ok(result));
        }
        _ => {
            let state = Arc::clone(state);
            let method = method.to_owned();
            tokio::spawn(async move {
                let result = run(&state, &method, &params, id).await;
                state.reply(id, result);
            });
        }
    }
}

async fn run(state: &Arc<State>, method: &str, params: &Json, id: u64) -> Result<Json, Error> {
    match method {
        "connect" => {
            let values = wire::string_map_from_json(params.get("values"));
            let secrets: BTreeMap<String, SecretString> =
                wire::string_map_from_json(params.get("secrets"))
                    .into_iter()
                    .map(|(k, v)| (k, SecretString::from(v)))
                    .collect();
            let config = ConnectConfig::new(state.adapter.options(), values, secrets)?;
            let conn = state.adapter.connect(config).await?;
            *lock(&state.conn) = Some(conn);
            Ok(json!({}))
        }
        "execute" => execute(state, params, id).await,
        "children" => {
            let path = wire::path_from_json(params.get("path").unwrap_or(&Json::Null))
                .map_err(Error::Query)?;
            let entries = state.connection()?.children(&path).await?;
            Ok(wire::entries_to_json(&entries))
        }
        "ddl" => {
            let path = wire::path_from_json(params.get("path").unwrap_or(&Json::Null))
                .map_err(Error::Query)?;
            Ok(state
                .connection()?
                .ddl(&path)
                .await?
                .map_or(Json::Null, Json::String))
        }
        _ => Err(Error::Unsupported("unknown method")),
    }
}

/// Runs a statement, streaming `columns` and `rows` events. A `stop`
/// notification (the host has enough rows) drops the receiver, which makes
/// the adapter's sink report "consumer gone" so it stops fetching.
async fn execute(state: &Arc<State>, params: &Json, id: u64) -> Result<Json, Error> {
    let conn = state.connection()?;
    let sql = params
        .get("sql")
        .and_then(Json::as_str)
        .unwrap_or("")
        .to_owned();
    let limit = params.get("limit").and_then(Json::as_u64);
    let stop = Arc::new(AtomicBool::new(false));
    lock(&state.streams).insert(id, Arc::clone(&stop));

    let (tx, mut rx) = mpsc::channel(DEFAULT_CHANNEL_CAPACITY);
    let sink = RowSink::new(tx, limit);
    let task = tokio::spawn(async move { conn.execute(&sql, sink).await });
    while let Some(event) = rx.recv().await {
        if stop.load(Ordering::SeqCst) {
            break;
        }
        state.send(match event {
            ResultEvent::Columns(cols) => {
                json!({ "id": id, "event": "columns", "columns": wire::columns_to_json(&cols) })
            }
            ResultEvent::Rows(rows) => json!({
                "id": id,
                "event": "rows",
                "rows": rows.iter().map(|r| wire::row_to_json(r)).collect::<Vec<_>>(),
            }),
        });
    }
    drop(rx);
    let result = task
        .await
        .map_err(|e| Error::Query(format!("plugin task failed: {e}")))?;
    lock(&state.streams).remove(&id);
    result.map(|s| wire::summary_to_json(&s))
}
