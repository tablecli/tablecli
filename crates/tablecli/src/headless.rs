//! Headless mode: `tablecli TARGET -e "SQL"` (or `-f file.sql`) runs the
//! statements without the TUI and prints each result set to stdout.
//!
//! CSV, TSV and JSON Lines stream row batch by row batch, so output size is
//! not bounded by memory; the table format needs every row first to size its
//! columns, so it keeps the row limit. Errors go to stderr, and the exit
//! code says whether everything ran. The server's messages (`NOTICE`,
//! `WARNING`) go to stderr too, one per line, severity first, so stdout
//! stays the result. A signal (`SIGTERM`, `SIGHUP`,
//! `SIGINT`) cancels the running statement and ends the run.

use std::collections::BTreeMap;
use std::io::{self, Write};
use std::sync::Arc;
use std::time::Duration;

use tablecli_core::secrecy::SecretString;
use tablecli_core::{Adapter, Column, Connection, OptionValues, ResultEvent, Row, RowSink, Value};
use unicode_width::UnicodeWidthStr;

use crate::export::{Format, Writer};

/// `--format`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum OutputFormat {
    /// Aligned columns, for reading (the default on a terminal).
    Table,
    /// RFC 4180 CSV with a header row (the default when piped).
    Csv,
    Tsv,
    /// A JSON array of objects per result set.
    Json,
    /// One JSON object per row.
    Jsonl,
}

impl OutputFormat {
    /// The exporter's format for it (`None`: the table, printed here).
    pub(crate) fn file_format(self) -> Option<Format> {
        match self {
            OutputFormat::Table => None,
            OutputFormat::Csv => Some(Format::Csv),
            OutputFormat::Tsv => Some(Format::Tsv),
            OutputFormat::Json => Some(Format::Json),
            OutputFormat::Jsonl => Some(Format::Jsonl),
        }
    }
}

/// Rows kept for the table format when `--limit` is not given.
pub(crate) const TABLE_LIMIT: u64 = 10_000;

/// What to run and how to print it.
pub(crate) struct Job {
    pub(crate) sql: String,
    /// SQL tablecli runs first for its own purposes (the view that opens a
    /// data file): not the user's, so not checked under read-only, and
    /// nothing of it printed.
    pub(crate) setup: Option<String>,
    pub(crate) format: OutputFormat,
    pub(crate) limit: Option<u64>,
    pub(crate) read_only: bool,
    pub(crate) timeout: Option<Duration>,
}

/// Where to connect: as for the TUI (see `connections::open_connection`).
pub(crate) struct Target {
    pub(crate) adapter: &'static dyn Adapter,
    pub(crate) values: OptionValues,
    pub(crate) secrets: BTreeMap<String, SecretString>,
    pub(crate) profile_id: Option<String>,
    pub(crate) password_command: Option<String>,
}

/// Why a run ended before its last statement.
#[derive(Debug)]
pub(crate) enum Stopped {
    Error(String),
    /// A signal, by number; the running statement was cancelled.
    Signal(i32),
}

impl From<String> for Stopped {
    fn from(e: String) -> Self {
        Self::Error(e)
    }
}

impl From<&str> for Stopped {
    fn from(e: &str) -> Self {
        Self::Error(e.to_owned())
    }
}

/// How long cancelling a statement may take when a signal ends the run.
pub(crate) const CANCEL_TIMEOUT: Duration = Duration::from_secs(5);

/// Connects, runs every statement in order, and prints results to `out`.
/// Stops at the first error, or at a signal from `signals`.
pub(crate) async fn run(
    target: Target,
    job: Job,
    out: &mut dyn Write,
    signals: &mut crate::signals::Signals,
) -> Result<(), Stopped> {
    let dialect = target.adapter.info().dialect;
    // A byte-order mark some editors write at the start of a file isn't
    // SQL (and would hide the first word from the read-only check).
    let sql = job.sql.strip_prefix('\u{feff}').unwrap_or(&job.sql);
    let statements: Vec<String> = tablecli_core::split_statements(sql, dialect)
        .iter()
        .map(|s| s.text(sql).to_owned())
        .filter(|s| !s.trim().is_empty())
        .collect();
    if statements.is_empty() {
        return Err("nothing to run".into());
    }
    // What this version doesn't run at all, before connecting.
    if let Some(why) = statements
        .iter()
        .find_map(|s| tablecli_core::unsupported(s, dialect))
    {
        return Err(format!("not run: {why}").into());
    }
    let mut values = target.values;
    // `--read-only`, or the connection's own setting (a saved connection's
    // Read only box), as in the TUI.
    let read_only = job.read_only
        || values
            .get(tablecli_core::READ_ONLY_OPTION)
            .is_some_and(|v| v == "true");
    if read_only {
        values.insert(tablecli_core::READ_ONLY_OPTION.into(), "true".into());
        // Nothing runs, not even the statements before a write.
        if let Some(why) = statements
            .iter()
            .find_map(|s| tablecli_core::read_only_violation(s, dialect))
        {
            return Err(format!("not run: {why}").into());
        }
    }
    let store: Arc<dyn tablecli_store::SecretStore> =
        Arc::from(tablecli_store::default_secret_store());
    let connect = crate::connections::open_connection(
        target.adapter,
        values,
        target.secrets,
        target.profile_id,
        target.password_command,
        store,
    );
    // Nothing runs yet: a signal just ends it (a tunnel being opened is
    // stopped with it).
    let conn = tokio::select! {
        conn = connect => conn?.0,
        signal = signals.recv() => return Err(Stopped::Signal(signal)),
    };
    let result = run_statements(conn.as_ref(), &job, &statements, out, signals).await;
    // However the run ended (done, a failed statement, a signal: its
    // statement has been stopped), a file database writes back what it
    // holds (DuckDB's write-ahead log) before the process exits. Bounded
    // as when quitting the interface; a server connection has little or
    // nothing to do.
    let _ = tokio::time::timeout(crate::connections::QUIT_CLOSE_TIMEOUT, conn.close()).await;
    result
}

/// Runs the setup and then each statement on `conn`, in order.
async fn run_statements(
    conn: &dyn Connection,
    job: &Job,
    statements: &[String],
    out: &mut dyn Write,
    signals: &mut crate::signals::Signals,
) -> Result<(), Stopped> {
    if let Some(setup) = &job.setup {
        let (sink, mut rx) = RowSink::channel(None);
        let drain = async { while rx.recv().await.is_some() {} };
        let setup = async {
            let (result, ()) = tokio::join!(conn.execute(setup, sink), drain);
            result.map_err(|e| e.to_string())
        };
        tokio::select! {
            result = setup => result?,
            signal = signals.recv() => return Err(Stopped::Signal(signal)),
        };
    }
    let mut first = true;
    for sql in statements {
        let printed = run_one(conn, sql, job, out, first, signals).await?;
        first &= !printed;
    }
    out.flush().map_err(|e| e.to_string().into())
}

/// Runs one statement; returns whether it printed a result set.
async fn run_one(
    conn: &dyn Connection,
    sql: &str,
    job: &Job,
    out: &mut dyn Write,
    first: bool,
    signals: &mut crate::signals::Signals,
) -> Result<bool, Stopped> {
    let limit = match job.format {
        OutputFormat::Table => Some(job.limit.unwrap_or(TABLE_LIMIT)),
        _ => job.limit,
    };
    let (sink, mut rx) = RowSink::channel(limit);
    let exec = conn.execute(sql, sink);
    let exec = async {
        match job.timeout {
            None => exec.await.map_err(|e| e.to_string()),
            Some(t) => match tokio::time::timeout(t, exec).await {
                Ok(r) => r.map_err(|e| e.to_string()),
                Err(_) => {
                    if let Some(c) = conn.canceller() {
                        let _ = c.cancel().await;
                    }
                    Err(format!("timed out after {}s", t.as_secs()))
                }
            },
        }
    };
    tokio::pin!(exec);
    let mut printer = Printer::new(job.format, first);
    let result = loop {
        tokio::select! {
            biased;
            signal = signals.recv() => {
                // Stopped on the server, and its answer awaited (the
                // statement ends with an error), before the tunnel the
                // cancel went through is closed: a cancel request sent but
                // not yet passed on would be lost with it.
                if let Some(c) = conn.canceller() {
                    let _ = tokio::time::timeout(CANCEL_TIMEOUT, async {
                        let _ = c.cancel().await;
                        let mut open = true;
                        loop {
                            tokio::select! {
                                _ = &mut exec => break,
                                event = rx.recv(), if open => open = event.is_some(),
                            }
                        }
                    })
                    .await;
                }
                return Err(Stopped::Signal(signal));
            }
            Some(event) = rx.recv() => printer.event(event, out)?,
            result = &mut exec => break result,
        }
    };
    while let Some(event) = rx.recv().await {
        printer.event(event, out)?;
    }
    let summary = result?;
    let printed = printer.finish(out)?;
    if summary.messages_dropped > 0 {
        eprintln!(
            "tablecli: {}",
            crate::messages::not_kept(summary.messages_dropped)
        );
    }
    if summary.truncated {
        eprintln!(
            "tablecli: stopped at {} rows (--limit{})",
            summary.rows,
            if job.format == OutputFormat::Table {
                "; csv, tsv and jsonl have no default limit"
            } else {
                ""
            }
        );
    } else if !summary.has_result_set
        && let Some(n) = summary.rows_affected
    {
        eprintln!("{n} row{} affected", if n == 1 { "" } else { "s" });
    }
    Ok(printed)
}

/// Prints one result set as it arrives.
struct Printer {
    format: OutputFormat,
    /// No result set printed before this one (no separator needed).
    first: bool,
    columns: Vec<Column>,
    /// Table format: every row, printed at the end.
    rows: Vec<Row>,
    writer: Option<Writer<Vec<u8>>>,
    started: bool,
}

impl Printer {
    fn new(format: OutputFormat, first: bool) -> Self {
        Self {
            format,
            first,
            columns: Vec::new(),
            rows: Vec::new(),
            writer: None,
            started: false,
        }
    }

    fn file_format(&self) -> Option<Format> {
        self.format.file_format()
    }

    /// Writes what the writer buffered to `out`.
    fn drain(&mut self, out: &mut dyn Write) -> Result<(), String> {
        if let Some(w) = &mut self.writer {
            let buf = w.get_mut();
            out.write_all(buf).map_err(|e| e.to_string())?;
            buf.clear();
        }
        Ok(())
    }

    fn event(&mut self, event: ResultEvent, out: &mut dyn Write) -> Result<(), String> {
        match event {
            ResultEvent::Columns(cols) => {
                self.started = true;
                // Result sets are separated by a blank line (JSON Lines just
                // continues).
                if !self.first && self.format != OutputFormat::Jsonl {
                    writeln!(out).map_err(|e| e.to_string())?;
                }
                if let Some(f) = self.file_format() {
                    self.writer =
                        Some(Writer::new(Vec::new(), f, &cols).map_err(|e| e.to_string())?);
                    self.drain(out)?;
                }
                self.columns = cols;
            }
            ResultEvent::ColumnsAdded(cols) => {
                if let Some(w) = &mut self.writer {
                    w.add_columns(&cols);
                    // The header printed can't take them back.
                    if w.header_after_added_columns().is_some() {
                        let names: Vec<&str> = cols.iter().map(|c| c.name.as_str()).collect();
                        eprintln!(
                            "tablecli: columns added after the header, at the end of the rows that follow: {}",
                            printable(&names.join(", "))
                        );
                    }
                }
                self.columns.extend(cols);
                crate::ui::results::widen(&mut self.rows, self.columns.len());
            }
            ResultEvent::Rows(rows) => match &mut self.writer {
                Some(w) => {
                    w.write_rows(&rows).map_err(|e| e.to_string())?;
                    self.drain(out)?;
                }
                None => self.rows.extend(rows),
            },
            // As they come, between the rows (they are not part of the
            // result).
            ResultEvent::Message(m) => eprintln!("{}", message_line(&m)),
        }
        Ok(())
    }

    /// Ends the result set; returns whether there was one.
    fn finish(mut self, out: &mut dyn Write) -> Result<bool, String> {
        if !self.started {
            return Ok(false);
        }
        self.drain(out)?;
        match self.writer.take() {
            Some(w) => {
                // What is left: JSON's closing bracket.
                let tail = w.finish_into_inner().map_err(|e| e.to_string())?;
                out.write_all(&tail).map_err(|e| e.to_string())?;
            }
            None => {
                out.write_all(table(&self.columns, &self.rows).as_bytes())
                    .map_err(|e| e.to_string())?;
            }
        }
        Ok(true)
    }
}

/// A message from the server as one line of stderr: the severity, then
/// the text with line breaks as spaces and control characters escaped (as
/// in the table format, uncut).
fn message_line(m: &tablecli_core::Message) -> String {
    let escape = |s: &str| -> String {
        s.chars()
            .flat_map(|c| match c {
                '\n' | '\r' | '\t' => vec![' '],
                c if c.is_control() => format!("\\x{:02x}", u32::from(c)).chars().collect(),
                c => vec![c],
            })
            .collect()
    };
    let text = escape(&m.text.replace("\r\n", "\n"));
    if m.severity.is_empty() {
        text
    } else {
        format!("{}: {text}", escape(&m.severity))
    }
}

/// Longest cell shown in the table format, in columns.
const MAX_CELL: usize = 60;

fn cell_text(v: &Value) -> String {
    printable(&v.to_string())
}

/// `s` as the table format shows it, a cell or a column name: control
/// characters escaped, cut to [`MAX_CELL`] columns.
fn printable(s: &str) -> String {
    // Control characters from the database must not reach the terminal (an
    // ESC sequence could change colours, the title, or worse): shown
    // escaped.
    let s: String = s
        .chars()
        .flat_map(|c| match c {
            '\n' | '\r' | '\t' => vec![' '],
            c if c.is_control() => format!("\\x{:02x}", u32::from(c)).chars().collect(),
            c => vec![c],
        })
        .collect();
    if s.width() <= MAX_CELL {
        return s;
    }
    let mut out = String::new();
    for c in s.chars() {
        if out.width() + 1 >= MAX_CELL {
            break;
        }
        out.push(c);
    }
    out.push('…');
    out
}

/// Aligned columns with a header rule and a row count; numbers align right.
fn table(columns: &[Column], rows: &[Row]) -> String {
    let texts: Vec<Vec<String>> = rows
        .iter()
        .map(|r| r.iter().map(cell_text).collect())
        .collect();
    let names: Vec<String> = columns.iter().map(|c| printable(&c.name)).collect();
    let numeric: Vec<bool> = columns
        .iter()
        .map(|c| crate::ui::results::is_numeric_type(&c.type_name))
        .collect();
    let widths: Vec<usize> = names
        .iter()
        .enumerate()
        .map(|(i, name)| {
            texts
                .iter()
                .filter_map(|r| r.get(i))
                .map(|t| t.width())
                .chain([name.width()])
                .max()
                .unwrap_or(0)
        })
        .collect();
    let pad = |text: &str, w: usize, right: bool| {
        let fill = " ".repeat(w.saturating_sub(text.width()));
        if right {
            format!("{fill}{text}")
        } else {
            format!("{text}{fill}")
        }
    };
    let line = |cells: Vec<String>| cells.join("  ").trim_end().to_owned() + "\n";
    let mut out = line(
        names
            .iter()
            .zip(&widths)
            .map(|(name, w)| pad(name, *w, false))
            .collect(),
    );
    out.push_str(&line(widths.iter().map(|w| "─".repeat(*w)).collect()));
    for r in &texts {
        out.push_str(&line(
            r.iter()
                .zip(&widths)
                .zip(&numeric)
                .map(|((t, w), n)| pad(t, *w, *n))
                .collect(),
        ));
    }
    let n = rows.len();
    out.push_str(&format!("({n} row{})\n", if n == 1 { "" } else { "s" }));
    out
}

/// The format when `--format` is not given.
pub(crate) fn default_format() -> OutputFormat {
    use std::io::IsTerminal;
    if io::stdout().is_terminal() {
        OutputFormat::Table
    } else {
        OutputFormat::Csv
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_is_one_line_with_its_severity_first_and_nothing_raw() {
        let m = tablecli_core::Message::new("NOTICE", "hello\nDETAIL: a\x1b[31mb\r\nc");
        assert_eq!(message_line(&m), "NOTICE: hello DETAIL: a\\x1b[31mb c");
    }

    fn job(sql: &str, format: OutputFormat) -> Job {
        Job {
            sql: sql.into(),
            setup: None,
            format,
            limit: None,
            read_only: false,
            timeout: None,
        }
    }

    #[cfg(feature = "sqlite")]
    async fn output(sql: &str, format: OutputFormat, read_only: bool) -> Result<String, String> {
        let adapter = crate::registry::by_id("sqlite").expect("sqlite");
        let parsed = adapter.parse_target("sqlite::memory:").expect("target");
        let target = Target {
            adapter,
            values: parsed.values,
            secrets: parsed.secrets,
            profile_id: None,
            password_command: None,
        };
        let mut out = Vec::new();
        let mut j = job(sql, format);
        j.read_only = read_only;
        let mut signals = crate::signals::Signals::none();
        match run(target, j, &mut out, &mut signals).await {
            Ok(()) => Ok(String::from_utf8(out).expect("utf-8")),
            Err(Stopped::Error(e)) => Err(e),
            Err(Stopped::Signal(n)) => Err(format!("signal {n}")),
        }
    }

    #[cfg(feature = "sqlite")]
    #[tokio::test]
    async fn prints_each_format() {
        let setup = "create table t(id integer, name text); \
                     insert into t values (1, 'ada'), (22, 'b,ob'); ";
        let csv = output(
            &format!("{setup} select * from t"),
            OutputFormat::Csv,
            false,
        )
        .await
        .expect("csv");
        assert_eq!(csv, "id,name\n1,ada\n22,\"b,ob\"\n");
        let jsonl = output(
            &format!("{setup} select * from t"),
            OutputFormat::Jsonl,
            false,
        )
        .await
        .expect("jsonl");
        assert_eq!(
            jsonl,
            "{\"id\":1,\"name\":\"ada\"}\n{\"id\":22,\"name\":\"b,ob\"}\n"
        );
        let json = output(
            &format!("{setup} select * from t"),
            OutputFormat::Json,
            false,
        )
        .await
        .expect("json");
        let v: serde_json::Value = serde_json::from_str(&json).expect("valid JSON");
        assert_eq!(v[1]["name"], "b,ob");
        let table = output(
            &format!("{setup} select * from t; select 'x' as only"),
            OutputFormat::Table,
            false,
        )
        .await
        .expect("table");
        assert_eq!(
            table,
            "id  name\n──  ────\n 1  ada\n22  b,ob\n(2 rows)\n\nonly\n────\nx\n(1 row)\n"
        );
    }

    #[cfg(feature = "sqlite")]
    #[tokio::test]
    async fn errors_and_read_only() {
        let err = output("select * from missing", OutputFormat::Csv, false)
            .await
            .expect_err("error");
        assert!(err.contains("missing"), "{err}");
        let err = output("select 1; delete from t", OutputFormat::Csv, true)
            .await
            .expect_err("refused");
        assert!(err.starts_with("not run"), "{err}");
        // A first word followed by `(`, or a function that lifts the mode.
        for sql in [
            "exec('drop table t')",
            "select set_config('default_transaction_read_only', 'off', false)",
        ] {
            let err = output(sql, OutputFormat::Csv, true)
                .await
                .expect_err("refused");
            assert!(err.starts_with("not run"), "{sql}: {err}");
        }
        assert_eq!(
            output("  ;  ", OutputFormat::Csv, false)
                .await
                .expect_err("empty"),
            "nothing to run"
        );
    }

    /// A trigger body's `;` don't cut it (`-f` on a script with a trigger).
    #[cfg(feature = "sqlite")]
    #[tokio::test]
    async fn trigger_bodies_run_whole() {
        let script = "create table a(id integer); create table log(id integer);\n\
                      create trigger tr after insert on a begin insert into log values (new.id); \
                      insert into log values (2); end;\n\
                      insert into a values (1); select count(*) as n from log;";
        let out = output(script, OutputFormat::Csv, false)
            .await
            .expect("runs");
        assert_eq!(out, "n\n2\n");
    }

    #[test]
    fn long_cells_are_cut() {
        let long = Value::text("x".repeat(100));
        let t = cell_text(&long);
        assert_eq!(t.width(), MAX_CELL);
        assert!(t.ends_with('…'));
        assert_eq!(cell_text(&Value::text("a\nb")), "a b");
        assert_eq!(
            cell_text(&Value::text("\x1b[31mRED\x07")),
            "\\x1b[31mRED\\x07"
        );
    }
}
