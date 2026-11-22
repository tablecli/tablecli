//! `:import file [table]`: loads a CSV, TSV, JSON (an array of objects) or
//! JSONL file into a table.
//!
//! Two passes over the file: the first counts rows and guesses column
//! types, then a review shows the `CREATE TABLE` (or the existing table's
//! columns) and the row count; the second sends multi-row `INSERT`s inside
//! one transaction. CSV and TSV are streamed, so memory stays flat however
//! large the file; JSON and JSONL are read whole (their columns are the keys
//! of every object). `Esc` stops between batches and rolls back.

use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use tablecli_core::{Connection, Dialect, ObjectKind, ObjectPath, RowSink, Value, sql_literal};

use crate::app::{App, ConfirmAction, Msg, Outcome, Overlay};
use crate::ui::catalog::SessionId;

/// Rows per `INSERT`.
const BATCH: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Format {
    Csv,
    Tsv,
    Json,
    Jsonl,
}

/// `true` when `word` ends in the extension of a file `:import` reads.
pub(crate) fn is_data_file(word: &str) -> bool {
    Format::from_path(Path::new(word)).is_some()
}

impl Format {
    fn from_path(path: &Path) -> Option<Self> {
        match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
            "csv" => Some(Self::Csv),
            "tsv" | "tab" => Some(Self::Tsv),
            "json" => Some(Self::Json),
            "jsonl" | "ndjson" => Some(Self::Jsonl),
            _ => None,
        }
    }
}

/// A column's guessed type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ColType {
    Int,
    Real,
    Bool,
    Text,
    /// Only NULLs so far.
    Unknown,
}

impl ColType {
    fn join(self, other: Self) -> Self {
        use ColType::{Bool, Int, Real, Text, Unknown};
        match (self, other) {
            (Unknown, t) | (t, Unknown) => t,
            (a, b) if a == b => a,
            (Int, Real) | (Real, Int) => Real,
            (Bool, _) | (_, Bool) | (Text, _) | (_, Text) => Text,
            _ => Text,
        }
    }

    fn of(v: &Value) -> Self {
        match v {
            Value::Null => Self::Unknown,
            Value::Int(_) => Self::Int,
            Value::Float(_) => Self::Real,
            Value::Bool(_) => Self::Bool,
            _ => Self::Text,
        }
    }

    fn sql(self, dialect: Dialect) -> &'static str {
        match (self, dialect) {
            (Self::Int, Dialect::Sqlite) => "INTEGER",
            (Self::Int, _) => "BIGINT",
            (Self::Real, Dialect::Sqlite) => "REAL",
            (Self::Real, Dialect::MySql | Dialect::DuckDb) => "DOUBLE",
            (Self::Real, _) => "DOUBLE PRECISION",
            (Self::Bool, Dialect::SqlServer) => "BIT",
            (Self::Bool, _) => "BOOLEAN",
            // `text` is deprecated (and not comparable) on SQL Server.
            (Self::Text | Self::Unknown, Dialect::SqlServer) => "NVARCHAR(MAX)",
            (Self::Text | Self::Unknown, _) => "TEXT",
        }
    }
}

/// A CSV cell as a value: numbers and booleans when they clearly are, text
/// otherwise (`007` stays text, so codes keep their zeros, and so does
/// `+41…`: Rust's parsers take a leading plus, a number doesn't); empty is
/// NULL. Whether a typed value is used depends on its whole column: see
/// [`cell_value`].
fn csv_value(cell: String) -> Value {
    if cell.is_empty() {
        return Value::Null;
    }
    let t = cell.trim();
    let digits = t.strip_prefix('-').unwrap_or(t);
    let leading_zero = digits.len() > 1 && digits.starts_with('0') && !digits.starts_with("0.");
    if !leading_zero && !t.starts_with('+') && t == cell {
        if let Ok(i) = t.parse::<i64>() {
            return Value::Int(i);
        }
        if t.contains(['.', 'e', 'E'])
            && let Ok(f) = t.parse::<f64>()
            && f.is_finite()
        {
            return Value::Float(f);
        }
    }
    match t.to_ascii_lowercase().as_str() {
        "true" => Value::Bool(true),
        "false" => Value::Bool(false),
        _ => Value::Text(cell.into()),
    }
}

/// A cell as the file wrote it, for a column that holds text: CSV cells are
/// text already; JSON numbers and booleans become their JSON text.
fn as_written(v: Value) -> Value {
    match v {
        Value::Bool(b) => Value::Text(b.to_string().into()),
        Value::Int(i) => Value::Text(i.to_string().into()),
        // `{:?}` keeps the decimal point (`2.0`), as JSON writes it.
        Value::Float(x) => Value::Text(format!("{x:?}").into()),
        other => other,
    }
}

/// A cell as it is inserted: as written into a text column (`1.10`, `007`,
/// `TRUE`, `+41…` unchanged), otherwise typed (CSV cells are guessed by
/// [`csv_value`]; JSON values are typed by the file).
fn cell_value(format: Format, as_text: bool, v: Value) -> Value {
    match (as_text, format, v) {
        (true, _, v) => as_written(v),
        (false, Format::Csv | Format::Tsv, Value::Text(s)) => csv_value(s.into()),
        (false, _, v) => v,
    }
}

/// `true` for a declared column type that holds text (`TEXT`,
/// `varchar(20)`, `character varying`, `NVARCHAR(MAX)`, `CLOB`, `String`),
/// into which cells go as written.
fn is_text_type(type_name: &str) -> bool {
    let t = type_name.to_ascii_lowercase();
    ["char", "text", "clob", "string"]
        .iter()
        .any(|w| t.contains(w))
}

fn json_value(v: serde_json::Value) -> Value {
    match v {
        serde_json::Value::Null => Value::Null,
        serde_json::Value::Bool(b) => Value::Bool(b),
        serde_json::Value::Number(n) => n
            .as_i64()
            .map(Value::Int)
            .or_else(|| n.as_f64().map(Value::Float))
            .unwrap_or_else(|| Value::Text(n.to_string().into())),
        serde_json::Value::String(s) => Value::Text(s.into()),
        // Nested objects and arrays are kept as JSON text.
        other => Value::Text(other.to_string().into()),
    }
}

/// Reads one CSV record (RFC 4180: quotes, doubled quotes, newlines inside
/// quotes, CRLF). `None` at the end of the input.
pub(crate) fn csv_record(
    input: &mut impl BufRead,
    sep: u8,
) -> std::io::Result<Option<Vec<String>>> {
    let mut fields = Vec::new();
    let mut field = Vec::new();
    let mut quoted = false;
    let mut any = false;
    let mut byte = [0u8; 1];
    loop {
        if input.read(&mut byte)? == 0 {
            if !any {
                return Ok(None);
            }
            fields.push(String::from_utf8_lossy(&field).into_owned());
            return Ok(Some(fields));
        }
        any = true;
        let b = byte[0];
        if quoted {
            if b == b'"' {
                // A doubled quote is a quote; otherwise the field's end.
                let next = input.fill_buf()?.first().copied();
                if next == Some(b'"') {
                    input.consume(1);
                    field.push(b'"');
                } else {
                    quoted = false;
                }
            } else {
                field.push(b);
            }
            continue;
        }
        match b {
            b'"' if field.is_empty() => quoted = true,
            b'\n' => {
                if field.last() == Some(&b'\r') {
                    field.pop();
                }
                fields.push(String::from_utf8_lossy(&field).into_owned());
                return Ok(Some(fields));
            }
            b if b == sep => {
                fields.push(String::from_utf8_lossy(&field).into_owned());
                field.clear();
            }
            b => field.push(b),
        }
    }
}

/// Calls `row` for each record of the file, after `header` with the column
/// names. Stops at the first error `row` returns. CSV and TSV cells come as
/// text (empty ones as NULL), JSON values typed: see [`cell_value`].
fn read_file(
    path: &Path,
    format: Format,
    header: &mut dyn FnMut(&[String]) -> Result<(), String>,
    row: &mut dyn FnMut(Vec<Value>) -> Result<(), String>,
) -> Result<(), String> {
    let file = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut input = BufReader::new(file);
    match format {
        Format::Csv | Format::Tsv => {
            let sep = if format == Format::Csv { b',' } else { b'\t' };
            let names = csv_record(&mut input, sep)
                .map_err(|e| e.to_string())?
                .ok_or("the file is empty")?;
            let mut names: Vec<String> = names.into_iter().map(|n| n.trim().to_owned()).collect();
            if let Some(first) = names.first_mut() {
                // A byte-order mark is not part of the first name.
                *first = first.trim_start_matches('\u{feff}').to_owned();
            }
            header(&names)?;
            let mut line = 1;
            while let Some(record) = csv_record(&mut input, sep).map_err(|e| e.to_string())? {
                line += 1;
                if record.len() == 1 && record[0].is_empty() {
                    continue; // blank line
                }
                if record.len() > names.len() {
                    return Err(format!(
                        "record {line} has {} fields, the header {}",
                        record.len(),
                        names.len()
                    ));
                }
                let mut values: Vec<Value> = record
                    .into_iter()
                    .map(|c| {
                        if c.is_empty() {
                            Value::Null
                        } else {
                            Value::Text(c.into())
                        }
                    })
                    .collect();
                values.resize(names.len(), Value::Null);
                row(values)?;
            }
            Ok(())
        }
        Format::Json | Format::Jsonl => {
            // Columns: every key, in the order first seen. JSON arrays are
            // parsed whole; JSONL is read line by line.
            let objects: Box<dyn Iterator<Item = Result<serde_json::Value, String>>> =
                if format == Format::Json {
                    let v: serde_json::Value =
                        serde_json::from_reader(input).map_err(|e| e.to_string())?;
                    let serde_json::Value::Array(items) = v else {
                        return Err("a .json file must hold an array of objects".into());
                    };
                    Box::new(items.into_iter().map(Ok))
                } else {
                    Box::new(input.lines().filter_map(|l| match l {
                        Ok(l) if l.trim().is_empty() => None,
                        Ok(l) => Some(serde_json::from_str(&l).map_err(|e| e.to_string())),
                        Err(e) => Some(Err(e.to_string())),
                    }))
                };
            let mut names: Vec<String> = Vec::new();
            let mut objects_seen: Vec<serde_json::Map<String, serde_json::Value>> = Vec::new();
            // Keys must be known before the first row: collect them in a
            // first sweep over the objects (JSON is in memory already;
            // JSONL is read twice, see `plan`).
            for o in objects {
                let serde_json::Value::Object(map) = o? else {
                    return Err("every item must be an object".into());
                };
                for k in map.keys() {
                    if !names.contains(k) {
                        names.push(k.clone());
                    }
                }
                objects_seen.push(map);
            }
            header(&names)?;
            for mut map in objects_seen {
                let values = names
                    .iter()
                    .map(|n| map.remove(n).map_or(Value::Null, json_value))
                    .collect();
                row(values)?;
            }
            Ok(())
        }
    }
}

/// A file ready to import, after the first pass.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Plan {
    path: PathBuf,
    format: Format,
    session: SessionId,
    dialect: Dialect,
    /// Quoted table name.
    table: String,
    /// Quoted column names in file order.
    columns: Vec<String>,
    /// Per column: cells go in as written (a text column) rather than
    /// typed.
    as_text: Vec<bool>,
    /// `CREATE TABLE`, when the table doesn't exist.
    create: Option<String>,
    rows: u64,
}

/// Table and column names for SQL: the file stem with anything unusual
/// replaced, for a table named after the file.
pub(crate) fn safe_name(text: &str) -> String {
    let mut out: String = text
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if out.is_empty() || out.starts_with(|c: char| c.is_ascii_digit()) {
        out.insert(0, '_');
    }
    out
}

/// First pass: reads the file, guesses types, and checks the table.
async fn plan(
    conn: Arc<dyn Connection>,
    dialect: Dialect,
    session: SessionId,
    path: PathBuf,
    table: Option<String>,
) -> Result<Plan, String> {
    let format = Format::from_path(&path).ok_or("Import a .csv, .tsv, .json or .jsonl file")?;
    let table = table.unwrap_or_else(|| {
        safe_name(
            &path
                .file_stem()
                .map(|s| s.to_string_lossy())
                .unwrap_or_default(),
        )
    });
    let scan_path = path.clone();
    let (names, types, rows) = tokio::task::spawn_blocking(move || {
        let mut names = Vec::new();
        let mut types: Vec<ColType> = Vec::new();
        let mut rows = 0u64;
        read_file(
            &scan_path,
            format,
            &mut |h| {
                if h.iter().any(String::is_empty) {
                    return Err("a column has no name in the header".into());
                }
                names = h.to_vec();
                Ok(())
            },
            &mut |values| {
                if types.len() < values.len() {
                    types.resize(values.len(), ColType::Unknown);
                }
                for (t, v) in types.iter_mut().zip(values) {
                    *t = t.join(ColType::of(&cell_value(format, false, v)));
                }
                rows += 1;
                Ok(())
            },
        )?;
        types.resize(names.len(), ColType::Unknown);
        Ok::<_, String>((names, types, rows))
    })
    .await
    .map_err(|e| e.to_string())??;
    if rows == 0 {
        return Err(format!("{} has no rows", path.display()));
    }
    // `schema.table` (a database for SQLite and MySQL) names another schema.
    let (schema, name) = match table.split_once('.') {
        Some((s, t)) if !s.is_empty() && !t.is_empty() => (Some(s), t),
        _ => (None, table.as_str()),
    };
    let mut target = ObjectPath::root();
    if let Some(s) = schema {
        let kind = match dialect {
            Dialect::Sqlite | Dialect::MySql => ObjectKind::Database,
            _ => ObjectKind::Schema,
        };
        target = target.child(kind, s);
    }
    let existing = tablecli_core::table_info(
        conn.as_ref(),
        dialect,
        &target.child(ObjectKind::Table, name),
    )
    .await
    .map_err(|e| e.to_string())?
    .filter(|info| !info.columns.is_empty());
    let quoted_table = match schema {
        Some(s) => format!("{}.{}", dialect.quote_ident(s), dialect.quote_ident(name)),
        None => dialect.quote_ident(name),
    };
    let (columns, as_text, create) = match existing {
        Some(info) => {
            // Into an existing table: every file column must be one of its
            // columns (matched ignoring case). A text column takes cells as
            // written; any other, typed values (the database converts or
            // refuses what doesn't fit, as it would typed by hand).
            let mut cols = Vec::new();
            let mut as_text = Vec::new();
            for n in &names {
                let c = info
                    .columns
                    .iter()
                    .find(|c| c.name.eq_ignore_ascii_case(n))
                    .ok_or_else(|| format!("{table} has no column {n}"))?;
                cols.push(dialect.quote_ident(&c.name));
                as_text.push(is_text_type(&c.type_name));
            }
            (cols, as_text, None)
        }
        None => {
            let cols: Vec<String> = names.iter().map(|n| dialect.quote_ident(n)).collect();
            let defs = cols
                .iter()
                .zip(&types)
                .map(|(c, t)| format!("  {c} {}", t.sql(dialect)))
                .collect::<Vec<_>>()
                .join(",\n");
            // A column with any text cell is text, every cell as written.
            let as_text = types.iter().map(|t| *t == ColType::Text).collect();
            (
                cols,
                as_text,
                Some(format!("CREATE TABLE {quoted_table} (\n{defs}\n)")),
            )
        }
    };
    Ok(Plan {
        path,
        format,
        session,
        dialect,
        table: quoted_table,
        columns,
        as_text,
        create,
        rows,
    })
}

async fn exec(conn: &dyn Connection, sql: &str) -> Result<(), String> {
    let (sink, _rx) = RowSink::channel(None);
    conn.execute(sql, sink)
        .await
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// Second pass: creates the table if needed and inserts every row, in one
/// transaction when the database has them.
async fn load(
    conn: Arc<dyn Connection>,
    plan: Plan,
    transactions: bool,
    cancel: Arc<AtomicBool>,
    tx: tokio::sync::mpsc::UnboundedSender<Msg>,
) -> Result<u64, String> {
    // The reader runs on a blocking thread and hands batches over.
    let (batch_tx, mut batch_rx) = tokio::sync::mpsc::channel::<Vec<Vec<Value>>>(2);
    let (path, format) = (plan.path.clone(), plan.format);
    let reader = tokio::task::spawn_blocking(move || {
        let mut batch = Vec::with_capacity(BATCH);
        read_file(&path, format, &mut |_| Ok(()), &mut |values| {
            batch.push(values);
            if batch.len() == BATCH {
                batch_tx
                    .blocking_send(std::mem::take(&mut batch))
                    .map_err(|_| "stopped".to_owned())?;
            }
            Ok(())
        })?;
        if !batch.is_empty() {
            let _ = batch_tx.blocking_send(batch);
        }
        Ok::<_, String>(())
    });
    let insert = format!(
        "INSERT INTO {} ({}) VALUES ",
        plan.table,
        plan.columns.join(", ")
    );
    let run = async {
        if transactions {
            exec(conn.as_ref(), "BEGIN").await?;
        }
        if let Some(create) = &plan.create {
            exec(conn.as_ref(), create).await?;
        }
        let mut done = 0u64;
        while let Some(batch) = batch_rx.recv().await {
            if cancel.load(Ordering::Relaxed) {
                return Err("cancelled".to_owned());
            }
            let rows = batch.len() as u64;
            let values = batch
                .into_iter()
                .map(|r| {
                    let cells = r
                        .into_iter()
                        .zip(&plan.as_text)
                        .map(|(v, as_text)| {
                            sql_literal(plan.dialect, &cell_value(plan.format, *as_text, v))
                        })
                        .collect::<Result<Vec<String>, _>>()?;
                    Ok(format!("({})", cells.join(", ")))
                })
                .collect::<Result<Vec<_>, tablecli_core::UnsafeLiteral>>()
                .map_err(|e| e.to_string())?
                .join(", ");
            exec(conn.as_ref(), &format!("{insert}{values}")).await?;
            done += rows;
            let _ = tx.send(Msg::Status(Outcome::Info(format!(
                "Importing… {done} of {} rows (Esc stops)",
                plan.rows
            ))));
        }
        if transactions {
            exec(conn.as_ref(), "COMMIT").await?;
        }
        Ok(done)
    };
    let result = run.await;
    if result.is_err() && transactions {
        let _ = exec(conn.as_ref(), "ROLLBACK").await;
    }
    drop(batch_rx);
    match (result, reader.await) {
        (Ok(n), Ok(Ok(()))) => Ok(n),
        (Err(e), _) | (Ok(_), Ok(Err(e))) => Err(e),
        (Ok(_), Err(e)) => Err(e.to_string()),
    }
}

/// A running import.
#[derive(Debug)]
pub(crate) struct ImportJob {
    cancel: Arc<AtomicBool>,
}

impl App {
    /// `:import file [table]`.
    pub(crate) fn start_import(&mut self, file: &str, table: Option<String>) {
        if self.import.is_some() {
            self.status = Some(Outcome::Error("An import is already running".into()));
            return;
        }
        let Some(id) = self.active else {
            self.status = Some(Outcome::Error("Not connected".into()));
            return;
        };
        let Some(session) = self.sessions.get(id) else {
            return;
        };
        if self.read_only || session.read_only_option() {
            self.status = Some(Outcome::Error(
                "Read-only connection: nothing can be imported".into(),
            ));
            return;
        }
        if self.tx_state(id).open {
            self.status = Some(Outcome::Error(
                "A transaction is open: :commit or :rollback first".into(),
            ));
            return;
        }
        if let Some(why) = self.busy_with(id) {
            self.status = Some(Outcome::Error(format!(
                "Not imported: {why}; import when it ends"
            )));
            return;
        }
        let Some(conn) = session.conn.clone() else {
            self.status = Some(Outcome::Error(format!(
                "{} is not connected",
                session.label
            )));
            return;
        };
        let dialect = session.adapter.info().dialect;
        let path = crate::files::expand_home(file);
        self.status = Some(Outcome::Info(format!("Reading {}…", path.display())));
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let result = plan(conn, dialect, id, path, table).await;
            let _ = tx.send(Msg::ImportPlanned(Box::new(result)));
        });
    }

    pub(crate) fn on_import_planned(&mut self, result: Result<Plan, String>) {
        let plan = match result {
            Ok(p) => p,
            Err(e) => {
                self.status = Some(Outcome::Error(format!("Import: {e}")));
                return;
            }
        };
        let rows = plan.rows;
        let mut message = format!(
            "Import {rows} row{} from {} into {}?\n\n",
            if rows == 1 { "" } else { "s" },
            plan.path.display(),
            plan.table
        );
        match &plan.create {
            Some(create) => {
                message.push_str("The table is created:\n");
                message.push_str(create);
                message.push(';');
            }
            None => {
                message.push_str("The table exists; columns: ");
                message.push_str(&plan.columns.join(", "));
            }
        }
        message.push_str("\n\nIn one transaction: if anything fails, nothing is kept.");
        self.push_overlay(Overlay::Confirm {
            message,
            action: ConfirmAction::Import(Box::new(plan)),
        });
    }

    pub(crate) fn run_import(&mut self, plan: Plan) {
        let Some(session) = self.sessions.get(plan.session) else {
            return;
        };
        let Some(conn) = session.conn.clone() else {
            return;
        };
        // Asked while the connection was free; it may not be any more.
        if let Some(why) = self.busy_with(plan.session) {
            self.status = Some(Outcome::Error(format!(
                "Not imported: {why}; import when it ends"
            )));
            return;
        }
        let transactions = session.adapter.info().capabilities.transactions;
        let cancel = Arc::new(AtomicBool::new(false));
        self.take_turn(plan.session, crate::app::Holder::Import);
        self.import = Some(ImportJob {
            cancel: cancel.clone(),
        });
        let tx = self.tx.clone();
        let table = plan.table.clone();
        let session_id = plan.session;
        tokio::spawn(async move {
            let result = load(conn, plan, transactions, cancel, tx.clone()).await;
            let _ = tx.send(Msg::Imported {
                session: session_id,
                table,
                result,
            });
        });
    }

    pub(crate) fn on_imported(
        &mut self,
        session: SessionId,
        table: &str,
        result: Result<u64, String>,
    ) {
        self.import = None;
        self.release_turn(session, crate::app::Holder::Import);
        self.status = Some(match result {
            Ok(n) => Outcome::Info(format!(
                "Imported {n} row{} into {table}",
                if n == 1 { "" } else { "s" }
            )),
            Err(e) if e == "cancelled" => Outcome::Info("Import stopped; nothing was kept".into()),
            Err(e) => Outcome::Error(format!("Import failed, nothing was kept: {e}")),
        });
        for request in self.catalog.refresh_session(session) {
            self.spawn_load(request);
        }
    }

    /// `Esc` while importing: stop after the current batch, roll back.
    pub(crate) fn cancel_import(&mut self) -> bool {
        match &self.import {
            Some(job) => {
                job.cancel.store(true, Ordering::Relaxed);
                self.status = Some(Outcome::Info("Stopping the import…".into()));
                true
            }
            None => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_csv_records() {
        let mut input = std::io::Cursor::new(
            "a,b,c\r\n1,\"x, \"\"y\"\"\",\n2,\"multi\nline\",007\n".as_bytes(),
        );
        assert_eq!(
            csv_record(&mut input, b',').expect("io"),
            Some(vec!["a".into(), "b".into(), "c".into()])
        );
        assert_eq!(
            csv_record(&mut input, b',').expect("io"),
            Some(vec!["1".into(), "x, \"y\"".into(), String::new()])
        );
        assert_eq!(
            csv_record(&mut input, b',').expect("io"),
            Some(vec!["2".into(), "multi\nline".into(), "007".into()])
        );
        assert_eq!(csv_record(&mut input, b',').expect("io"), None);
    }

    #[test]
    fn guesses_types() {
        assert_eq!(csv_value("42".into()), Value::Int(42));
        assert_eq!(csv_value("4.5".into()), Value::Float(4.5));
        assert_eq!(
            csv_value("007".into()),
            Value::text("007"),
            "codes keep zeros"
        );
        assert_eq!(csv_value("".into()), Value::Null);
        assert_eq!(csv_value("TRUE".into()), Value::Bool(true));
        assert_eq!(csv_value(" 5".into()), Value::text(" 5"));
        assert_eq!(
            csv_value("+41791234567".into()),
            Value::text("+41791234567"),
            "a leading plus is not a number"
        );
        assert_eq!(csv_value("+1.5".into()), Value::text("+1.5"));
        assert_eq!(csv_value("-007".into()), Value::text("-007"));
        assert_eq!(csv_value("-7".into()), Value::Int(-7));
        assert_eq!(csv_value("-0.5".into()), Value::Float(-0.5));
        assert_eq!(ColType::Int.join(ColType::Real), ColType::Real);
        assert_eq!(ColType::Int.join(ColType::Text), ColType::Text);
        assert_eq!(ColType::Unknown.join(ColType::Bool), ColType::Bool);
        assert_eq!(safe_name("2024 sales-q1"), "_2024_sales_q1");
    }

    /// Real SQLite file: a CSV and a JSONL file land in new tables (types
    /// guessed), then the CSV again into the existing table.
    #[cfg(feature = "sqlite")]
    #[tokio::test]
    async fn imports_into_sqlite() {
        use tablecli_core::ConnectConfig;
        let dir = std::env::temp_dir().join(format!(
            "tablecli-import-{}-{}",
            std::process::id(),
            tablecli_store::new_profile_id()
        ));
        std::fs::create_dir_all(&dir).expect("dir");
        let csv = dir.join("people.csv");
        let mut text = String::from("id,name,score\n");
        for i in 0..450 {
            text.push_str(&format!("{i},\"n{i}, jr\",{}.5\n", i % 7));
        }
        std::fs::write(&csv, text).expect("csv");
        let jsonl = dir.join("events.jsonl");
        std::fs::write(
            &jsonl,
            "{\"kind\":\"a\",\"ok\":true}\n{\"kind\":\"b\",\"n\":3,\"tags\":[1,2]}\n",
        )
        .expect("jsonl");

        let adapter = crate::registry::by_id("sqlite").expect("sqlite");
        let parsed = adapter
            .parse_target(&dir.join("i.db").display().to_string())
            .expect("target");
        let mut values = parsed.values.clone();
        values.insert("create".into(), "true".into());
        let config =
            ConnectConfig::new(adapter.options(), values, Default::default()).expect("config");
        let conn = adapter.connect(config).await.expect("connect");
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let cancel = Arc::new(AtomicBool::new(false));

        let p = plan(conn.clone(), Dialect::Sqlite, 0, csv.clone(), None)
            .await
            .expect("plan");
        assert_eq!(p.rows, 450);
        let create = p.create.clone().expect("new table");
        assert!(
            create.contains("\"id\" INTEGER") && create.contains("\"score\" REAL"),
            "{create}"
        );
        let n = load(conn.clone(), p, true, cancel.clone(), tx.clone())
            .await
            .expect("load");
        assert_eq!(n, 450);

        let p = plan(conn.clone(), Dialect::Sqlite, 0, jsonl, None)
            .await
            .expect("plan");
        let create = p.create.clone().expect("new table");
        assert!(
            create.contains("\"ok\" BOOLEAN") && create.contains("\"tags\" TEXT"),
            "{create}"
        );
        load(conn.clone(), p, true, cancel.clone(), tx.clone())
            .await
            .expect("load");

        // Again into the existing table.
        let p = plan(conn.clone(), Dialect::Sqlite, 0, csv, Some("people".into()))
            .await
            .expect("plan");
        assert!(p.create.is_none());
        load(conn.clone(), p, true, cancel.clone(), tx.clone())
            .await
            .expect("load");

        let count = |sql: &'static str| {
            let conn = conn.clone();
            async move {
                let rows = {
                    let (sink, mut rx) = RowSink::channel(None);
                    conn.execute(sql, sink).await.expect(sql);
                    let mut out = Vec::new();
                    while let Some(ev) = rx.recv().await {
                        if let tablecli_core::ResultEvent::Rows(r) = ev {
                            out.extend(r);
                        }
                    }
                    out
                };
                rows[0][0].to_string()
            }
        };
        assert_eq!(count("select count(*) from people").await, "900");
        assert_eq!(
            count("select name from people where id = 3").await,
            "n3, jr"
        );
        assert_eq!(
            count("select tags from events where kind = 'b'").await,
            "[1,2]"
        );

        // A failing batch keeps nothing.
        let bad = dir.join("bad.csv");
        std::fs::write(&bad, "id,name,score\n1,x,1.5\n").expect("bad");
        let mut p = plan(conn.clone(), Dialect::Sqlite, 0, bad, Some("people".into()))
            .await
            .expect("plan");
        p.columns[2] = "\"nope\"".into();
        assert!(load(conn.clone(), p, true, cancel, tx).await.is_err());
        assert_eq!(count("select count(*) from people").await, "900");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A connection to a new SQLite file in a new temp folder.
    #[cfg(feature = "sqlite")]
    async fn sqlite_in_temp_dir(name: &str) -> (Arc<dyn Connection>, PathBuf) {
        use tablecli_core::ConnectConfig;
        let dir = std::env::temp_dir().join(format!(
            "tablecli-{name}-{}-{}",
            std::process::id(),
            tablecli_store::new_profile_id()
        ));
        std::fs::create_dir_all(&dir).expect("dir");
        let adapter = crate::registry::by_id("sqlite").expect("sqlite");
        let parsed = adapter
            .parse_target(&dir.join("i.db").display().to_string())
            .expect("target");
        let mut values = parsed.values.clone();
        values.insert("create".into(), "true".into());
        let config =
            ConnectConfig::new(adapter.options(), values, Default::default()).expect("config");
        (adapter.connect(config).await.expect("connect"), dir)
    }

    /// Plans and loads `file` into `table` (named after the file if `None`);
    /// returns the plan's `CREATE TABLE`, if any.
    #[cfg(feature = "sqlite")]
    async fn import_file(
        conn: &Arc<dyn Connection>,
        file: &Path,
        table: Option<&str>,
    ) -> Option<String> {
        let p = plan(
            conn.clone(),
            Dialect::Sqlite,
            0,
            file.to_owned(),
            table.map(Into::into),
        )
        .await
        .expect("plan");
        let create = p.create.clone();
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        load(conn.clone(), p, true, Arc::new(AtomicBool::new(false)), tx)
            .await
            .expect("load");
        create
    }

    /// Each row of `sql` as `typeof(value):value` texts.
    #[cfg(feature = "sqlite")]
    async fn typed_rows(conn: &Arc<dyn Connection>, sql: &str) -> Vec<Vec<String>> {
        tablecli_core::collect_rows(conn.as_ref(), sql)
            .await
            .expect(sql)
            .iter()
            .map(|r| r.iter().map(ToString::to_string).collect())
            .collect()
    }

    /// A column with one cell that isn't a number is text, and then every
    /// cell goes in as written; a column of numbers stays numeric.
    #[cfg(feature = "sqlite")]
    #[tokio::test]
    async fn text_columns_keep_cells_as_written() {
        let (conn, dir) = sqlite_in_temp_dir("import-text").await;
        let csv = dir.join("cells.csv");
        std::fs::write(
            &csv,
            "phone,code,price,flag,v,n\n\
             +41791234567,007,1.10,TRUE,1.10,1\n\
             +44,010,2.5,false,TRUE,2\n\
             ,,,,1E5,\n",
        )
        .expect("csv");
        let create = import_file(&conn, &csv, None).await.expect("new table");
        for def in [
            "\"phone\" TEXT",
            "\"code\" TEXT",
            "\"price\" REAL",
            "\"flag\" BOOLEAN",
            "\"v\" TEXT",
            "\"n\" INTEGER",
        ] {
            assert!(create.contains(def), "{def} in {create}");
        }
        let rows = typed_rows(
            &conn,
            "select typeof(phone) || ':' || phone, typeof(code) || ':' || code, \
             typeof(price) || ':' || price, typeof(v) || ':' || v, typeof(n) || ':' || n \
             from cells order by rowid",
        )
        .await;
        assert_eq!(
            rows[0],
            [
                "text:+41791234567",
                "text:007",
                "real:1.1",
                "text:1.10",
                "integer:1"
            ]
        );
        assert_eq!(
            rows[1],
            ["text:+44", "text:010", "real:2.5", "text:TRUE", "integer:2"]
        );
        // Empty cells are NULL, whatever the column.
        assert_eq!(rows[2], ["NULL", "NULL", "NULL", "text:1E5", "NULL"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Into an existing table: a text column takes cells as written, a
    /// numeric one typed values.
    #[cfg(feature = "sqlite")]
    #[tokio::test]
    async fn existing_text_columns_take_cells_as_written() {
        let (conn, dir) = sqlite_in_temp_dir("import-existing").await;
        exec(
            conn.as_ref(),
            "create table e(phone varchar(20), v text, n integer, r real)",
        )
        .await
        .expect("create");
        let csv = dir.join("rows.csv");
        // Every cell of `v` looks like a number: the table says text.
        std::fs::write(&csv, "phone,v,n,r\n+41791234567,1.10,5,2.50\n0041,2,6,3\n").expect("csv");
        assert_eq!(import_file(&conn, &csv, Some("e")).await, None);
        let rows = typed_rows(
            &conn,
            "select typeof(phone) || ':' || phone, typeof(v) || ':' || v, \
             typeof(n) || ':' || n, typeof(r) || ':' || r from e order by rowid",
        )
        .await;
        assert_eq!(
            rows,
            [
                ["text:+41791234567", "text:1.10", "integer:5", "real:2.5"],
                ["text:0041", "text:2", "integer:6", "real:3.0"],
            ]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// JSON values are typed by the file; a column of mixed types is text,
    /// each value as the file wrote it.
    #[cfg(feature = "sqlite")]
    #[tokio::test]
    async fn json_columns_of_mixed_types_are_text() {
        let (conn, dir) = sqlite_in_temp_dir("import-json").await;
        let jsonl = dir.join("mixed.jsonl");
        std::fs::write(
            &jsonl,
            "{\"a\":1,\"b\":\"x\",\"n\":1.5}\n{\"a\":\"y\",\"b\":true,\"n\":2}\n",
        )
        .expect("jsonl");
        let create = import_file(&conn, &jsonl, None).await.expect("new table");
        assert!(
            create.contains("\"a\" TEXT") && create.contains("\"n\" REAL"),
            "{create}"
        );
        let rows = typed_rows(
            &conn,
            "select typeof(a) || ':' || a, typeof(b) || ':' || b, typeof(n) || ':' || n \
             from mixed order by rowid",
        )
        .await;
        assert_eq!(
            rows,
            [
                ["text:1", "text:x", "real:1.5"],
                ["text:y", "text:true", "real:2.0"],
            ]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A test Postgres (`crate::testdb`): a CSV into a new Postgres table.
    #[cfg(feature = "postgres")]
    #[tokio::test]
    async fn imports_into_postgres() {
        let Some((_db, conn)) = crate::testdb::postgres().await else {
            return;
        };
        let dir = std::env::temp_dir().join(format!(
            "tablecli-pgimport-{}-{}",
            std::process::id(),
            tablecli_store::new_profile_id()
        ));
        std::fs::create_dir_all(&dir).expect("dir");
        let table = format!("tablecli_import_{}", std::process::id());
        let csv = dir.join(format!("{table}.csv"));
        std::fs::write(&csv, "id,ok,price,note\n1,true,2.5,it's\n2,false,3,\n").expect("csv");
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let p = plan(conn.clone(), Dialect::Postgres, 0, csv, None)
            .await
            .expect("plan");
        let create = p.create.clone().expect("new table");
        assert!(
            create.contains("\"ok\" BOOLEAN") && create.contains("\"price\" DOUBLE PRECISION"),
            "{create}"
        );
        let n = load(conn.clone(), p, true, Arc::new(AtomicBool::new(false)), tx)
            .await
            .expect("load");
        assert_eq!(n, 2);
        let (sink, mut rx) = RowSink::channel(None);
        conn.execute(&format!("select note from {table} where id = 1"), sink)
            .await
            .expect("select");
        let mut got = String::new();
        while let Some(ev) = rx.recv().await {
            if let tablecli_core::ResultEvent::Rows(r) = ev {
                got = r[0][0].to_string();
            }
        }
        assert_eq!(got, "it's");
        exec(conn.as_ref(), &format!("drop table {table}"))
            .await
            .expect("drop");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A test MySQL (`crate::testdb`): a CSV into a new table.
    #[cfg(feature = "mysql")]
    #[tokio::test]
    async fn imports_into_mysql() {
        let Some((_db, conn)) = crate::testdb::mysql().await else {
            return;
        };
        let dir = std::env::temp_dir().join(format!(
            "tablecli-myimport-{}-{}",
            std::process::id(),
            tablecli_store::new_profile_id()
        ));
        std::fs::create_dir_all(&dir).expect("dir");
        let db = format!("tablecli_import_{}", std::process::id());
        exec(
            conn.as_ref(),
            &format!("create database if not exists {db}"),
        )
        .await
        .expect("db");
        let csv = dir.join("people.csv");
        std::fs::write(
            &csv,
            "id,ok,price,note,code\n1,true,2.5,it's,007\n2,false,3,,010\n",
        )
        .expect("csv");
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let p = plan(
            conn.clone(),
            Dialect::MySql,
            0,
            csv,
            Some(format!("{db}.people")),
        )
        .await
        .expect("plan");
        let create = p.create.clone().expect("new table");
        assert!(create.contains("`code` TEXT"), "{create}");
        let n = load(conn.clone(), p, true, Arc::new(AtomicBool::new(false)), tx)
            .await
            .expect("load");
        assert_eq!(n, 2);
        let rows = tablecli_core::collect_rows(
            conn.as_ref(),
            &format!("select note, code, ok from {db}.people order by id"),
        )
        .await
        .expect("select");
        let cells: Vec<Vec<String>> = rows
            .iter()
            .map(|r| r.iter().map(ToString::to_string).collect())
            .collect();
        assert_eq!(cells[0][..2], ["it's", "007"]);
        assert_eq!(cells[1][0], "NULL");
        exec(conn.as_ref(), &format!("drop database {db}"))
            .await
            .expect("drop");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
