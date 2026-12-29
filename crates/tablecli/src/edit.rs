//! Editing rows in the grid: `e` changes a cell, `a` adds a row, `d` marks
//! rows for deletion, `u` undoes, `w` reviews the generated SQL and applies
//! it in one transaction. Nothing reaches the database before the review.
//!
//! Only rows that can be identified are editable: the results must be a
//! table's rows (see `structure.rs`) with its whole primary key among the
//! columns. Adding rows needs only a table: rows added here are the
//! grid's own until they are written, so they are edited (and dropped)
//! without a key. On a database whose rows change by mutation
//! (ClickHouse), `e` and `d` on the table's rows open a panel with the
//! statement to run instead (`mutation.rs`).

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use tablecli_core::{Dialect, Value, sql_literal, typed_literal};

use crate::app::{App, ConfirmAction, Outcome, Overlay};
use crate::ui::catalog::SessionId;
use crate::ui::results::Results;

/// What edits apply to.
pub(crate) struct Target {
    pub(crate) session: SessionId,
    pub(crate) dialect: Dialect,
    /// The table's quoted, qualified name.
    pub(crate) table: String,
    /// The row key's columns as (result column index, name), or why the
    /// table's rows can't be singled out by one.
    pub(crate) key: Result<Vec<(usize, String)>, String>,
    /// Columns the database computes and never takes a value for
    /// (ClickHouse's `MATERIALIZED` and `ALIAS`), with how it computes
    /// them: left out of an `INSERT`.
    pub(crate) computed: Vec<(String, String)>,
}

/// Most statements listed in the review; the rest are counted.
const REVIEW_LINES: usize = 12;

impl App {
    /// Whether the shown rows can be edited, and how.
    pub(crate) fn edit_target(&self) -> Result<Target, String> {
        let src = self.result_source().ok_or_else(|| {
            self.source_elsewhere()
                .unwrap_or_else(|| "Edit a table's rows: preview or open a table first".into())
        })?;
        let session = self.sessions.get(src.session).ok_or("Not connected")?;
        let dialect = session.adapter.info().dialect;
        if !dialect.browser().edits_rows() {
            return Err(format!(
                "This version of tablecli reads {} only: documents can't be edited, added or \
                 deleted here yet",
                session.adapter.info().name
            ));
        }
        if self.read_only || session.read_only_option() {
            return Err("Read-only connection: rows can't be edited".into());
        }
        if self.tabs[self.tab].running.is_some() {
            return Err("A query is running".into());
        }
        let info = self
            .structure(src.session, &src.path)
            .ok_or("Still loading the table's keys; try again")?;
        let table = dialect.qualified_name(&src.path).ok_or("Not a table")?;
        if src
            .path
            .relation()
            .is_some_and(|r| r.kind != tablecli_core::ObjectKind::Table)
        {
            return Err("Only tables can be edited, not views".into());
        }
        let key = row_key(info, self.tabs[self.tab].results().columns());
        let computed = info
            .columns
            .iter()
            .filter(|c| c.computed())
            .map(|c| (c.name.clone(), c.default_note().unwrap_or_default()))
            .collect();
        Ok(Target {
            session: src.session,
            dialect,
            table,
            key,
            computed,
        })
    }

    /// [`App::edit_target`], for adding rows (no key needed); else says
    /// why not.
    fn check_insertable(&mut self) -> bool {
        match self.edit_target() {
            Ok(_) => true,
            Err(e) => {
                self.status = Some(Outcome::Error(e));
                false
            }
        }
    }

    /// The edit target for changing or deleting rows the table has, with
    /// a row key; on a database whose rows change by mutation, the panel
    /// with the statement for `change` instead (`mutation.rs`). Else says
    /// why not.
    fn change_target(&mut self, change: crate::mutation::Change) -> Option<Target> {
        let target = match self.edit_target() {
            Ok(t) => t,
            Err(e) => {
                self.status = Some(Outcome::Error(e));
                return None;
            }
        };
        if target.dialect.changes_rows_by_mutation() {
            let r = self.tabs[self.tab].results();
            let raws: Vec<usize> = match change {
                crate::mutation::Change::Update(_) => r.cursor_raw().into_iter().collect(),
                crate::mutation::Change::Delete => r.selected_raws(),
            };
            // Rows added in the grid aren't the table's yet.
            let raws: Vec<usize> = raws
                .into_iter()
                .filter(|raw| !r.pending().inserted.contains(raw))
                .collect();
            self.show_mutation(&target, change, &raws);
            return None;
        }
        if let Err(e) = &target.key {
            self.status = Some(Outcome::Error(e.clone()));
            return None;
        }
        Some(target)
    }

    /// `e`: edit the cursor cell: of a row added here, wherever rows can
    /// be added; of the table's rows, where a key identifies them.
    pub(crate) fn edit_cell(&mut self) {
        let r = self.tabs[self.tab].results();
        let col = r.cursor_col();
        let added = r
            .cursor_raw()
            .is_some_and(|raw| r.pending().inserted.contains(&raw));
        let target = if added {
            match self.edit_target() {
                Ok(t) => t,
                Err(e) => {
                    self.status = Some(Outcome::Error(e));
                    return;
                }
            }
        } else {
            match self.change_target(crate::mutation::Change::Update(col)) {
                Some(t) => t,
                None => return,
            }
        };
        let name = self.tabs[self.tab]
            .results()
            .selected_column()
            .map(|c| c.name.clone())
            .unwrap_or_default();
        if let Some((_, how)) = target.computed.iter().find(|(c, _)| *c == name) {
            self.status = Some(Outcome::Error(format!(
                "{name} is computed by the database ({how}): it takes no value"
            )));
            return;
        }
        let Some(value) = self.tabs[self.tab].results().selected_value() else {
            return;
        };
        // Its text is a display, cut short past a few hundred bytes: given
        // back, it would replace the bytes with that text.
        if matches!(value, Value::Bytes(_)) {
            self.status = Some(Outcome::Error(
                "A binary value can't be edited as text: change it with an UPDATE in the editor"
                    .into(),
            ));
            return;
        }
        let text = if value.is_null() {
            String::new()
        } else {
            value.to_string()
        };
        let column = self.tabs[self.tab]
            .results()
            .selected_column()
            .map(|c| c.name.clone())
            .unwrap_or_default();
        self.push_overlay(Overlay::EditCell {
            column,
            null: value.is_null(),
            text,
        });
    }

    pub(crate) fn on_edit_cell_key(&mut self, key: KeyEvent) {
        let Some(Overlay::EditCell { text, null, .. }) = &mut self.overlay else {
            return;
        };
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc => self.close_overlay(),
            // Ctrl+N: NULL (Enter then saves it).
            KeyCode::Char('n') if ctrl => {
                text.clear();
                *null = true;
            }
            // Ctrl+E: edit a long value in $EDITOR.
            KeyCode::Char('e') if ctrl => self.request_external_edit(),
            KeyCode::Enter => {
                let value = entered(self.tabs[self.tab].results(), text, *null);
                self.close_overlay();
                if let Some(value) = value {
                    self.tabs[self.tab].results_mut().set_cell(value);
                }
            }
            _ => {
                if crate::keys::edit_line(text, &key) {
                    *null = false;
                }
            }
        }
    }

    /// `D`: a copy of the cursor's row as a new row (pending), without its
    /// primary key, so the database assigns one. A key that doesn't make
    /// rows unique (ClickHouse's) is copied with the rest.
    pub(crate) fn duplicate_row(&mut self) {
        if !self.check_insertable() {
            return;
        }
        let Some(src) = self.result_source().cloned() else {
            return;
        };
        let pk: Vec<String> = self
            .structure(src.session, &src.path)
            .map(|i| i.row_key().into_iter().map(str::to_owned).collect())
            .unwrap_or_default();
        let r = self.tabs[self.tab].results();
        let Some(row) = r.selected_rows().into_iter().next() else {
            return;
        };
        let values: Vec<Value> = r
            .columns()
            .iter()
            .zip(row.iter())
            .map(|(c, v)| {
                if pk.contains(&c.name) {
                    Value::Null
                } else {
                    v.clone()
                }
            })
            .collect();
        self.tabs[self.tab].results_mut().add_row_with(values);
        self.status = Some(Outcome::Info(if pk.is_empty() {
            "Duplicated: w reviews and applies".into()
        } else {
            "Duplicated (without the primary key): w reviews and applies".into()
        }));
    }

    /// The selected rows (or the cursor's) as `INSERT` statements, copied:
    /// into the table they come from, else a `table_name` placeholder.
    pub(crate) fn copy_inserts(&mut self) {
        if let Some((text, n)) = self.inserts_text() {
            self.copy(
                &text,
                &format!("{n} INSERT statement{}", if n == 1 { "" } else { "s" }),
            );
        }
    }

    /// The text of [`App::copy_inserts`] and its statement count.
    pub(crate) fn inserts_text(&self) -> Option<(String, usize)> {
        let dialect = self.tabs[self.tab]
            .session
            .or(self.active)
            .and_then(|s| self.sessions.get(s))
            .map_or(tablecli_core::Dialect::Ansi, |s| s.adapter.info().dialect);
        let table = self
            .result_source()
            .and_then(|s| dialect.qualified_name(&s.path))
            .unwrap_or_else(|| "table_name".to_owned());
        let r = self.tabs[self.tab].results();
        let rows = r.selected_rows();
        if rows.is_empty() {
            return None;
        }
        let hidden = r.hidden_names();
        let keep: Vec<usize> = r
            .columns()
            .iter()
            .enumerate()
            .filter(|(_, c)| !hidden.contains(&c.name))
            .map(|(i, _)| i)
            .collect();
        let names = keep
            .iter()
            .map(|&i| dialect.quote_ident(&r.columns()[i].name))
            .collect::<Vec<_>>()
            .join(", ");
        let text = rows
            .iter()
            .map(|row| {
                let values = keep
                    .iter()
                    .map(|&i| copied_literal(dialect, row.get(i).unwrap_or(&Value::Null)))
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("INSERT INTO {table} ({names}) VALUES ({values});")
            })
            .collect::<Vec<_>>()
            .join("\n");
        Some((text, rows.len()))
    }

    /// `a`: add a row.
    pub(crate) fn add_row(&mut self) {
        if self.check_insertable() {
            self.tabs[self.tab].results_mut().add_row();
            self.status = Some(Outcome::Info(
                "New row: e edits its cells; empty cells get the column's default".into(),
            ));
        }
    }

    /// `d`: mark (or unmark) rows for deletion. Rows added here only
    /// (then they aren't inserted) need no key.
    pub(crate) fn delete_rows(&mut self) {
        let r = self.tabs[self.tab].results();
        let raws = r.selected_raws();
        let added = !raws.is_empty() && raws.iter().all(|raw| r.pending().inserted.contains(raw));
        if added
            || self
                .change_target(crate::mutation::Change::Delete)
                .is_some()
        {
            self.tabs[self.tab].results_mut().toggle_delete();
        }
    }

    /// `u`: undo the last pending change.
    pub(crate) fn undo_edit(&mut self) {
        if !self.tabs[self.tab].results_mut().undo_edit() {
            self.status = Some(Outcome::Info("No change to undo".into()));
        }
    }

    /// `w`: review the generated statements, then apply them.
    pub(crate) fn review_edits(&mut self) {
        // Changes of the table's rows need its key (`edit_statements`
        // says so); added rows don't.
        let target = match self.edit_target() {
            Ok(t) => t,
            Err(e) => {
                self.status = Some(Outcome::Error(e));
                return;
            }
        };
        let statements = match edit_statements(self.tabs[self.tab].results(), &target) {
            Ok(s) => s,
            Err(e) => {
                self.status = Some(Outcome::Error(e));
                return;
            }
        };
        if statements.is_empty() {
            self.status = Some(Outcome::Info("No changes to apply".into()));
            return;
        }
        let mut message = format!(
            "Apply {} change{} to {} on {}?\n\n",
            statements.len(),
            if statements.len() == 1 { "" } else { "s" },
            target.table,
            self.connection_name(target.session)
        );
        for s in statements.iter().take(REVIEW_LINES) {
            message.push_str(s);
            message.push_str(";\n");
        }
        if statements.len() > REVIEW_LINES {
            message.push_str(&format!("… and {} more\n", statements.len() - REVIEW_LINES));
        }
        let inserts = statements.iter().all(|s| s.starts_with("INSERT "));
        message.push_str(if self.supports_transactions(target.session) {
            "\nThey run in one transaction; the rows are read again after."
        } else if inserts {
            // Lines short enough for 80 columns: the review doesn't wrap.
            "\nThis connection has no transactions: each row is inserted\n\
             at once, as its statement runs, and can't be rolled back;\n\
             if one fails, those before it stay. The rows are read again after."
        } else {
            "\nThis connection has no transactions: they run one by one, and if one fails, \
             those before it stay. The rows are read again after."
        });
        self.push_overlay(Overlay::Confirm {
            message,
            action: ConfirmAction::ApplyEdits {
                tab: self.tabs[self.tab].id,
                session: target.session,
                statements,
                write_confirmed: false,
            },
        });
    }

    /// A connection as the review and the write prompt name it: its
    /// environment badge (`PROD`), if any, and its name.
    pub(crate) fn connection_name(&self, session: SessionId) -> String {
        let Some(s) = self.sessions.get(session) else {
            return String::new();
        };
        let env = crate::protect::Env::of(&s.values)
            .map_or_else(String::new, |e| format!("{} ", e.badge().trim()));
        format!("{env}{}", s.label)
    }

    /// Runs reviewed statements: in a transaction of their own unless one is
    /// open (or manual commit opens one), then reads the rows again. The
    /// grid and its pending edits stay until the re-read starts; if a
    /// statement fails in the transaction opened here, it is rolled back at
    /// once and the edits stay to be corrected. A transaction the user
    /// opened is left to them.
    ///
    /// First, unless `write_confirmed`, asks what running the statements
    /// by hand would ask on that connection (`protect.rs`: production).
    pub(crate) fn apply_edits(
        &mut self,
        session: SessionId,
        statements: Vec<String>,
        write_confirmed: bool,
    ) {
        // The rows reviewed are still the table's rows on `session`.
        let Some(source) = self
            .result_source()
            .filter(|s| s.session == session)
            .cloned()
        else {
            self.status = Some(Outcome::Error(
                "Not applied: the rows changed since the review".into(),
            ));
            return;
        };
        let Some(s) = self.sessions.get(session) else {
            return;
        };
        if !write_confirmed
            && let Some(why) =
                crate::protect::needs_confirmation(&s.values, s.adapter.info().dialect, &statements)
        {
            self.push_overlay(Overlay::Confirm {
                message: format!("Run on {}?\n\n{why}", self.connection_name(session)),
                action: ConfirmAction::ApplyEdits {
                    tab: self.tabs[self.tab].id,
                    session,
                    statements,
                    write_confirmed: true,
                },
            });
            return;
        }
        self.active = Some(session);
        // Reading the rows again refreshes the grid (and drops the edits).
        self.run_work(crate::app::Work::Apply {
            edits: statements,
            reread: source.sql.clone(),
        });
    }

    /// The statements of an apply of `edits` on `session`, as its run
    /// starts (it may have waited for its turn, and a transaction opened
    /// meanwhile): `BEGIN`, the edits, `COMMIT` unless a transaction is
    /// open (or manual commit opens one), then `reread`. Also where the
    /// results stay until, whether a failure rolls back, and which
    /// statements must each change one row.
    ///
    /// Without transactions the edits run one by one: after a failure the
    /// ones before it stay, so the rows are read again (unless nothing was
    /// made, when the edits are kept to be corrected).
    pub(crate) fn apply_run(
        &self,
        session: SessionId,
        edits: Vec<String>,
        reread: String,
    ) -> crate::app::ApplyRun {
        let tx = self.tx_state(session);
        let transactions = self.supports_transactions(session);
        let wrap = !tx.open && !tx.manual && transactions;
        let mut run = Vec::with_capacity(edits.len() + 3);
        if wrap {
            run.push("BEGIN".to_owned());
        }
        let first = run.len();
        let one_row_each = crate::app::OneRowEach {
            statements: first..first + edits.len(),
            missing_count_is_zero: self.supports_transactions(session),
        };
        run.extend(edits);
        if wrap {
            run.push("COMMIT".to_owned());
        }
        let reread_at = run.len();
        run.push(reread);
        crate::app::ApplyRun {
            statements: run,
            reread_at,
            rollback_on_error: wrap,
            one_row_each,
            without_transaction: !transactions,
        }
    }
}

/// The columns that single out a row of the table `info` describes, as
/// (index in `columns`, name), or why there are none.
fn row_key(
    info: &tablecli_core::TableInfo,
    columns: &[tablecli_core::Column],
) -> Result<Vec<(usize, String)>, String> {
    if info.primary_key_not_unique() {
        return Err(
            "This table's primary key doesn't make its rows unique (many rows can share \
             a key), so a row can't be identified to edit it"
                .into(),
        );
    }
    let pk = info.row_key();
    if pk.is_empty() {
        return Err("This table has no primary key, so rows can't be identified".into());
    }
    pk.into_iter()
        .map(|name| {
            columns
                .iter()
                .position(|c| c.name == name)
                .map(|i| (i, name.to_owned()))
                .ok_or_else(|| format!("The key column {name} isn't in the result"))
        })
        .collect()
}

/// What Enter in the cell editor puts in the selected cell: `None` when
/// nothing changed (NULL left NULL, or the text is the value's own display,
/// which for a decimal or a float isn't always the value typed back).
pub(crate) fn entered(r: &Results, text: &str, null: bool) -> Option<Value> {
    let current = r.selected_value()?;
    if null && text.is_empty() {
        return (!current.is_null()).then_some(Value::Null);
    }
    if !current.is_null() && text == current.to_string() {
        return None;
    }
    Some(typed(r, text))
}

/// Text typed into a cell, as a value: numbers stay numbers when the
/// column holds numbers, written as typed (a decimal never goes through a
/// float); anything else is text, quoted when written.
fn typed(r: &Results, text: &str) -> Value {
    let numeric = r.selected_value().is_some_and(Value::is_numeric)
        || r.selected_column()
            .is_some_and(|c| crate::ui::results::is_numeric_type(&c.type_name));
    if numeric {
        let t = text.trim();
        if let Ok(i) = t.parse::<i64>() {
            return Value::Int(i);
        }
        if let Some(n) = number_literal(t) {
            return Value::Decimal(n.into());
        }
    }
    Value::text(text)
}

/// `t` when it is a plain decimal number, which SQL takes unquoted in
/// every dialect: an optional `-` (a `+` is dropped), digits with at most
/// one `.` (at least one digit), an optional exponent (`e`, an optional
/// sign, digits). Nothing else, so nothing else is written unquoted.
fn number_literal(t: &str) -> Option<&str> {
    let t = t.strip_prefix('+').unwrap_or(t);
    let unsigned = t.strip_prefix('-').unwrap_or(t);
    let (mantissa, exponent) = match unsigned.find(['e', 'E']) {
        Some(i) => (&unsigned[..i], Some(&unsigned[i + 1..])),
        None => (unsigned, None),
    };
    let (int, frac) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    let mantissa_ok = digits(int) && digits(frac) && !(int.is_empty() && frac.is_empty());
    let exponent_ok = exponent.is_none_or(|e| {
        let e = e.strip_prefix(['+', '-']).unwrap_or(e);
        !e.is_empty() && digits(e)
    });
    (mantissa_ok && exponent_ok).then_some(t)
}

/// A value in text that is copied, not run (rows as `INSERT`s): where the
/// dialect can't write it (see [`tablecli_core::UnsafeLiteral`]), in
/// standard SQL quoting, for the reader to adapt.
fn copied_literal(dialect: Dialect, value: &Value) -> String {
    sql_literal(dialect, value)
        .or_else(|_| sql_literal(Dialect::Sqlite, value))
        .unwrap_or_default()
}

/// The `INSERT`, `UPDATE` and `DELETE` statements for the pending edits.
/// Fails when a value can't be written as a literal for the connection.
pub(crate) fn edit_statements(r: &Results, t: &Target) -> Result<Vec<String>, String> {
    let p = r.pending();
    let columns = r.columns();
    let ident = |i: usize| t.dialect.quote_ident(&columns[i].name);
    let lit = |v: &Value| sql_literal(t.dialect, v).map_err(|e| e.to_string());
    // A value of a column, by its type (a ClickHouse array as one).
    let typed = |c: usize, v: &Value| {
        typed_literal(t.dialect, &columns[c].type_name, v).map_err(|e| e.to_string())
    };
    let computed = |c: usize| t.computed.iter().any(|(n, _)| *n == columns[c].name);
    let key_of = |raw: usize| -> Result<String, String> {
        let row = r.original(raw).ok_or("row not found")?;
        t.key
            .as_ref()
            .map_err(Clone::clone)?
            .iter()
            .map(|(i, name)| {
                let v = row.get(*i).unwrap_or(&Value::Null);
                if v.is_null() {
                    return Err(format!("A row has no value for its key {name}"));
                }
                Ok(format!("{} = {}", t.dialect.quote_ident(name), lit(v)?))
            })
            .collect::<Result<Vec<_>, _>>()
            .map(|parts| parts.join(" AND "))
    };
    let mut out = Vec::new();
    // Deletions first, so a re-added key doesn't collide.
    for &raw in p.deleted.difference(&p.inserted) {
        out.push(format!("DELETE FROM {} WHERE {}", t.table, key_of(raw)?));
    }
    let mut updated: Vec<usize> = p
        .changed
        .keys()
        .map(|(row, _)| *row)
        .filter(|row| !p.inserted.contains(row) && !p.deleted.contains(row))
        .collect();
    updated.sort_unstable();
    updated.dedup();
    for raw in updated {
        let mut cols: Vec<usize> = p
            .changed
            .keys()
            .filter(|(row, _)| *row == raw)
            .map(|(_, c)| *c)
            .collect();
        cols.sort_unstable();
        let set = cols
            .iter()
            .map(|&c| Ok(format!("{} = {}", ident(c), typed(c, r.cell(raw, c))?)))
            .collect::<Result<Vec<_>, String>>()?
            .join(", ");
        out.push(format!(
            "UPDATE {} SET {set} WHERE {}",
            t.table,
            key_of(raw)?
        ));
    }
    for &raw in p.inserted.difference(&p.deleted) {
        // Cells left empty are left out, so the table's defaults apply.
        let mut cols: Vec<usize> = p
            .changed
            .keys()
            .filter(|(row, c)| *row == raw && !computed(*c))
            .map(|(_, c)| *c)
            .collect();
        cols.sort_unstable();
        if cols.is_empty() {
            out.push(match t.dialect {
                Dialect::MySql => format!("INSERT INTO {} () VALUES ()", t.table),
                // No `DEFAULT VALUES` nor `() VALUES ()`: one column's
                // `DEFAULT` gives every column its default.
                Dialect::ClickHouse => {
                    let first = (0..columns.len())
                        .find(|&c| !computed(c))
                        .ok_or("No column of the table takes a value")?;
                    format!(
                        "INSERT INTO {} ({}) VALUES (DEFAULT)",
                        t.table,
                        ident(first)
                    )
                }
                _ => format!("INSERT INTO {} DEFAULT VALUES", t.table),
            });
            continue;
        }
        let names = cols
            .iter()
            .map(|&c| ident(c))
            .collect::<Vec<_>>()
            .join(", ");
        let values = cols
            .iter()
            .map(|&c| typed(c, r.cell(raw, c)))
            .collect::<Result<Vec<_>, String>>()?
            .join(", ");
        out.push(format!(
            "INSERT INTO {} ({names}) VALUES ({values})",
            t.table
        ));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
    use tablecli_core::{
        Adapter, ConnectConfig, Connection, ObjectKind, ObjectPath, ParsedTarget, ResultEvent,
        RowSink,
    };

    use crate::app::{App, Overlay};
    use crate::test_support::settle;

    #[test]
    fn only_plain_numbers_are_written_unquoted() {
        use super::number_literal;
        for (typed, written) in [
            ("123456789.123456789", "123456789.123456789"),
            ("12345678901234567890", "12345678901234567890"),
            ("-0.5", "-0.5"),
            ("+7", "7"),
            (".5", ".5"),
            ("5.", "5."),
            ("1e-7", "1e-7"),
            ("2E+10", "2E+10"),
        ] {
            assert_eq!(number_literal(typed), Some(written), "{typed}");
        }
        for text in [
            "", "-", ".", "+", "1e", "e5", "1.2.3", "--1", "1 or 1=1", "1;", "0x1f", "NaN", "inf",
            "1_000", "１", "1e5x", "- 1",
        ] {
            assert_eq!(number_literal(text), None, "{text}");
        }
    }

    /// A number typed into a cell of an interval, a range, a point or an
    /// array is text (written quoted, for the database to read), not a
    /// number written bare: `SET d = 5` on a Postgres interval fails
    /// ("column is of type interval but expression is of type integer"),
    /// `SET d = '5'` is 5 seconds. Numbers stay numbers in number columns.
    #[test]
    fn a_number_typed_into_an_interval_is_quoted() {
        use tablecli_core::{Column, Value};
        let cell = |type_name: &str, current: Value| {
            let mut r = crate::ui::results::Results::default();
            r.set_columns(vec![Column::new("d", type_name)]);
            r.append(vec![vec![current].into_boxed_slice()]);
            super::entered(&r, "5", false)
        };
        for (ty, current) in [
            ("interval", Value::Interval("1 day".into())),
            ("int4range", Value::Other("[1,3)".into())),
            ("point", Value::Other("(1,2)".into())),
            (
                "int4[]",
                Value::List(vec![Value::Int(1)].into_boxed_slice()),
            ),
            ("interval", Value::Null),
        ] {
            assert_eq!(cell(ty, current), Some(Value::text("5")), "{ty}");
        }
        assert_eq!(cell("bigint unsigned", Value::Null), Some(Value::Int(5)));
        assert_eq!(cell("year", Value::Null), Some(Value::Int(5)));
        assert_eq!(cell("Nullable(Int64)", Value::Null), Some(Value::Int(5)));
    }

    async fn exec(conn: &dyn Connection, sql: &str) {
        let (sink, _rx) = RowSink::channel(None);
        conn.execute(sql, sink).await.expect(sql);
    }

    async fn dump(conn: &dyn Connection, table: &str) -> Vec<String> {
        let (sink, mut rx) = RowSink::channel(None);
        conn.execute(
            &format!("select id, name, n from {table} order by id"),
            sink,
        )
        .await
        .expect("select");
        let mut out = Vec::new();
        while let Some(ev) = rx.recv().await {
            if let ResultEvent::Rows(rows) = ev {
                for r in rows {
                    let cells: Vec<_> = r.iter().map(ToString::to_string).collect();
                    out.push(cells.join("|"));
                }
            }
        }
        out
    }

    /// Table `t(id auto primary key, name text, n int default 7)` holding
    /// (1, 'ada', 1), (2, 'bob', 2), (3, 'it''s', 3), reached at `path`:
    /// edit a cell, add a row, delete one, review, apply. `other` is a second
    /// connection that checks the database; `table` is `t` qualified and
    /// quoted as the review shows it, `q` quotes a column name.
    async fn edit_round_trip(
        adapter: &'static dyn Adapter,
        target: ParsedTarget,
        other: Arc<dyn Connection>,
        path: ObjectPath,
        table: &str,
        q: fn(&str) -> String,
    ) {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            tx,
            None,
            None,
            std::sync::Arc::new(tablecli_store::MemoryStore::default()),
        );
        let key = |app: &mut App, code: KeyCode| {
            app.on_event(Event::Key(KeyEvent::new(code, KeyModifiers::NONE)));
        };
        let typing = |app: &mut App, text: &str| {
            for c in text.chars() {
                app.on_event(Event::Key(KeyEvent::new(
                    KeyCode::Char(c),
                    KeyModifiers::NONE,
                )));
            }
        };
        app.init_connections(Some(crate::connections::StartTarget::Adhoc(
            adapter, target,
        )));
        settle(&mut app, &mut rx).await;
        app.dismiss_overlays();
        let session = app.active.expect("connected");
        app.open_path_in_tab(session, path, "t".into());
        settle(&mut app, &mut rx).await;
        assert_eq!(
            app.tabs[app.tab].results().row_count(),
            3,
            "{:?}",
            app.status
        );

        // Row 1: name → "o'neil" (quotes), n → NULL.
        typing(&mut app, "le");
        assert!(
            matches!(app.overlay, Some(Overlay::EditCell { .. })),
            "{:?}",
            app.status
        );
        for _ in 0..3 {
            key(&mut app, KeyCode::Backspace);
        }
        typing(&mut app, "o'neil");
        key(&mut app, KeyCode::Enter);
        typing(&mut app, "le");
        app.on_event(Event::Key(KeyEvent::new(
            KeyCode::Char('n'),
            KeyModifiers::CONTROL,
        )));
        key(&mut app, KeyCode::Enter);
        // Row 2: deleted. Then a new row with only a name (n gets its default).
        typing(&mut app, "jd");
        typing(&mut app, "a");
        typing(&mut app, "he");
        typing(&mut app, "new");
        key(&mut app, KeyCode::Enter);
        assert_eq!(app.tabs[app.tab].results().pending().count(), 3);
        assert_eq!(
            dump(other.as_ref(), table).await.len(),
            3,
            "nothing written before the review"
        );
        // Running something else, closing the tab or quitting asks first;
        // Esc keeps the edits.
        app.run(vec!["select 1".into()]);
        let Some(Overlay::Confirm { message, .. }) = &app.overlay else {
            panic!("asks before dropping edits: {:?}", app.overlay);
        };
        assert!(message.contains("3 changes"), "{message}");
        key(&mut app, KeyCode::Esc);
        assert_eq!(app.tabs[app.tab].results().pending().count(), 3);
        app.request_close_tab(app.tab);
        let Some(Overlay::Confirm { message, .. }) = &app.overlay else {
            panic!("asks before closing: {:?}", app.overlay);
        };
        assert!(message.contains("3 changes"), "{message}");
        key(&mut app, KeyCode::Esc);
        assert!(app.quit_message().contains("3 changes"));

        typing(&mut app, "w");
        let Some(Overlay::Confirm { message, .. }) = &app.overlay else {
            panic!("review expected: {:?}", app.status);
        };
        let (id, name, n) = (q("id"), q("name"), q("n"));
        for expected in [
            format!("DELETE FROM {table} WHERE {id} = 2"),
            format!("SET {name} = 'o''neil', {n} = NULL WHERE {id} = 1"),
            format!("INSERT INTO {table} ({name}) VALUES ('new')"),
        ] {
            assert!(message.contains(&expected), "{expected} in {message}");
        }
        typing(&mut app, "y");
        settle(&mut app, &mut rx).await;
        assert_eq!(
            dump(other.as_ref(), table).await,
            ["1|o'neil|NULL", "3|it's|3", "4|new|7"],
            "{:?}",
            app.status
        );
        // The grid shows the table again, with no pending changes.
        assert_eq!(app.tabs[app.tab].results().row_count(), 3);
        assert_eq!(app.tabs[app.tab].results().pending().count(), 0);
        assert!(!app.tx_state(session).open);

        // Copy as INSERT: the cursor's row into the same table.
        app.tabs[app.tab].results_mut().first_row();
        let (text, n) = app.inserts_text().expect("text");
        assert_eq!(n, 1);
        assert!(
            text.starts_with(&format!(
                "INSERT INTO {table} ({id}, {name}, {n_col}) VALUES (1, 'o''neil', NULL);",
                n_col = q("n")
            )),
            "{text}"
        );
        // Duplicate: a new row with everything but the key.
        app.tabs[app.tab].results_mut().jump_to(1, 0);
        typing(&mut app, "D");
        typing(&mut app, "w");
        let Some(Overlay::Confirm { message, .. }) = &app.overlay else {
            panic!("review expected: {:?}", app.status);
        };
        assert!(
            message.contains(&format!(
                "INSERT INTO {table} ({name}, {n_col}) VALUES ('it''s', 3)",
                n_col = q("n")
            )),
            "{message}"
        );
        key(&mut app, KeyCode::Esc);
    }

    /// Real SQLite file.
    #[cfg(feature = "sqlite")]
    #[tokio::test]
    async fn edits_reach_sqlite_after_review() {
        let dir = std::env::temp_dir().join(format!(
            "tablecli-edit-{}-{}",
            std::process::id(),
            tablecli_store::new_profile_id()
        ));
        std::fs::create_dir_all(&dir).expect("dir");
        let path = dir.join("e.db");
        let adapter = crate::registry::by_id("sqlite").expect("sqlite");
        let parsed = adapter
            .parse_target(&path.display().to_string())
            .expect("target");
        let mut values = parsed.values.clone();
        values.insert("create".into(), "true".into());
        let config =
            ConnectConfig::new(adapter.options(), values, Default::default()).expect("config");
        let other = adapter.connect(config).await.expect("connect");
        exec(
            other.as_ref(),
            "create table t(id integer primary key, name text, n integer default 7)",
        )
        .await;
        exec(
            other.as_ref(),
            "insert into t values (1, 'ada', 1), (2, 'bob', 2), (3, 'it''s', 3)",
        )
        .await;
        let t = ObjectPath::root()
            .child(ObjectKind::Database, "main")
            .child(ObjectKind::Table, "t");
        edit_round_trip(adapter, parsed, other, t, "\"main\".\"t\"", |c| {
            format!("\"{c}\"")
        })
        .await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An apply whose second edit breaks a constraint: rolled back at once,
    /// nothing changed, no transaction left open, the edits still pending;
    /// corrected, it applies.
    #[cfg(feature = "sqlite")]
    #[tokio::test]
    async fn a_failed_apply_rolls_back_and_keeps_the_edits() {
        let dir = std::env::temp_dir().join(format!(
            "tablecli-edit-fail-{}-{}",
            std::process::id(),
            tablecli_store::new_profile_id()
        ));
        std::fs::create_dir_all(&dir).expect("dir");
        let path = dir.join("e.db");
        let adapter = crate::registry::by_id("sqlite").expect("sqlite");
        let parsed = adapter
            .parse_target(&path.display().to_string())
            .expect("target");
        let mut values = parsed.values.clone();
        values.insert("create".into(), "true".into());
        let config =
            ConnectConfig::new(adapter.options(), values, Default::default()).expect("config");
        let other = adapter.connect(config).await.expect("connect");
        exec(
            other.as_ref(),
            "create table t(id integer primary key, name text, n integer check (n < 10))",
        )
        .await;
        exec(
            other.as_ref(),
            "insert into t values (1, 'a', 1), (2, 'b', 2)",
        )
        .await;

        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            tx,
            None,
            None,
            std::sync::Arc::new(tablecli_store::MemoryStore::default()),
        );
        let typing = |app: &mut App, text: &str| {
            for c in text.chars() {
                let code = match c {
                    '\n' => KeyCode::Enter,
                    '\x08' => KeyCode::Backspace,
                    c => KeyCode::Char(c),
                };
                app.on_event(Event::Key(KeyEvent::new(code, KeyModifiers::NONE)));
            }
        };
        app.init_connections(Some(crate::connections::StartTarget::Adhoc(
            adapter, parsed,
        )));
        settle(&mut app, &mut rx).await;
        app.dismiss_overlays();
        let session = app.active.expect("connected");
        let t = ObjectPath::root()
            .child(ObjectKind::Database, "main")
            .child(ObjectKind::Table, "t");
        app.open_path_in_tab(session, t, "t".into());
        settle(&mut app, &mut rx).await;
        assert_eq!(app.tabs[app.tab].results().row_count(), 2);

        // Row 1: n → 5 (fine); row 2: n → 50 (breaks the check).
        typing(&mut app, "lle\x08\x08\x085\n");
        typing(&mut app, "je\x08\x08\x0850\n");
        assert_eq!(app.tabs[app.tab].results().pending().count(), 2);
        typing(&mut app, "w");
        assert!(matches!(app.overlay, Some(Overlay::Confirm { .. })));
        typing(&mut app, "y");
        settle(&mut app, &mut rx).await;

        let status = format!("{:?}", app.status);
        assert!(
            status.contains("Not applied, nothing was changed") && status.contains("CHECK"),
            "{status}"
        );
        assert!(!app.tx_state(session).open, "no transaction open");
        assert_eq!(
            dump(other.as_ref(), "t").await,
            ["1|a|1", "2|b|2"],
            "no row changed"
        );
        // Another connection can write: no lock is left behind.
        exec(other.as_ref(), "update t set name = 'b' where id = 2").await;
        assert_eq!(app.tabs[app.tab].results().row_count(), 2);
        assert_eq!(
            app.tabs[app.tab].results().pending().count(),
            2,
            "the edits are kept"
        );

        // Corrected, the same edits apply.
        typing(&mut app, "e\x08\x08\x08\x086\n");
        typing(&mut app, "w");
        typing(&mut app, "y");
        settle(&mut app, &mut rx).await;
        assert_eq!(dump(other.as_ref(), "t").await, ["1|a|5", "2|b|6"]);
        assert_eq!(app.tabs[app.tab].results().pending().count(), 0);
        assert!(!app.tx_state(session).open);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A test MySQL (`crate::testdb`).
    #[cfg(feature = "mysql")]
    #[tokio::test]
    async fn edits_reach_mysql_after_review() {
        let Some((db, other)) = crate::testdb::mysql().await else {
            return;
        };
        let name = format!("tablecli_edit_{}", std::process::id());
        exec(other.as_ref(), &format!("drop database if exists {name}")).await;
        exec(other.as_ref(), &format!("create database {name}")).await;
        exec(
            other.as_ref(),
            &format!(
                "create table {name}.t(id int auto_increment primary key, name text, n int default 7)"
            ),
        )
        .await;
        exec(
            other.as_ref(),
            &format!("insert into {name}.t values (1, 'ada', 1), (2, 'bob', 2), (3, 'it''s', 3)"),
        )
        .await;
        let adapter = crate::registry::by_id("mysql").expect("mysql");
        let parsed = adapter.parse_target(&db.url).expect("url");
        let t = ObjectPath::root()
            .child(ObjectKind::Database, &name)
            .child(ObjectKind::Table, "t");
        let table = format!("`{name}`.`t`");
        edit_round_trip(adapter, parsed, other.clone(), t, &table, |c| {
            format!("`{c}`")
        })
        .await;
        exec(other.as_ref(), &format!("drop database {name}")).await;
    }
}
