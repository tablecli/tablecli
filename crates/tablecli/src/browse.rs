//! Browsing a table on the server. A tab opened on a table (from the
//! catalog) keeps what it shows as a [`Browse`]: `/` becomes a `WHERE`, `s`
//! an `ORDER BY`, and moving past the last loaded row runs the query again
//! with twice the limit (the cursor stays put). The row count says when it
//! is only a lower bound; `#` counts exactly, and Postgres and MySQL show
//! the catalog's estimate at once.
//!
//! Each run is a plain `SELECT … WHERE … ORDER BY … LIMIT n`, written to
//! the editor so it is visible and editable; results of hand-written
//! queries keep the in-memory sort and filter.

use tablecli_core::{Column, Dialect, ObjectKind, ObjectPath, UnsafeLiteral, quote_literal};

use crate::app::{App, Msg, Outcome};
use crate::ui::rowview::{Filter, Op};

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

/// `col` contains `needle` (lower case), ignoring case.
fn contains(dialect: Dialect, col: &str, needle: &str) -> Result<String, UnsafeLiteral> {
    let pattern = quote_literal(dialect, &format!("%{needle}%"))?;
    Ok(match dialect {
        Dialect::Postgres => format!("{col}::text ILIKE {pattern}"),
        Dialect::DuckDb => format!("CAST({col} AS VARCHAR) ILIKE {pattern}"),
        // Case-insensitive with the default collations.
        Dialect::MySql => format!("CAST({col} AS CHAR) LIKE {pattern}"),
        Dialect::Sqlite => format!("CAST({col} AS TEXT) LIKE {pattern}"),
        // Case-insensitive with the default (`_CI_`) collations.
        Dialect::SqlServer => format!("CAST({col} AS NVARCHAR(MAX)) LIKE {pattern}"),
        Dialect::ClickHouse => format!("toString({col}) ILIKE {pattern}"),
        // MongoDB's filters are documents (task 34.4); until then the
        // generic form, which the server refuses.
        Dialect::Ansi | Dialect::MongoDb => format!("LOWER(CAST({col} AS VARCHAR)) LIKE {pattern}"),
    })
}

/// The `WHERE` condition for `filter` (`None`: it names a column that
/// isn't there). Fails when a text of the filter can't be written as a
/// literal for the dialect.
fn condition(
    dialect: Dialect,
    filter: &Filter,
    columns: &[Column],
) -> Result<Option<String>, UnsafeLiteral> {
    let col = |i: usize| columns.get(i).map(|c| dialect.quote_ident(&c.name));
    Ok(Some(match filter {
        Filter::Text(needle) => {
            let parts = columns
                .iter()
                .map(|c| contains(dialect, &dialect.quote_ident(&c.name), needle))
                .collect::<Result<Vec<String>, _>>()?;
            if parts.is_empty() {
                return Ok(None);
            }
            format!("({})", parts.join(" OR "))
        }
        Filter::Null { col: i, negate } => {
            let Some(name) = col(*i) else {
                return Ok(None);
            };
            format!("{name} IS {}NULL", if *negate { "NOT " } else { "" })
        }
        Filter::Compare { col: i, op, value } => {
            let Some(name) = col(*i) else {
                return Ok(None);
            };
            if *op == Op::Contains {
                return contains(dialect, &name, &value.to_lowercase()).map(Some);
            }
            let numeric = columns
                .get(*i)
                .is_some_and(|c| crate::ui::results::is_numeric_type(&c.type_name));
            let literal = if numeric && value.parse::<f64>().is_ok() {
                value.clone()
            } else {
                quote_literal(dialect, value)?
            };
            let op = match op {
                Op::Eq => "=",
                Op::Ne => "<>",
                Op::Lt => "<",
                Op::Le => "<=",
                Op::Gt => ">",
                Op::Ge => ">=",
                Op::Contains => unreachable!("handled above"),
            };
            format!("{name} {op} {literal}")
        }
    }))
}

/// `FROM … [WHERE …]` for `browse`.
fn from_where(
    dialect: Dialect,
    path: &ObjectPath,
    browse: &Browse,
    columns: &[Column],
) -> Option<String> {
    let table = dialect.qualified_name(path)?;
    let mut sql = format!("FROM {table}");
    if let Some(filter) = Filter::parse(&browse.filter, columns) {
        // A filter that can't be written safely gives no query at all:
        // showing every row as if they matched would be worse.
        if let Some(cond) = condition(dialect, &filter, columns).ok()? {
            sql.push_str(&format!(" WHERE {cond}"));
        }
    }
    Some(sql)
}

/// The query showing `browse` of the table at `path`.
pub(crate) fn browse_sql(
    dialect: Dialect,
    path: &ObjectPath,
    browse: &Browse,
    columns: &[Column],
) -> Option<String> {
    let mut body = format!("* {}", from_where(dialect, path, browse, columns)?);
    if let Some((col, desc)) = &browse.sort {
        body.push_str(&format!(
            " ORDER BY {}{}",
            dialect.quote_ident(col),
            if *desc { " DESC" } else { "" }
        ));
    }
    // One row more than shown says whether there are more.
    Some(dialect.limited_select(&body, browse.limit + 1))
}

fn count_sql(
    dialect: Dialect,
    path: &ObjectPath,
    browse: &Browse,
    columns: &[Column],
) -> Option<String> {
    Some(format!(
        "SELECT COUNT(*) {}",
        from_where(dialect, path, browse, columns)?
    ))
}

/// The exact row count of a Parquet file (or glob of them) from its
/// metadata.
fn parquet_count_sql(dialect: Dialect, path: &ObjectPath) -> Option<String> {
    let file = path.relation().filter(|r| r.kind == ObjectKind::File)?;
    if !file.name.to_ascii_lowercase().ends_with(".parquet") {
        return None;
    }
    Some(format!(
        "SELECT sum(num_rows) FROM parquet_file_metadata({})",
        dialect.qualified_name(path)?
    ))
}

/// The catalog's row estimate for a table, where there is a cheap one.
fn estimate_sql(dialect: Dialect, path: &ObjectPath) -> Option<String> {
    let table = path.relation()?;
    match dialect {
        Dialect::Postgres => {
            let qualified = dialect.qualified_name(path)?;
            Some(format!(
                "SELECT GREATEST(reltuples, 0)::bigint FROM pg_class WHERE oid = to_regclass({})",
                quote_literal(dialect, &qualified).ok()?
            ))
        }
        Dialect::MySql => {
            let db = path.find(ObjectKind::Database).map_or_else(
                || Some("DATABASE()".to_owned()),
                |d| quote_literal(dialect, d).ok(),
            )?;
            Some(format!(
                "SELECT TABLE_ROWS FROM information_schema.TABLES \
                 WHERE TABLE_SCHEMA = {db} AND TABLE_NAME = {}",
                quote_literal(dialect, &table.name).ok()?
            ))
        }
        Dialect::SqlServer => {
            // Rows of the heap or clustered index, from the partition stats.
            let qualified = dialect.qualified_name(path)?;
            let sys = path.find(ObjectKind::Database).map_or_else(
                || "sys".to_owned(),
                |d| format!("{}.sys", dialect.quote_ident(d)),
            );
            Some(format!(
                "SELECT CAST(SUM(rows) AS bigint) FROM {sys}.partitions \
                 WHERE object_id = OBJECT_ID({}) AND index_id IN (0, 1)",
                quote_literal(dialect, &qualified).ok()?
            ))
        }
        _ => None,
    }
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
        let Some(sql) = browse_sql(dialect, &state.path, &browse, &state.columns) else {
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

    /// The browse state of the shown result, if it is a browsed table.
    pub(crate) fn browsing(&self) -> Option<&Browse> {
        self.result_source().and_then(|s| s.browse.as_ref())
    }

    /// Runs the current tab's table again as `browse`; `keep_cursor` puts
    /// the cursor back where it is once the rows arrive.
    fn browse_run(&mut self, browse: Browse, keep_cursor: bool) {
        let Some(src) = self.result_source().cloned() else {
            return;
        };
        let Some(session) = self.sessions.get(src.session) else {
            return;
        };
        let dialect = session.adapter.info().dialect;
        let columns = self.tabs[self.tab].results().columns().to_vec();
        let Some(sql) = browse_sql(dialect, &src.path, &browse, &columns) else {
            // The table was browsed a moment ago, so it is the filter.
            self.status = Some(Outcome::Error(format!(
                "Filter not applied: {}",
                UnsafeLiteral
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
            restore_cursor: keep_cursor.then(|| (r.cursor_row(), r.cursor_col())),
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
        let columns = self.tabs[self.tab].results().columns().to_vec();
        let Some(sql) = count_sql(dialect, &src.path, &b, &columns) else {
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

    /// The catalog's estimate for a table just opened (Postgres, MySQL).
    pub(crate) fn browse_estimate(&mut self) {
        let Some(src) = self.result_source().cloned() else {
            return;
        };
        let Some(session) = self.sessions.get(src.session) else {
            return;
        };
        let dialect = session.adapter.info().dialect;
        if let Some(sql) = parquet_count_sql(dialect, &src.path) {
            // Exact, from the files' metadata: no rows are read.
            self.spawn_count(sql, String::new(), true);
        } else if let Some(sql) = estimate_sql(dialect, &src.path) {
            self.spawn_count(sql, String::new(), false);
        }
    }

    fn spawn_count(&mut self, sql: String, filter: String, exact: bool) {
        let Some(src) = self.result_source().cloned() else {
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
    /// and the cursor back where it was when more rows were loaded.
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
        if let Some((row, col)) = restore {
            r.jump_to(row, col);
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
}
