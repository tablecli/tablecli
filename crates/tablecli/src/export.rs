//! Writing result sets to files: CSV, TSV, JSON and JSON Lines, row batch by
//! row batch, so an export never needs the whole result in memory.

use std::io::{self, Write};
use std::path::{Path, PathBuf};

use tablecli_core::{Column, ResultEvent, Row, RowSink, Value};

use crate::app::{App, Msg, Outcome, Overlay};

/// File formats, chosen by the file extension.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Format {
    Csv,
    Tsv,
    /// One JSON array of objects.
    Json,
    /// One JSON object per line.
    Jsonl,
    /// Apache Parquet, written by the DuckDB plugin from a JSON Lines file
    /// (see [`to_parquet`]); never by [`Writer`].
    Parquet,
}

impl Format {
    /// The formats the export dialog offers, in order.
    pub(crate) const ALL: [Format; 5] = [
        Format::Csv,
        Format::Tsv,
        Format::Json,
        Format::Jsonl,
        Format::Parquet,
    ];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Format::Csv => "CSV",
            Format::Tsv => "TSV",
            Format::Json => "JSON",
            Format::Jsonl => "JSON Lines",
            Format::Parquet => "Parquet",
        }
    }

    /// The file extension it's written with.
    pub(crate) fn ext(self) -> &'static str {
        match self {
            Format::Csv => "csv",
            Format::Tsv => "tsv",
            Format::Json => "json",
            Format::Jsonl => "jsonl",
            Format::Parquet => "parquet",
        }
    }

    /// The format for `path`'s extension, if it is one we write.
    pub(crate) fn from_path(path: &Path) -> Option<Self> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        Some(match ext.as_str() {
            "csv" => Self::Csv,
            "tsv" | "tab" => Self::Tsv,
            "json" => Self::Json,
            "jsonl" | "ndjson" => Self::Jsonl,
            "parquet" => Self::Parquet,
            _ => return None,
        })
    }
}

/// Streams one result set into `out` in `format`.
pub(crate) struct Writer<W: Write> {
    out: W,
    format: Format,
    columns: Vec<String>,
    rows: u64,
    /// CSV and TSV: the bytes of the header line written, and whether
    /// columns were added after it (it then lacks them: see
    /// [`Writer::add_columns`]).
    header_len: u64,
    header_short: bool,
}

impl<W: Write> Writer<W> {
    /// Starts the file: the header line for CSV/TSV, `[` for JSON.
    pub(crate) fn new(mut out: W, format: Format, columns: &[Column]) -> io::Result<Self> {
        let columns: Vec<String> = columns.iter().map(|c| c.name.clone()).collect();
        let mut header_len = 0;
        let columns = match format {
            Format::Csv | Format::Tsv => {
                // A header may repeat a name; nothing collides in CSV.
                let header = header_line(&columns, format);
                out.write_all(header.as_bytes())?;
                header_len = header.len() as u64;
                columns
            }
            Format::Json | Format::Jsonl | Format::Parquet => {
                if format == Format::Json {
                    out.write_all(b"[")?;
                }
                // Keys of one object must differ, or a reader keeps one.
                unique_names(columns)
            }
        };
        Ok(Self {
            out,
            format,
            columns,
            rows: 0,
            header_len,
            header_short: false,
        })
    }

    /// Columns that joined the result after rows were written (a field
    /// first seen in a later document). JSON keys are named for them
    /// (made distinct from those taken); the rows written before simply
    /// lack them. A CSV or TSV header already written lacks them too:
    /// [`Writer::header_after_added_columns`] gives the header to put in
    /// its place, where the output can be rewritten.
    pub(crate) fn add_columns(&mut self, columns: &[Column]) {
        for c in columns {
            let name = match self.format {
                Format::Csv | Format::Tsv => c.name.clone(),
                _ => distinct_name(&c.name, &self.columns),
            };
            self.columns.push(name);
        }
        if !columns.is_empty() && matches!(self.format, Format::Csv | Format::Tsv) {
            self.header_short = true;
        }
    }

    /// For CSV and TSV after [`Writer::add_columns`]: the header line for
    /// every column, and the length in bytes of the one written.
    pub(crate) fn header_after_added_columns(&self) -> Option<(String, u64)> {
        self.header_short
            .then(|| (header_line(&self.columns, self.format), self.header_len))
    }

    pub(crate) fn write_rows(&mut self, rows: &[Row]) -> io::Result<()> {
        for row in rows {
            match self.format {
                Format::Csv | Format::Tsv => {
                    let sep = if self.format == Format::Csv {
                        ","
                    } else {
                        "\t"
                    };
                    let fields: Vec<String> = row
                        .iter()
                        .map(|v| field(&plain_text(v), self.format))
                        .collect();
                    writeln!(self.out, "{}", fields.join(sep))?;
                }
                Format::Json | Format::Jsonl | Format::Parquet => {
                    if self.format == Format::Json {
                        self.out
                            .write_all(if self.rows == 0 { b"\n" } else { b",\n" })?;
                    }
                    let mut obj = String::from("{");
                    // A field the row's document doesn't have is left out
                    // (a null one is written as null).
                    let fields = self.columns.iter().zip(row.iter());
                    for (i, (name, value)) in fields.filter(|(_, v)| !v.is_absent()).enumerate() {
                        if i > 0 {
                            obj.push(',');
                        }
                        json_string(&mut obj, name);
                        obj.push(':');
                        json_value(&mut obj, value);
                    }
                    obj.push('}');
                    self.out.write_all(obj.as_bytes())?;
                    if self.format == Format::Jsonl {
                        self.out.write_all(b"\n")?;
                    }
                }
            }
            self.rows += 1;
        }
        Ok(())
    }

    /// Ends the file and flushes it; returns the number of rows written.
    pub(crate) fn finish(self) -> io::Result<u64> {
        let rows = self.rows;
        self.finish_into_inner()?;
        Ok(rows)
    }

    /// Ends the output and returns where it went.
    pub(crate) fn finish_into_inner(mut self) -> io::Result<W> {
        if self.format == Format::Json {
            self.out
                .write_all(if self.rows == 0 { b"]\n" } else { b"\n]\n" })?;
        }
        self.out.flush()?;
        Ok(self.out)
    }

    /// The output written so far (headless mode drains it to stdout).
    pub(crate) fn get_mut(&mut self) -> &mut W {
        &mut self.out
    }
}

/// Column names made distinct for the keys of a JSON object: the first of
/// a name keeps it, the next ones get `_2`, `_3`… skipping any name another
/// column already has (`id, id, id_2` → `id, id_3, id_2`). The same columns
/// always get the same names.
fn unique_names(names: Vec<String>) -> Vec<String> {
    let taken: std::collections::HashSet<String> = names.iter().cloned().collect();
    let mut used = std::collections::HashSet::new();
    names
        .into_iter()
        .map(|name| {
            if used.insert(name.clone()) {
                return name;
            }
            let mut n = 2u64;
            loop {
                let candidate = format!("{name}_{n}");
                if !taken.contains(&candidate) && used.insert(candidate.clone()) {
                    return candidate;
                }
                n += 1;
            }
        })
        .collect()
}

/// A name for a column added after the others: its own, or with `_2`,
/// `_3`… when a column already has that key.
fn distinct_name(name: &str, taken: &[String]) -> String {
    if !taken.iter().any(|t| t == name) {
        return name.to_owned();
    }
    (2u64..)
        .map(|n| format!("{name}_{n}"))
        .find(|candidate| !taken.contains(candidate))
        .unwrap_or_else(|| name.to_owned())
}

/// The header line of a CSV or TSV file, ended by a line break.
fn header_line(columns: &[String], format: Format) -> String {
    let sep = if format == Format::Csv { "," } else { "\t" };
    let header: Vec<String> = columns.iter().map(|c| field(c, format)).collect();
    format!("{}\n", header.join(sep))
}

/// Replaces the header line of the file at `path` (its first `old_len`
/// bytes) with `header`, through a file beside it renamed over it.
fn rewrite_header(path: &Path, header: &str, old_len: u64) -> io::Result<()> {
    use std::io::Seek;
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".tablecli-tmp");
    let tmp = path.with_file_name(name);
    let result = (|| {
        let mut from = std::fs::File::open(path)?;
        from.seek(io::SeekFrom::Start(old_len))?;
        let mut to = create(&tmp)?;
        to.write_all(header.as_bytes())?;
        io::copy(&mut from, &mut to)?;
        to.flush()?;
        drop(to);
        std::fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// A value as text for CSV/TSV: NULL is empty, bytes are full hex, a list
/// is a JSON array (in full, its elements kept apart and typed).
fn plain_text(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        // CSV keeps the text shown (an ObjectId's 24 characters).
        Value::Exact(e) => plain_text(&e.shown),
        Value::Bytes(b) => {
            let mut s = String::with_capacity(2 + b.len() * 2);
            s.push_str("\\x");
            for byte in b.iter() {
                s.push_str(&format!("{byte:02x}"));
            }
            s
        }
        Value::List(_) => {
            let mut s = String::new();
            json_value(&mut s, v);
            s
        }
        other => other.to_string(),
    }
}

/// One CSV field (RFC 4180: quoted when it holds a comma, quote or line
/// break, quotes doubled) or TSV field (tabs and line breaks become spaces,
/// since TSV has no quoting).
fn field(text: &str, format: Format) -> String {
    match format {
        Format::Csv => {
            if text.contains([',', '"', '\n', '\r']) || text.starts_with(' ') || text.ends_with(' ')
            {
                format!("\"{}\"", text.replace('"', "\"\""))
            } else {
                text.to_owned()
            }
        }
        _ => text.replace(['\t', '\n', '\r'], " "),
    }
}

fn json_string(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

/// A value as JSON: numbers and booleans as themselves (NaN and infinities
/// as strings, which JSON can't represent), valid JSON documents embedded
/// (on one line), lists as arrays, a value with its source's own JSON
/// (`Value::Exact`, from MongoDB: Extended JSON) as that JSON, everything
/// else as a string.
fn json_value(out: &mut String, v: &Value) {
    match v {
        Value::Null => out.push_str("null"),
        Value::Exact(e) if is_valid_json(&e.json) => {
            out.push_str(&e.json.trim().replace(['\n', '\r'], " "));
        }
        Value::Exact(e) => json_value(out, &e.shown),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Int(i) => out.push_str(&i.to_string()),
        Value::UInt(u) => out.push_str(&u.to_string()),
        Value::Float(x) if x.is_finite() => out.push_str(&x.to_string()),
        Value::Json(s) if is_valid_json(s) => {
            // Valid JSON has no raw line breaks inside strings, so these are
            // whitespace between tokens: a space keeps a JSON Lines record
            // on its line.
            out.push_str(&s.trim().replace(['\n', '\r'], " "));
        }
        Value::List(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                json_value(out, item);
            }
            out.push(']');
        }
        other => json_string(out, &plain_text(other)),
    }
}

/// `true` when `s` is one whole JSON value, by a real parser: a `json`
/// column may hold text that isn't (SQLite doesn't check), and that is
/// written as a string instead.
fn is_valid_json(s: &str) -> bool {
    serde_json::from_str::<serde::de::IgnoredAny>(s).is_ok()
}

/// Whether `sql`, in `dialect`, only reads, so re-running it for a full
/// export is safe. A MongoDB statement is read by its shape, as the
/// read-only guard reads it (ADR 0022). SQL is read conservatively: the
/// first keyword must be a read, and no data-changing keyword may appear
/// anywhere (which also rules out `WITH … DELETE` and `… RETURNING`).
/// Words inside strings count too; that only means a safe query is not
/// re-run.
pub(crate) fn is_read_only(sql: &str, dialect: tablecli_core::Dialect) -> bool {
    if dialect == tablecli_core::Dialect::MongoDb {
        return !sql.trim().is_empty()
            && tablecli_core::read_only_violation(sql, dialect).is_none();
    }
    let lower = sql.to_ascii_lowercase();
    let mut words = lower
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .filter(|w| !w.is_empty());
    let Some(first) = words.next() else {
        return false;
    };
    if !matches!(first, "select" | "with" | "table" | "values" | "show") {
        return false;
    }
    !lower
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .any(|w| {
            matches!(
                w,
                "insert"
                    | "update"
                    | "delete"
                    | "merge"
                    | "upsert"
                    | "returning"
                    | "into"
                    | "create"
                    | "drop"
                    | "alter"
                    | "truncate"
                    | "call"
                    | "exec"
                    | "execute"
                    | "copy"
                    | "grant"
                    | "lock"
            )
        })
}

/// Clipboard formats for a selected block. All but plain `y` include the
/// column names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CopyFormat {
    /// Values only, tab-separated: pastes into spreadsheets (`y`).
    Values,
    Tsv,
    Csv,
    Markdown,
    Json,
}

impl CopyFormat {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Values | Self::Tsv => "TSV",
            Self::Csv => "CSV",
            Self::Markdown => "Markdown",
            Self::Json => "JSON",
        }
    }
}

/// `rows` of `columns` as text in `format`.
pub(crate) fn to_text(format: CopyFormat, columns: &[Column], rows: &[Row]) -> String {
    let via = |f: Format| -> String {
        let mut out = Vec::new();
        // Writing to a Vec cannot fail.
        if let Ok(mut w) = Writer::new(&mut out, f, columns) {
            let _ = w.write_rows(rows);
            let _ = w.finish();
        }
        String::from_utf8(out).unwrap_or_default()
    };
    let mut text = match format {
        CopyFormat::Values => rows
            .iter()
            .map(|row| {
                row.iter()
                    .map(|v| field(&plain_text(v), Format::Tsv))
                    .collect::<Vec<_>>()
                    .join("\t")
            })
            .collect::<Vec<_>>()
            .join("\n"),
        CopyFormat::Tsv => via(Format::Tsv),
        CopyFormat::Csv => via(Format::Csv),
        CopyFormat::Json => via(Format::Json),
        CopyFormat::Markdown => {
            let cell = |s: &str| s.replace('|', "\\|").replace(['\n', '\r'], " ");
            let mut out = String::new();
            let header: Vec<String> = columns.iter().map(|c| cell(&c.name)).collect();
            out.push_str(&format!("| {} |\n", header.join(" | ")));
            out.push_str(&format!("|{}\n", " --- |".repeat(columns.len())));
            for row in rows {
                let cells: Vec<String> = row.iter().map(|v| cell(&plain_text(v))).collect();
                out.push_str(&format!("| {} |\n", cells.join(" | ")));
            }
            out
        }
    };
    if text.ends_with('\n') {
        text.pop();
    }
    text
}

/// An export running in the background.
#[derive(Debug)]
pub(crate) struct Job {
    pub(crate) path: PathBuf,
    handle: tokio::task::AbortHandle,
    /// The connection it runs the statement again on, whose turn it has.
    session: Option<crate::ui::catalog::SessionId>,
}

impl App {
    /// Asks where to export the shown result set (`E`).
    pub(crate) fn prompt_export(&mut self) {
        if self.export.is_some() {
            self.status = Some(Outcome::Error(
                "An export is already running (Esc cancels it)".into(),
            ));
            return;
        }
        let tab = &self.tabs[self.tab];
        if !tab.results().has_result_set() {
            self.status = Some(Outcome::Error(
                "No result to export: run a query first".into(),
            ));
            return;
        }
        let format = self.export_format;
        let path = with_format_ext(&default_path(&tab.name, Path::new(".")), format);
        self.push_overlay(Overlay::Export { path, format });
    }

    /// Writes the shown result set to `path`. A complete result is written
    /// from memory; a truncated one is re-run without limits and streamed to
    /// the file, if the statement only reads.
    pub(crate) fn start_export(&mut self, path: &str, format: Format) {
        let path = expand_home(path);
        if path.as_os_str().is_empty() {
            self.status = Some(Outcome::Error("Name the file to export to".into()));
            return;
        }
        // Parquet: JSON Lines first, then the DuckDB plugin converts it.
        let parquet = format == Format::Parquet;
        // Parquet learns the columns' types from the rows: an empty result
        // can't be written.
        let set = self.tabs[self.tab].results();
        let truncated = set.summary.as_ref().is_some_and(|s| s.truncated);
        if parquet && set.row_count() == 0 && !truncated {
            self.push_overlay(Overlay::Alert {
                title: "Can't export".into(),
                message: "The result is empty: there is nothing to write to Parquet,\n\
                          which needs at least one row to know the columns' types."
                    .into(),
            });
            return;
        }
        if parquet && crate::registry::by_id("duckdb").is_none() {
            self.push_overlay(Overlay::Alert {
                title: "Parquet needs the DuckDB plugin".into(),
                message: "Parquet files are written by the DuckDB plugin, which isn't installed.\n\
                          Put tablecli-duckdb on your PATH (see docs/plugins.md), or pick another format."
                    .into(),
            });
            return;
        }
        let format = if parquet { Format::Jsonl } else { format };
        let written = if parquet {
            path.with_extension("parquet.tablecli-tmp.jsonl")
        } else {
            path.clone()
        };
        if path.exists() {
            // Never overwrite silently.
            self.status = Some(Outcome::Error(format!(
                "{} already exists: choose another name",
                path.display()
            )));
            return;
        }
        let tab = &self.tabs[self.tab];
        let set = tab.results();
        let truncated = set.summary.as_ref().is_some_and(|s| s.truncated);
        let session = tab.session;
        let conn = session
            .and_then(|id| self.sessions.get(id))
            .and_then(|s| s.conn.clone());
        let dialect = session
            .and_then(|id| self.sessions.get(id))
            .map_or(tablecli_core::Dialect::Ansi, |s| s.adapter.info().dialect);
        let rerun = conn.is_some()
            && truncated
            && !set.is_viewed()
            && set.pending().count() == 0
            && is_read_only(&set.sql, dialect);
        // Running the statement again takes the connection's turn: not in
        // the middle of another tab's run.
        if rerun && let Some(why) = session.and_then(|id| self.busy_with(id)) {
            self.status = Some(Outcome::Error(format!(
                "Not exported: {why}; export when it ends"
            )));
            return;
        }
        let tab = &self.tabs[self.tab];
        let set = tab.results();
        let tx = self.tx.clone();
        let target = path.clone();
        let mut holds = None;
        let handle = match conn {
            // A sorted, filtered or edited grid exports what it shows.
            Some(conn) if rerun => {
                holds = session;
                let sql = set.sql.clone();
                self.status = Some(Outcome::Info(format!(
                    "Exporting every row to {}… (Esc cancels)",
                    path.display()
                )));
                tokio::spawn(async move {
                    let result = stream_to_file(conn, &sql, &written, format).await;
                    let result = finish_parquet(result, parquet, &written, &target).await;
                    let _ = tx.send(Msg::Exported {
                        path: target,
                        result: result.map(|n| (n, true)),
                    });
                })
            }
            _ => {
                // Everything is loaded, or the statement must not run twice:
                // write what the grid holds.
                let columns = set.columns().to_vec();
                let rows = set.shown_rows();
                // What is shown is the whole of what was asked for.
                let complete = !truncated || set.is_viewed();
                tokio::spawn(async move {
                    let file = written.clone();
                    let result = tokio::task::spawn_blocking(move || {
                        write_file(&file, format, &columns, &rows)
                    })
                    .await
                    .unwrap_or_else(|e| Err(e.to_string()));
                    let result = finish_parquet(result, parquet, &written, &target).await;
                    let _ = tx.send(Msg::Exported {
                        path: target,
                        result: result.map(|n| (n, complete)),
                    });
                })
            }
        };
        if let Some(id) = holds {
            self.take_turn(id, crate::app::Holder::Export);
        }
        self.export = Some(Job {
            path,
            handle: handle.abort_handle(),
            session: holds,
        });
    }

    /// Stops the running export and removes its partial file.
    pub(crate) fn cancel_export(&mut self) {
        if let Some(job) = self.export.take() {
            job.handle.abort();
            if let Some(id) = job.session {
                self.release_turn(id, crate::app::Holder::Export);
            }
            let _ = std::fs::remove_file(&job.path);
            self.status = Some(Outcome::Info("Export cancelled".into()));
        }
    }

    pub(crate) fn on_exported(&mut self, path: &Path, result: Result<(u64, bool), String>) {
        if self.export.as_ref().is_none_or(|j| j.path != path) {
            return; // cancelled
        }
        if let Some(id) = self.export.take().and_then(|j| j.session) {
            self.release_turn(id, crate::app::Holder::Export);
        }
        self.status = Some(match result {
            Ok((n, true)) => Outcome::Info(format!(
                "Exported {n} row{} to {}",
                if n == 1 { "" } else { "s" },
                path.display()
            )),
            Ok((n, false)) => Outcome::Info(format!(
                "Exported the {n} loaded rows to {} (the statement changes data, so it \
                 wasn't re-run for the rest)",
                path.display()
            )),
            Err(e) if e.starts_with("no rows to write") => {
                self.push_overlay(Overlay::Alert {
                    title: "Can't export".into(),
                    message: "The query returned no rows: there is nothing to write to Parquet,\n\
                              which needs at least one row to know the columns' types."
                        .into(),
                });
                return;
            }
            Err(e) => Outcome::Error(format!("Export failed: {e}")),
        });
    }
}

/// For a Parquet export, converts the JSON Lines file `written` into
/// `target` and removes it; otherwise passes `result` through.
async fn finish_parquet(
    result: Result<u64, String>,
    parquet: bool,
    written: &Path,
    target: &Path,
) -> Result<u64, String> {
    if !parquet {
        return result;
    }
    let result = match result {
        Ok(0) => Err("no rows to write: Parquet needs at least one to know the columns".into()),
        Ok(n) => to_parquet(written, target).await.map(|()| n),
        Err(e) => Err(e),
    };
    let _ = std::fs::remove_file(written);
    if result.is_err() {
        let _ = std::fs::remove_file(target);
    }
    result
}

/// Writes the JSON Lines file `jsonl` as Parquet at `target`, through an
/// in-memory database of the DuckDB plugin (which brings its Parquet
/// writer; the main binary doesn't carry one).
pub(crate) async fn to_parquet(jsonl: &Path, target: &Path) -> Result<(), String> {
    let adapter = crate::registry::by_id("duckdb").ok_or("the DuckDB plugin isn't installed")?;
    let parsed = adapter
        .parse_target("duckdb::memory:")
        .ok_or("the DuckDB plugin can't open an in-memory database")?;
    let config =
        tablecli_core::ConnectConfig::new(adapter.options(), parsed.values, parsed.secrets)
            .map_err(|e| e.to_string())?;
    let conn = adapter.connect(config).await.map_err(|e| e.to_string())?;
    let quote = |p: &Path| p.display().to_string().replace('\'', "''");
    let sql = format!(
        "COPY (SELECT * FROM read_json_auto('{}', format = 'newline_delimited')) TO '{}' (FORMAT parquet)",
        quote(jsonl),
        quote(target)
    );
    let (sink, _rx) = RowSink::channel(None);
    let result = conn.execute(&sql, sink).await.map_err(|e| e.to_string());
    let _ = conn.close().await;
    result.map(|_| ())
}

/// `path` with the extension of `format`: a known export extension is
/// replaced (`file.csv` → `file.json`), otherwise it's added (`file` →
/// `file.json`, `v1.2` → `v1.2.json`).
pub(crate) fn with_format_ext(path: &str, format: Format) -> String {
    let p = Path::new(path);
    let file = p.file_name().and_then(|f| f.to_str()).unwrap_or("");
    let known = Format::from_path(p).is_some();
    let stem_len = if known {
        path.len() - p.extension().map_or(0, |e| e.len() + 1)
    } else {
        path.len()
    };
    if file.is_empty() {
        return path.to_owned();
    }
    format!("{}.{}", &path[..stem_len], format.ext())
}

/// `<tab name>.csv` in `dir`, made filename-safe, with `-2`, `-3`… if taken.
fn default_path(tab_name: &str, dir: &Path) -> String {
    let stem: String = tab_name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let stem = stem.trim_matches('-');
    let stem = if stem.is_empty() { "results" } else { stem };
    let mut name = format!("{stem}.csv");
    let mut n = 2;
    while dir.join(&name).exists() {
        name = format!("{stem}-{n}.csv");
        n += 1;
    }
    name
}

/// `~/…` to the home directory.
fn expand_home(path: &str) -> PathBuf {
    match path.strip_prefix("~/") {
        Some(rest) => std::env::var_os("HOME").map_or_else(
            || PathBuf::from(path),
            |home| PathBuf::from(home).join(rest),
        ),
        None => PathBuf::from(path),
    }
}

fn create(path: &Path) -> io::Result<io::BufWriter<std::fs::File>> {
    // `create_new`: never overwrite a file that appeared since the check.
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    Ok(io::BufWriter::new(file))
}

fn write_file(
    path: &Path,
    format: Format,
    columns: &[Column],
    rows: &[Row],
) -> Result<u64, String> {
    let out = create(path).map_err(|e| e.to_string())?;
    let result = (|| {
        let mut w = Writer::new(out, format, columns)?;
        w.write_rows(rows)?;
        w.finish()
    })();
    // Only a file this export created is removed on failure.
    result.map_err(|e| {
        let _ = std::fs::remove_file(path);
        e.to_string()
    })
}

/// Runs `sql` with no row limit or memory cap, writing batches as they
/// arrive; memory stays at one batch.
async fn stream_to_file(
    conn: std::sync::Arc<dyn tablecli_core::Connection>,
    sql: &str,
    path: &Path,
    format: Format,
) -> Result<u64, String> {
    let created = std::sync::atomic::AtomicBool::new(false);
    let result = stream_inner(conn, sql, path, format, &created).await;
    if result.is_err() && created.load(std::sync::atomic::Ordering::Relaxed) {
        // Only a file this export created is removed on failure.
        let _ = std::fs::remove_file(path);
    }
    result
}

async fn stream_inner(
    conn: std::sync::Arc<dyn tablecli_core::Connection>,
    sql: &str,
    path: &Path,
    format: Format,
    created: &std::sync::atomic::AtomicBool,
) -> Result<u64, String> {
    let (sink, mut rx) = RowSink::channel(None);
    let exec = conn.execute(sql, sink);
    tokio::pin!(exec);
    let mut writer: Option<Writer<io::BufWriter<std::fs::File>>> = None;
    let handle = |event: ResultEvent, writer: &mut Option<Writer<_>>| -> Result<(), String> {
        match event {
            ResultEvent::Columns(cols) => {
                let out = create(path).map_err(|e| e.to_string())?;
                created.store(true, std::sync::atomic::Ordering::Relaxed);
                *writer = Some(Writer::new(out, format, &cols).map_err(|e| e.to_string())?);
            }
            ResultEvent::ColumnsAdded(cols) => {
                if let Some(w) = writer.as_mut() {
                    w.add_columns(&cols);
                }
            }
            ResultEvent::Rows(rows) => {
                if let Some(w) = writer.as_mut() {
                    w.write_rows(&rows).map_err(|e| e.to_string())?;
                }
            }
            // The file holds the rows only.
            ResultEvent::Message(_) => {}
        }
        Ok(())
    };
    let result = loop {
        tokio::select! {
            biased;
            Some(event) = rx.recv() => handle(event, &mut writer)?,
            result = &mut exec => break result,
        }
    };
    while let Some(event) = rx.recv().await {
        handle(event, &mut writer)?;
    }
    result.map_err(|e| e.to_string())?;
    let Some(w) = writer else {
        return Err("the statement returned no result set".into());
    };
    // Columns came after the CSV header was written: it is written again
    // with them (the rows before them are shorter, which readers fill).
    let header = w.header_after_added_columns();
    let rows = w.finish().map_err(|e| e.to_string())?;
    if let Some((header, old_len)) = header {
        rewrite_header(path, &header, old_len).map_err(|e| e.to_string())?;
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cols(names: &[&str]) -> Vec<Column> {
        names.iter().map(|n| Column::new(*n, "")).collect()
    }

    fn rows() -> Vec<Row> {
        vec![
            vec![
                Value::Int(1),
                Value::Text("Ada, \"the\" first".into()),
                Value::Null,
                Value::Json(r#"{"a":[1,2]}"#.into()),
            ]
            .into(),
            vec![
                Value::Float(f64::NAN),
                Value::Text("two\nlines\tand tab".into()),
                Value::Bool(true),
                Value::Json("not json".into()),
            ]
            .into(),
        ]
    }

    fn export(format: Format) -> String {
        let mut out = Vec::new();
        let mut w = Writer::new(&mut out, format, &cols(&["id", "name", "x", "doc"])).expect("w");
        let r = rows();
        w.write_rows(&r[..1]).expect("rows");
        w.write_rows(&r[1..]).expect("rows");
        assert_eq!(w.finish().expect("finish"), 2);
        String::from_utf8(out).expect("utf8")
    }

    /// A field a document doesn't have is left out of its JSON object; a
    /// null one is written as null. CSV can't tell them apart: both empty.
    #[test]
    fn absent_fields_are_left_out_of_json() {
        let rows: Vec<Row> = vec![
            vec![Value::Int(1), Value::Absent, Value::Null].into(),
            vec![Value::Absent, Value::text("x"), Value::Absent].into(),
        ];
        let jsonl = export_rows(Format::Jsonl, &["a", "b", "c"], &rows);
        assert_eq!(jsonl, "{\"a\":1,\"c\":null}\n{\"b\":\"x\"}\n");
        let json = export_rows(Format::Json, &["a", "b", "c"], &rows);
        assert_eq!(json, "[\n{\"a\":1,\"c\":null},\n{\"b\":\"x\"}\n]\n");
        let csv = export_rows(Format::Csv, &["a", "b", "c"], &rows);
        assert_eq!(csv, "a,b,c\n1,,\n,x,\n");
        let all_absent: Vec<Row> = vec![vec![Value::Absent].into()];
        assert_eq!(export_rows(Format::Jsonl, &["a"], &all_absent), "{}\n");
        assert_eq!(
            to_text(CopyFormat::Json, &cols(&["a", "b", "c"]), &rows[..1]),
            "[\n{\"a\":1,\"c\":null}\n]"
        );
    }

    /// A value with its source's own JSON is written as that JSON to JSON
    /// exports and copies (MongoDB's Extended JSON, which `mongoimport`
    /// reads back as the same type), and as the text shown to CSV; JSON
    /// that isn't valid falls back to the value shown.
    #[test]
    fn exact_values_write_their_own_json() {
        let oid = "65a1b2c3d4e5f60718293a4b";
        let rows: Vec<Row> = vec![
            vec![
                Value::exact(Value::Other(oid.into()), format!("{{\"$oid\": \"{oid}\"}}")),
                Value::exact(Value::Int(5), "{\"$numberLong\": \"5\"}"),
                Value::exact(Value::Float(2.0), "2.0"),
                Value::exact(Value::Int(7), "{not json"),
            ]
            .into(),
        ];
        let names = ["_id", "n", "x", "bad"];
        assert_eq!(
            export_rows(Format::Jsonl, &names, &rows),
            format!(
                "{{\"_id\":{{\"$oid\": \"{oid}\"}},\"n\":{{\"$numberLong\": \"5\"}},\"x\":2.0,\"bad\":7}}\n"
            )
        );
        assert_eq!(
            export_rows(Format::Csv, &names, &rows),
            format!("_id,n,x,bad\n{oid},5,2,7\n")
        );
        assert_eq!(
            to_text(CopyFormat::Values, &cols(&names), &rows),
            format!("{oid}\t5\t2\t7")
        );
    }

    /// Columns added after rows were written: JSON keys for them (distinct
    /// from those taken), and for CSV the header to write in place of the
    /// one written, which `rewrite_header` puts in the file.
    #[test]
    fn columns_added_while_writing() {
        let mut out = Vec::new();
        let mut w = Writer::new(&mut out, Format::Jsonl, &cols(&["a", "b_2"])).expect("w");
        w.write_rows(&[vec![Value::Int(1), Value::Int(2)].into()])
            .expect("rows");
        w.add_columns(&cols(&["b", "a"]));
        assert!(w.header_after_added_columns().is_none());
        w.write_rows(&[vec![Value::Absent, Value::Absent, Value::Int(3), Value::Int(4)].into()])
            .expect("rows");
        w.finish().expect("finish");
        assert_eq!(
            String::from_utf8(out).expect("utf8"),
            "{\"a\":1,\"b_2\":2}\n{\"b\":3,\"a_2\":4}\n"
        );

        let dir = std::env::temp_dir().join(format!(
            "tablecli-export-header-{}-{}",
            std::process::id(),
            tablecli_store::new_profile_id()
        ));
        std::fs::create_dir_all(&dir).expect("dir");
        let path = dir.join("out.csv");
        let mut w =
            Writer::new(create(&path).expect("file"), Format::Csv, &cols(&["a"])).expect("w");
        w.write_rows(&[vec![Value::Int(1)].into()]).expect("rows");
        w.add_columns(&cols(&["b, c"]));
        w.write_rows(&[vec![Value::Int(2), Value::Int(3)].into()])
            .expect("rows");
        let (header, old) = w.header_after_added_columns().expect("a new header");
        assert_eq!((header.as_str(), old), ("a,\"b, c\"\n", 2));
        w.finish().expect("finish");
        rewrite_header(&path, &header, old).expect("rewritten");
        assert_eq!(
            std::fs::read_to_string(&path).expect("read"),
            "a,\"b, c\"\n1\n2,3\n"
        );
        assert_eq!(std::fs::read_dir(&dir).expect("dir").count(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn csv_quotes_per_rfc_4180() {
        assert_eq!(
            export(Format::Csv),
            "id,name,x,doc\n\
             1,\"Ada, \"\"the\"\" first\",,\"{\"\"a\"\":[1,2]}\"\n\
             NaN,\"two\nlines\tand tab\",true,not json\n"
        );
    }

    #[test]
    fn tsv_flattens_tabs_and_newlines() {
        assert_eq!(
            export(Format::Tsv),
            "id\tname\tx\tdoc\n\
             1\tAda, \"the\" first\t\t{\"a\":[1,2]}\n\
             NaN\ttwo lines and tab\ttrue\tnot json\n"
        );
    }

    #[test]
    fn json_and_jsonl_keep_types() {
        let first = r#"{"id":1,"name":"Ada, \"the\" first","x":null,"doc":{"a":[1,2]}}"#;
        let second = r#"{"id":"NaN","name":"two\nlines\tand tab","x":true,"doc":"not json"}"#;
        assert_eq!(export(Format::Json), format!("[\n{first},\n{second}\n]\n"));
        assert_eq!(export(Format::Jsonl), format!("{first}\n{second}\n"));
        // An empty JSON export is still valid JSON.
        let mut out = Vec::new();
        let w = Writer::new(&mut out, Format::Json, &cols(&["a"])).expect("w");
        w.finish().expect("finish");
        assert_eq!(out, b"[]\n");
    }

    /// Writes `rows` of `columns` in `format` and returns the text.
    fn export_rows(format: Format, columns: &[&str], rows: &[Row]) -> String {
        let mut out = Vec::new();
        let mut w = Writer::new(&mut out, format, &cols(columns)).expect("w");
        w.write_rows(rows).expect("rows");
        w.finish().expect("finish");
        String::from_utf8(out).expect("utf8")
    }

    /// Every line of JSON Lines output, parsed.
    fn parse_jsonl(text: &str) -> Vec<serde_json::Map<String, serde_json::Value>> {
        text.lines()
            .map(|line| match serde_json::from_str(line) {
                Ok(serde_json::Value::Object(o)) => o,
                other => panic!("not an object: {line} ({other:?})"),
            })
            .collect()
    }

    /// CSV output read back with the importer's RFC 4180 reader.
    fn parse_csv(text: &str, sep: u8) -> Vec<Vec<String>> {
        let mut input = std::io::Cursor::new(text.as_bytes());
        let mut records = Vec::new();
        while let Some(r) = crate::import::csv_record(&mut input, sep).expect("io") {
            records.push(r);
        }
        records
    }

    /// The keys of each object, in the order written (serde_json's map
    /// sorts them, so they are read from the text).
    fn keys_in_order(line: &str) -> Vec<String> {
        let mut keys = Vec::new();
        let mut de = serde_json::Deserializer::from_str(line);
        struct Keys<'a>(&'a mut Vec<String>);
        impl<'de> serde::de::Visitor<'de> for Keys<'_> {
            type Value = ();
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("an object")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
                while let Some((k, _)) = map.next_entry::<String, serde::de::IgnoredAny>()? {
                    self.0.push(k);
                }
                Ok(())
            }
        }
        serde::Deserializer::deserialize_map(&mut de, Keys(&mut keys)).expect("object");
        keys
    }

    #[test]
    fn repeated_column_names_get_distinct_keys() {
        // `id` twice, and a real column already called `id_2`.
        let names = ["id", "name", "id", "id_2", "id", "name"];
        let row: Row = (1..=6).map(Value::Int).collect::<Vec<_>>().into();
        let jsonl = export_rows(Format::Jsonl, &names, std::slice::from_ref(&row));
        let line = jsonl.lines().next().expect("a line");
        assert_eq!(
            keys_in_order(line),
            ["id", "name", "id_3", "id_2", "id_4", "name_2"],
            "{line}"
        );
        let objects = parse_jsonl(&jsonl);
        assert_eq!(objects[0].len(), 6, "no value lost: {line}");
        assert_eq!(objects[0]["id_3"], 3);
        assert_eq!(objects[0]["id_2"], 4, "the real id_2 keeps its name");
        let json: serde_json::Value =
            serde_json::from_str(&export_rows(Format::Json, &names, &[row])).expect("json");
        assert_eq!(json[0].as_object().map(|o| o.len()), Some(6));
        // CSV keeps the header as the database named it.
        assert_eq!(
            export_rows(Format::Csv, &["id", "id"], &[]),
            "id,id\n",
            "CSV has no keys to collide"
        );
    }

    #[test]
    fn invalid_json_documents_are_written_as_strings() {
        let docs = [
            ("{a: 1}", None),
            ("\"a\"b\"", None),
            ("[1, 2", None),
            ("{} {}", None),
            ("NaN", None),
            ("", None),
            ("{\"k\":\n 1}", Some(serde_json::json!({"k": 1}))),
            ("[1, \"x\"]", Some(serde_json::json!([1, "x"]))),
            ("\"ok\"", Some(serde_json::json!("ok"))),
            (" 12 ", Some(serde_json::json!(12))),
            ("null", Some(serde_json::Value::Null)),
        ];
        let rows: Vec<Row> = docs
            .iter()
            .map(|(d, _)| vec![Value::Json((*d).into())].into())
            .collect();
        let jsonl = export_rows(Format::Jsonl, &["doc"], &rows);
        let objects = parse_jsonl(&jsonl);
        assert_eq!(objects.len(), docs.len(), "one line per row:\n{jsonl}");
        for ((text, valid), object) in docs.iter().zip(&objects) {
            let expected = valid
                .clone()
                .unwrap_or_else(|| serde_json::Value::String((*text).into()));
            assert_eq!(object["doc"], expected, "{text:?}");
        }
        let json: serde_json::Value =
            serde_json::from_str(&export_rows(Format::Json, &["doc"], &rows)).expect("json");
        assert_eq!(json[0]["doc"], "{a: 1}");
    }

    #[test]
    fn lists_in_csv_and_tsv_are_json_arrays() {
        let list = |items: Vec<Value>| Value::List(items.into_boxed_slice());
        let rows: Vec<Row> = vec![
            vec![list(vec![Value::text("a, b"), Value::text("c")])].into(),
            vec![list(vec![
                Value::text("a"),
                Value::text("b"),
                Value::text("c"),
            ])]
            .into(),
            vec![list(vec![Value::Int(1), Value::Null, Value::text("NULL")])].into(),
            vec![list(vec![Value::from(vec![0xab_u8; 100])])].into(),
            vec![list(vec![Value::text("tab\there\nline")])].into(),
        ];
        let expected = [
            serde_json::json!(["a, b", "c"]),
            serde_json::json!(["a", "b", "c"]),
            serde_json::json!([1, null, "NULL"]),
            serde_json::json!([format!("\\x{}", "ab".repeat(100))]),
            serde_json::json!(["tab\there\nline"]),
        ];
        for (format, sep) in [(Format::Csv, b','), (Format::Tsv, b'\t')] {
            let text = export_rows(format, &["l"], &rows);
            let records = parse_csv(&text, sep);
            assert_eq!(records.len(), rows.len() + 1, "{text}");
            for (record, want) in records[1..].iter().zip(&expected) {
                let got: serde_json::Value = serde_json::from_str(&record[0])
                    .unwrap_or_else(|e| panic!("{format:?}: {:?}: {e}", record[0]));
                assert_eq!(&got, want, "{format:?}");
            }
        }
    }

    /// Each format read back with a parser: what was written is what was
    /// in the rows.
    #[test]
    fn every_format_reads_back() {
        let names = ["id", "name", "x", "doc", "tags"];
        let rows: Vec<Row> = vec![
            vec![
                Value::Int(1),
                Value::text("Ada, \"the\" first"),
                Value::Null,
                Value::Json(r#"{"a":[1,2]}"#.into()),
                Value::List(vec![Value::text("p, q")].into_boxed_slice()),
            ]
            .into(),
            vec![
                Value::Float(2.5),
                Value::text(" padded "),
                Value::Bool(true),
                Value::Json("{not json".into()),
                Value::List(Box::new([])),
            ]
            .into(),
        ];
        // CSV: RFC 4180, NULL as an empty field.
        let csv = parse_csv(&export_rows(Format::Csv, &names, &rows), b',');
        assert_eq!(csv[0], names);
        assert_eq!(
            csv[1],
            [
                "1",
                "Ada, \"the\" first",
                "",
                r#"{"a":[1,2]}"#,
                r#"["p, q"]"#
            ]
        );
        assert_eq!(csv[2], ["2.5", " padded ", "true", "{not json", "[]"]);
        // TSV: no quoting, one record per line.
        let tsv = export_rows(Format::Tsv, &names, &rows);
        let tsv: Vec<Vec<&str>> = tsv.lines().map(|l| l.split('\t').collect()).collect();
        assert_eq!(
            tsv[1],
            [
                "1",
                "Ada, \"the\" first",
                "",
                r#"{"a":[1,2]}"#,
                r#"["p, q"]"#
            ]
        );
        // JSON and JSON Lines: the same objects.
        let want = serde_json::json!([
            {"id": 1, "name": "Ada, \"the\" first", "x": null, "doc": {"a": [1, 2]}, "tags": ["p, q"]},
            {"id": 2.5, "name": " padded ", "x": true, "doc": "{not json", "tags": []},
        ]);
        let json: serde_json::Value =
            serde_json::from_str(&export_rows(Format::Json, &names, &rows)).expect("json");
        assert_eq!(json, want);
        let jsonl: Vec<serde_json::Value> = parse_jsonl(&export_rows(Format::Jsonl, &names, &rows))
            .into_iter()
            .map(serde_json::Value::Object)
            .collect();
        assert_eq!(serde_json::Value::Array(jsonl), want);
    }

    #[test]
    fn default_names_are_safe_and_unique() {
        let dir = std::env::temp_dir().join(format!("tablecli-export-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        assert_eq!(default_path("Query 1", &dir), "query-1.csv");
        assert_eq!(default_path("../etc/passwd", &dir), "etc-passwd.csv");
        assert_eq!(default_path("  ", &dir), "results.csv");
        std::fs::write(dir.join("query-1.csv"), "").expect("write");
        assert_eq!(default_path("Query 1", &dir), "query-1-2.csv");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn clipboard_formats() {
        let c = cols(&["id", "name"]);
        let r: Vec<Row> = vec![
            vec![Value::Int(1), Value::Text("a|b".into())].into(),
            vec![Value::Null, Value::Text("x\ty".into())].into(),
        ];
        assert_eq!(to_text(CopyFormat::Values, &c, &r), "1\ta|b\n\tx y");
        assert_eq!(to_text(CopyFormat::Tsv, &c, &r), "id\tname\n1\ta|b\n\tx y");
        assert_eq!(to_text(CopyFormat::Csv, &c, &r), "id,name\n1,a|b\n,x\ty");
        assert_eq!(
            to_text(CopyFormat::Markdown, &c, &r),
            "| id | name |\n| --- | --- |\n| 1 | a\\|b |\n|  | x\ty |"
        );
        assert_eq!(
            to_text(CopyFormat::Json, &c, &r),
            "[\n{\"id\":1,\"name\":\"a|b\"},\n{\"id\":null,\"name\":\"x\\ty\"}\n]"
        );
    }

    #[test]
    fn format_from_extension() {
        assert_eq!(Format::from_path(Path::new("a/b.CSV")), Some(Format::Csv));
        assert_eq!(
            Format::from_path(Path::new("x.ndjson")),
            Some(Format::Jsonl)
        );
        assert_eq!(Format::from_path(Path::new("x.xlsx")), None);
        assert_eq!(Format::from_path(Path::new("noext")), None);
    }

    #[test]
    fn only_plain_reads_are_rerun() {
        let is_read_only = |sql: &str| is_read_only(sql, tablecli_core::Dialect::Postgres);
        assert!(is_read_only("select * from users"));
        assert!(is_read_only("  WITH t AS (select 1) SELECT * FROM t"));
        assert!(is_read_only("values (1), (2)"));
        assert!(!is_read_only("update users set a = 1 returning *"));
        assert!(!is_read_only(
            "with d as (delete from t returning *) select * from d"
        ));
        assert!(!is_read_only("insert into t select 1"));
        assert!(!is_read_only("select * into new_table from t"));
        assert!(!is_read_only("call refresh()"));
        assert!(!is_read_only(""));
    }

    /// A MongoDB statement is re-run when it only reads, by its shape (as
    /// the read-only guard reads it); SQL words mean nothing to it.
    #[test]
    fn mongodb_reads_are_rerun() {
        let reads = |s: &str| is_read_only(s, tablecli_core::Dialect::MongoDb);
        for read in [
            "db.orders.find({status: 'open'}).sort({_id: 1})",
            "db.orders.aggregate([{$match: {n: {$gt: 1}}}])",
            "db.getCollection('order items').find()",
            "{find: 'orders', filter: {}}",
            "db.runCommand({aggregate: 'orders', pipeline: [], cursor: {}})",
            "db.orders.find({note: 'insert into t select 1'})",
        ] {
            assert!(reads(read), "{read}");
        }
        for write in [
            "db.orders.insertOne({_id: 1})",
            "db.orders.aggregate([{$out: 'copy'}])",
            "db.orders.aggregate([{$merge: {into: 'copy'}}])",
            "{delete: 'orders', deletes: [{q: {}, limit: 0}]}",
            "db.orders.drop()",
            "var x = 1",
            "",
        ] {
            assert!(!reads(write), "{write}");
        }
        assert!(!is_read_only("select 1", tablecli_core::Dialect::MongoDb));
    }

    /// A connected app on a temp SQLite file holding `t(n)` with 1000 rows,
    /// whose tab shows the first 10 as a truncated result of `sql`.
    #[cfg(feature = "sqlite")]
    async fn app_with_truncated_result(
        sql: &str,
    ) -> (App, tokio::sync::mpsc::UnboundedReceiver<Msg>, PathBuf) {
        use tablecli_core::{ConnectConfig, ExecSummary, OptionValues};
        let dir = std::env::temp_dir().join(format!(
            "tablecli-export-e2e-{}-{}",
            std::process::id(),
            tablecli_store::new_profile_id()
        ));
        std::fs::create_dir_all(&dir).expect("dir");
        let adapter = crate::registry::by_id("sqlite").expect("sqlite");
        let mut values = OptionValues::new();
        values.insert("path".into(), dir.join("t.db").display().to_string());
        values.insert("create".into(), "true".into());
        let config = ConnectConfig::new(adapter.options(), values.clone(), Default::default())
            .expect("config");
        let conn = adapter.connect(config).await.expect("connect");
        let setup = "create table t(n integer); \
             with recursive c(n) as (select 1 union all select n + 1 from c where n < 1000) \
             insert into t select n from c";
        for stmt in setup.split("; ") {
            let (sink, _rx) = RowSink::channel(None);
            conn.execute(stmt, sink).await.expect("setup");
        }
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            tx,
            Some(10),
            None,
            std::sync::Arc::new(tablecli_store::MemoryStore::default()),
        );
        app.sessions.push(crate::app::Session {
            adapter,
            label: "t".into(),
            profile_id: None,
            values,
            adhoc_secrets: Default::default(),
            conn: Some(conn),
            connecting: false,
            removed: false,
            tabs_restored: false,
            prefetched: 0,
            prefetched_all: false,
            password_command: None,
            secrets_of: None,
        });
        let tab = &mut app.tabs[0];
        tab.session = Some(0);
        tab.begin_result_set(0, vec![Column::new("n", "integer")]);
        let set = tab.streaming();
        set.append((1..=10).map(|n| vec![Value::Int(n)].into()).collect());
        set.sql = sql.into();
        set.summary = Some(ExecSummary {
            has_result_set: true,
            rows: 10,
            truncated: true,
            rows_affected: None,
            memory_capped: false,
            messages_dropped: 0,
        });
        (app, rx, dir)
    }

    #[cfg(feature = "sqlite")]
    async fn finish(app: &mut App, rx: &mut tokio::sync::mpsc::UnboundedReceiver<Msg>) {
        let msg = tokio::time::timeout(std::time::Duration::from_secs(10), rx.recv())
            .await
            .expect("export finished in time")
            .expect("message");
        app.on_msg(msg);
        assert!(app.export.is_none());
    }

    #[cfg(feature = "sqlite")]
    #[tokio::test]
    async fn truncated_reads_are_rerun_and_exported_in_full() {
        let (mut app, mut rx, dir) = app_with_truncated_result("select n from t order by n").await;
        let out = dir.join("all.csv");
        app.start_export(&out.display().to_string(), Format::Csv);
        finish(&mut app, &mut rx).await;
        let text = std::fs::read_to_string(&out).expect("file");
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(
            lines.len(),
            1001,
            "header + every row, not just the 10 loaded"
        );
        assert_eq!((lines[0], lines[1], lines[1000]), ("n", "1", "1000"));
        assert!(matches!(&app.status, Some(Outcome::Info(m)) if m.contains("Exported 1000 rows")));

        // Never overwrites.
        app.start_export(&out.display().to_string(), Format::Csv);
        assert!(matches!(&app.status, Some(Outcome::Error(m)) if m.contains("already exists")));
        assert!(app.export.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(feature = "sqlite")]
    #[tokio::test]
    async fn data_changing_statements_are_not_rerun() {
        let (mut app, mut rx, dir) =
            app_with_truncated_result("update t set n = n + 1000 returning n").await;
        let out = dir.join("loaded.jsonl");
        app.start_export(&out.display().to_string(), Format::Jsonl);
        finish(&mut app, &mut rx).await;
        let text = std::fs::read_to_string(&out).expect("file");
        assert_eq!(text.lines().count(), 10, "only the loaded rows");
        assert!(text.starts_with("{\"n\":1}\n"));
        assert!(matches!(&app.status, Some(Outcome::Info(m)) if m.contains("wasn't re-run")));
        // The UPDATE did not run a second time.
        let (sink, mut rows) = RowSink::channel(None);
        let conn = app.sessions[0].conn.clone().expect("conn");
        conn.execute("select max(n) from t", sink)
            .await
            .expect("query");
        let mut max = None;
        while let Some(event) = rows.recv().await {
            if let ResultEvent::Rows(r) = event {
                max = r.first().and_then(|row| row.first()).cloned();
            }
        }
        assert_eq!(max, Some(Value::Int(1000)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_extension_follows_the_format() {
        assert_eq!(with_format_ext("file.csv", Format::Json), "file.json");
        assert_eq!(with_format_ext("file", Format::Csv), "file.csv");
        assert_eq!(
            with_format_ext("dir/report.jsonl", Format::Parquet),
            "dir/report.parquet"
        );
        assert_eq!(with_format_ext("v1.2", Format::Tsv), "v1.2.tsv");
        assert_eq!(with_format_ext("", Format::Csv), "");
    }

    /// The dialog: ←→ changes the format and the extension, a typed
    /// extension picks the format, and an empty result can't go to Parquet.
    #[test]
    fn export_dialog_and_empty_parquet() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            tx,
            None,
            None,
            std::sync::Arc::new(tablecli_store::MemoryStore::default()),
        );
        app.dismiss_overlays();
        app.tabs[0].begin_result_set(0, vec![Column::new("a", "int")]);
        app.prompt_export();
        let key = |app: &mut App, code| app.on_key(KeyEvent::new(code, KeyModifiers::NONE));
        let state = |app: &App| match &app.overlay {
            Some(Overlay::Export { path, format }) => (path.clone(), *format),
            other => panic!("{other:?}"),
        };
        assert_eq!(state(&app), ("query-1.csv".into(), Format::Csv));
        key(&mut app, KeyCode::Right);
        assert_eq!(state(&app), ("query-1.tsv".into(), Format::Tsv));
        key(&mut app, KeyCode::Left);
        key(&mut app, KeyCode::Left);
        assert_eq!(
            state(&app),
            ("query-1.parquet".into(), Format::Parquet),
            "wraps"
        );
        for _ in 0.."parquet".len() {
            key(&mut app, KeyCode::Backspace);
        }
        for c in "json".chars() {
            key(&mut app, KeyCode::Char(c));
        }
        assert_eq!(state(&app).1, Format::Json, "the typed extension picks it");
        // Back to Parquet: the result is empty, so an alert says why not.
        if let Some(Overlay::Export { format, .. }) = &mut app.overlay {
            *format = Format::Parquet;
        }
        key(&mut app, KeyCode::Enter);
        assert!(
            matches!(&app.overlay, Some(Overlay::Alert { message, .. }) if message.contains("empty")),
            "{:?} {:?}",
            app.overlay,
            app.status
        );
        key(&mut app, KeyCode::Enter);
        assert!(app.overlay.is_none());
    }
}
