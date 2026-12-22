//! `tablecli --connections`: the saved connections, one per line, for
//! shells, pickers and completion scripts.
//!
//! Only three fields are printed: the name, the adapter and the
//! environment. A connection's other options say where it connects and as
//! whom (and `password_command` what it runs), which a list meant to be
//! piped into other programs has no reason to show.

use std::io::Write;

use tablecli_core::{Column, Row, Value};
use tablecli_store::Profile;
use unicode_width::UnicodeWidthStr;

use crate::export::Writer;
use crate::headless::OutputFormat;
use crate::protect::Env;

/// The connections in `profiles` (in their order) as `format` prints them.
pub(crate) fn render(profiles: &[Profile], format: OutputFormat) -> std::io::Result<Vec<u8>> {
    let fields: Vec<[Option<&str>; 3]> = profiles
        .iter()
        .map(|p| {
            [
                Some(p.name.as_str()),
                Some(p.adapter.as_str()),
                Env::of(&p.options).map(Env::id),
            ]
        })
        .collect();
    match format.file_format() {
        Some(file_format) => {
            let columns = ["name", "adapter", "environment"].map(|c| Column::new(c, "text"));
            let rows: Vec<Row> = fields
                .iter()
                .map(|f| f.map(|v| v.map_or(Value::Null, Value::text)).into())
                .collect();
            let mut writer = Writer::new(Vec::new(), file_format, &columns)?;
            writer.write_rows(&rows)?;
            writer.finish_into_inner()
        }
        None => Ok(table(&fields).into_bytes()),
    }
}

/// Aligned columns without a header, like `--adapters`.
fn table(fields: &[[Option<&str>; 3]]) -> String {
    let cells: Vec<[String; 3]> = fields
        .iter()
        .map(|f| f.map(|v| printable(v.unwrap_or(""))))
        .collect();
    let mut widths = [0; 3];
    for row in &cells {
        for (w, cell) in widths.iter_mut().zip(row) {
            *w = (*w).max(cell.width());
        }
    }
    let mut out = String::new();
    for row in &cells {
        let mut line = String::new();
        for (i, cell) in row.iter().enumerate() {
            if i > 0 {
                line.push_str("  ");
            }
            line.push_str(cell);
            line.push_str(&" ".repeat(widths[i] - cell.width()));
        }
        out.push_str(line.trim_end());
        out.push('\n');
    }
    out
}

/// `s` safe for a terminal: tabs and line breaks become spaces, other
/// control characters are shown escaped (a name comes from a file anyone
/// may have edited).
fn printable(s: &str) -> String {
    s.chars()
        .flat_map(|c| match c {
            '\n' | '\r' | '\t' => vec![' '],
            c if c.is_control() => format!("\\x{:02x}", u32::from(c)).chars().collect(),
            c => vec![c],
        })
        .collect()
}

/// Prints the saved connections in `format` (`None`: the table) and
/// returns the exit code. A file that doesn't parse is an error.
pub(crate) fn print(format: Option<OutputFormat>) -> std::process::ExitCode {
    let profiles = match crate::saved_profiles() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("tablecli: saved connections unavailable: {e}");
            return std::process::ExitCode::FAILURE;
        }
    };
    let written = render(profiles.list(), format.unwrap_or(OutputFormat::Table))
        .and_then(|out| std::io::stdout().lock().write_all(&out));
    match written {
        Ok(()) => std::process::ExitCode::SUCCESS,
        // `tablecli --connections | head -1`
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("tablecli: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(name: &str, adapter: &str, env: Option<&str>) -> Profile {
        let mut options = tablecli_core::OptionValues::new();
        options.insert("host".into(), "db.example.invalid".into());
        if let Some(env) = env {
            options.insert(crate::protect::ENVIRONMENT_OPTION.into(), env.into());
        }
        Profile {
            id: name.into(),
            name: name.into(),
            adapter: adapter.into(),
            options,
            password_command: Some("echo hunter2".into()),
        }
    }

    fn text(profiles: &[Profile], format: OutputFormat) -> String {
        String::from_utf8(render(profiles, format).expect("renders")).expect("utf-8")
    }

    #[test]
    fn table_is_aligned_without_a_header() {
        let p = [
            profile("local pg", "postgres", Some("dev")),
            profile("a", "sqlite", Some("none")),
            profile("bad\x1b[31m", "mysql", Some("prod")),
        ];
        assert_eq!(
            text(&p, OutputFormat::Table),
            "local pg     postgres  dev\n\
             a            sqlite\n\
             bad\\x1b[31m  mysql     prod\n"
        );
        assert_eq!(text(&[], OutputFormat::Table), "");
    }

    #[test]
    fn nothing_but_the_three_fields() {
        let p = [profile("x", "postgres", Some("staging"))];
        for f in [
            OutputFormat::Table,
            OutputFormat::Csv,
            OutputFormat::Tsv,
            OutputFormat::Json,
            OutputFormat::Jsonl,
        ] {
            let out = text(&p, f);
            assert!(!out.contains("example"), "{out}");
            assert!(!out.contains("hunter2"), "{out}");
            assert!(out.contains("staging"), "{out}");
        }
    }
}
