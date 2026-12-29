//! What the grid offers instead of changing or deleting a row on a
//! database that changes rows only by mutation (ClickHouse, see
//! [`Dialect::changes_rows_by_mutation`]): a panel that says why, with the
//! `ALTER TABLE … UPDATE` (or `DELETE`) the user could run themselves,
//! written for the cell or rows they were on. The panel puts it in a new
//! tab's editor or on the clipboard; nothing is ever run from it.
//!
//! The `WHERE` names a row by the values of the table's sorting-key
//! columns when the result has them all, otherwise by every column shown.
//! Neither is known to be unique, so the panel always says the statement
//! may match more than the row. Values that can't be compared as a
//! literal (floats, arrays, maps, tuples, binary values) are left out of
//! it, and the panel says which.

use crossterm::event::{KeyCode, KeyEvent};
use tablecli_core::{Column, Dialect, Value, sql_literal, typed_literal};

use crate::app::{App, Outcome, Overlay};
use crate::ui::catalog::SessionId;

/// A single row's conditions stay on one line up to this many characters
/// (what fits the panel beside `DELETE WHERE `); longer, each gets a line.
const ONE_LINE_WHERE: usize = 52;

/// The panel's content (`Overlay::Mutation`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Mutation {
    pub(crate) session: SessionId,
    /// The database's name, for the title (`ClickHouse`).
    pub(crate) database: String,
    /// The column a cell edit was asked for; `None`: a delete.
    pub(crate) column: Option<String>,
    /// How many rows the statement is for.
    pub(crate) rows: usize,
    pub(crate) written: Written,
}

/// A statement written for rows (see [`write`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Written {
    /// In full, as it goes to the editor and the clipboard (without `;`).
    pub(crate) statement: String,
    /// As the panel shows it: long values cut, control characters escaped.
    pub(crate) shown: String,
    /// The sorting-key columns the `WHERE` names the row by; empty: by
    /// every column shown.
    pub(crate) by_key: Vec<String>,
    /// Columns left out of the `WHERE`, each with why.
    pub(crate) left_out: Vec<(String, &'static str)>,
    /// No column of a row could be named: the `WHERE` is `0`, to be
    /// written by the user.
    pub(crate) unnamed: bool,
    /// The column updated is one of the sorting key, which ClickHouse
    /// refuses to `UPDATE`.
    pub(crate) key_column: bool,
}

/// What the statement does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Change {
    /// `UPDATE` column `i` (of the result) to its current value, for the
    /// user to change.
    Update(usize),
    Delete,
}

/// Values past this many characters are cut in what the panel shows.
const SHOWN_CHARS: usize = 40;

/// The `ALTER TABLE … UPDATE` or `DELETE` for `rows` (whole result rows,
/// of `columns`) of `table` (quoted, qualified), naming each row by the
/// columns `shown` (indexes into `columns`) or, when the result has
/// them all and they can be written, by `sorting_key`'s.
pub(crate) fn write(
    dialect: Dialect,
    table: &str,
    columns: &[Column],
    shown: &[usize],
    rows: &[&[Value]],
    sorting_key: &[String],
    change: Change,
) -> Written {
    let value = |row: &[Value], i: usize| row.get(i).cloned().unwrap_or(Value::Null);
    // The sorting key's columns, if the result has each and every row's
    // values of them can be written.
    let by_key: Option<Vec<usize>> = (!sorting_key.is_empty())
        .then(|| {
            sorting_key
                .iter()
                .map(|name| shown.iter().copied().find(|&i| columns[i].name == *name))
                .collect::<Option<Vec<usize>>>()
        })
        .flatten()
        .filter(|key| {
            key.iter().all(|&i| {
                rows.iter()
                    .all(|row| condition(dialect, &columns[i], &value(row, i)).is_ok())
            })
        });
    let named: &[usize] = by_key.as_deref().unwrap_or(shown);
    let mut left_out: Vec<(String, &'static str)> = Vec::new();
    let mut unnamed = false;
    let mut full_rows = Vec::with_capacity(rows.len());
    let mut short_rows = Vec::with_capacity(rows.len());
    for row in rows {
        let mut full = Vec::new();
        let mut short = Vec::new();
        for &i in named {
            match condition(dialect, &columns[i], &value(row, i)) {
                Ok((ident, op, literal)) => {
                    full.push(format!("{ident}{op}{literal}"));
                    short.push(format!("{ident}{op}{}", shorten(&literal)));
                }
                Err(why) => {
                    if !left_out.iter().any(|(n, _)| *n == columns[i].name) {
                        left_out.push((columns[i].name.clone(), why));
                    }
                }
            }
        }
        if full.is_empty() {
            unnamed = true;
        }
        full_rows.push(full);
        short_rows.push(short);
    }
    let condition_of = |rows: &[Vec<String>]| -> String {
        if unnamed {
            // Matches nothing as it is: the user names the row.
            return "0".to_owned();
        }
        match rows {
            // One row: its conditions on one line when that line is short,
            // otherwise one per line, so none is broken in the middle of a
            // value where the panel wraps.
            [one] => {
                let line = one.join(" AND ");
                if line.chars().count() <= ONE_LINE_WHERE {
                    line
                } else {
                    one.join("\n  AND ")
                }
            }
            many => many
                .iter()
                .map(|p| format!("({})", p.join(" AND ")))
                .collect::<Vec<_>>()
                .join("\n   OR "),
        }
    };
    let (full_where, short_where) = (condition_of(&full_rows), condition_of(&short_rows));
    let (statement, shown_text, key_column) = match change {
        Change::Update(c) => {
            let column = &columns[c];
            let current = rows.first().map(|r| value(r, c)).unwrap_or(Value::Null);
            let literal = typed_literal(dialect, &column.type_name, &current)
                .or_else(|_| sql_literal(Dialect::Sqlite, &current))
                .unwrap_or_else(|_| "NULL".to_owned());
            let ident = dialect.quote_ident(&column.name);
            (
                format!("ALTER TABLE {table}\nUPDATE {ident} = {literal}\nWHERE {full_where}"),
                format!(
                    "ALTER TABLE {table}\nUPDATE {ident} = {}\nWHERE {short_where}",
                    shorten(&literal)
                ),
                sorting_key.contains(&column.name),
            )
        }
        Change::Delete => (
            format!("ALTER TABLE {table}\nDELETE WHERE {full_where}"),
            format!("ALTER TABLE {table}\nDELETE WHERE {short_where}"),
            false,
        ),
    };
    Written {
        statement,
        // Names may hold control characters too: only line breaks stay.
        shown: shown_text
            .chars()
            .map(|c| {
                if c.is_control() && c != '\n' {
                    '\u{fffd}'
                } else {
                    c
                }
            })
            .collect(),
        by_key: by_key
            .map(|k| k.iter().map(|&i| columns[i].name.clone()).collect())
            .unwrap_or_default(),
        left_out,
        unnamed,
        key_column,
    }
}

/// `column = literal` (as its three parts) for a value, `column IS NULL`
/// for NULL; or why the value isn't compared.
fn condition(
    dialect: Dialect,
    column: &Column,
    value: &Value,
) -> Result<(String, &'static str, String), &'static str> {
    let ident = dialect.quote_ident(&column.name);
    match value {
        Value::Null => Ok((ident, " IS NULL", String::new())),
        Value::Absent => Err("no value"),
        Value::Float(_) => Err("a float, not compared exactly"),
        Value::Json(_) | Value::List(_) => Err("an array, map or tuple"),
        Value::Bytes(_) => Err("binary"),
        Value::Exact(_) => Err("not written exactly as text"),
        v => sql_literal(dialect, v)
            .map(|l| (ident, " = ", l))
            .map_err(|_| "can't be written safely"),
    }
}

/// A literal as the panel shows it: cut past [`SHOWN_CHARS`] characters
/// (the closing quote kept), control characters escaped.
fn shorten(literal: &str) -> String {
    let count = literal.chars().count();
    let mut out = String::new();
    let push = |c: char, out: &mut String| match c {
        '\n' => out.push_str("\\n"),
        '\r' => out.push_str("\\r"),
        '\t' => out.push_str("\\t"),
        c if c.is_control() => out.push('\u{fffd}'),
        c => out.push(c),
    };
    if count <= SHOWN_CHARS + 8 {
        for c in literal.chars() {
            push(c, &mut out);
        }
        return out;
    }
    for c in literal.chars().take(SHOWN_CHARS) {
        push(c, &mut out);
    }
    out.push('…');
    if literal.ends_with('\'') {
        out.push('\'');
    }
    out
}

impl App {
    /// Opens the panel for a cell edit (`column` of the cursor's row) or a
    /// delete (the selected rows that are the table's, `raws`).
    pub(crate) fn show_mutation(
        &mut self,
        target: &crate::edit::Target,
        change: Change,
        raws: &[usize],
    ) {
        let Some(src) = self.result_source().cloned() else {
            return;
        };
        let sorting_key: Vec<String> = self
            .structure(src.session, &src.path)
            .map(|i| i.sorting_key.clone())
            .unwrap_or_default();
        let database = self
            .sessions
            .get(target.session)
            .map_or_else(String::new, |s| s.adapter.info().name.to_owned());
        let r = self.tabs[self.tab].results();
        let hidden = r.hidden_names();
        let columns = r.columns();
        let shown: Vec<usize> = (0..columns.len())
            .filter(|&i| !hidden.contains(&columns[i].name))
            .collect();
        let rows: Vec<&[Value]> = raws
            .iter()
            .filter_map(|&raw| r.original(raw).map(|row| &row[..]))
            .collect();
        if rows.is_empty() {
            return;
        }
        let column = match change {
            Change::Update(c) => columns.get(c).map(|c| c.name.clone()),
            Change::Delete => None,
        };
        let written = write(
            target.dialect,
            &target.table,
            columns,
            &shown,
            &rows,
            &sorting_key,
            change,
        );
        let rows = rows.len();
        self.push_overlay(Overlay::Mutation(Box::new(Mutation {
            session: target.session,
            database,
            column,
            rows,
            written,
        })));
    }

    pub(crate) fn on_mutation_key(&mut self, key: KeyEvent) {
        let Some(Overlay::Mutation(m)) = &self.overlay else {
            return;
        };
        let sql = format!("{};", m.written.statement);
        let session = m.session;
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => self.close_overlay(),
            // Into a new tab's editor, not run.
            KeyCode::Enter => {
                self.dismiss_overlays();
                if self.sessions.get(session).is_some() {
                    self.active = Some(session);
                }
                let i = self.new_tab(None);
                self.tabs[i].editor.set_text(&sql);
                self.tabs[i].editor.jump_to(0, 0);
                self.status = Some(Outcome::Info("Not run: check its WHERE first".into()));
            }
            KeyCode::Char('c') => {
                self.close_overlay();
                self.copy(&sql, "the statement");
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cols(spec: &[(&str, &str)]) -> Vec<Column> {
        spec.iter().map(|(n, t)| Column::new(*n, *t)).collect()
    }

    const T: &str = "`shop`.`events`";

    #[test]
    fn an_edit_names_the_row_by_its_sorting_key() {
        let c = cols(&[
            ("id", "UInt64"),
            ("ts", "DateTime64(3)"),
            ("name", "String"),
        ]);
        let row = [
            Value::Int(7),
            Value::Timestamp("2026-01-02 03:04:05.678".into()),
            Value::text("ada"),
        ];
        let w = write(
            Dialect::ClickHouse,
            T,
            &c,
            &[0, 1, 2],
            &[&row],
            &["id".into(), "ts".into()],
            Change::Update(2),
        );
        assert_eq!(
            w.statement,
            "ALTER TABLE `shop`.`events`\nUPDATE `name` = 'ada'\n\
             WHERE `id` = 7 AND `ts` = '2026-01-02 03:04:05.678'"
        );
        assert_eq!(w.shown, w.statement);
        assert_eq!(w.by_key, ["id", "ts"]);
        assert!(w.left_out.is_empty() && !w.unnamed && !w.key_column);
        // A column of the key: ClickHouse refuses to update it.
        let w = write(
            Dialect::ClickHouse,
            T,
            &c,
            &[0, 1, 2],
            &[&row],
            &["id".into()],
            Change::Update(0),
        );
        assert!(w.key_column);
        assert!(w.statement.contains("UPDATE `id` = 7\nWHERE `id` = 7"));
    }

    #[test]
    fn without_the_key_every_shown_column_names_the_row() {
        let c = cols(&[
            ("id", "UInt64"),
            ("f", "Float32"),
            ("arr", "Array(String)"),
            ("n", "Nullable(Int32)"),
            ("hidden", "String"),
            ("b", "Bool"),
        ]);
        let row = [
            Value::Int(1),
            Value::Float(1.1),
            Value::Json(r#"["a"]"#.into()),
            Value::Null,
            Value::text("x"),
            Value::Bool(true),
        ];
        // The key's column `ts` isn't in the result: every shown column.
        let w = write(
            Dialect::ClickHouse,
            T,
            &c,
            &[0, 1, 2, 3, 5],
            &[&row],
            &["ts".into()],
            Change::Delete,
        );
        assert_eq!(
            w.statement,
            "ALTER TABLE `shop`.`events`\nDELETE WHERE `id` = 1 AND `n` IS NULL AND `b` = TRUE"
        );
        assert!(w.by_key.is_empty());
        assert_eq!(
            w.left_out,
            [
                ("f".to_owned(), "a float, not compared exactly"),
                ("arr".to_owned(), "an array, map or tuple"),
            ]
        );
        // An array is written as a ClickHouse literal where it is the value set.
        let w = write(
            Dialect::ClickHouse,
            T,
            &c,
            &[0],
            &[&row],
            &[],
            Change::Update(2),
        );
        assert!(
            w.statement.contains("UPDATE `arr` = ['a']\n"),
            "{}",
            w.statement
        );
    }

    #[test]
    fn names_and_values_are_quoted() {
        let c = cols(&[("we`ird \\ name", "String"), ("s", "String")]);
        let row = [Value::text("it's \\ a\nline"), Value::text("x".repeat(500))];
        let w = write(
            Dialect::ClickHouse,
            T,
            &c,
            &[0, 1],
            &[&row],
            &[],
            Change::Delete,
        );
        assert!(
            w.statement.contains(r"`we\`ird \\ name` = 'it\'s \\ a"),
            "{}",
            w.statement
        );
        // The whole value goes to the editor; the panel shows it cut, its
        // line break escaped.
        assert!(w.statement.contains(&"x".repeat(500)));
        assert!(w.shown.contains(r"'it\'s \\ a\nline'"), "{}", w.shown);
        assert!(
            w.shown
                .contains(&format!("'{}…'", "x".repeat(SHOWN_CHARS - 1)))
        );
        assert!(!w.shown.contains(&"x".repeat(SHOWN_CHARS + 1)));
    }

    #[test]
    fn several_rows_and_a_row_that_cant_be_named() {
        let c = cols(&[("k", "UInt8"), ("v", "String")]);
        let (a, b) = (
            [Value::Int(1), Value::text("a")],
            [Value::Int(2), Value::text("b")],
        );
        let w = write(
            Dialect::ClickHouse,
            T,
            &c,
            &[0, 1],
            &[&a, &b],
            &["k".into()],
            Change::Delete,
        );
        assert_eq!(
            w.statement,
            "ALTER TABLE `shop`.`events`\nDELETE WHERE (`k` = 1)\n   OR (`k` = 2)"
        );
        // Only a float: nothing to name it by, and a WHERE that matches
        // nothing as it is.
        let c = cols(&[("f", "Float64")]);
        let row = [Value::Float(0.5)];
        let w = write(
            Dialect::ClickHouse,
            T,
            &c,
            &[0],
            &[&row],
            &[],
            Change::Delete,
        );
        assert!(w.unnamed);
        assert!(w.statement.ends_with("DELETE WHERE 0"), "{}", w.statement);
    }

    #[test]
    fn a_long_where_has_one_condition_per_line() {
        let short = ["`id` = 1".to_owned(), "`n` IS NULL".to_owned()];
        assert!(short.join(" AND ").chars().count() <= ONE_LINE_WHERE);
        // The rule itself is in `write`; here, that the bound is what the
        // panel's 78 columns leave beside `DELETE WHERE ` and its margins.
        assert!(ONE_LINE_WHERE + "  DELETE WHERE ".len() + 4 <= 78);
    }
}
