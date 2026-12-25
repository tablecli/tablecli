//! Readable query plans: `X` in the editor (or `:explain`) explains the
//! statement under the cursor and shows the plan as a tree; `:explain
//! analyze` runs it to show real timings (reads only).
//!
//! Postgres plans come as JSON and SQLite's as rows with parent ids: both
//! become a tree with cost and rows, the step doing the most work marked.
//! MySQL (`FORMAT=TREE`) and DuckDB already print trees, shown as they are.
//! ClickHouse's JSON plan (`EXPLAIN json = 1, indexes = 1, actions = 1`)
//! becomes the same tree, its reads with the granules and parts their
//! indexes leave ([`clickhouse`]); a plan of another shape is shown as
//! ClickHouse's text `EXPLAIN` prints it, and an `EXPLAIN` the user wrote
//! (`EXPLAIN PIPELINE`, …) is run as it is and shown as text.
//! MariaDB has neither `FORMAT=TREE` nor `EXPLAIN ANALYZE`: its JSON plan
//! (`EXPLAIN FORMAT=JSON`, `ANALYZE FORMAT=JSON`) becomes the same tree
//! ([`mariadb`]), or is shown indented when it isn't the shape expected.
//! SQL Server's plan isn't a statement's result: the adapter returns
//! showplan XML ([`tablecli_core::Connection::plan`]), which becomes the
//! same tree. MongoDB's statement is explained by the server's `explain`
//! command, whose reply (a document, in one row) becomes the same tree
//! ([`mongodb`]), or is shown indented when it isn't the shape expected.

#[cfg(test)]
mod app_tests;
#[cfg(test)]
mod captured;
mod clickhouse;
#[cfg(test)]
mod hostile;
mod mariadb;
mod mongodb;
mod showplan;

use std::fmt::Write as _;

use showplan::counted;

use tablecli_core::{Dialect, Value};

use crate::app::{App, Msg, Outcome, Overlay};

/// One step of a plan.
#[derive(Debug, Default)]
struct Node {
    label: String,
    /// Details shown after the label (cost, rows, conditions).
    detail: String,
    /// Work done in this step alone (cost or time minus its children's),
    /// for marking the heaviest.
    own: f64,
    children: Vec<Node>,
}

fn num(v: Option<&serde_json::Value>) -> Option<f64> {
    v.and_then(serde_json::Value::as_f64)
}

/// The name Postgres gives a plan node in its text format: `HashAggregate`
/// for an `Aggregate` whose strategy is `Hashed`, `Parallel Seq Scan`,
/// `Update on orders`, `CTE Scan on big b`; prefixed with the subplan it
/// is (`InitPlan 1`, `SubPlan 1`, `CTE big`), which is why it hangs under
/// a step it isn't an input of.
fn pg_label(v: &serde_json::Value) -> String {
    let s = |k: &str| v.get(k).and_then(serde_json::Value::as_str);
    let node = s("Node Type").unwrap_or("?");
    let mut label = String::new();
    if let Some(sub) = s("Subplan Name") {
        let _ = write!(label, "{sub}: ");
    }
    if let Some(m) = s("Partial Mode").filter(|m| *m != "Simple") {
        let _ = write!(label, "{m} ");
    }
    if v.get("Parallel Aware") == Some(&serde_json::Value::Bool(true)) {
        label.push_str("Parallel ");
    }
    let strategy = match (node, s("Strategy")) {
        ("Aggregate", Some("Sorted")) => "Group",
        ("Aggregate" | "SetOp", Some("Hashed")) => "Hash",
        ("Aggregate", Some("Mixed")) => "Mixed",
        _ => "",
    };
    match (node, s("Operation")) {
        ("ModifyTable", Some(op)) => label.push_str(op),
        _ => {
            if let Some(j) = s("Join Type").filter(|_| node.contains("Join")) {
                let _ = write!(label, "{j} ");
            }
            let _ = write!(label, "{strategy}{node}");
        }
    }
    if let Some(c) = s("Command") {
        let _ = write!(label, " {c}");
    }
    if s("Scan Direction") == Some("Backward") {
        label.push_str(" Backward");
    }
    if let Some(i) = s("Index Name") {
        let _ = write!(label, " using {i}");
    }
    let name = s("Relation Name")
        .or(s("CTE Name"))
        .or(s("Function Name"))
        .or(s("Table Function Name"));
    match (name, s("Alias")) {
        (Some(n), alias) => {
            let _ = write!(label, " on {n}");
            if let Some(a) = alias.filter(|a| *a != n) {
                let _ = write!(label, " {a}");
            }
        }
        (None, Some(a)) => {
            let _ = write!(label, " on {a}");
        }
        (None, None) => {}
    }
    label
}

/// Reads a Postgres plan (`EXPLAIN (FORMAT JSON)`).
struct Pg {
    analyze: bool,
    /// The time of each CTE's subplan (`CTE big`), by name: a CTE runs
    /// when a `CTE Scan` reads it, so its time is inside that scan's, not
    /// in the step it hangs under.
    ctes: Vec<(String, f64)>,
}

impl Pg {
    fn new(root: &serde_json::Value, analyze: bool) -> Self {
        /// Depth: bounded by `serde_json`'s 128 levels.
        fn walk(v: &serde_json::Value, out: &mut Vec<(String, f64)>) {
            if let Some(name) = v
                .get("Subplan Name")
                .and_then(serde_json::Value::as_str)
                .and_then(|n| n.strip_prefix("CTE "))
            {
                let time = num(v.get("Actual Total Time")).unwrap_or(0.0)
                    * num(v.get("Actual Loops")).unwrap_or(1.0);
                out.push((name.to_owned(), time));
            }
            for p in v
                .get("Plans")
                .and_then(serde_json::Value::as_array)
                .into_iter()
                .flatten()
            {
                walk(p, out);
            }
        }
        let mut ctes = Vec::new();
        if analyze {
            walk(root, &mut ctes);
        }
        Pg { analyze, ctes }
    }

    /// A plan node and its whole figure (cost, or time with what is below
    /// it). `workers` is how many processes share the node's loops: 1, or
    /// under a `Gather` its workers and the leader, whose loops run side
    /// by side.
    ///
    /// An analysed node's time and rows are per loop, as Postgres gives
    /// them: the time shown is the loops' together (divided among the
    /// processes running them at once), the rows those of one loop, with
    /// the loops beside them.
    ///
    /// An estimated node's cost is that of one run, and `times` is how
    /// often it is expected to run: the inner side of a nested loop once
    /// per row of the outer, a subplan once per row of the step holding
    /// it. Its cost times that is what it weighs against the others.
    ///
    /// Depth: `serde_json` refuses JSON nested deeper than 128 levels,
    /// which bounds this recursion.
    fn node(&self, v: &serde_json::Value, workers: f64, times: f64) -> (Node, f64) {
        let analyze = self.analyze;
        let str_of = |k: &str| v.get(k).and_then(serde_json::Value::as_str);
        let label = pg_label(v);
        let mut detail = Vec::new();
        let total = num(v.get("Total Cost")).unwrap_or(0.0);
        let loops = num(v.get("Actual Loops")).unwrap_or(1.0);
        let time = num(v.get("Actual Total Time")).unwrap_or(0.0) * loops / workers;
        let gather = matches!(str_of("Node Type"), Some("Gather" | "Gather Merge"));
        let planned = num(v.get("Workers Planned"));
        let launched = num(v.get("Workers Launched"));
        if analyze && loops == 0.0 {
            detail.push("never executed".to_owned());
        } else if analyze {
            detail.push(format!("{time:.2} ms"));
            if let Some(r) = num(v.get("Actual Rows")) {
                detail.push(counted(r, "row"));
            }
            if loops != 1.0 {
                detail.push(counted(loops, "loop"));
            }
            match (launched, planned) {
                (Some(l), Some(p)) if l != p => {
                    detail.push(format!("{} of {}", showplan::rows(l), counted(p, "worker")))
                }
                (Some(l), _) => detail.push(counted(l, "worker")),
                _ => {}
            }
        } else {
            detail.push(format!("cost {total:.1}"));
            if let Some(r) = num(v.get("Plan Rows")) {
                detail.push(format!("~{}", counted(r, "row")));
            }
            if times != 1.0 {
                detail.push(format!("~{}", counted(times, "loop")));
            }
            if let Some(p) = planned {
                detail.push(counted(p, "worker"));
            }
        }
        for key in [
            "Index Cond",
            "Hash Cond",
            "Merge Cond",
            "Join Filter",
            "Filter",
            "Group Key",
            "Sort Key",
        ] {
            match v.get(key) {
                Some(serde_json::Value::String(c)) => detail.push(format!("{key}: {c}")),
                Some(serde_json::Value::Array(items)) => detail.push(format!(
                    "{key}: {}",
                    items
                        .iter()
                        .filter_map(serde_json::Value::as_str)
                        .collect::<Vec<_>>()
                        .join(", ")
                )),
                _ => {}
            }
        }
        // Under a Gather, its workers and the leader run the loops at once.
        let below_workers = match launched {
            Some(l) if analyze && gather => (l + 1.0).max(1.0),
            _ => workers,
        };
        let plans = v.get("Plans").and_then(serde_json::Value::as_array);
        fn relation(p: &serde_json::Value) -> Option<&str> {
            p.get("Parent Relationship")
                .and_then(serde_json::Value::as_str)
        }
        let outer_rows = plans
            .into_iter()
            .flatten()
            .find(|p| relation(p) == Some("Outer"))
            .and_then(|p| num(p.get("Plan Rows")));
        let mut children = Vec::new();
        let mut below = 0.0;
        // A step is an object: anything else in the list is not one.
        for p in plans.into_iter().flatten().filter(|p| p.is_object()) {
            let runs = match (relation(p), str_of("Node Type"), outer_rows) {
                _ if analyze => 1.0,
                (Some("Inner"), Some("Nested Loop"), Some(r)) => times * r.max(0.0),
                (Some("SubPlan"), ..) => times * num(v.get("Plan Rows")).unwrap_or(1.0).max(0.0),
                _ => times,
            };
            let (child, whole) = self.node(p, below_workers, runs);
            // A CTE's time is counted where it is read (below).
            let cte = p
                .get("Subplan Name")
                .and_then(serde_json::Value::as_str)
                .is_some_and(|n| n.starts_with("CTE "));
            if !(analyze && cte) {
                below += whole;
            }
            children.push(child);
        }
        if analyze
            && str_of("Node Type") == Some("CTE Scan")
            && let Some(name) = str_of("CTE Name")
        {
            below += self
                .ctes
                .iter()
                .filter(|(n, _)| n == name)
                .map(|(_, t)| t)
                .sum::<f64>();
        }
        let mine = if analyze { time } else { total * times };
        let node = Node {
            label,
            detail: detail.join(" · "),
            own: (mine - below).max(0.0),
            children,
        };
        (node, mine)
    }
}

/// The most levels a plan tree is drawn with. Postgres and MariaDB plans
/// can't be deeper (`serde_json` reads no more than 128 levels of JSON)
/// and SQL Server's are bounded when read ([`showplan`]); SQLite's rows
/// name their parents, so a plan deeper than this is refused. It bounds
/// the recursion of the readers and of [`draw`].
const MAX_DEPTH: usize = 1000;

/// SQLite's `EXPLAIN QUERY PLAN` rows: (id, parent, _, detail). Rows of
/// another shape are an error; a row that names itself or an ancestor as
/// its parent is drawn once.
fn sqlite_tree(rows: &[Vec<Value>]) -> Result<Vec<Node>, String> {
    use std::collections::{BTreeMap, HashSet};
    /// Depth: [`MAX_DEPTH`] levels.
    fn build(
        by_parent: &BTreeMap<i64, Vec<(i64, String)>>,
        parent: i64,
        depth: usize,
        seen: &mut HashSet<i64>,
    ) -> Result<Vec<Node>, String> {
        let mut out = Vec::new();
        for (id, detail) in by_parent.get(&parent).into_iter().flatten() {
            if !seen.insert(*id) {
                continue;
            }
            if depth > MAX_DEPTH {
                return Err(format!("the plan is more than {MAX_DEPTH} levels deep"));
            }
            out.push(Node {
                label: detail.clone(),
                children: build(by_parent, *id, depth + 1, seen)?,
                ..Node::default()
            });
        }
        Ok(out)
    }
    let int = |v: Option<&Value>| match v {
        Some(Value::Int(i)) => Some(*i),
        Some(v) => v.to_string().parse().ok(),
        None => None,
    };
    let mut by_parent: BTreeMap<i64, Vec<(i64, String)>> = BTreeMap::new();
    for r in rows {
        let (Some(id), Some(parent), Some(detail)) = (int(r.first()), int(r.get(1)), r.get(3))
        else {
            return Err("not a SQLite query plan".into());
        };
        by_parent
            .entry(parent)
            .or_default()
            .push((id, detail.to_string()));
    }
    // The top steps' parent is 0; a step can't be its own ancestor.
    let mut seen = HashSet::from([0]);
    build(&by_parent, 0, 1, &mut seen)
}

/// The heaviest step's own work, to mark it.
fn heaviest(nodes: &[Node]) -> f64 {
    nodes
        .iter()
        .map(|n| n.own.max(heaviest(&n.children)))
        .fold(0.0, f64::max)
}

/// Text from a plan as it may be drawn: no control characters, so none
/// reaches the terminal and a line break can't split a step.
fn clean(s: &str) -> String {
    s.chars().map(crate::ui::printable).collect()
}

/// Draws `nodes` under `prefix`; a single step at the top (`root`) has no
/// branch, the steps under it do. Depth: the readers build no tree deeper
/// than [`MAX_DEPTH`].
fn draw(out: &mut String, nodes: &[Node], prefix: &str, top: f64, root: bool) {
    for (i, n) in nodes.iter().enumerate() {
        let last = i + 1 == nodes.len();
        let (branch, more) = if root && nodes.len() == 1 {
            ("", "")
        } else if last {
            ("└─ ", "   ")
        } else {
            ("├─ ", "│  ")
        };
        let mark = if top > 0.0 && n.own >= top {
            "  ◀ most work"
        } else {
            ""
        };
        let detail = if n.detail.is_empty() {
            String::new()
        } else {
            format!("  ({})", clean(&n.detail))
        };
        let _ = writeln!(out, "{prefix}{branch}{}{detail}{mark}", clean(&n.label));
        draw(out, &n.children, &format!("{prefix}{more}"), top, false);
    }
}

fn tree_text(nodes: &[Node]) -> String {
    let mut out = String::new();
    draw(&mut out, nodes, "", heaviest(nodes), true);
    out.trim_end().to_owned()
}

/// ClickHouse's plan as JSON, with what each index kept and what each
/// step does ([`clickhouse`]).
const CLICKHOUSE_EXPLAIN: &str = "EXPLAIN json = 1, indexes = 1, actions = 1";

/// Whether `sql` is an `EXPLAIN` already (its first word).
fn is_explain(sql: &str, dialect: Dialect) -> bool {
    tablecli_core::tokenize(sql, dialect)
        .into_iter()
        .find(|t| {
            matches!(
                t.kind,
                tablecli_core::TokenKind::Keyword | tablecli_core::TokenKind::Identifier
            )
        })
        .and_then(|t| sql.get(t.range))
        .is_some_and(|w| w.eq_ignore_ascii_case("explain"))
}

/// The `EXPLAIN` statement for `sql` in `dialect`, or `None` when the
/// connection makes the plan itself ([`tablecli_core::Connection::plan`]).
fn explain_sql(dialect: Dialect, sql: &str, analyze: bool) -> Result<Option<String>, String> {
    Ok(Some(match (dialect, analyze) {
        (Dialect::Postgres, false) => format!("EXPLAIN (FORMAT JSON) {sql}"),
        (Dialect::Postgres, true) => format!("EXPLAIN (ANALYZE, FORMAT JSON) {sql}"),
        (Dialect::Sqlite, false) => format!("EXPLAIN QUERY PLAN {sql}"),
        (Dialect::Sqlite, true) => return Err("SQLite has no EXPLAIN ANALYZE".into()),
        (Dialect::MySql, false) => format!("EXPLAIN FORMAT=TREE {sql}"),
        // ClickHouse's EXPLAIN has no ANALYZE (a syntax error on 25.8):
        // said here, before anything is sent.
        (Dialect::ClickHouse, true) => return Err("ClickHouse has no EXPLAIN ANALYZE".into()),
        (Dialect::MySql | Dialect::DuckDb | Dialect::Ansi, true) => {
            format!("EXPLAIN ANALYZE {sql}")
        }
        // An EXPLAIN of the user's own (`EXPLAIN PIPELINE`, `EXPLAIN
        // SYNTAX`) as it is, shown as text.
        (Dialect::ClickHouse, false) if is_explain(sql, dialect) => sql.to_owned(),
        (Dialect::ClickHouse, false) => format!("{CLICKHOUSE_EXPLAIN} {sql}"),
        (Dialect::DuckDb | Dialect::Ansi, false) => format!("EXPLAIN {sql}"),
        // `SET SHOWPLAN_XML ON` (or `STATISTICS XML`) must be a batch of
        // its own around the statement: the adapter does that.
        (Dialect::SqlServer, _) => return Ok(None),
        // The statement with `.explain("…")`, or its command in `{explain:
        // …}`: the reply is a document ([`mongodb`]).
        (Dialect::MongoDb, _) => tablecli_core::mongo::explain_statement(sql, analyze)?,
    }))
}

/// The plan as text from the `EXPLAIN` rows.
fn plan_text(dialect: Dialect, rows: &[Vec<Value>], analyze: bool) -> Result<String, String> {
    match dialect {
        Dialect::Postgres => {
            let json = rows
                .first()
                .and_then(|r| r.first())
                .map(ToString::to_string)
                .ok_or("no plan")?;
            let v: serde_json::Value = serde_json::from_str(&json).map_err(|e| e.to_string())?;
            let root = v
                .get(0)
                .and_then(|p| p.get("Plan"))
                .filter(|p| p.is_object())
                .ok_or("unexpected plan format")?;
            let mut text = tree_text(&[Pg::new(root, analyze).node(root, 1.0, 1.0).0]);
            if let Some(t) = num(v.get(0).and_then(|p| p.get("Execution Time"))) {
                let _ = write!(text, "\n\nExecution time: {t:.2} ms");
            }
            Ok(text)
        }
        Dialect::Sqlite if rows.is_empty() => Err("no plan".into()),
        Dialect::Sqlite => Ok(tree_text(&sqlite_tree(rows)?)),
        // Trees already: the last column of each row, as printed.
        _ => Ok(rows
            .iter()
            .filter_map(|r| r.last().map(ToString::to_string))
            .collect::<Vec<_>>()
            .join("\n")),
    }
}

/// MariaDB's JSON plan as a tree; JSON of another shape indented, as it
/// is.
fn mariadb_text(json: &str, analyze: bool) -> String {
    match mariadb::plan(json, analyze) {
        Some((nodes, notes)) => {
            let mut text = tree_text(&nodes);
            if !notes.is_empty() {
                let _ = write!(text, "\n\n{}", notes.join("\n"));
            }
            text
        }
        None => serde_json::from_str::<serde_json::Value>(json)
            .ok()
            .and_then(|v| serde_json::to_string_pretty(&v).ok())
            .unwrap_or_else(|| json.to_owned()),
    }
}

/// MongoDB's explain reply as a tree, a line above it when a collection
/// is read whole to return few documents and the figures of the whole
/// under it; a reply of another shape indented, as it is.
fn mongodb_text(json: &str, analyze: bool) -> String {
    let Some(plan) = mongodb::plan(json, analyze) else {
        return mongodb::indented(json);
    };
    let mut text = String::new();
    for line in &plan.above {
        let _ = write!(text, "{}\n\n", clean(line));
    }
    text.push_str(&tree_text(&plan.nodes));
    if !plan.notes.is_empty() {
        let _ = write!(text, "\n\n{}", plan.notes.join("\n"));
    }
    text
}

/// ClickHouse's plan of `sql` as a tree, from the JSON `query` returns; as
/// the text `EXPLAIN` prints it, with a line saying why, when the JSON
/// isn't of the shape known or isn't answered (an older server). An error
/// of the text `EXPLAIN` too is the statement's own, and is what is said.
async fn clickhouse_plan(
    conn: &dyn tablecli_core::Connection,
    sql: &str,
    query: &str,
) -> Result<String, String> {
    let why = match tablecli_core::collect_rows(conn, query).await {
        Ok(rows) => {
            // One row and one column, its lines in one string; joined in
            // case a server splits them.
            let json = rows
                .iter()
                .filter_map(|r| r.last().map(ToString::to_string))
                .collect::<Vec<_>>()
                .join("\n");
            if let Some(plan) = clickhouse::plan(&json) {
                let mut text = tree_text(&plan.nodes);
                if !plan.notes.is_empty() {
                    let _ = write!(text, "\n\n{}", plan.notes.join("\n"));
                }
                return Ok(text);
            }
            "its JSON plan isn't of a shape known here".to_owned()
        }
        Err(e) => e.to_string().lines().next().unwrap_or_default().to_owned(),
    };
    let rows = tablecli_core::collect_rows(conn, &format!("EXPLAIN {sql}"))
        .await
        .map_err(|e| e.to_string())?;
    let text = plan_text(Dialect::ClickHouse, &rows, false)?;
    Ok(format!(
        "The plan as ClickHouse prints it ({}):\n\n{text}",
        clean(&why)
    ))
}

/// Runs the `EXPLAIN` for `sql` and returns the plan as text.
async fn fetch_plan(
    conn: &dyn tablecli_core::Connection,
    dialect: Dialect,
    sql: &str,
    analyze: bool,
) -> Result<String, String> {
    let Some(query) = explain_sql(dialect, sql, analyze)? else {
        let docs = conn
            .plan(sql, analyze)
            .await
            .map_err(|e| e.to_string())?
            .ok_or("this connection has no query plans")?;
        return Ok(tree_text(&showplan::nodes(&docs, analyze)?));
    };
    if dialect == Dialect::ClickHouse && query.starts_with(CLICKHOUSE_EXPLAIN) {
        return clickhouse_plan(conn, sql, &query).await;
    }
    if dialect == Dialect::MongoDb {
        // The reply, one row with a column per field, as the document it
        // was.
        let (names, rows) = tablecli_core::collect_columns_and_rows(conn, &query)
            .await
            .map_err(|e| e.to_string())?;
        let row = rows.first().ok_or("no plan")?;
        return Ok(mongodb_text(
            &tablecli_core::row_document(&names, row),
            analyze,
        ));
    }
    match tablecli_core::collect_rows(conn, &query).await {
        Ok(rows) => plan_text(dialect, &rows, analyze),
        // MariaDB refuses FORMAT=TREE (1791) and EXPLAIN ANALYZE (1064).
        Err(e)
            if dialect == Dialect::MySql
                && ["1791", "1064"].iter().any(|c| e.to_string().contains(c)) =>
        {
            // On MariaDB the refusal above is about the form asked for,
            // so what is wrong with the statement is in the second
            // answer. On MySQL the first error is the statement's own.
            let first = e.to_string();
            let mariadb = first.contains("1791") || first.contains("MariaDB");
            let verb = if analyze { "ANALYZE" } else { "EXPLAIN" };
            let rows = tablecli_core::collect_rows(conn, &format!("{verb} FORMAT=JSON {sql}"))
                .await
                .map_err(|second| if mariadb { second.to_string() } else { first })?;
            let json = rows
                .first()
                .and_then(|r| r.first())
                .map(ToString::to_string)
                .ok_or("no plan")?;
            Ok(mariadb_text(&json, analyze))
        }
        Err(e) => Err(e.to_string()),
    }
}

impl App {
    /// `X` / `:explain [analyze]`: the plan of the statement under the
    /// cursor (or the selection's first).
    pub(crate) fn explain(&mut self, analyze: bool) {
        let Some(id) = self.tabs[self.tab].session.or(self.active) else {
            self.status = Some(Outcome::Error("Not connected".into()));
            return;
        };
        let Some(session) = self.sessions.get(id) else {
            return;
        };
        let Some(conn) = session.conn.clone() else {
            self.status = Some(Outcome::Error(format!(
                "{} is not connected",
                session.label
            )));
            return;
        };
        let dialect = session.adapter.info().dialect;
        let Some(sql) = self.tabs[self.tab]
            .editor
            .statements_to_run(dialect)
            .into_iter()
            .next()
        else {
            self.status = Some(Outcome::Error("No statement under the cursor".into()));
            return;
        };
        // ANALYZE runs the statement: reads only.
        if analyze && tablecli_core::read_only_violation(&sql, dialect).is_some() {
            self.status = Some(Outcome::Error(format!(
                "{} runs the statement, so only for reads",
                dialect.analyze_name()
            )));
            return;
        }
        if let Err(e) = explain_sql(dialect, &sql, analyze) {
            self.status = Some(Outcome::Error(e));
            return;
        }
        // The plan runs on the connection's session (with ANALYZE, the
        // statement itself): not in the middle of another tab's run.
        if let Some(why) = self.busy_with(id) {
            self.status = Some(Outcome::Error(format!("Not explained: {why}")));
            return;
        }
        self.take_turn(id, crate::app::Holder::Explain);
        self.status = Some(Outcome::Info("Explaining…".into()));
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let result = fetch_plan(conn.as_ref(), dialect, &sql, analyze).await;
            let _ = tx.send(Msg::Explained {
                session: id,
                analyze,
                result,
            });
        });
    }

    /// A plan from `session` arrived: the overlay, or the error.
    pub(crate) fn on_explained(
        &mut self,
        session: crate::ui::catalog::SessionId,
        analyze: bool,
        result: Result<String, String>,
    ) {
        // Trees (ours, MySQL's, ClickHouse's text) wrap under
        // each step's text; DuckDB draws boxes side by side, and a
        // plugin's plan is of a form not known here: as text.
        let dialect = self.sessions.get(session).map(|s| s.adapter.info().dialect);
        let kind = match dialect {
            Some(Dialect::DuckDb | Dialect::Ansi) | None => crate::app::CellKind::Text,
            Some(_) => crate::app::CellKind::Plan,
        };
        match result {
            Ok(text) => {
                self.status = None;
                self.overlay = Some(Overlay::Cell {
                    title: if analyze { "Plan (analyzed)" } else { "Plan" }.into(),
                    text,
                    scroll: 0,
                    kind,
                    tree: None,
                });
            }
            // On one line: the status bar is one (a server's error can
            // carry a detail or a hint on lines of their own).
            Err(e) => {
                let e = e.split('\n').map(str::trim).collect::<Vec<_>>().join(" ");
                self.status = Some(Outcome::Error(format!("Explain: {e}")));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn postgres_plans_become_trees() {
        let json = r#"[{"Plan": {"Node Type": "Hash Join", "Join Type": "Inner", "Total Cost": 30.0,
            "Plan Rows": 10, "Hash Cond": "(a.id = b.a_id)", "Plans": [
              {"Node Type": "Seq Scan", "Relation Name": "a", "Alias": "a", "Total Cost": 22.0, "Plan Rows": 1000},
              {"Node Type": "Hash", "Total Cost": 5.0, "Plans": [
                {"Node Type": "Index Scan", "Index Name": "b_idx", "Relation Name": "b", "Total Cost": 4.0}]}]}}]"#;
        let text = plan_text(Dialect::Postgres, &[vec![Value::text(json)]], false).expect("plan");
        let lines: Vec<&str> = text.lines().collect();
        assert!(
            lines[0].starts_with(
                "Inner Hash Join  (cost 30.0 · ~10 rows · Hash Cond: (a.id = b.a_id))"
            ),
            "{text}"
        );
        assert!(
            lines[1].starts_with("├─ Seq Scan on a") && lines[1].ends_with("◀ most work"),
            "{text}"
        );
        assert!(
            lines[3].starts_with("   └─ Index Scan using b_idx on b"),
            "{text}"
        );
    }

    /// A step with one step under it, at the top: the steps below it are
    /// still drawn as its children.
    #[test]
    fn a_chain_under_one_root_is_indented() {
        let node = |label: &str, children| Node {
            label: label.into(),
            children,
            ..Node::default()
        };
        let tree = node("Limit", vec![node("Sort", vec![node("Seq Scan", vec![])])]);
        assert_eq!(tree_text(&[tree]), "Limit\n└─ Sort\n   └─ Seq Scan");
    }

    #[test]
    fn sqlite_rows_become_trees() {
        let row = |id: i64, parent: i64, d: &str| {
            vec![
                Value::Int(id),
                Value::Int(parent),
                Value::Int(0),
                Value::text(d),
            ]
        };
        let text = plan_text(
            Dialect::Sqlite,
            &[
                row(2, 0, "SCAN t"),
                row(5, 0, "CORRELATED SCALAR SUBQUERY 1"),
                row(9, 5, "SEARCH u USING INDEX u_idx (id=?)"),
            ],
            false,
        )
        .expect("plan");
        assert_eq!(
            text,
            "├─ SCAN t\n└─ CORRELATED SCALAR SUBQUERY 1\n   └─ SEARCH u USING INDEX u_idx (id=?)"
        );
    }

    #[test]
    fn explain_statements_per_dialect() {
        assert_eq!(
            explain_sql(Dialect::Postgres, "select 1", true),
            Ok(Some("EXPLAIN (ANALYZE, FORMAT JSON) select 1".into()))
        );
        assert!(explain_sql(Dialect::Sqlite, "select 1", true).is_err());
        assert_eq!(
            explain_sql(Dialect::ClickHouse, "select 1", true),
            Err("ClickHouse has no EXPLAIN ANALYZE".into())
        );
        assert_eq!(
            explain_sql(Dialect::ClickHouse, "select 1", false),
            Ok(Some(
                "EXPLAIN json = 1, indexes = 1, actions = 1 select 1".into()
            ))
        );
        // An EXPLAIN the user wrote runs as it is.
        for typed in [
            "EXPLAIN PIPELINE select 1",
            "/* x */ explain syntax select 1",
        ] {
            assert_eq!(
                explain_sql(Dialect::ClickHouse, typed, false),
                Ok(Some(typed.into()))
            );
        }
        assert_eq!(
            explain_sql(Dialect::MySql, "select 1", false),
            Ok(Some("EXPLAIN FORMAT=TREE select 1".into()))
        );
        assert_eq!(explain_sql(Dialect::SqlServer, "select 1", true), Ok(None));
    }

    /// Showplan XML as written by SQL Server 2022 (trimmed).
    #[test]
    fn sql_server_showplans_become_trees() {
        let xml = r#"<?xml version="1.0" encoding="utf-16"?>
<ShowPlanXML xmlns="http://schemas.microsoft.com/sqlserver/2004/07/showplan" Version="1.564">
<BatchSequence><Batch><Statements>
<StmtSimple StatementText="SELECT a.n FROM t a JOIN t b ON b.id = a.n / 10 WHERE a.n &gt; 5"
  StatementType="SELECT" StatementSubTreeCost="0.00673492" StatementEstRows="2">
<QueryPlan CachedPlanSize="24"><MemoryGrantInfo SerialRequiredMemory="0"/>
<RelOp NodeId="0" PhysicalOp="Nested Loops" LogicalOp="Inner Join" EstimateRows="2"
  EstimatedTotalSubtreeCost="0.00673492">
 <OutputList><ColumnReference Table="t" Alias="[a]" Column="n"/></OutputList>
 <RunTimeInformation><RunTimeCountersPerThread Thread="0" ActualRows="2" ActualElapsedms="1"/></RunTimeInformation>
 <NestedLoops Optimized="0">
  <RelOp NodeId="2" PhysicalOp="Clustered Index Scan" LogicalOp="Clustered Index Scan"
    EstimateRows="2" EstimatedTotalSubtreeCost="0.0032842">
   <IndexScan Ordered="0"><Object Database="[db]" Schema="[dbo]" Table="[t]" Index="[pk_t]" Alias="[a]"/>
    <Predicate><ScalarOperator ScalarString="[db].[dbo].[t].[n] as [a].[n]&gt;(5)"/></Predicate>
   </IndexScan>
  </RelOp>
  <RelOp NodeId="3" PhysicalOp="Clustered Index Seek" LogicalOp="Clustered Index Seek"
    EstimateRows="1" EstimatedTotalSubtreeCost="0.0032831">
   <RunTimeInformation><RunTimeCountersPerThread Thread="0" ActualRows="1"/>
    <RunTimeCountersPerThread Thread="1" ActualRows="1"/></RunTimeInformation>
   <IndexScan Ordered="1"><Object Database="[db]" Schema="[dbo]" Table="[t]" Index="[pk_t]" Alias="[b]"/></IndexScan>
  </RelOp>
 </NestedLoops>
</RelOp></QueryPlan></StmtSimple></Statements></Batch></BatchSequence></ShowPlanXML>"#;
        let docs = [xml.to_owned()];
        let text = tree_text(&showplan::nodes(&docs, false).expect("plan"));
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(
            lines[0], "Nested Loops (Inner Join)  (cost 0.00673 · ~2 rows)",
            "{text}"
        );
        assert_eq!(
            lines[1],
            "├─ Clustered Index Scan on [dbo].[t] [a] using [pk_t]  \
             (cost 0.00328 · ~2 rows · where [db].[dbo].[t].[n] as [a].[n]>(5))  ◀ most work",
            "{text}"
        );
        assert!(lines[2].starts_with("└─ Clustered Index Seek on [dbo].[t] [b]"));
        // Several statements: one root each.
        let two = [xml.to_owned(), xml.replace("SELECT\"", "UPDATE\"")];
        let text = tree_text(&showplan::nodes(&two, false).expect("plan"));
        assert!(
            text.starts_with("├─ SELECT  (cost 0.00673 · ~2 rows)\n│  └─ Nested"),
            "{text}"
        );
        assert!(text.contains("\n└─ UPDATE  (cost"), "{text}");
        let text = tree_text(&showplan::nodes(&docs, true).expect("plan"));
        assert!(
            text.contains("Nested Loops (Inner Join)  (2 rows · 1 ms · cost"),
            "{text}"
        );
        assert!(
            text.contains("Seek on [dbo].[t] [b] using [pk_t]  (2 rows · cost"),
            "{text}"
        );
        assert!(showplan::nodes(&["<ShowPlanXML/>".to_owned()], false).is_err());
    }

    /// The shape of a plan tree as drawn, before the notes under it: each
    /// step one level below the one above at most, with its branch (but a
    /// single step at the top), a label, and a figure where `figure` says;
    /// a step marked when `marked` (or two that weigh the same). A server
    /// whose plan format changed fails here. Returns the steps, without
    /// their branches.
    fn assert_tree(text: &str, marked: bool, figure: impl Fn(&str) -> bool) -> Vec<&str> {
        let tree: Vec<&str> = text.split("\n\n").next().unwrap_or("").lines().collect();
        assert!(!tree.is_empty(), "{text}");
        let mut above: Option<usize> = None;
        let mut steps = Vec::new();
        for (i, line) in tree.iter().enumerate() {
            let mut rest = *line;
            let mut depth = 0;
            while let Some(r) = rest.strip_prefix("│  ").or(rest.strip_prefix("   ")) {
                rest = r;
                depth += 1;
            }
            match rest.strip_prefix("├─ ").or(rest.strip_prefix("└─ ")) {
                Some(r) => {
                    rest = r;
                    depth += 1;
                }
                None => assert!(i == 0 && depth == 0, "line {i}: {text}"),
            }
            assert!(depth <= above.map_or(1, |a| a + 1), "line {i}: {text}");
            above = Some(depth);
            assert!(
                !rest.is_empty() && !rest.starts_with('?') && !rest.starts_with(' '),
                "line {i}: {text}"
            );
            assert!(figure(rest), "line {i}: {text}");
            steps.push(rest);
        }
        let marks = tree.iter().filter(|l| l.ends_with("  ◀ most work")).count();
        assert_eq!(marks > 0, marked, "{text}");
        steps
    }

    /// A test SQL Server (`crate::testdb`): a join and a sort, estimated
    /// and actual, as a tree.
    #[cfg(feature = "sqlserver")]
    #[tokio::test]
    async fn explains_on_sqlserver() {
        let Some((_db, conn)) = crate::testdb::sqlserver().await else {
            return;
        };
        let run = |sql: &'static str| {
            let conn = conn.clone();
            async move {
                tablecli_core::collect_rows(conn.as_ref(), sql)
                    .await
                    .expect(sql)
            }
        };
        for sql in [
            "IF OBJECT_ID('plan_child') IS NOT NULL DROP TABLE plan_child",
            "IF OBJECT_ID('plan_parent') IS NOT NULL DROP TABLE plan_parent",
            "CREATE TABLE plan_parent (id INT PRIMARY KEY, name VARCHAR(20))",
            "CREATE TABLE plan_child (id INT PRIMARY KEY, parent_id INT NOT NULL \
             REFERENCES plan_parent(id), note VARCHAR(20))",
            "WITH n AS (SELECT TOP 50 ROW_NUMBER() OVER (ORDER BY (SELECT NULL)) AS i \
             FROM sys.all_objects) INSERT INTO plan_parent SELECT i, CONCAT('p', i) FROM n",
            "WITH n AS (SELECT TOP 2000 ROW_NUMBER() OVER (ORDER BY (SELECT NULL)) AS i \
             FROM sys.all_objects a CROSS JOIN sys.all_objects b) \
             INSERT INTO plan_child SELECT i, 1 + i % 50, CONCAT('n', i % 300) FROM n",
        ] {
            run(sql).await;
        }
        let sql = "SELECT p.name, c.note FROM plan_parent p JOIN plan_child c \
                   ON c.parent_id = p.id ORDER BY c.note DESC";
        for analyze in [false, true] {
            let text = fetch_plan(conn.as_ref(), Dialect::SqlServer, sql, analyze)
                .await
                .expect("plan");
            let steps = assert_tree(&text, true, |s| s.contains("cost "));
            let has = |what: &str| steps.iter().any(|s| s.contains(what));
            assert!(
                has("Join") || has("Nested Loops") || has("Hash Match"),
                "{text}"
            );
            assert!(has("Sort"), "{text}");
            assert!(has("on [dbo].[plan_child]"), "{text}");
            assert_eq!(analyze, text.contains(" ms · cost"), "{text}");
        }
        run("DROP TABLE plan_child").await;
        run("DROP TABLE plan_parent").await;
    }

    /// A test Postgres (`crate::testdb`): a join and a sort, estimated and
    /// analysed, as a tree; and a function's scan named.
    #[cfg(feature = "postgres")]
    #[tokio::test]
    async fn explains_on_postgres() {
        let Some((_db, conn)) = crate::testdb::postgres().await else {
            return;
        };
        let run = |sql: &'static str| {
            let conn = conn.clone();
            async move {
                tablecli_core::collect_rows(conn.as_ref(), sql)
                    .await
                    .expect(sql)
            }
        };
        for sql in [
            "drop table if exists plan_child, plan_parent",
            "create table plan_parent (id int primary key, name text)",
            "create table plan_child (id int primary key, parent_id int not null \
             references plan_parent, note text)",
            "insert into plan_parent select i, 'p' || i from generate_series(1, 50) i",
            "insert into plan_child select i, 1 + i % 50, 'n' || (i % 300) \
             from generate_series(1, 2000) i",
            "analyze plan_parent, plan_child",
        ] {
            run(sql).await;
        }
        let joined = "select p.name, c.note from plan_parent p join plan_child c \
                      on c.parent_id = p.id order by c.note desc";
        let function = "select * from generate_series(1, 100) g join pg_class c on c.oid = g";
        for analyze in [false, true] {
            for sql in [joined, function] {
                let text = fetch_plan(conn.as_ref(), Dialect::Postgres, sql, analyze)
                    .await
                    .expect("plan");
                let steps = assert_tree(&text, true, |s| {
                    if analyze {
                        s.contains(" ms") || s.contains("(never executed")
                    } else {
                        s.contains("  (cost ")
                    }
                });
                let has = |what: &str| steps.iter().any(|s| s.contains(what));
                assert!(has("Join") || has("Nested Loop"), "{text}");
                if sql == joined {
                    assert!(has("Sort") && has("Seq Scan on plan_child c"), "{text}");
                } else {
                    assert!(has("Function Scan on generate_series g"), "{text}");
                }
                assert_eq!(analyze, text.contains("\n\nExecution time: "), "{text}");
            }
        }
        run("drop table plan_child, plan_parent").await;
    }

    /// A test MySQL (`crate::testdb`): `FORMAT=TREE`, shown as is; ANALYZE
    /// adds timings. MariaDB (`TABLECLI_TEST_MYSQL_IMAGE=mariadb:11`): its
    /// JSON plan as a tree, on a join that uses an index and one that
    /// cannot. On both, a join and a sort, estimated and analysed, and the
    /// tree's shape.
    #[cfg(feature = "mysql")]
    #[tokio::test]
    async fn explains_on_mysql() {
        let Some((_db, conn)) = crate::testdb::mysql().await else {
            return;
        };
        let run = |sql: &'static str| {
            let conn = conn.clone();
            async move {
                tablecli_core::collect_rows(conn.as_ref(), sql)
                    .await
                    .expect(sql)
            }
        };
        let version = run("select version()").await;
        let mariadb = version
            .first()
            .and_then(|r| r.first())
            .is_some_and(|v| v.to_string().contains("MariaDB"));
        for sql in [
            "drop table if exists plan_child, plan_parent",
            "create table plan_parent (id int primary key, name varchar(20))",
            "create table plan_child (id int primary key, parent_id int not null, note varchar(20), \
             key parent_idx (parent_id), foreign key (parent_id) references plan_parent (id))",
            "insert into plan_parent with recursive n (i) as \
             (select 1 union all select i + 1 from n where i < 50) \
             select i, concat('p', i) from n",
            "insert into plan_child with recursive n (i) as \
             (select 1 union all select i + 1 from n where i < 500) \
             select i, 1 + i % 50, concat('p', i) from n",
            "analyze table plan_parent, plan_child",
        ] {
            run(sql).await;
        }
        let indexed = "select * from plan_parent p join plan_child c on c.parent_id = p.id \
                       where p.name <> 'z'";
        let unindexed = "select * from plan_parent p join plan_child c on c.note = p.name";
        let sorted = "select p.name, count(*) as n from plan_parent p join plan_child c \
                      on c.parent_id = p.id group by p.name order by n desc";
        for analyze in [false, true] {
            for sql in [indexed, unindexed, sorted] {
                let text = fetch_plan(conn.as_ref(), Dialect::MySql, sql, analyze)
                    .await
                    .expect("plan");
                if mariadb {
                    let steps = assert_tree(&text, true, |_| true);
                    assert!(text.starts_with("select #1"), "{text}");
                    assert!(text.contains("(ALL) on ") || sql == sorted, "{text}");
                    assert_eq!(analyze, text.contains("Execution time:"), "{text}");
                    assert_eq!(analyze, text.contains(" ms · "), "{text}");
                    if sql != sorted {
                        assert_eq!(sql == indexed, text.contains("index lookup"), "{text}");
                    }
                    let has = |what: &str| steps.iter().any(|s| s.contains(what));
                    assert_eq!(sql == sorted, has("sort (filesort)"), "{text}");
                } else {
                    // MySQL's own tree: an arrow a step, four spaces a level.
                    let lines: Vec<&str> = text.lines().collect();
                    assert!(lines[0].starts_with("-> "), "{text}");
                    let mut above = 0;
                    for line in &lines {
                        let indent = line.len() - line.trim_start().len();
                        assert!(indent % 4 == 0 && indent <= above + 4, "{text}");
                        assert!(line.trim_start().starts_with("-> "), "{text}");
                        above = indent;
                    }
                    assert!(text.contains("join"), "{text}");
                    assert_eq!(sql == sorted, lines[0].starts_with("-> Sort"), "{text}");
                    assert_eq!(analyze, text.contains("(actual time="), "{text}");
                }
            }
        }
        // What is wrong with the statement is what is said, on both: not
        // MariaDB's refusal of the form MySQL's plan is first asked in.
        for analyze in [false, true] {
            let err = fetch_plan(
                conn.as_ref(),
                Dialect::MySql,
                "select * from plan_no_such_table",
                analyze,
            )
            .await
            .expect_err("no such table");
            assert!(err.contains("plan_no_such_table"), "{err}");
        }
        run("drop table plan_child, plan_parent").await;
    }
    /// A test ClickHouse (`crate::testdb`): the JSON plan as a tree, each
    /// read with the granules and parts its indexes leave; an `EXPLAIN
    /// PIPELINE` typed as it comes; the server has no `EXPLAIN ANALYZE`,
    /// which is why it isn't sent.
    #[cfg(feature = "clickhouse")]
    #[tokio::test]
    async fn explains_on_clickhouse() {
        let Some((_db, conn)) = crate::testdb::clickhouse().await else {
            return;
        };
        let run = |sql: &'static str| {
            let conn = conn.clone();
            async move { tablecli_core::collect_rows(conn.as_ref(), sql).await }
        };
        for sql in [
            "DROP TABLE IF EXISTS plan_orders",
            "DROP TABLE IF EXISTS plan_customers",
            "CREATE TABLE plan_customers (id UInt32, city String) ENGINE = MergeTree ORDER BY id",
            "CREATE TABLE plan_orders (id UInt32, customer_id UInt32, total Float64, \
             INDEX total_idx total TYPE minmax GRANULARITY 1) \
             ENGINE = MergeTree PARTITION BY id % 4 ORDER BY id \
             SETTINGS index_granularity = 64",
            "INSERT INTO plan_customers SELECT number, toString(number % 5) FROM numbers(200)",
            "INSERT INTO plan_orders SELECT number, number % 200, number % 97 FROM numbers(2000)",
        ] {
            run(sql).await.expect(sql);
        }
        // A filter on the sorting key: the read keeps few granules.
        let filtered = "SELECT * FROM plan_orders WHERE id < 100 AND total > 95";
        let text = fetch_plan(conn.as_ref(), Dialect::ClickHouse, filtered, false)
            .await
            .expect("plan");
        let steps = assert_tree(&text, true, |_| true);
        let read = steps
            .iter()
            .find(|s| s.starts_with("ReadFromMergeTree (default.plan_orders)"))
            .unwrap_or_else(|| panic!("a read in\n{text}"));
        // 2000 rows in 4 partitions of 500, 8 granules of 64 rows each.
        assert!(
            read.contains("of 32 granules") && read.contains("of 4 parts"),
            "{text}"
        );
        assert!(!read.contains("32 of 32 granules"), "{text}");
        assert!(
            steps
                .iter()
                .any(|s| s.starts_with("PrimaryKey index (id)  (id in ")),
            "{text}"
        );
        assert!(
            steps.iter().any(|s| s.starts_with("Skip index total_idx")),
            "{text}"
        );
        assert!(text.ends_with(clickhouse::GRANULES), "{text}");
        // A join, an aggregation and a sort.
        let joined = "SELECT c.city, sum(o.total) AS spent FROM plan_customers c \
                   JOIN plan_orders o ON o.customer_id = c.id GROUP BY c.city ORDER BY spent DESC";
        let text = fetch_plan(conn.as_ref(), Dialect::ClickHouse, joined, false)
            .await
            .expect("plan");
        let steps = assert_tree(&text, true, |_| true);
        let has = |what: &str| steps.iter().any(|s| s.starts_with(what));
        assert!(has("Join  (INNER ALL"), "{text}");
        assert!(has("Aggregating  (by city · sum(total))"), "{text}");
        assert!(
            has("Sorting (Sorting for ORDER BY)  (order by sum(total) DESC"),
            "{text}"
        );
        assert!(has("ReadFromMergeTree (default.plan_customers)"), "{text}");
        // An EXPLAIN of the user's own, as ClickHouse prints it.
        let pipeline = "EXPLAIN PIPELINE SELECT sum(total) FROM plan_orders";
        let text = fetch_plan(conn.as_ref(), Dialect::ClickHouse, pipeline, false)
            .await
            .expect("pipeline");
        assert!(!text.contains("├─") && text.contains("MergeTree"), "{text}");
        // The statement's own error, once.
        let err = fetch_plan(
            conn.as_ref(),
            Dialect::ClickHouse,
            "SELECT * FROM plan_no_such_table",
            false,
        )
        .await
        .expect_err("no such table");
        assert!(err.contains("plan_no_such_table"), "{err}");
        assert_eq!(
            fetch_plan(conn.as_ref(), Dialect::ClickHouse, joined, true).await,
            Err("ClickHouse has no EXPLAIN ANALYZE".into())
        );
        // Should a server learn it, this says so.
        let analyze = run("EXPLAIN ANALYZE SELECT 1").await;
        assert!(analyze.is_err(), "{analyze:?}");
        run("DROP TABLE plan_orders").await.expect("drop");
        run("DROP TABLE plan_customers").await.expect("drop");
    }

    /// A connection to an in-process database.
    async fn local(
        adapter: &dyn tablecli_core::Adapter,
        target: &str,
        setup: &[&str],
    ) -> std::sync::Arc<dyn tablecli_core::Connection> {
        let parsed = adapter.parse_target(target).expect("target");
        let config =
            tablecli_core::ConnectConfig::new(adapter.options(), parsed.values, parsed.secrets)
                .expect("config");
        let conn = adapter.connect(config).await.expect("connect");
        for sql in setup {
            tablecli_core::collect_rows(conn.as_ref(), sql)
                .await
                .expect(sql);
        }
        conn
    }

    /// Real SQLite: a search by index, and a join and a sort as a tree;
    /// no ANALYZE.
    #[cfg(feature = "sqlite")]
    #[tokio::test]
    async fn explains_on_sqlite() {
        let adapter = crate::registry::by_id("sqlite").expect("sqlite");
        let conn = local(
            adapter,
            "sqlite::memory:",
            &[
                "create table t(id integer primary key, n int)",
                "create index t_n on t(n)",
                "create table u(id integer primary key, t_id int references t, note text)",
            ],
        )
        .await;
        let text = fetch_plan(
            conn.as_ref(),
            Dialect::Sqlite,
            "select * from t where n = 3",
            false,
        )
        .await
        .expect("plan");
        assert_eq!(text, "SEARCH t USING COVERING INDEX t_n (n=?)");
        let sql = "select t.n, u.note from t join u on u.t_id = t.id order by u.note desc";
        let text = fetch_plan(conn.as_ref(), Dialect::Sqlite, sql, false)
            .await
            .expect("plan");
        let steps = assert_tree(&text, false, |_| true);
        let has = |what: &str| steps.iter().any(|s| s.starts_with(what));
        assert!(
            has("SCAN u") && has("SEARCH t USING INTEGER PRIMARY KEY"),
            "{text}"
        );
        assert!(has("USE TEMP B-TREE FOR ORDER BY"), "{text}");
        assert_eq!(
            fetch_plan(conn.as_ref(), Dialect::Sqlite, sql, true).await,
            Err("SQLite has no EXPLAIN ANALYZE".into())
        );
    }

    /// Real DuckDB (the bundled one): a join and a sort, estimated and
    /// analysed, shown as DuckDB draws them.
    #[cfg(any(feature = "duckdb", feature = "duckdb-plugin"))]
    #[tokio::test]
    async fn explains_on_duckdb() {
        static DUCKDB: tablecli_duckdb::DuckDbAdapter = tablecli_duckdb::DuckDbAdapter;
        let conn = local(
            &DUCKDB,
            "duckdb:",
            &[
                "create table t (id integer primary key, n integer)",
                "create table u (id integer primary key, t_id integer, note text)",
                "insert into t select i, i % 7 from range(1, 201) r(i)",
                "insert into u select i, 1 + i % 200, 'n' || (i % 30) from range(1, 2001) r(i)",
            ],
        )
        .await;
        let sql = "select t.n, u.note from t join u on u.t_id = t.id order by u.note desc";
        for analyze in [false, true] {
            let q = explain_sql(Dialect::DuckDb, sql, analyze)
                .expect("sql")
                .expect("a statement");
            let rows = tablecli_core::collect_rows(conn.as_ref(), &q)
                .await
                .expect("explain");
            let text = fetch_plan(conn.as_ref(), Dialect::DuckDb, sql, analyze)
                .await
                .expect("plan");
            // The plan column as it came: the same boxes as a second
            // run's (whose times, and their units, differ), the sort above
            // the join.
            let plan = rows[0].last().expect("a column").to_string();
            let boxes = |t: &str| -> Vec<String> {
                t.lines()
                    .map(|l| {
                        l.chars()
                            .filter(|c| ('\u{2500}'..='\u{257f}').contains(c))
                            .collect()
                    })
                    .collect()
            };
            assert_eq!(boxes(&text), boxes(&plan), "{text}");
            let sort = text.find("Order By").expect("a sort");
            let join = text.find("Hash Join").expect("a join");
            assert!(sort < join, "{text}");
            assert!(text.contains("╭─"), "{text}");
            assert_eq!(analyze, text.contains("Total Time:"), "{text}");
        }
    }
}
