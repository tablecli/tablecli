//! Browsing a table on the server. A tab opened on a table (from the
//! catalog) keeps what it shows as a [`Browse`]: `/` becomes a filter
//! (`WHERE`), `s` a sort (`ORDER BY`), and moving past the last loaded
//! row runs the query again with twice the limit (the cursor stays put).
//! The row count says when it is only a lower bound; `#` counts exactly,
//! and Postgres, MySQL, SQL Server and MongoDB show an estimate at once.
//!
//! The statements are the connection's dialect's
//! ([`tablecli_core::Browser`], ADR 0025): a plain `SELECT … WHERE … ORDER
//! BY … LIMIT n` for SQL, `db.orders.find({…}).sort({…}).limit(n)` for
//! MongoDB. This module reads the filter typed into a
//! [`tablecli_core::Condition`], with the type each field's values have in
//! the rows shown, and asks the dialect for the statement; each one is
//! written to the editor so it is visible and editable. Results of
//! hand-written queries keep the in-memory sort and filter.

use tablecli_core::{
    Browser, Column, Condition, Dialect, Field, Kind, ObjectPath, UnsafeLiteral, View,
};

#[cfg(test)]
use tablecli_core::ObjectKind;

use crate::app::{App, Msg, Outcome};
use crate::ui::catalog::SessionId;
use crate::ui::results::Results;
use crate::ui::rowview::{Comparison, Filter};

/// Rows of the first page.
pub(crate) const PAGE: u64 = 1000;

/// What a browsed table shows.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Browse {
    /// The filter as typed (`/`), empty for none.
    pub(crate) filter: String,
    /// Column name and descending.
    pub(crate) sort: Option<(String, bool)>,
    pub(crate) limit: u64,
    /// A row count and the filter it was taken with.
    pub(crate) count: Option<(String, Count)>,
    /// The columns shown when it last ran: a filter typed after a run
    /// that failed (no columns shown) is read against them.
    pub(crate) columns: Vec<Column>,
}

impl Browse {
    /// Whether the loaded rows stop short of the table (or filter).
    pub(crate) fn has_more(&self, loaded: usize) -> bool {
        loaded as u64 > self.limit
    }

    pub(crate) fn new(limit: u64) -> Self {
        Self {
            filter: String::new(),
            sort: None,
            limit,
            count: None,
            columns: Vec::new(),
        }
    }

    /// The count for the current filter, if known.
    pub(crate) fn current_count(&self) -> Option<Count> {
        self.count
            .as_ref()
            .filter(|(f, _)| *f == self.filter)
            .map(|(_, c)| *c)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Count {
    Estimate(u64),
    Exact(u64),
    Counting,
}

/// `4.3M`, `12k`, `950`.
pub(crate) fn short(n: u64) -> String {
    match n {
        0..1_000 => n.to_string(),
        1_000..1_000_000 => format!("{:.1}k", n as f64 / 1e3).replace(".0k", "k"),
        1_000_000..1_000_000_000 => format!("{:.1}M", n as f64 / 1e6).replace(".0M", "M"),
        _ => format!("{:.1}B", n as f64 / 1e9).replace(".0B", "B"),
    }
}

/// Rows looked at for the type of a field's values.
const SAMPLE: usize = 200;

/// A browsed table as the statements about it need it: where it is, and
/// what is shown of it.
pub(crate) struct Target<'a> {
    pub(crate) dialect: Dialect,
    pub(crate) path: &'a ObjectPath,
    /// The database statements run in when they don't name one (see
    /// `App::statement_database`).
    pub(crate) database: Option<&'a str>,
    pub(crate) columns: &'a [Column],
    /// The rows shown, which say what type a field's values have.
    pub(crate) results: Option<&'a Results>,
}

impl Target<'_> {
    /// The type of the values of column `col` in the rows shown, else as
    /// its type's name says.
    fn column_kind(&self, col: usize) -> Kind {
        let shown = self.results.into_iter().flat_map(|r| {
            (0..r.loaded_rows().min(SAMPLE)).filter_map(move |i| r.original(i)?.get(col))
        });
        match common_kind(shown.filter(|v| !v.is_null()).map(Kind::of_value)) {
            Kind::Unknown => self
                .columns
                .get(col)
                .map_or(Kind::Unknown, |c| Kind::of_type_name(&c.type_name)),
            kind => kind,
        }
    }

    /// Column `col` as a field of a filter.
    fn column_field(&self, col: usize) -> Option<Field> {
        let c = self.columns.get(col)?;
        Some(Field {
            name: c.name.clone(),
            numeric: crate::ui::results::is_numeric_type(&c.type_name),
            kind: self.column_kind(col),
        })
    }

    /// The field at `path` (`customer.name`): the type of its values in
    /// the nested documents shown.
    fn path_field(&self, path: &str) -> Field {
        let mut kind = Kind::Unknown;
        if let Some((top, rest)) = path.split_once('.')
            && let Some(col) = self.columns.iter().position(|c| c.name == top)
            && let Some(r) = self.results
        {
            let segments: Vec<&str> = rest.split('.').collect();
            kind = common_kind(
                (0..r.loaded_rows().min(SAMPLE))
                    .filter_map(|i| r.original(i)?.get(col))
                    .filter_map(|v| match v {
                        tablecli_core::Value::Json(text) => crate::ui::json_tree::parse(text),
                        _ => None,
                    })
                    .map(|node| node_kind(&node, &segments)),
            );
        }
        Field {
            kind,
            ..Field::new(path)
        }
    }

    /// The condition for the filter typed as `text` (`None`: no filter,
    /// or it names a column that isn't there).
    fn condition(&self, text: &str) -> Option<Condition> {
        let browser = self.dialect.browser();
        let text = text.trim();
        if text.is_empty() {
            return None;
        }
        if browser.native_filter(text) {
            return Some(Condition::Native(text.to_owned()));
        }
        Some(match Filter::parse(text, self.columns)? {
            Filter::Text(needle) => {
                if browser.nested_fields()
                    && let Some(c) = self.path_condition(text)
                {
                    return Some(c);
                }
                Condition::AnyContains {
                    fields: (0..self.columns.len())
                        .filter_map(|i| self.column_field(i))
                        .collect(),
                    needle,
                }
            }
            Filter::Null { col, negate } => Condition::Null {
                field: self.column_field(col)?,
                negate,
            },
            Filter::Compare { col, op, value } => Condition::Compare {
                field: self.column_field(col)?,
                op,
                value,
            },
        })
    }

    /// `customer.name = Ada`, or a comparison on a field no column shown
    /// is (`missing is null`): a name, with dots between the names of
    /// nested fields, or in double quotes, then a comparison.
    fn path_condition(&self, text: &str) -> Option<Condition> {
        let (path, rest) = if let Some(quoted) = text.strip_prefix('"') {
            let end = quoted.find('"')?;
            (&quoted[..end], &quoted[end + 1..])
        } else {
            let end = text
                .find(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '$' | '.')))
                .unwrap_or(text.len());
            (&text[..end], &text[end..])
        };
        if path.is_empty() || path.starts_with('.') || path.ends_with('.') {
            return None;
        }
        Some(match crate::ui::rowview::comparison(rest)? {
            Comparison::Null { negate } => Condition::Null {
                field: self.path_field(path),
                negate,
            },
            Comparison::Compare { op, value } => Condition::Compare {
                field: self.path_field(path),
                op,
                value,
            },
        })
    }

    /// Asks the dialect, with `browse`'s filter, sort and limit.
    fn ask<T>(&self, browse: &Browse, question: impl Fn(&dyn Browser, &View) -> T) -> T {
        let filter = self.condition(&browse.filter);
        let view = View {
            path: self.path,
            database: self.database,
            filter: filter.as_ref(),
            sort: browse.sort.as_ref().map(|(c, d)| (c.as_str(), *d)),
            limit: browse.limit,
        };
        question(self.dialect.browser(), &view)
    }

    /// The statement showing `browse`.
    pub(crate) fn select(&self, browse: &Browse) -> Option<String> {
        self.ask(browse, |b, v| b.select(v))
    }

    /// The statement counting the rows `browse`'s filter keeps.
    pub(crate) fn count(&self, browse: &Browse) -> Option<String> {
        self.ask(browse, |b, v| b.count(v))
    }

    /// A count that reads no rows, and whether it is exact.
    fn quick_count(&self) -> Option<tablecli_core::QuickCount> {
        self.ask(&Browse::new(0), |b, v| b.quick_count(v))
    }
}

/// The type most of `kinds` are, the first seen winning a tie: a field
/// that holds a number in most of the documents shown and text in a few
/// is compared as a number, whichever document comes first.
fn common_kind(kinds: impl Iterator<Item = Kind>) -> Kind {
    let mut seen: Vec<(Kind, usize)> = Vec::new();
    for kind in kinds.filter(|k| *k != Kind::Unknown) {
        match seen.iter_mut().find(|(k, _)| *k == kind) {
            Some((_, n)) => *n += 1,
            None => seen.push((kind, 1)),
        }
    }
    let mut most: Option<(Kind, usize)> = None;
    for (kind, n) in seen {
        if most.is_none_or(|(_, m)| n > m) {
            most = Some((kind, n));
        }
    }
    most.map_or(Kind::Unknown, |(kind, _)| kind)
}

/// The type of the value at `path` in a nested document, looking into
/// arrays as MongoDB's paths do.
fn node_kind(node: &crate::ui::json_tree::Node, path: &[&str]) -> Kind {
    use crate::ui::json_tree::Node;
    match (node, path.split_first()) {
        (Node::Array(items), _) => items
            .iter()
            .map(|n| node_kind(n, path))
            .find(|k| *k != Kind::Unknown)
            .unwrap_or(Kind::Unknown),
        (Node::Object(fields), Some((first, rest))) => {
            let key = format!("\"{first}\"");
            fields
                .iter()
                .find(|(k, _)| *k == key)
                .map_or(Kind::Unknown, |(_, n)| node_kind(n, rest))
        }
        (Node::Object(fields), None) => match fields.first().map(|(k, _)| k.as_str()) {
            Some("\"$oid\"") => Kind::ObjectId,
            Some("\"$numberLong\"") => Kind::Long,
            Some("\"$numberDecimal\"") => Kind::Decimal,
            Some("\"$date\"") => Kind::Date,
            Some("\"$numberDouble\"") => Kind::Double,
            _ => Kind::Document,
        },
        (Node::Scalar(s), None) => match s.as_str() {
            "null" => Kind::Unknown,
            "true" | "false" => Kind::Bool,
            s if s.starts_with('"') => Kind::Text,
            s if s.contains(['.', 'e', 'E']) => Kind::Double,
            _ => Kind::Int,
        },
        _ => Kind::Unknown,
    }
}

/// Where an error at `line 1, column N` of `statement`, written from the
/// filter `filter`, falls in that filter: the filter with a caret under
/// the place (`None` when it falls elsewhere, or the error has no place).
pub(crate) fn point_at_filter(statement: &str, filter: &str, error: &str) -> Option<String> {
    let filter = filter.trim();
    if filter.is_empty() || statement.contains('\n') {
        return None;
    }
    const AT: &str = "line 1, column ";
    let at = error.find(AT)? + AT.len();
    let column: usize = error[at..]
        .chars()
        .take_while(char::is_ascii_digit)
        .collect::<String>()
        .parse()
        .ok()?;
    // In the call's arguments (`….find({…})`), not in a name before it.
    let call = statement.find(".find(").map_or(0, |i| i + ".find(".len());
    let start = statement[..call + statement[call..].find(filter)?]
        .chars()
        .count();
    let offset = column.checked_sub(1)?.checked_sub(start)?;
    (offset <= filter.chars().count())
        .then(|| format!("In the filter:\n{filter}\n{}^", " ".repeat(offset)))
}

#[cfg(test)]
/// The query showing `browse` of the table at `path`, from its columns
/// alone (no rows shown, no database in use known).
pub(crate) fn browse_sql(
    dialect: Dialect,
    path: &ObjectPath,
    browse: &Browse,
    columns: &[Column],
) -> Option<String> {
    Target {
        dialect,
        path,
        database: None,
        columns,
        results: None,
    }
    .select(browse)
}

#[cfg(test)]
fn count_sql(
    dialect: Dialect,
    path: &ObjectPath,
    browse: &Browse,
    columns: &[Column],
) -> Option<String> {
    Target {
        dialect,
        path,
        database: None,
        columns,
        results: None,
    }
    .count(browse)
}

/// The exact row count of a Parquet file (or glob of them) from its
/// metadata.
#[cfg(test)]
fn parquet_count_sql(dialect: Dialect, path: &ObjectPath) -> Option<String> {
    Target {
        dialect,
        path,
        database: None,
        columns: &[],
        results: None,
    }
    .quick_count()
    .filter(|q| q.exact)
    .map(|q| q.statement)
}

/// What a browsed table restored at start says until Enter loads it.
pub(crate) fn placeholder(state: &crate::view::BrowseState) -> String {
    let name = state.path.last().map_or("", |s| s.name.as_str());
    let mut text = format!("Rows of {name}");
    if !state.filter.is_empty() {
        text.push_str(&format!(", filtered by {}", state.filter));
    }
    if let Some((col, desc)) = &state.sort {
        text.push_str(&format!(
            ", sorted by {col}{}",
            if *desc { " descending" } else { "" }
        ));
    }
    text.push_str(": Enter loads them");
    text
}

/// Why the statement for a browse with the filter `filter` couldn't be
/// written.
fn why_not_written(dialect: Dialect, filter: &str) -> String {
    if dialect.browser().native_filter(filter) {
        "a filter that starts with { is one document, with nothing after its closing } and no \
         // comment"
            .into()
    } else {
        UnsafeLiteral.to_string()
    }
}

impl App {
    /// Enter on a browsed table restored at start: runs it in place, with
    /// its filter and sort, once its connection is up.
    pub(crate) fn reload_browse(&mut self) {
        let tab = &self.tabs[self.tab];
        let Some(state) = tab
            .pending_view
            .as_ref()
            .and_then(crate::view::SavedView::as_browse)
        else {
            self.status = Some(Outcome::Error(
                "This table was saved by a newer tablecli; open it from the catalog".into(),
            ));
            return;
        };
        let Some((id, session)) = tab
            .session
            .or(self.active)
            .and_then(|id| self.sessions.get(id).map(|s| (id, s)))
        else {
            self.status = Some(Outcome::Error("Not connected".into()));
            return;
        };
        if session.conn.is_none() {
            self.status = Some(Outcome::Error(format!(
                "{} is not connected — expand it in the catalog (F2)",
                session.label
            )));
            return;
        }
        let dialect = session.adapter.info().dialect;
        let mut browse = Browse::new(self.browse_limit());
        browse.filter = state.filter;
        browse.sort = state.sort;
        let database = self.statement_database(id);
        let target = Target {
            dialect,
            path: &state.path,
            database: database.as_deref(),
            columns: &state.columns,
            results: None,
        };
        let Some(sql) = target.select(&browse) else {
            self.status = Some(Outcome::Error(
                "This connection can't browse that table".into(),
            ));
            return;
        };
        self.active = Some(id);
        self.tabs[self.tab].editor.set_text(&format!("{sql};"));
        self.set_source(id, state.path, &sql);
        if let Some(src) = &mut self.tabs[self.tab].source {
            src.browse = Some(browse);
        }
        self.run(vec![sql]);
        self.browse_estimate();
    }

    /// The browse state of the shown result, if it is a browsed table (or
    /// the table whose browse statement just failed, whose filter can
    /// still be changed).
    pub(crate) fn browsing(&self) -> Option<&Browse> {
        self.browse_source().and_then(|s| s.browse.as_ref())
    }

    /// The browsed table of the current tab: the shown result's source,
    /// or the source whose browse statement was the latest run and failed.
    fn browse_source(&self) -> Option<&crate::structure::Source> {
        let tab = &self.tabs[self.tab];
        self.result_source()
            .filter(|s| s.browse.is_some())
            .or_else(|| {
                tab.source
                    .as_ref()
                    .filter(|s| tab.browse_failed && s.browse.is_some())
            })
    }

    /// Runs the current tab's table again as `browse`. Once the rows
    /// arrive the cursor is on the column it is on now, and on its row if
    /// `keep_row` (more rows of the same order), else on the first.
    fn browse_run(&mut self, mut browse: Browse, keep_row: bool) {
        let Some(src) = self.browse_source().cloned() else {
            return;
        };
        let shown = self.tabs[self.tab].results().columns();
        if !shown.is_empty() {
            browse.columns = shown.to_vec();
        }
        let Some(session) = self.sessions.get(src.session) else {
            return;
        };
        let dialect = session.adapter.info().dialect;
        let Some(sql) = self.browse_target(&src, dialect, &browse).select(&browse) else {
            // The table was browsed a moment ago, so it is the filter.
            self.status = Some(Outcome::Error(format!(
                "Filter not applied: {}",
                why_not_written(dialect, &browse.filter)
            )));
            return;
        };
        let mut source = self.source_for(src.session, src.path, &sql);
        source.browse = Some(browse);
        let tab = &mut self.tabs[self.tab];
        let r = tab.results();
        // Into the tab when the run starts (not if it is declined).
        tab.next = Some(crate::tabs::NextRun {
            source,
            // The editor shows what ran, unless the user changed it.
            editor_text: (tab.editor.text().trim().trim_end_matches(';') == src.sql)
                .then(|| format!("{sql};")),
            restore_cursor: Some(crate::tabs::CursorAt {
                row: if keep_row { r.cursor_row() } else { 0 },
                col: r.cursor_col(),
                column: r.selected_column().map(|c| c.name.clone()),
            }),
            // Not in history; the SQL carries its own limit.
            quiet: true,
        });
        // On the table's connection, wherever the catalog's cursor is.
        self.active = Some(src.session);
        self.run(vec![sql]);
    }

    /// `/` + Enter on a browsed table: filter on the server.
    pub(crate) fn browse_filter(&mut self, text: &str) {
        let Some(mut b) = self.browsing().cloned() else {
            return;
        };
        b.filter = text.trim().to_owned();
        b.limit = PAGE;
        self.browse_run(b, false);
    }

    /// `s` (or a header click) on a browsed table: sort on the server,
    /// ascending, descending, then off.
    pub(crate) fn browse_sort(&mut self, col: usize) {
        let Some(mut b) = self.browsing().cloned() else {
            return;
        };
        let Some(name) = self.tabs[self.tab]
            .results()
            .columns()
            .get(col)
            .map(|c| c.name.clone())
        else {
            return;
        };
        b.sort = match b.sort {
            Some((c, false)) if c == name => Some((name, true)),
            Some((c, true)) if c == name => None,
            _ => Some((name, false)),
        };
        b.limit = PAGE;
        self.browse_run(b, false);
    }

    /// Loads more rows when the cursor reaches the end of a browsed table
    /// that has more.
    pub(crate) fn maybe_load_more(&mut self) {
        let tab = &self.tabs[self.tab];
        let r = tab.results();
        let capped = r.summary.as_ref().is_some_and(|s| s.memory_capped);
        let more = self.browsing().is_some_and(|b| b.has_more(r.loaded_rows()));
        if !more
            || capped
            || tab.running.is_some()
            || self.overlay.is_some()
            || r.pending().count() > 0
            || r.cursor_row() + 1 < r.row_count()
            // A chart draws what is loaded; it never loads the table.
            || tab.chart_shown()
        {
            return;
        }
        let Some(mut b) = self.browsing().cloned() else {
            return;
        };
        b.limit = b.limit.saturating_mul(2);
        self.status = Some(Outcome::Info(format!(
            "Loading up to {} rows…",
            short(b.limit)
        )));
        self.browse_run(b, true);
    }

    /// `#`: count the rows (with the filter) on the server.
    pub(crate) fn browse_count(&mut self) {
        let Some(src) = self.result_source().cloned() else {
            self.status = Some(Outcome::Error(
                "Counting works on a table opened from the catalog".into(),
            ));
            return;
        };
        let Some(b) = src.browse.clone() else {
            return;
        };
        let Some(session) = self.sessions.get(src.session) else {
            return;
        };
        let dialect = session.adapter.info().dialect;
        let Some(sql) = self.browse_target(&src, dialect, &b).count(&b) else {
            self.status = Some(Outcome::Error(format!(
                "Not counted: {}",
                why_not_written(dialect, &b.filter)
            )));
            return;
        };
        if let Some(s) = self.tabs[self.tab]
            .source
            .as_mut()
            .and_then(|s| s.browse.as_mut())
        {
            s.count = Some((b.filter.clone(), Count::Counting));
        }
        self.spawn_count(sql, b.filter, true);
    }

    /// The estimate for a table just opened (Postgres, MySQL, SQL Server,
    /// MongoDB), or a Parquet file's exact count from its metadata.
    pub(crate) fn browse_estimate(&mut self) {
        // The table's run has just started: its rows aren't shown yet.
        let Some(src) = self.tabs[self.tab]
            .source
            .clone()
            .filter(|s| s.browse.is_some())
        else {
            return;
        };
        let Some(session) = self.sessions.get(src.session) else {
            return;
        };
        let dialect = session.adapter.info().dialect;
        let all = Browse::new(0);
        if let Some(q) = self.browse_target(&src, dialect, &all).quick_count() {
            self.spawn_count(q.statement, String::new(), q.exact);
        }
    }

    /// The browsed table of `src` as the current tab shows it, or, when it
    /// shows no rows (its browse statement failed), with the columns
    /// `browse` last showed.
    fn browse_target<'a>(
        &'a self,
        src: &'a crate::structure::Source,
        dialect: Dialect,
        browse: &'a Browse,
    ) -> Target<'a> {
        let r = self.tabs[self.tab].results();
        let shown = r.has_result_set() && !r.columns().is_empty();
        Target {
            dialect,
            path: &src.path,
            database: self
                .used_databases
                .get(&src.session)
                .map(String::as_str)
                .or_else(|| self.configured_database(src.session)),
            columns: if shown { r.columns() } else { &browse.columns },
            results: shown.then_some(r),
        }
    }

    /// The database the statements of session `id` run in when they don't
    /// name one: the one a `use` switched to, else the connection's own.
    pub(crate) fn statement_database(&self, id: SessionId) -> Option<String> {
        self.used_databases
            .get(&id)
            .map(String::as_str)
            .or_else(|| self.configured_database(id))
            .map(str::to_owned)
    }

    /// The database a connection was opened on: its `database` option,
    /// else that option's default (MongoDB's `test`).
    fn configured_database(&self, id: SessionId) -> Option<&str> {
        let s = self.sessions.get(id)?;
        s.values
            .get("database")
            .map(String::as_str)
            .filter(|d| !d.is_empty())
            .or_else(|| {
                s.adapter
                    .options()
                    .iter()
                    .find(|o| o.key == "database")
                    .and_then(|o| o.default)
            })
    }

    /// Remembers the database a MongoDB `use` that ran switched session
    /// `id` to, as the adapter does: browsing statements then name the
    /// database of a collection elsewhere.
    pub(crate) fn track_database(
        &mut self,
        id: SessionId,
        sql: &str,
        result: &Result<tablecli_core::ExecSummary, tablecli_core::Error>,
    ) {
        let mongo = self
            .sessions
            .get(id)
            .is_some_and(|s| s.adapter.info().dialect == Dialect::MongoDb);
        if mongo
            && result.is_ok()
            && let Some(db) = tablecli_core::mongo::used_database(sql)
        {
            self.used_databases.insert(id, db.to_owned());
        }
    }

    fn spawn_count(&mut self, sql: String, filter: String, exact: bool) {
        let Some(src) = self.tabs[self.tab].source.clone() else {
            return;
        };
        let Some(conn) = self.sessions.get(src.session).and_then(|s| s.conn.clone()) else {
            return;
        };
        let tab = self.tabs[self.tab].id;
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let result = tablecli_core::collect_rows(conn.as_ref(), &sql)
                .await
                .map_err(|e| e.to_string())
                .and_then(|rows| {
                    rows.first()
                        .and_then(|r| r.first())
                        .and_then(|v| v.to_string().parse::<u64>().ok())
                        .ok_or_else(|| "no count".to_owned())
                });
            let _ = tx.send(Msg::Counted {
                tab,
                filter,
                exact,
                result,
            });
        });
    }

    pub(crate) fn on_counted(
        &mut self,
        tab: u64,
        filter: String,
        exact: bool,
        result: Result<u64, String>,
    ) {
        let Some(ti) = self.tab_index(tab) else {
            return;
        };
        let Some(b) = self.tabs[ti]
            .source
            .as_mut()
            .and_then(|s| s.browse.as_mut())
        else {
            return;
        };
        match result {
            // A table never analyzed has no estimate (Postgres says -1 → 0).
            Ok(0) if !exact => {}
            Ok(n) => {
                // An estimate never replaces an exact count.
                let keep = !exact && matches!(b.current_count(), Some(Count::Exact(_)));
                if !keep {
                    let c = if exact {
                        Count::Exact(n)
                    } else {
                        Count::Estimate(n)
                    };
                    b.count = Some((filter, c));
                }
            }
            Err(e) => {
                if exact {
                    b.count = None;
                    self.status = Some(Outcome::Error(format!("Count: {e}")));
                }
            }
        }
    }

    /// After a run finishes in tab `ti`: header marks for a browsed table,
    /// and the cursor back on its column (and on its row when more rows
    /// were loaded).
    pub(crate) fn after_browse_run(&mut self, ti: usize) {
        let tab = &mut self.tabs[ti];
        let restore = tab.restore_cursor.take();
        let Some(src) = tab.source.clone() else {
            return;
        };
        let Some(b) = src.browse.clone().filter(|_| src.shows(tab.results())) else {
            return;
        };
        let r = tab.results_mut();
        let sort = b.sort.as_ref().and_then(|(name, desc)| {
            r.columns()
                .iter()
                .position(|c| c.name == *name)
                .map(|i| (i, *desc))
        });
        r.set_server_view(sort, &b.filter);
        if let Some(at) = restore {
            let col = at
                .column
                .and_then(|name| r.columns().iter().position(|c| c.name == name))
                .unwrap_or(at.col);
            r.jump_to(at.row, col);
        }
        if self
            .status
            .as_ref()
            .is_some_and(|s| matches!(s, Outcome::Info(t) if t.starts_with("Loading up to")))
        {
            self.status = None;
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn parquet_files_are_counted_from_their_metadata() {
        let file = |name: &str| ObjectPath::root().child(ObjectKind::File, name);
        assert_eq!(
            parquet_count_sql(Dialect::DuckDb, &file("s3://b/x.parquet")).as_deref(),
            Some("SELECT sum(num_rows) FROM parquet_file_metadata('s3://b/x.parquet')")
        );
        assert!(parquet_count_sql(Dialect::DuckDb, &file("/d/**/*.PARQUET")).is_some());
        assert_eq!(parquet_count_sql(Dialect::DuckDb, &file("/d/x.csv")), None);
        let table = ObjectPath::root().child(ObjectKind::Table, "x.parquet");
        assert_eq!(
            parquet_count_sql(Dialect::DuckDb, &table),
            None,
            "only files"
        );
    }

    use super::*;

    #[test]
    fn a_field_is_compared_as_the_type_most_of_its_values_have() {
        use Kind::{Int, Text, Unknown};
        // Text in the first document shown, a number in the others.
        assert_eq!(common_kind([Text, Int, Int, Unknown, Int].into_iter()), Int);
        // A tie goes to the first seen, and nothing known is unknown.
        assert_eq!(common_kind([Text, Int].into_iter()), Text);
        assert_eq!(common_kind([Unknown, Unknown].into_iter()), Unknown);
        assert_eq!(common_kind(std::iter::empty()), Unknown);
    }

    fn cols() -> Vec<Column> {
        vec![
            Column::new("id", "integer"),
            Column::new("name", "text"),
            Column::new("order", "text"),
        ]
    }

    fn path() -> ObjectPath {
        ObjectPath::root()
            .child(ObjectKind::Schema, "public")
            .child(ObjectKind::Table, "users")
    }

    /// A filter compares an interval (a range, an array) with a quoted
    /// value, for the database to read as one: `"d" = 5` on a Postgres
    /// interval is an error (no `interval = integer` operator), `"d" = '5'`
    /// compares with 5 seconds. Number columns still compare with numbers.
    #[test]
    fn a_filter_quotes_a_number_compared_with_an_interval() {
        let columns = vec![
            Column::new("d", "interval"),
            Column::new("r", "int4range"),
            Column::new("n", "bigint"),
            Column::new("y", "Nullable(Int64)"),
        ];
        let mut b = Browse::new(10);
        let sql = |b: &Browse| browse_sql(Dialect::Postgres, &path(), b, &columns).expect("sql");
        b.filter = "d = 5".into();
        assert!(sql(&b).contains("WHERE \"d\" = '5'"), "{}", sql(&b));
        b.filter = "r = 5".into();
        assert!(sql(&b).contains("WHERE \"r\" = '5'"), "{}", sql(&b));
        b.filter = "n > 5".into();
        assert!(sql(&b).contains("WHERE \"n\" > 5 "), "{}", sql(&b));
        b.filter = "y > 5".into();
        assert!(sql(&b).contains("WHERE \"y\" > 5 "), "{}", sql(&b));
    }

    #[test]
    fn builds_where_order_and_limit() {
        let mut b = Browse::new(1000);
        assert_eq!(
            browse_sql(Dialect::Postgres, &path(), &b, &cols()).as_deref(),
            Some("SELECT * FROM \"public\".\"users\" LIMIT 1001")
        );
        b.filter = "id > 5".into();
        b.sort = Some(("order".into(), true));
        assert_eq!(
            browse_sql(Dialect::Postgres, &path(), &b, &cols()).as_deref(),
            Some(
                "SELECT * FROM \"public\".\"users\" WHERE \"id\" > 5 ORDER BY \"order\" DESC LIMIT 1001"
            )
        );
        b.filter = "name = O'Neil".into();
        assert!(
            browse_sql(Dialect::MySql, &path(), &b, &cols())
                .expect("sql")
                .contains("WHERE `name` = 'O''Neil'"),
        );
        b.filter = "ada".into();
        let sql = browse_sql(Dialect::Sqlite, &path(), &b, &cols()).expect("sql");
        assert!(
            sql.contains(
                "(CAST(\"id\" AS TEXT) LIKE '%ada%' OR CAST(\"name\" AS TEXT) LIKE '%ada%'"
            ),
            "{sql}"
        );
        b.filter = "name is not null".into();
        assert!(
            count_sql(Dialect::Postgres, &path(), &b, &cols())
                .expect("sql")
                .ends_with("WHERE \"name\" IS NOT NULL")
        );
        b.filter = "name = Zoë".into();
        assert_eq!(
            browse_sql(Dialect::SqlServer, &path(), &b, &cols()).as_deref(),
            Some(
                "SELECT TOP 1001 * FROM [public].[users] WHERE [name] = N'Zoë' ORDER BY [order] DESC"
            )
        );
    }

    #[test]
    fn short_counts() {
        assert_eq!(short(950), "950");
        assert_eq!(short(12_000), "12k");
        assert_eq!(short(4_321_000), "4.3M");
    }
}

#[cfg(all(test, feature = "sqlite"))]
mod app_tests {
    use crate::test_support::settle;

    use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
    use tablecli_core::{ConnectConfig, ObjectKind, ObjectPath, RowSink};

    use crate::app::App;

    /// A 2500-row SQLite table: 1000 rows first, more on reaching the end,
    /// filter and sort on the server, an exact count, edits still possible.
    #[tokio::test]
    async fn browses_a_big_table_on_the_server() {
        let dir = std::env::temp_dir().join(format!(
            "tablecli-browse-{}-{}",
            std::process::id(),
            tablecli_store::new_profile_id()
        ));
        std::fs::create_dir_all(&dir).expect("dir");
        let file = dir.join("big.db");
        let adapter = crate::registry::by_id("sqlite").expect("sqlite");
        let parsed = adapter
            .parse_target(&file.display().to_string())
            .expect("target");
        let mut values = parsed.values.clone();
        values.insert("create".into(), "true".into());
        let conn = adapter
            .connect(
                ConnectConfig::new(adapter.options(), values, Default::default()).expect("config"),
            )
            .await
            .expect("connect");
        for sql in [
            "create table t(id integer primary key, n integer, label text)",
            "with recursive s(i) as (select 1 union all select i + 1 from s where i < 2500) \
             insert into t select i, i % 100, 'row ' || i from s",
        ] {
            let (sink, _rx) = RowSink::channel(None);
            conn.execute(sql, sink).await.expect(sql);
        }
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            tx,
            Some(10_000),
            None,
            std::sync::Arc::new(tablecli_store::MemoryStore::default()),
        );
        let key = |app: &mut App, code: KeyCode| {
            app.on_event(Event::Key(KeyEvent::new(code, KeyModifiers::NONE)));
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
        let rows = |app: &App| app.tabs[app.tab].results().row_count();
        assert_eq!(rows(&app), 1001, "one more than shown says there are more");
        assert!(app.browsing().is_some());

        // The end of the rows loads more; the cursor stays on row 1000.
        key(&mut app, KeyCode::Char('G'));
        settle(&mut app, &mut rx).await;
        assert_eq!(rows(&app), 2001, "{:?}", app.status);
        assert_eq!(app.tabs[app.tab].results().cursor_row(), 1000);
        assert!(app.tabs[app.tab].editor.text().contains("LIMIT 2001"));
        // Once more: everything (2500 < 4000), so no more loading.
        key(&mut app, KeyCode::Char('G'));
        settle(&mut app, &mut rx).await;
        assert_eq!(rows(&app), 2500);
        key(&mut app, KeyCode::Char('G'));
        settle(&mut app, &mut rx).await;
        assert!(app.tabs[app.tab].editor.text().contains("LIMIT 4001"));

        // Filter on the server: all 25 rows with n = 7, not just loaded ones.
        key(&mut app, KeyCode::Char('/'));
        for c in "n = 7".chars() {
            key(&mut app, KeyCode::Char(c));
        }
        key(&mut app, KeyCode::Enter);
        settle(&mut app, &mut rx).await;
        assert_eq!(rows(&app), 25);
        assert!(app.tabs[app.tab].editor.text().contains("WHERE \"n\" = 7"));

        // Sort on the server by id, descending (second press).
        key(&mut app, KeyCode::Char('0'));
        key(&mut app, KeyCode::Char('s'));
        settle(&mut app, &mut rx).await;
        key(&mut app, KeyCode::Char('s'));
        settle(&mut app, &mut rx).await;
        let first = app.tabs[app.tab]
            .results()
            .selected_value()
            .map(ToString::to_string);
        assert_eq!(first.as_deref(), Some("2407"));

        // An exact count with the filter.
        key(&mut app, KeyCode::Char('#'));
        settle(&mut app, &mut rx).await;
        assert_eq!(
            app.browsing().and_then(super::Browse::current_count),
            Some(super::Count::Exact(25))
        );
        // Still editable: the result's source is the table.
        assert!(app.edit_target().is_ok(), "{:?}", app.edit_target().err());

        // Saved with the tab: the table, its filter and sort, and the
        // columns the filter needs.
        let saved = app.tabs[app.tab].snapshot(true);
        let view = saved
            .view
            .as_deref()
            .and_then(crate::view::SavedView::from_json)
            .and_then(|v| v.as_browse())
            .expect("a browse tab saves its state");
        assert_eq!(view.filter, "n = 7");
        assert_eq!(view.sort, Some(("id".to_owned(), true)));
        assert_eq!(view.columns.len(), 3);
        // Restored: says what it will load, and runs nothing on its own.
        app.new_tab(Some("restored".into()));
        app.tabs[app.tab].apply_saved(&saved);
        app.rebuild_view_if_needed();
        settle(&mut app, &mut rx).await;
        let message = app.tabs[app.tab].view.message().map(|m| m.text.clone());
        assert_eq!(
            message.as_deref(),
            Some("Rows of t, filtered by n = 7, sorted by id descending: Enter loads them")
        );
        assert!(app.tabs[app.tab].running.is_none());
        // Enter in the pane loads it in place, filtered and sorted.
        app.set_focus(crate::app::Focus::Results);
        let tabs = app.tabs.len();
        key(&mut app, KeyCode::Enter);
        settle(&mut app, &mut rx).await;
        assert_eq!(app.tabs.len(), tabs, "in place");
        assert_eq!(rows(&app), 25, "{:?}", app.status);
        let first = app.tabs[app.tab]
            .results()
            .selected_value()
            .map(ToString::to_string);
        assert_eq!(first.as_deref(), Some("2407"), "sorted descending");
        let b = app.browsing().expect("browsing again");
        assert_eq!(
            (b.filter.as_str(), b.sort.clone()),
            ("n = 7", Some(("id".into(), true)))
        );
        assert!(app.tabs[app.tab].pending_view.is_none());
        // Saved again as a browse tab, the same.
        let again = app.tabs[app.tab].snapshot(true).view;
        assert_eq!(again, saved.view);
        // Browse pages stay out of history.
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `s` pressed again on a column other than the first sorts it the
    /// other way: the cursor stays on its column when the sort, a filter
    /// or more rows run the table again. Three presses: ascending,
    /// descending, unsorted.
    #[tokio::test]
    async fn sorting_again_keeps_the_column() {
        let dir = std::env::temp_dir().join(format!(
            "tablecli-resort-{}-{}",
            std::process::id(),
            tablecli_store::new_profile_id()
        ));
        std::fs::create_dir_all(&dir).expect("dir");
        let file = dir.join("t.db");
        let adapter = crate::registry::by_id("sqlite").expect("sqlite");
        let parsed = adapter
            .parse_target(&file.display().to_string())
            .expect("target");
        let mut values = parsed.values.clone();
        values.insert("create".into(), "true".into());
        let conn = adapter
            .connect(
                ConnectConfig::new(adapter.options(), values, Default::default()).expect("config"),
            )
            .await
            .expect("connect");
        for sql in [
            "create table t(id integer primary key, label text, total integer)",
            "insert into t values (1, 'b', 30), (2, 'c', 10), (3, 'a', 20)",
        ] {
            let (sink, _rx) = RowSink::channel(None);
            conn.execute(sql, sink).await.expect(sql);
        }
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            tx,
            Some(10_000),
            None,
            std::sync::Arc::new(tablecli_store::MemoryStore::default()),
        );
        let key = |app: &mut App, code: KeyCode| {
            app.on_event(Event::Key(KeyEvent::new(code, KeyModifiers::NONE)));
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
        let column = |app: &App| app.tabs[app.tab].results().cursor_col();
        let sort = |app: &App| app.browsing().and_then(|b| b.sort.clone());
        let firsts = |app: &App| -> Vec<String> {
            app.tabs[app.tab]
                .results()
                .shown_rows()
                .iter()
                .map(|r| r[2].to_string())
                .collect()
        };
        key(&mut app, KeyCode::Char('l'));
        key(&mut app, KeyCode::Char('l'));
        assert_eq!(column(&app), 2);
        key(&mut app, KeyCode::Char('j'));
        key(&mut app, KeyCode::Char('s'));
        settle(&mut app, &mut rx).await;
        assert_eq!(sort(&app), Some(("total".to_owned(), false)));
        assert_eq!(firsts(&app), ["10", "20", "30"]);
        assert_eq!(column(&app), 2, "the cursor stays on total");
        assert_eq!(
            app.tabs[app.tab].results().cursor_row(),
            0,
            "rows reordered"
        );
        key(&mut app, KeyCode::Char('s'));
        settle(&mut app, &mut rx).await;
        assert_eq!(sort(&app), Some(("total".to_owned(), true)));
        assert_eq!(firsts(&app), ["30", "20", "10"]);
        assert_eq!(column(&app), 2);
        key(&mut app, KeyCode::Char('s'));
        settle(&mut app, &mut rx).await;
        assert_eq!(sort(&app), None, "the third press unsorts");
        assert_eq!(column(&app), 2);
        // A filter keeps the column too.
        key(&mut app, KeyCode::Char('/'));
        for c in "total > 15".chars() {
            key(&mut app, KeyCode::Char(c));
        }
        key(&mut app, KeyCode::Enter);
        settle(&mut app, &mut rx).await;
        assert_eq!(firsts(&app).len(), 2, "{:?}", app.status);
        assert_eq!(column(&app), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
