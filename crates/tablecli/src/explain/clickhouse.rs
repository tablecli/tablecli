//! ClickHouse's JSON plans (`EXPLAIN json = 1, indexes = 1, actions = 1`)
//! as plan steps.
//!
//! Each step is its `Node Type` and `Description`, as ClickHouse's text
//! `EXPLAIN` names it (`ReadFromMergeTree (default.events)`), with what
//! `actions = 1` says of it: a join's kind, algorithm and clauses, an
//! aggregation's keys and functions, a sort's columns, a limit, a filter.
//! The plan has no costs and no row estimates: what it has is what a read
//! of a MergeTree table leaves to read, so a read step shows the granules
//! and parts it reads against the table's, and has a step under it for
//! each index ClickHouse applied, in the order it applied them (MinMax,
//! Partition, PrimaryKey, then the skip indexes), each with its condition
//! and what it kept. The read with the most granules is marked.
//!
//! A plan of another shape (no `Plan`, a step without `Node Type`) is not
//! read: the caller shows the text plan instead. Members not known here
//! are left out. Column names lose the `__table1.` ClickHouse's analyzer
//! puts before them. Strings from the plan are data: they go through
//! [`super::clean`] when drawn.
//!
//! Depth: `serde_json` refuses JSON nested deeper than 128 levels, which
//! bounds the recursion here.

use serde_json::Value as Json;

use super::Node;
use super::showplan::counted;

/// A plan read: its steps, and the notes under them.
#[derive(Debug)]
pub(super) struct Plan {
    pub(super) nodes: Vec<Node>,
    pub(super) notes: Vec<String>,
}

/// The note under a plan whose reads show granules.
pub(super) const GRANULES: &str = "ClickHouse's plan has no costs: a read shows the granules \
     (blocks of index_granularity rows, 8192 by default) and the parts its indexes leave it to \
     read, of the table's. What a query really read is in system.query_log once it has run.";

/// The plan in `json`, or `None` when it isn't of the shape known here.
pub(super) fn plan(json: &str) -> Option<Plan> {
    let v: Json = serde_json::from_str(json).ok()?;
    let roots = v.as_array()?;
    let mut nodes = Vec::new();
    let mut granules = false;
    for r in roots {
        let p = r.get("Plan").filter(|p| p.is_object())?;
        nodes.push(step(p, &mut granules)?);
    }
    if nodes.is_empty() {
        return None;
    }
    let notes = if granules {
        vec![GRANULES.to_owned()]
    } else {
        Vec::new()
    };
    Some(Plan { nodes, notes })
}

/// `name` without the `__tableN.` the analyzer puts before columns.
fn unqualified(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find("__table") {
        out.push_str(&rest[..i]);
        let after = &rest[i + "__table".len()..];
        let digits = after.len() - after.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        match after[digits..].strip_prefix('.') {
            Some(tail) if digits > 0 => rest = tail,
            _ => {
                out.push_str("__table");
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

fn text<'a>(v: &'a Json, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Json::as_str)
}

fn number(v: &Json, key: &str) -> Option<f64> {
    v.get(key).and_then(Json::as_f64)
}

/// The strings of the list at `key`, joined.
fn names(v: &Json, key: &str) -> Option<String> {
    let list: Vec<String> = v
        .get(key)?
        .as_array()?
        .iter()
        .filter_map(Json::as_str)
        .map(unqualified)
        .collect();
    (!list.is_empty()).then(|| list.join(", "))
}

/// `s` without brackets around the whole of it (`(id in [1, 5])`), but
/// not those of `(a) and (b)`. Square brackets count as round ones: an
/// interval closes with either (`[19754, +Inf)`).
fn unbracketed(s: &str) -> &str {
    let s = s.trim();
    let Some(inner) = s.strip_prefix('(').and_then(|r| r.strip_suffix(')')) else {
        return s;
    };
    let mut depth = 0usize;
    for c in inner.chars() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' if depth == 0 => return s,
            ')' | ']' => depth -= 1,
            _ => {}
        }
    }
    if depth == 0 { inner } else { s }
}

/// A step's description as the text plan has it, without the brackets
/// ClickHouse puts around one made of several (`(WHERE + Projection)`) and
/// without an empty last part (`Before GROUP BY + `).
fn description(v: &Json) -> Option<String> {
    let d = unbracketed(text(v, "Description")?);
    let d = d.trim_end_matches([' ', '+']).trim();
    (!d.is_empty()).then(|| d.to_owned())
}

/// One step and those under it; `None` when one of them has no type.
/// `granules` is set when a read says what it reads.
fn step(v: &Json, granules: &mut bool) -> Option<Node> {
    let kind = text(v, "Node Type")?;
    let label = match description(v) {
        Some(d) => format!("{kind} ({d})"),
        None => kind.to_owned(),
    };
    let mut detail = Vec::new();
    if kind.contains("Join") {
        let how: Vec<&str> = ["Type", "Strictness"]
            .iter()
            .filter_map(|k| text(v, k))
            .collect();
        if !how.is_empty() {
            detail.push(how.join(" "));
        }
        if let Some(a) = text(v, "Algorithm") {
            detail.push(a.to_owned());
        }
        if let Some(c) = text(v, "Clauses") {
            detail.push(format!("on {}", unqualified(c)));
        }
    }
    if let Some(keys) = names(v, "Keys") {
        detail.push(format!("by {keys}"));
    }
    if let Some(list) = v.get("Aggregates").and_then(Json::as_array) {
        let aggregates: Vec<String> = list
            .iter()
            .filter_map(|a| text(a, "Name"))
            .map(unqualified)
            .collect();
        if !aggregates.is_empty() {
            detail.push(aggregates.join(", "));
        }
    }
    if let Some(list) = v.get("Sort Description").and_then(Json::as_array) {
        let columns: Vec<String> = list
            .iter()
            .filter_map(|c| {
                let name = unqualified(text(c, "Column")?);
                let desc = c.get("Ascending").and_then(Json::as_bool) == Some(false);
                Some(if desc { format!("{name} DESC") } else { name })
            })
            .collect();
        if !columns.is_empty() {
            detail.push(format!("order by {}", columns.join(", ")));
        }
    }
    if let Some(n) = number(v, "Limit") {
        detail.push(format!("limit {}", super::showplan::rows(n)));
    }
    if let Some(n) = number(v, "Offset").filter(|n| *n > 0.0) {
        detail.push(format!("offset {}", super::showplan::rows(n)));
    }
    if let Some(f) = text(v, "Filter Column") {
        detail.push(format!("filter {}", unqualified(f)));
    }
    if let Some(f) = v
        .get("Prewhere info")
        .and_then(|p| p.get("Prewhere filter"))
        .and_then(|p| text(p, "Prewhere filter column"))
    {
        detail.push(format!("prewhere {}", unqualified(f)));
    }
    if let Some(r) = text(v, "Read Type").filter(|r| *r != "Default") {
        detail.push(format!("read {r}"));
    }
    let indexes: Vec<&Json> = v
        .get("Indexes")
        .and_then(Json::as_array)
        .into_iter()
        .flatten()
        .filter(|i| i.is_object())
        .collect();
    // What the read reads: after every index (its own figures, or the
    // last index's), of what the first one started from.
    let read_granules = number(v, "Granules")
        .or_else(|| indexes.last().and_then(|i| number(i, "Selected Granules")));
    let read_parts =
        number(v, "Parts").or_else(|| indexes.last().and_then(|i| number(i, "Selected Parts")));
    let first = indexes.first();
    let all_granules = first.and_then(|i| number(i, "Initial Granules"));
    let all_parts = first.and_then(|i| number(i, "Initial Parts"));
    // A read's figures come first: they are what it is about.
    let mut figures = Vec::new();
    let mut own = 0.0;
    if let Some(g) = read_granules {
        *granules = true;
        own = g;
        figures.push(of(g, all_granules, "granule"));
    }
    if let Some(p) = read_parts {
        figures.push(of(p, all_parts, "part"));
    }
    figures.extend(detail);
    let detail = figures;
    let mut children: Vec<Node> = indexes.into_iter().map(index).collect();
    for p in v
        .get("Plans")
        .and_then(Json::as_array)
        .into_iter()
        .flatten()
        .filter(|p| p.is_object())
    {
        children.push(step(p, granules)?);
    }
    Some(Node {
        label,
        detail: detail.join(" · "),
        own,
        children,
    })
}

/// `4 of 51 granules (8%)`, or `4 granules` when the whole isn't known.
fn of(n: f64, whole: Option<f64>, what: &str) -> String {
    match whole {
        Some(w) if w > 0.0 => {
            let share = (n / w * 100.0).clamp(0.0, 100.0);
            let share = if share > 0.0 && share < 1.0 {
                "<1".to_owned()
            } else {
                format!("{share:.0}")
            };
            format!(
                "{} of {} ({share}%)",
                super::showplan::rows(n),
                counted(w, what)
            )
        }
        Some(w) => format!("{} of {}", super::showplan::rows(n), counted(w, what)),
        None => counted(n, what),
    }
}

/// An index ClickHouse applied to a read: its kind and keys (a skip
/// index's name and type), its condition and what it kept.
fn index(i: &Json) -> Node {
    let mut label = text(i, "Type").map_or_else(|| "Index".to_owned(), |t| format!("{t} index"));
    if let Some(name) = text(i, "Name") {
        label.push(' ');
        label.push_str(name);
    }
    if let Some(keys) = names(i, "Keys") {
        label.push_str(&format!(" ({keys})"));
    } else if let Some(d) = text(i, "Description") {
        label.push_str(&format!(" ({d})"));
    }
    let mut detail = Vec::new();
    match text(i, "Condition") {
        Some("true") => detail.push("no condition on it".to_owned()),
        Some(c) => detail.push(unqualified(unbracketed(c))),
        None => {}
    }
    if let Some(g) = number(i, "Selected Granules") {
        detail.push(format!(
            "keeps {}",
            of(g, number(i, "Initial Granules"), "granule")
        ));
    }
    if let Some(p) = number(i, "Selected Parts") {
        detail.push(of(p, number(i, "Initial Parts"), "part"));
    }
    Node {
        label,
        detail: detail.join(" · "),
        ..Node::default()
    }
}

#[cfg(test)]
mod tests {
    use super::super::tree_text;
    use super::*;

    const PRIMARY_KEY: &str = include_str!("clickhouse_plans/25.8-primarykey.json");
    const JOIN: &str = include_str!("clickhouse_plans/25.8-join.json");
    const AGGREGATE: &str = include_str!("clickhouse_plans/25.8-aggregate.json");
    const SKIP_INDEX: &str = include_str!("clickhouse_plans/25.8-skipindex.json");

    fn drawn(json: &str) -> String {
        tree_text(&plan(json).expect("a plan").nodes)
    }

    /// A read of a partitioned MergeTree table with a condition on its
    /// sorting key: each index, and what the read is left with.
    #[test]
    fn a_read_by_the_primary_key_shows_its_granules() {
        let p = plan(PRIMARY_KEY).expect("a plan");
        assert_eq!(p.notes, [GRANULES]);
        let text = tree_text(&p.nodes);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(
            lines[0], "Expression (Project names + Projection)",
            "{text}"
        );
        let read = lines
            .iter()
            .find(|l| l.contains("ReadFromMergeTree (default.ev)"))
            .expect("the read");
        assert!(
            read.ends_with(
                "(4 of 78 granules (5%) · 2 of 3 parts (67%) · prewhere \
                 and(greaterOrEquals(d, '2024-02-01'_String), less(id, 300_UInt16)))  ◀ most work"
            ),
            "{text}"
        );
        for index in [
            "MinMax index (d)  (d in [19754, +Inf) · keeps 51 of 78 granules (65%) · 2 of 3 parts",
            "Partition index (toYYYYMM(d))  (toYYYYMM(d) in [202402, +Inf) · keeps 51 of 51",
            "PrimaryKey index (id)  (id in (-Inf, 299] · keeps 4 of 51 granules (8%) · 2 of 2",
        ] {
            assert!(text.contains(index), "{index} in\n{text}");
        }
        // In the order ClickHouse applied them, before the read's inputs.
        let at = |s: &str| text.find(s).expect(s);
        assert!(at("MinMax index") < at("Partition index"));
        assert!(at("Partition index") < at("PrimaryKey index"));
        assert!(!text.contains("__table"), "{text}");
    }

    /// A join under an aggregation and a sort with a limit: each says
    /// what it does; both reads are drawn, the larger marked.
    #[test]
    fn a_join_says_its_kind_and_clauses() {
        let text = drawn(JOIN);
        assert!(
            text.contains(
                "Join  (INNER ALL · ConcurrentHashJoin · on [(_CAST(modulo(id, 200_UInt8), \
                 'UInt32'_String)) = (id)])"
            ),
            "{text}"
        );
        assert!(
            text.contains("Aggregating  (by city · count(), sum(v))"),
            "{text}"
        );
        assert!(
            text.contains("Sorting (Sorting for ORDER BY)  (order by sum(v) DESC · limit 3)"),
            "{text}"
        );
        assert!(
            text.contains("prewhere notEquals(city, '1'_String)"),
            "{text}"
        );
        let marked: Vec<&str> = text.lines().filter(|l| l.ends_with("most work")).collect();
        assert_eq!(marked.len(), 1, "{text}");
        assert!(
            marked[0].contains("ReadFromMergeTree (default.ev)"),
            "{text}"
        );
        assert!(text.contains("ReadFromMergeTree (default.cu)"), "{text}");
        assert!(text.contains("Expression (Before GROUP BY)"), "{text}");
    }

    /// An aggregation over the whole table: every index kept everything.
    #[test]
    fn an_aggregate_reads_the_whole_table() {
        let text = drawn(AGGREGATE);
        assert!(text.contains("Aggregating  (by k · avg(v))"), "{text}");
        assert!(
            text.contains("(78 of 78 granules (100%) · 3 of 3 parts (100%))"),
            "{text}"
        );
        assert!(
            text.contains("PrimaryKey index  (no condition on it · keeps 78 of 78"),
            "{text}"
        );
    }

    /// A skip index: its name and type, and the granules it skipped.
    #[test]
    fn a_skip_index_says_what_it_skipped() {
        let text = drawn(SKIP_INDEX);
        assert!(
            text.contains(
                "Skip index k_idx (bloom_filter GRANULARITY 1)  (keeps 38 of 78 granules (49%)"
            ),
            "{text}"
        );
        assert!(
            text.contains("Filter (WHERE + Change column names"),
            "{text}"
        );
        assert!(text.contains("filter equals(k, '5'_String)"), "{text}");
        assert!(
            text.contains("(38 of 78 granules (49%) · 3 of 3 parts"),
            "{text}"
        );
    }

    /// JSON of another shape is not read; a plan without reads of a
    /// MergeTree table has no note and no mark.
    #[test]
    fn plans_of_another_shape_are_not_read() {
        for json in [
            "",
            "not json",
            "{}",
            "[]",
            r#"[{"Plan": 1}]"#,
            r#"{"Plan": {"Node Type": "Expression"}}"#,
            r#"[{"Plan": {"Description": "no type"}}]"#,
            r#"[{"Plan": {"Node Type": "A", "Plans": [{"Node Type": 3}]}}]"#,
        ] {
            assert!(plan(json).is_none(), "{json}");
        }
        let p = plan(
            r#"[{"Plan": {"Node Type": "Expression", "Description": "()", "Plans": [
            {"Node Type": "ReadFromSystemNumbers", "Indexes": [7, {"Selected Granules": "x"}],
             "Plans": "none", "Limit": "x", "Keys": [1, null]}, 3]}}]"#,
        )
        .expect("a plan");
        assert!(p.notes.is_empty());
        assert_eq!(
            tree_text(&p.nodes),
            "Expression\n└─ ReadFromSystemNumbers\n   └─ Index"
        );
    }

    #[test]
    fn table_prefixes_go() {
        assert_eq!(unqualified("sum(__table1.v)"), "sum(v)");
        assert_eq!(unqualified("__table12.a = __table2.b"), "a = b");
        assert_eq!(unqualified("__tablex.a __table"), "__tablex.a __table");
        assert_eq!(unqualified("__table1"), "__table1");
        assert_eq!(unbracketed("(id in [1, 5])"), "id in [1, 5]");
        assert_eq!(unbracketed("(a) and (b)"), "(a) and (b)");
        assert_eq!(unbracketed("((a) and (b))"), "(a) and (b)");
        assert_eq!(unbracketed("(a"), "(a");
        assert_eq!(unbracketed("(d in [1, +Inf))"), "d in [1, +Inf)");
        assert_eq!(unbracketed("()"), "");
    }
}
