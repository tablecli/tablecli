//! MariaDB's JSON plans (`EXPLAIN FORMAT=JSON`, `ANALYZE FORMAT=JSON`) as
//! plan steps.
//!
//! The reader follows what MariaDB 10.6, 10.11, 11.4 and 13.1 write, and
//! stays tolerant of what it hasn't seen:
//!
//! - 10.6 writes the tables of a join as repeated `"table"` members of one
//!   object; 10.11 and later put them in a `"nested_loop"` list. The
//!   JSON is read into [`J`], which keeps members in order and keeps
//!   repeated names (a `serde_json::Value` keeps only the last), and both
//!   shapes become the same join step.
//! - `cost` and `loops` appear in 11.0; the analysed members start with
//!   `r_` (`r_rows`, `r_loops`, `r_total_time_ms`, `r_table_time_ms`, …).
//!   Each figure is shown when the server gives it.
//! - A member not known here becomes a step under its own name when it is
//!   an object or a list, and a figure (`name value`) when it is a value.
//!
//! Strings from the plan (tables, conditions, unknown members) are data:
//! control characters go through [`crate::ui::printable`] so that none of
//! them reaches the terminal, and a line break can't split a step.
//!
//! Depth: `serde_json` refuses JSON nested deeper than 128 levels, so [`J`]
//! and the steps built from it, each one level of the JSON at most, are no
//! deeper than that; the recursive functions here are bounded by it.

use std::fmt::{self, Write as _};

use serde::de::{Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};

use super::Node;
use super::showplan::{cost, counted, rows};

/// A JSON value that keeps an object's members in order, repeated names
/// included.
#[derive(Debug)]
pub(super) enum J {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<J>),
    Obj(Vec<(String, J)>),
}

impl<'de> Deserialize<'de> for J {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = J;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("JSON")
            }
            fn visit_bool<E>(self, b: bool) -> Result<J, E> {
                Ok(J::Bool(b))
            }
            fn visit_i64<E>(self, n: i64) -> Result<J, E> {
                Ok(J::Num(n as f64))
            }
            fn visit_u64<E>(self, n: u64) -> Result<J, E> {
                Ok(J::Num(n as f64))
            }
            fn visit_f64<E>(self, n: f64) -> Result<J, E> {
                Ok(J::Num(n))
            }
            fn visit_str<E>(self, s: &str) -> Result<J, E> {
                Ok(J::Str(s.to_owned()))
            }
            fn visit_string<E>(self, s: String) -> Result<J, E> {
                Ok(J::Str(s))
            }
            fn visit_unit<E>(self) -> Result<J, E> {
                Ok(J::Null)
            }
            fn visit_none<E>(self) -> Result<J, E> {
                Ok(J::Null)
            }
            fn visit_some<D: Deserializer<'de>>(self, d: D) -> Result<J, D::Error> {
                J::deserialize(d)
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<J, A::Error> {
                let mut items = Vec::new();
                while let Some(item) = seq.next_element()? {
                    items.push(item);
                }
                Ok(J::Arr(items))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<J, A::Error> {
                let mut members = Vec::new();
                while let Some(member) = map.next_entry::<String, J>()? {
                    members.push(member);
                }
                Ok(J::Obj(members))
            }
        }
        d.deserialize_any(V)
    }
}

impl J {
    pub(super) fn members(&self) -> &[(String, J)] {
        match self {
            J::Obj(m) => m,
            _ => &[],
        }
    }

    /// The first member named `k`.
    pub(super) fn get(&self, k: &str) -> Option<&J> {
        self.members().iter().find(|(n, _)| n == k).map(|(_, v)| v)
    }

    fn num(&self, k: &str) -> Option<f64> {
        match self.get(k) {
            Some(J::Num(n)) => Some(*n),
            _ => None,
        }
    }

    fn str(&self, k: &str) -> Option<String> {
        match self.get(k) {
            Some(J::Str(s)) => Some(clean(s)),
            _ => None,
        }
    }

    /// A list of strings (`ref`, `used_key_parts`).
    fn strs(&self, k: &str) -> Vec<String> {
        match self.get(k) {
            Some(J::Arr(items)) => items
                .iter()
                .filter_map(|i| match i {
                    J::Str(s) => Some(clean(s)),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        }
    }

    /// A value as text; `None` for an object, or a list holding one.
    fn scalar(&self) -> Option<String> {
        match self {
            J::Null => Some("null".into()),
            J::Bool(b) => Some(b.to_string()),
            J::Num(n) => Some(rows(*n)),
            J::Str(s) => Some(clean(s)),
            J::Arr(items) => items
                .iter()
                .map(J::scalar)
                .collect::<Option<Vec<_>>>()
                .map(|v| v.join(", ")),
            J::Obj(_) => None,
        }
    }
}

/// Text from the plan as it may be shown: no control characters.
fn clean(s: &str) -> String {
    s.chars().map(crate::ui::printable).collect()
}

/// Members read for the figures and labels of any step.
const FIGURES: &[&str] = &[
    "select_id",
    "operation",
    "table_name",
    "access_type",
    "key",
    "used_key_parts",
    "ref",
    "using_index",
    "cost",
    "rows",
    "loops",
    "filtered",
    "r_rows",
    "r_loops",
    "r_filtered",
    "r_output_rows",
    "r_total_time_ms",
    "r_table_time_ms",
    "r_other_time_ms",
    "r_unpack_time_ms",
    "sort_key",
    "index_condition",
    "attached_condition",
    "having_condition",
    "join_type",
    "buffer_type",
    "buffer_size",
    "state",
    "r_hit_ratio",
    "r_limit",
    "unique",
];

/// Members known and left out: the keys the optimizer considered and the
/// length used, page counts, buffer sizes and sort modes, how often the
/// engine read a table (`r_table_loops`), and the finer
/// filtered shares (`r_icp_filtered`, `r_total_filtered`): detail that
/// would crowd the line without telling where the work is.
const HIDDEN: &[&str] = &[
    "possible_keys",
    "key_length",
    "r_engine_stats",
    "r_buffer_size",
    "r_sort_mode",
    "r_used_priority_queue",
    "r_icp_filtered",
    "r_index_rows",
    "r_total_filtered",
    "r_effective_rows",
    "r_table_loops",
    "query_optimization",
];

/// Members whose items (or, for an object, members) are steps of the step
/// holding them, without a step of their own.
const TRANSPARENT: &[&str] = &["subqueries", "query_specifications", "sorts"];

/// Members that are one table of a join, repeated in older servers.
const JOINED: &[&str] = &["table", "block-nl-join"];

/// One plan step before the heaviest is chosen.
struct Step {
    label: String,
    detail: Vec<String>,
    /// Own and whole (with what is below) time, cost and expected reads.
    time: (f64, f64),
    cost: (f64, f64),
    reads: f64,
    /// Expected rows, the share kept, and loops when the server gives
    /// them: for a join to count a table's reads.
    expected: Option<(f64, f64, Option<f64>)>,
    children: Vec<Step>,
}

/// What the step is in words, MariaDB's term beside it.
fn access(t: &str) -> String {
    let words = match t {
        "ALL" => "full table scan",
        "index" => "full index scan",
        "range" => "index range scan",
        "ref" => "index lookup",
        "eq_ref" => "unique index lookup",
        "ref_or_null" => "index lookup with NULL",
        "const" => "single row by key",
        "system" => "single-row table",
        "index_merge" => "index merge",
        "fulltext" => "full-text index",
        "unique_subquery" => "unique subquery lookup",
        "index_subquery" => "subquery index lookup",
        "hash_ALL" => "hash join, full scan",
        "hash_index" => "hash join, index scan",
        "hash_range" => "hash join, range scan",
        "hash_index_merge" => "hash join, index merge",
        _ => return t.to_owned(),
    };
    format!("{words} ({t})")
}

fn label(name: &str, v: &J, subquery: bool) -> String {
    let id = v.num("select_id").map(rows);
    let mut label = match name {
        "query_block" => {
            let what = if subquery { "subquery" } else { "select" };
            id.map_or_else(|| what.to_owned(), |id| format!("{what} #{id}"))
        }
        // No table at all, and the server says why ("No tables used",
        // "Impossible WHERE"): its words are the step.
        "table" if only_a_message(v) => v.str("message").unwrap_or_default(),
        "table" => {
            let mut l = v
                .str("access_type")
                .map_or_else(|| "table".to_owned(), |a| access(&a));
            if let Some(t) = v.str("table_name") {
                let _ = write!(l, " on {t}");
            }
            if let Some(k) = v.str("key") {
                let _ = write!(l, " using {k}");
            }
            l
        }
        "union_result" => {
            let mut l = "union".to_owned();
            if let Some(t) = v.str("table_name") {
                let _ = write!(l, " on {t}");
            }
            l
        }
        "block-nl-join" => {
            let mut l = "join buffer".to_owned();
            if let Some(j) = v.str("join_type") {
                let _ = write!(l, " ({j})");
            }
            l
        }
        "filesort" => "sort (filesort)".to_owned(),
        "temporary_table" => "temporary table".to_owned(),
        "read_sorted_file" => "read sorted file".to_owned(),
        "materialized" => "materialize".to_owned(),
        "window_functions_computation" => "window functions".to_owned(),
        "subquery_cache" => "subquery cache".to_owned(),
        "expression_cache" => "expression cache".to_owned(),
        other => clean(other),
    };
    if let Some(op) = v.str("operation") {
        let _ = write!(label, " ({op})");
    }
    label
}

fn ms(t: f64) -> String {
    format!("{t:.2} ms")
}

/// `share%`, as MariaDB gives it (0 to 100).
fn pct(p: f64) -> String {
    format!("{}%", rows(p))
}

/// The figures and conditions of a step.
/// A `table` member that names no table and only carries a message.
fn only_a_message(v: &J) -> bool {
    v.get("table_name").is_none() && v.get("access_type").is_none() && v.str("message").is_some()
}

fn detail(v: &J, analyze: bool, own_time: Option<f64>) -> Vec<String> {
    let mut d = Vec::new();
    let est_rows = v.num("rows");
    if analyze {
        if let Some(t) = own_time.or(v.num("r_total_time_ms")) {
            d.push(ms(t));
        }
        if let Some(r) = v.num("r_rows").or(v.num("r_output_rows")) {
            let mut s = counted(r, "row");
            if let Some(e) = est_rows {
                let _ = write!(s, " (~{})", rows(e));
            }
            d.push(s);
        }
        if let Some(l) = v.num("r_loops").filter(|l| *l != 1.0) {
            d.push(counted(l, "loop"));
        }
        let (f, rf) = (v.num("filtered"), v.num("r_filtered"));
        if let Some(rf) = rf
            && (rf < 100.0 || f.is_some_and(|f| f < 100.0))
        {
            let mut s = format!("filtered {}", pct(rf));
            if let Some(f) = f {
                let _ = write!(s, " (~{})", pct(f));
            }
            d.push(s);
        }
    } else {
        if let Some(c) = v.num("cost") {
            d.push(format!("cost {}", cost(c)));
        }
        if let Some(r) = est_rows {
            d.push(format!("~{}", counted(r, "row")));
        }
        if let Some(l) = v.num("loops").filter(|l| *l != 1.0) {
            d.push(counted(l, "loop"));
        }
        if let Some(f) = v.num("filtered").filter(|f| *f < 100.0) {
            d.push(format!("filtered {}", pct(f)));
        }
    }
    let (parts, refs) = (v.strs("used_key_parts"), v.strs("ref"));
    if !refs.is_empty() {
        let pairs: Vec<String> = refs
            .iter()
            .enumerate()
            .map(|(i, r)| match parts.get(i) {
                Some(p) => format!("{p} = {r}"),
                None => format!("= {r}"),
            })
            .collect();
        d.push(format!("key {}", pairs.join(", ")));
    }
    if matches!(v.get("using_index"), Some(J::Bool(true))) {
        d.push("index only".into());
    }
    if let (Some(t), Some(s)) = (v.str("buffer_type"), v.str("buffer_size")) {
        d.push(format!("{t} buffer {s}"));
    }
    if let Some(s) = v.str("state").filter(|s| s != "uninitialized") {
        d.push(s);
    }
    if analyze && let Some(h) = v.num("r_hit_ratio") {
        d.push(format!("hit ratio {}", pct(h)));
    }
    if v.num("unique").is_some_and(|u| u != 0.0) {
        d.push("unique".into());
    }
    for (key, what) in [
        ("sort_key", "by"),
        ("index_condition", "index condition"),
        ("attached_condition", "where"),
        ("having_condition", "having"),
    ] {
        if let Some(c) = v.str(key) {
            d.push(format!("{what} {c}"));
        }
    }
    // What a sort was cut to (`ORDER BY … LIMIT`), under its SQL name.
    if let Some(l) = v.get("r_limit").and_then(J::scalar) {
        d.push(format!("limit {l}"));
    }
    // Values not known here: a figure under their own name.
    for (k, val) in v.members() {
        let known = FIGURES.contains(&k.as_str())
            || (k == "message" && only_a_message(v))
            || HIDDEN.contains(&k.as_str())
            || TRANSPARENT.contains(&k.as_str());
        if !known && let Some(s) = val.scalar() {
            d.push(format!("{} {s}", clean(k)));
        }
    }
    d
}

/// Own and whole figure of a step from its own `value`, given its
/// children's whole and own figures. MariaDB doesn't say whether a step's
/// figure includes the steps under it, and it varies (a block's cost is
/// its tables' and not a derived table's materialisation; a sort's time
/// can include reading its table or not; a subquery's time is inside the
/// time of the table whose condition runs it): what a figure gives beyond
/// its children's whole is its own, and a figure smaller than that has
/// none of its own that can be told apart.
fn split(value: Option<f64>, children: &[Step], pick: fn(&Step) -> (f64, f64)) -> (f64, f64) {
    let whole: f64 = children.iter().map(|c| pick(c).1).sum();
    match value {
        Some(v) => ((v - whole).max(0.0), v.max(whole)),
        None => (0.0, whole),
    }
}

/// The steps an object holds: its object and list members. In a query
/// block's list of subqueries a query block is a subquery.
fn steps(v: &J, analyze: bool, subquery: bool) -> Vec<Step> {
    let mut out = Vec::new();
    // Joined tables, repeated members in older servers: one join step, at
    // the place of the first.
    let mut joined: Option<(usize, Vec<Step>)> = None;
    for (k, val) in v.members() {
        let k = k.as_str();
        if FIGURES.contains(&k) || HIDDEN.contains(&k) {
            continue;
        }
        match (k, val) {
            (k, J::Obj(_)) if JOINED.contains(&k) => {
                let (_, list) = joined.get_or_insert_with(|| (out.len(), Vec::new()));
                list.push(step(k, val, analyze, false));
            }
            ("nested_loop", J::Arr(items)) => {
                let list = items
                    .iter()
                    .flat_map(|i| steps(i, analyze, false))
                    .collect();
                out.extend(join(list));
            }
            (k, J::Arr(items)) if TRANSPARENT.contains(&k) => {
                let sub = k == "subqueries";
                out.extend(items.iter().flat_map(|i| steps(i, analyze, sub)));
            }
            (k, J::Obj(_)) if TRANSPARENT.contains(&k) => {
                out.extend(steps(val, analyze, k == "subqueries"));
            }
            (k, J::Obj(_)) => out.push(step(k, val, analyze, subquery)),
            (k, J::Arr(items)) if items.iter().any(|i| matches!(i, J::Obj(_))) => {
                let children: Vec<Step> = items
                    .iter()
                    .flat_map(|i| steps(i, analyze, false))
                    .collect();
                let mut s = leaf(clean(k));
                s.time = split(None, &children, |c| c.time);
                s.cost = split(None, &children, |c| c.cost);
                s.children = children;
                out.push(s);
            }
            _ => {}
        }
    }
    if let Some((at, list)) = joined {
        let at = at.min(out.len());
        let tail = out.split_off(at);
        out.extend(join(list));
        out.extend(tail);
    }
    out
}

/// A step with no figures of its own (a join, an unknown list).
fn leaf(label: String) -> Step {
    Step {
        label,
        detail: Vec::new(),
        time: (0.0, 0.0),
        cost: (0.0, 0.0),
        reads: 0.0,
        expected: None,
        children: Vec::new(),
    }
}

/// Tables in join order: one join step over them, or the table alone. The
/// expected reads of a table without `loops` (before 11.0) are its rows
/// times the rows of the tables before it.
fn join(mut list: Vec<Step>) -> Vec<Step> {
    if list.len() < 2 {
        return list;
    }
    let mut outer = 1.0;
    for s in &mut list {
        if let Some((rows, filtered, loops)) = s.expected.take() {
            s.reads = rows * loops.unwrap_or(outer);
            outer *= rows * filtered / 100.0;
        }
    }
    let mut j = leaf("nested loop join".into());
    j.time = split(None, &list, |c| c.time);
    j.cost = split(None, &list, |c| c.cost);
    j.children = list;
    vec![j]
}

/// A step from the member `name` holding the object `v`.
fn step(name: &str, v: &J, analyze: bool, subquery: bool) -> Step {
    // A subquery's cache holds its query block; what is inside the block
    // is the block's own.
    let children = steps(v, analyze, subquery && name != "query_block");
    // A table's and a join buffer's time are their own; other steps give
    // a time that may include what is below them.
    let parts = ["r_table_time_ms", "r_other_time_ms", "r_unpack_time_ms"];
    let own_time = parts.iter().filter_map(|k| v.num(k)).reduce(|a, b| a + b);
    let time = match own_time {
        Some(t) => (t, t + children.iter().map(|c| c.time.1).sum::<f64>()),
        None => split(v.num("r_total_time_ms"), &children, |c| c.time),
    };
    let cost = split(v.num("cost"), &children, |c| c.cost);
    let detail = detail(v, analyze, own_time);
    let expected = v
        .num("rows")
        .map(|r| (r, v.num("filtered").unwrap_or(100.0), v.num("loops")));
    let mut s = Step {
        label: label(name, v, subquery),
        detail,
        time,
        cost,
        reads: expected.map_or(0.0, |(r, _, l)| r * l.unwrap_or(1.0)),
        children,
        expected,
    };
    if name == "block-nl-join"
        && let Some(inner) = s.children.first_mut()
        && s.expected.is_none()
    {
        // The buffer's table is the one joined: its rows count here.
        s.expected = inner.expected;
    }
    s
}

/// Which figure marks the heaviest step.
#[derive(Clone, Copy)]
enum Weight {
    Time,
    Cost,
    Reads,
}

fn has_cost(s: &Step) -> bool {
    s.cost.1 > 0.0 || s.children.iter().any(has_cost)
}

fn node(s: Step, weight: Weight) -> Node {
    Node {
        label: s.label,
        detail: s.detail.join(" · "),
        own: match weight {
            Weight::Time => s.time.0,
            Weight::Cost => s.cost.0,
            Weight::Reads => s.reads,
        },
        children: s.children.into_iter().map(|c| node(c, weight)).collect(),
    }
}

/// The plan as steps, and lines to show under the tree (the times of an
/// analysed plan); `None` when `json` isn't a MariaDB plan, to be shown as
/// it is.
pub(super) fn plan(json: &str, analyze: bool) -> Option<(Vec<Node>, Vec<String>)> {
    let root: J = serde_json::from_str(json).ok()?;
    let block = root.get("query_block")?;
    if !matches!(block, J::Obj(_)) {
        return None;
    }
    let mut top = steps(&root, analyze, false);
    // A union's outer block is only its holder.
    if let [only] = top.as_mut_slice()
        && only.label == "select"
        && only.detail.is_empty()
        && only.children.len() == 1
    {
        top = std::mem::take(&mut only.children);
    }
    if top.is_empty() {
        return None;
    }
    let weight = if analyze {
        Weight::Time
    } else if top.iter().any(has_cost) {
        Weight::Cost
    } else {
        Weight::Reads
    };
    let mut notes = Vec::new();
    if analyze {
        if let Some(t) = root
            .get("query_optimization")
            .and_then(|o| o.num("r_total_time_ms"))
        {
            notes.push(format!("Optimization time: {}", ms(t)));
        }
        if let Some(t) = block.num("r_total_time_ms") {
            notes.push(format!("Execution time: {}", ms(t)));
        }
    }
    Some((top.into_iter().map(|s| node(s, weight)).collect(), notes))
}

#[cfg(test)]
mod tests {
    use super::super::mariadb_text;

    /// Plans captured from MariaDB 10.6.28, 10.11.20, 11.4.14 and 13.1.2
    /// (`mariadb_plans/<version>-<statement>-<estimated|analyzed>.json`),
    /// on tables made for them:
    ///
    /// ```sql
    /// CREATE TABLE customers (id INT PRIMARY KEY, name VARCHAR(40), city VARCHAR(20), KEY city_idx (city));
    /// CREATE TABLE products (id INT PRIMARY KEY, title VARCHAR(40), price DECIMAL(8,2), KEY price_idx (price));
    /// CREATE TABLE orders (id INT PRIMARY KEY, customer_id INT NOT NULL, placed DATE, total DECIMAL(10,2),
    ///   KEY customer_idx (customer_id), FOREIGN KEY (customer_id) REFERENCES customers(id));
    /// CREATE TABLE order_lines (order_id INT NOT NULL, product_id INT NOT NULL, qty INT, note VARCHAR(40),
    ///   PRIMARY KEY (order_id, product_id), FOREIGN KEY (order_id) REFERENCES orders(id),
    ///   FOREIGN KEY (product_id) REFERENCES products(id));
    /// -- 200 customers in 5 cities, 100 products, 1000 orders, 5883 order lines.
    /// ```
    ///
    /// - join3: `SELECT c.name, o.placed, l.qty FROM customers c JOIN orders o ON o.customer_id = c.id
    ///   JOIN order_lines l ON l.order_id = o.id WHERE c.city = 'north'`
    /// - sort: `SELECT c.city, COUNT(*) AS n FROM orders o JOIN customers c ON c.id = o.customer_id
    ///   GROUP BY c.city HAVING n > 10 ORDER BY n DESC`
    /// - subquery: `SELECT name FROM customers c WHERE (SELECT COUNT(*) FROM orders o
    ///   WHERE o.customer_id = c.id) > 5 ORDER BY name`
    /// - semijoin: `SELECT title FROM products WHERE id IN (SELECT product_id FROM order_lines WHERE qty = 4)`
    /// - union: `SELECT id FROM customers WHERE city = 'north' UNION SELECT customer_id FROM orders
    ///   WHERE total > 90`
    /// - derived: `SELECT d.customer_id, d.n FROM (SELECT customer_id, COUNT(*) AS n FROM orders
    ///   GROUP BY customer_id) d WHERE d.n > 6`
    /// - window: `SELECT id, total, RANK() OVER (PARTITION BY customer_id ORDER BY total DESC) AS r
    ///   FROM orders`
    /// - range: `SELECT title FROM products WHERE price BETWEEN 10 AND 20`
    /// - noindex: `SELECT l.qty, c.name FROM order_lines l JOIN customers c ON c.name = l.note`
    macro_rules! plan {
        ($name:literal) => {
            ($name, include_str!(concat!("mariadb_plans/", $name)))
        };
    }

    const PLANS: &[(&str, &str)] = &[
        plan!("10.6-join3-analyzed.json"),
        plan!("10.6-join3-estimated.json"),
        plan!("10.6-noindex-analyzed.json"),
        plan!("10.6-sort-analyzed.json"),
        plan!("10.6-subquery-analyzed.json"),
        plan!("10.6-window-estimated.json"),
        plan!("10.11-join3-estimated.json"),
        plan!("11.4-join3-analyzed.json"),
        plan!("11.4-semijoin-analyzed.json"),
        plan!("13.1-derived-analyzed.json"),
        plan!("13.1-derived-estimated.json"),
        plan!("13.1-join3-analyzed.json"),
        plan!("13.1-join3-estimated.json"),
        plan!("13.1-range-analyzed.json"),
        plan!("13.1-range-estimated.json"),
        plan!("13.1-sort-analyzed.json"),
        plan!("13.1-sort-estimated.json"),
        plan!("13.1-subquery-analyzed.json"),
        plan!("13.1-subquery-estimated.json"),
        plan!("13.1-union-analyzed.json"),
        plan!("13.1-union-estimated.json"),
        plan!("13.1-window-analyzed.json"),
        plan!("13.1-window-estimated.json"),
    ];

    fn captured(name: &str) -> &'static str {
        PLANS
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, json)| *json)
            .expect("a captured plan of that name")
    }

    /// Each captured plan, and the tree drawn from it.
    const TREES: &[(&str, bool, &str)] = &[
        (
            "10.6-join3-analyzed.json",
            true,
            r#"select #1  (1.11 ms)
└─ nested loop join
   ├─ full table scan (ALL) on c  (0.16 ms · 200 rows (~200) · filtered 20% (~20%) · where c.city = 'north')
   ├─ index lookup (ref) on o using customer_idx  (0.57 ms · 5 rows (~2) · 40 loops · key customer_id = shop.c.id)  ◀ most work
   └─ index lookup (ref) on l using PRIMARY  (0.33 ms · 5.9 rows (~2) · 200 loops · key order_id = shop.o.id)

Execution time: 1.11 ms"#,
        ),
        (
            "10.6-join3-estimated.json",
            false,
            r#"select #1
└─ nested loop join
   ├─ full table scan (ALL) on c  (~200 rows · filtered 20% · where c.city = 'north')  ◀ most work
   ├─ index lookup (ref) on o using customer_idx  (~2 rows · key customer_id = shop.c.id)
   └─ index lookup (ref) on l using PRIMARY  (~2 rows · key order_id = shop.o.id)"#,
        ),
        (
            "10.6-noindex-analyzed.json",
            true,
            r#"select #1  (53.54 ms)
└─ nested loop join
   ├─ full table scan (ALL) on c  (0.04 ms · 200 rows (~200))
   └─ join buffer (BNL)  (52.82 ms · 200 loops · filtered 0% · flat buffer 31Kb · where l.note = c.`name`)  ◀ most work
      └─ full table scan (ALL) on l  (0.67 ms · 5883 rows (~5883))

Execution time: 53.54 ms"#,
        ),
        (
            "10.6-sort-analyzed.json",
            true,
            r#"select #1  (0.41 ms · having n > 10)
└─ sort (filesort)  (0.03 ms · 5 rows · by count(0) desc)
   └─ temporary table
      └─ nested loop join
         ├─ full index scan (index) on c using city_idx  (0.08 ms · 200 rows (~200) · index only)
         └─ index lookup (ref) on o using customer_idx  (0.27 ms · 5 rows (~2) · 200 loops · key customer_id = shop.c.id · index only)  ◀ most work

Execution time: 0.41 ms"#,
        ),
        (
            "10.6-subquery-analyzed.json",
            true,
            r#"select #1  (0.51 ms)
├─ read sorted file  (0 rows)
│  └─ sort (filesort)  (0.48 ms · 0 rows · by c.`name`)  ◀ most work
│     └─ full table scan (ALL) on c  (0.21 ms · 200 rows (~200) · filtered 0% (~100%) · where (subquery#2) > 5)
└─ expression cache  (200 loops · disabled · hit ratio 0%)
   └─ subquery #2  (0.23 ms · 200 loops)
      └─ index lookup (ref) on o using customer_idx  (0.20 ms · 5 rows (~2) · 200 loops · key customer_id = shop.c.id · index only)

Execution time: 0.51 ms"#,
        ),
        (
            "10.6-window-estimated.json",
            false,
            r#"select #1
└─ window functions
   ├─ sort (filesort)  (by orders.customer_id, orders.total desc)
   └─ temporary table
      └─ full table scan (ALL) on orders  (~1000 rows)  ◀ most work"#,
        ),
        (
            "10.11-join3-estimated.json",
            false,
            r#"select #1
└─ nested loop join
   ├─ full table scan (ALL) on c  (~200 rows · filtered 20% · where c.city = 'north')  ◀ most work
   ├─ index lookup (ref) on o using customer_idx  (~2 rows · key customer_id = shop.c.id)
   └─ index lookup (ref) on l using PRIMARY  (~2 rows · key order_id = shop.o.id)"#,
        ),
        (
            "11.4-join3-analyzed.json",
            true,
            r#"select #1  (0.47 ms)
└─ nested loop join
   ├─ index lookup (ref) on c using city_idx  (0.07 ms · 40 rows (~40) · key city = const · index condition c.city = 'north')
   ├─ index lookup (ref) on o using customer_idx  (0.13 ms · 5 rows (~5) · 40 loops · key customer_id = shop.c.id)
   └─ index lookup (ref) on l using PRIMARY  (0.25 ms · 5.9 rows (~5) · 200 loops · key order_id = shop.o.id)  ◀ most work

Optimization time: 0.09 ms
Execution time: 0.47 ms"#,
        ),
        (
            "11.4-semijoin-analyzed.json",
            true,
            r#"select #1  (0.58 ms)
└─ nested loop join
   ├─ full table scan (ALL) on products  (0.04 ms · 100 rows (~100))
   └─ unique index lookup (eq_ref) on <subquery2> using distinct_key  (0.08 ms · 1 row (~1) · 100 loops · key product_id = func)
      └─ materialize  (unique)
         └─ select #2
            └─ full table scan (ALL) on order_lines  (0.45 ms · 5883 rows (~5883) · filtered 25.1% (~100%) · where order_lines.qty = 4)  ◀ most work

Optimization time: 0.07 ms
Execution time: 0.58 ms"#,
        ),
        (
            "13.1-derived-analyzed.json",
            true,
            r#"select #1  (0.09 ms)
└─ full table scan (ALL) on <derived2>  (0.00 ms · 0 rows (~200) · where d.n > 6)
   └─ materialize
      └─ select #2  (0.08 ms · having n > 6)
         └─ full index scan (index) on orders using customer_idx  (0.08 ms · 1000 rows (~1000) · index only)  ◀ most work

Optimization time: 0.07 ms
Execution time: 0.09 ms"#,
        ),
        (
            "13.1-derived-estimated.json",
            false,
            r#"select #1  (cost 0.0189)
└─ full table scan (ALL) on <derived2>  (cost 0.0189 · ~200 rows · where d.n > 6)
   └─ materialize
      └─ select #2  (cost 0.808 · having n > 6)  ◀ most work
         └─ full index scan (index) on orders using customer_idx  (cost 0.153 · ~1000 rows · index only)"#,
        ),
        (
            "13.1-join3-analyzed.json",
            true,
            r#"select #1  (0.55 ms)
└─ nested loop join
   ├─ index lookup (ref) on c using city_idx  (0.13 ms · 40 rows (~40) · key city = const · index condition c.city = 'north')
   ├─ index lookup (ref) on o using customer_idx  (0.12 ms · 5 rows (~5) · 40 loops · key customer_id = shop.c.id)
   └─ index lookup (ref) on l using PRIMARY  (0.27 ms · 5.9 rows (~5) · 200 loops · key order_id = shop.o.id)  ◀ most work

Optimization time: 0.08 ms
Execution time: 0.55 ms"#,
        ),
        (
            "13.1-join3-estimated.json",
            false,
            r#"select #1  (cost 0.613)
└─ nested loop join
   ├─ index lookup (ref) on c using city_idx  (cost 0.0422 · ~40 rows · key city = const · index condition c.city = 'north')
   ├─ index lookup (ref) on o using customer_idx  (cost 0.236 · ~5 rows · 40 loops · key customer_id = shop.c.id)
   └─ index lookup (ref) on l using PRIMARY  (cost 0.335 · ~5 rows · 200 loops · key order_id = shop.o.id)  ◀ most work"#,
        ),
        (
            "13.1-range-analyzed.json",
            true,
            r#"select #1  (0.04 ms)
└─ index range scan (range) on products using price_idx  (0.03 ms · 7 rows (~7) · index condition products.price between 10 and 20)  ◀ most work

Optimization time: 0.12 ms
Execution time: 0.04 ms"#,
        ),
        (
            "13.1-range-estimated.json",
            false,
            r#"select #1  (cost 0.0102)
└─ index range scan (range) on products using price_idx  (cost 0.0102 · ~7 rows · index condition products.price between 10 and 20)  ◀ most work"#,
        ),
        (
            "13.1-sort-analyzed.json",
            true,
            r#"select #1  (0.21 ms · having n > 10)
└─ sort (filesort)  (0.01 ms · 5 rows · by count(0) desc)
   └─ temporary table
      └─ nested loop join
         ├─ full index scan (index) on c using city_idx  (0.03 ms · 200 rows (~200) · index only)
         └─ index lookup (ref) on o using customer_idx  (0.17 ms · 5 rows (~5) · 200 loops · key customer_id = shop.c.id · index only)  ◀ most work

Optimization time: 0.08 ms
Execution time: 0.21 ms"#,
        ),
        (
            "13.1-sort-estimated.json",
            false,
            r#"select #1  (cost 0.350 · having n > 10)
└─ sort (filesort)  (by count(0) desc)
   └─ temporary table
      └─ nested loop join
         ├─ full index scan (index) on c using city_idx  (cost 0.0368 · ~200 rows · index only)
         └─ index lookup (ref) on o using customer_idx  (cost 0.313 · ~5 rows · 200 loops · key customer_id = shop.c.id · index only)  ◀ most work"#,
        ),
        (
            "13.1-subquery-analyzed.json",
            true,
            r#"select #1  (0.30 ms)
├─ read sorted file  (0 rows)
│  └─ sort (filesort)  (0.30 ms · 0 rows · by c.`name`)  ◀ most work
│     └─ full table scan (ALL) on c  (0.10 ms · 200 rows (~200) · filtered 0% (~100%) · where (subquery#2) > 5)
└─ subquery cache  (200 loops · disabled · hit ratio 0%)
   └─ subquery #2  (0.16 ms · 200 loops)
      └─ index lookup (ref) on o using customer_idx  (0.14 ms · 5 rows (~5) · 200 loops · key customer_id = shop.c.id · index only)

Optimization time: 0.06 ms
Execution time: 0.30 ms"#,
        ),
        (
            "13.1-subquery-estimated.json",
            false,
            r#"select #1  (cost 0.173)  ◀ most work
├─ read sorted file
│  └─ sort (filesort)  (by c.`name`)
│     └─ full table scan (ALL) on c  (cost 0.0435 · ~200 rows · where (subquery#2) > 5)
└─ subquery cache
   └─ subquery #2  (cost 0.00238)
      └─ index lookup (ref) on o using customer_idx  (cost 0.00238 · ~5 rows · key customer_id = shop.c.id · index only)"#,
        ),
        (
            "13.1-union-analyzed.json",
            true,
            r#"union on <union1,2>  (88 rows)
├─ select #1  (0.02 ms)
│  └─ index lookup (ref) on customers using city_idx  (0.02 ms · 40 rows (~40) · key city = const · index only · where customers.city = 'north')
└─ select #2 (UNION)  (0.10 ms)
   └─ full table scan (ALL) on orders  (0.10 ms · 1000 rows (~1000) · filtered 6% (~100%) · where orders.total > 90)  ◀ most work

Optimization time: 0.09 ms"#,
        ),
        (
            "13.1-union-estimated.json",
            false,
            r#"union on <union1,2>
├─ select #1  (cost 0.00751)
│  └─ index lookup (ref) on customers using city_idx  (cost 0.00751 · ~40 rows · key city = const · index only · where customers.city = 'north')
└─ select #2 (UNION)  (cost 0.176)
   └─ full table scan (ALL) on orders  (cost 0.176 · ~1000 rows · where orders.total > 90)  ◀ most work"#,
        ),
        (
            "13.1-window-analyzed.json",
            true,
            r#"select #1  (0.36 ms)
└─ window functions
   ├─ sort (filesort)  (0.07 ms · 1000 rows · by orders.customer_id, orders.total desc)
   └─ temporary table
      └─ full table scan (ALL) on orders  (0.16 ms · 1000 rows (~1000))  ◀ most work

Optimization time: 0.04 ms
Execution time: 0.36 ms"#,
        ),
        (
            "13.1-window-estimated.json",
            false,
            r#"select #1  (cost 0.176)
└─ window functions
   ├─ sort (filesort)  (by orders.customer_id, orders.total desc)
   └─ temporary table
      └─ full table scan (ALL) on orders  (cost 0.176 · ~1000 rows)  ◀ most work"#,
        ),
    ];

    #[test]
    fn captured_plans_become_trees() {
        assert_eq!(TREES.len(), PLANS.len());
        for (name, analyze, tree) in TREES {
            assert_eq!(mariadb_text(captured(name), *analyze), *tree, "{name}");
        }
    }

    /// 10.6 repeats `"table"` in one object where 10.11 has a
    /// `"nested_loop"` list: the same tree.
    #[test]
    fn repeated_tables_are_a_join() {
        let old = captured("10.6-join3-estimated.json");
        assert_eq!(old.matches("\"table\":").count(), 3);
        assert!(!old.contains("nested_loop"));
        assert_eq!(
            mariadb_text(old, false),
            mariadb_text(captured("10.11-join3-estimated.json"), false)
        );
    }

    /// Without costs (before 11.0), the rows a table is expected to read
    /// times the rows of the tables before it.
    #[test]
    fn without_costs_the_most_rows_read_is_heaviest() {
        let json = r#"{"query_block": {"select_id": 1,
            "table": {"table_name": "a", "access_type": "ALL", "rows": 100, "filtered": 100},
            "table": {"table_name": "b", "access_type": "ref", "key": "b_a", "rows": 20, "filtered": 100}}}"#;
        let text = mariadb_text(json, false);
        let marked: Vec<&str> = text.lines().filter(|l| l.contains("◀")).collect();
        assert_eq!(marked.len(), 1, "{text}");
        assert!(marked[0].contains("on b using b_a"), "{text}");
        // With costs, the cost; with times, the time.
        let json = r#"{"query_block": {"select_id": 1, "cost": 3, "r_total_time_ms": 9, "nested_loop": [
            {"table": {"table_name": "a", "access_type": "ALL", "rows": 100, "cost": 2, "r_table_time_ms": 1}},
            {"table": {"table_name": "b", "access_type": "ALL", "rows": 9, "cost": 1, "r_table_time_ms": 8}}]}}"#;
        let marked = |analyze| {
            mariadb_text(json, analyze)
                .lines()
                .filter(|l| l.contains("◀"))
                .map(|l| l.contains(" on b"))
                .collect::<Vec<_>>()
        };
        assert_eq!(marked(false), [false]);
        assert_eq!(marked(true), [true]);
    }

    /// A newer server's members: an object or a list is a step under its
    /// own name, a value a figure.
    #[test]
    fn unknown_members_are_kept() {
        let json = r#"{"query_block": {"select_id": 1, "nested_loop": [
            {"table": {"table_name": "t", "access_type": "teleport", "rows": 5, "r_warp": 9,
              "flags": ["a", "b"], "hyper_scan": {"table": {"table_name": "u", "access_type": "ALL"}}}}],
            "future_steps": [{"shuffle": {"seed": 4}}]}}"#;
        let text = mariadb_text(json, false);
        assert_eq!(
            text,
            "select #1\n\
             ├─ teleport on t  (~5 rows · r_warp 9 · flags a, b)  ◀ most work\n\
             │  └─ hyper_scan\n\
             │     └─ full table scan (ALL) on u\n\
             └─ future_steps\n   \
                └─ shuffle  (seed 4)",
        );
    }

    /// A statement that reads no table: the server's reason is the step.
    /// And the limit a sort was cut to is `limit`, not the member's name.
    /// (Plans from MariaDB 11.8, the sort's shortened.)
    #[test]
    fn a_message_is_the_step_and_a_sorts_limit_is_named() {
        for message in ["No tables used", "Impossible WHERE"] {
            let json = format!(
                r#"{{"query_block": {{"select_id": 1, "table": {{"message": "{message}"}}}}}}"#
            );
            assert_eq!(
                mariadb_text(&json, false),
                format!("select #1\n└─ {message}")
            );
        }
        // A message beside a table stays a figure of that table.
        let json = r#"{"query_block": {"select_id": 1, "table": {"table_name": "t",
            "access_type": "ALL", "message": "odd"}}}"#;
        assert_eq!(
            mariadb_text(json, false),
            "select #1\n└─ full table scan (ALL) on t  (message odd)"
        );
        let json = r#"{"query_block": {"select_id": 1, "r_loops": 1, "r_total_time_ms": 0.44,
            "nested_loop": [{"read_sorted_file": {"r_rows": 3, "filesort": {
              "sort_key": "`authors`.`name`", "r_loops": 1, "r_total_time_ms": 0.38,
              "r_limit": 3, "r_used_priority_queue": true, "r_output_rows": 4,
              "table": {"table_name": "authors", "access_type": "ALL", "r_loops": 1,
                "rows": 500, "r_rows": 500, "r_table_time_ms": 0.16, "r_other_time_ms": 0.2,
                "filtered": 100, "r_filtered": 100}}}}]}}"#;
        let text = mariadb_text(json, true);
        assert!(text.contains("by `authors`.`name` · limit 3)"), "{text}");
        assert!(!text.contains("r_limit"), "{text}");
    }

    /// Not a MariaDB plan: shown as before, indented JSON (or as it came),
    /// never an error.
    #[test]
    fn other_json_is_shown_as_it_is() {
        assert_eq!(
            mariadb_text(r#"{"a":[1]}"#, false),
            "{\n  \"a\": [\n    1\n  ]\n}"
        );
        assert_eq!(
            mariadb_text(r#"{"query_block": 5}"#, true),
            "{\n  \"query_block\": 5\n}"
        );
        // A query block, however empty, is a plan.
        assert_eq!(mariadb_text(r#"{"query_block": {}}"#, false), "select");
        assert_eq!(mariadb_text("not json", false), "not json");
        assert_eq!(mariadb_text("[]", false), "[]");
        // Deeper than serde_json reads: the text as it came, no overflow.
        let deep = format!(
            "{}1{}",
            r#"{"query_block": "#.repeat(10_000),
            "}".repeat(10_000)
        );
        assert_eq!(mariadb_text(&deep, false), deep);
    }

    /// Names and conditions are data: an escape sequence in one is drawn
    /// as text, and a line break doesn't start a line.
    #[test]
    fn escape_sequences_are_drawn_as_text() {
        let json = r#"{"query_block": {"select_id": 1, "nested_loop": [{"table": {
            "table_name": "t\u001b]0;owned\u0007", "access_type": "ALL\u001b[2J",
            "key": "k\u009b31m", "attached_condition": "a = '\u001b[2J'\nor 1",
            "x\u001b[1m": "\u001b[5m"}}]}}"#;
        for analyze in [false, true] {
            let text = mariadb_text(json, analyze);
            assert_eq!(text.lines().count(), 2, "{text}");
            assert!(
                !text.chars().any(|c| c.is_control() && c != '\n'),
                "{text:?}"
            );
            assert!(text.contains("on t�]0;owned� using k�31m"), "{text}");
            assert!(text.contains("where a = '�[2J'↵or 1"), "{text}");
            assert!(text.contains("x�[1m �[5m"), "{text}");
        }
    }
}
