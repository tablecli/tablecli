//! MongoDB's explain replies as plan steps.
//!
//! The adapter returns the reply of `{explain: …, verbosity: …}` as it
//! returns any command's: one row, a column per field. The app makes the
//! document of it again (Extended JSON where plain JSON would lose a type,
//! [`tablecli_core::row_document`]), built in or through the plugin alike,
//! and this reads it. What it follows, as MongoDB 6.0, 7.0 and 8.0 write
//! it (the captured replies are in `mongodb_plans/`):
//!
//! - **The classic engine**: `queryPlanner.winningPlan`, a stage with its
//!   input in `inputStage` (or several in `inputStages`); analysed, the
//!   same tree in `executionStats.executionStages` with each stage's
//!   `nReturned`, `executionTimeMillisEstimate` (its inputs' included),
//!   `docsExamined` and `keysExamined`.
//! - **The slot-based engine** (`explainVersion: "2"`): the tree in
//!   `winningPlan.queryPlan`, each stage with a `planNodeId`; analysed, the
//!   figures are those of the engine's own stages (`slotBasedPlan`,
//!   `executionStats.executionStages`), which carry the `planNodeId` of the
//!   stage they run: the first one met is the stage's result and time, and
//!   the keys and documents read by all of them are added up.
//! - **An aggregation** that isn't run by the query alone: `stages`, the
//!   first `{$cursor: {queryPlanner, executionStats}}` (the query, read as
//!   above), then each stage of the pipeline with its `nReturned` and
//!   `executionTimeMillisEstimate` (the stages before it included). A
//!   pipeline is drawn as a plan is: the last stage at the top, what it
//!   reads under it. `$facet` and `$unionWith` carry pipelines of their
//!   own, drawn under them.
//! - Sharded plans (`SHARD_MERGE` with a plan per shard) aren't read: no
//!   sharded cluster was at hand to capture one, and a guess at their
//!   shape would draw wrong figures. They are shown as text, as is any
//!   reply of a shape not known here.
//!
//! A stage not known here is drawn under its own name with its fields.
//! Strings from the plan are data: [`super::draw`] makes them printable.
//!
//! Depth: [`J`] is read by `serde_json`, which refuses more than 128
//! levels, so the stages of one plan are no deeper than that; a pipeline
//! adds a level a stage, and one of more than [`MAX_STAGES`] stages is
//! shown as text.

use std::collections::HashMap;
use std::fmt::Write as _;

use tablecli_core::mongo::quote;

use super::Node;
use super::mariadb::J;
use super::showplan::counted;

/// The most stages of pipelines a plan is drawn with (the server allows
/// 1,000 in one pipeline); with the levels of the query's plan, this
/// keeps the tree within [`super::MAX_DEPTH`].
const MAX_STAGES: usize = 800;

/// The longest a value (a filter, a projection) is shown, in characters.
const LONG: usize = 240;

/// A collection read whole is flagged from this many documents.
const MANY: f64 = 1000.0;

/// Members where a stage's inputs are.
const INPUTS: &[&str] = &[
    "inputStage",
    "outerStage",
    "innerStage",
    "thenStage",
    "elseStage",
];

/// Members of a stage never shown as its fields: its name, its inputs,
/// the figures read on their own, and the engine's bookkeeping.
const HIDDEN: &[&str] = &[
    "stage",
    "planNodeId",
    "inputStage",
    "inputStages",
    "outerStage",
    "innerStage",
    "thenStage",
    "elseStage",
    "nReturned",
    "executionTimeMillisEstimate",
    "docsExamined",
    "keysExamined",
    "works",
    "advanced",
    "needTime",
    "needYield",
    "saveState",
    "restoreState",
    "isEOF",
    "isCached",
    "opens",
    "closes",
];

/// A number, plain or in Extended JSON (`{"$numberLong": "5"}`).
fn number(v: &J) -> Option<f64> {
    match v {
        J::Num(n) => Some(*n),
        J::Obj(m) if m.len() == 1 => match (m[0].0.as_str(), &m[0].1) {
            ("$numberLong" | "$numberInt" | "$numberDouble" | "$numberDecimal", J::Str(s)) => {
                s.parse().ok()
            }
            _ => None,
        },
        _ => None,
    }
}

fn num(v: &J, k: &str) -> Option<f64> {
    v.get(k).and_then(number)
}

fn text<'a>(v: &'a J, k: &str) -> Option<&'a str> {
    match v.get(k) {
        Some(J::Str(s)) => Some(s),
        _ => None,
    }
}

/// `12345` → `12,345`, for sentences.
fn grouped(n: f64) -> String {
    let digits = format!("{:.0}", n.abs());
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    if n < 0.0 {
        out.insert(0, '-');
    }
    out
}

/// A number as the shell writes it: whole numbers without a fraction.
fn plain_number(n: f64) -> String {
    if n.is_finite() && n.fract() == 0.0 && n.abs() < 1e15 {
        format!("{n:.0}")
    } else {
        n.to_string()
    }
}

/// A key as the shell writes it: bare when it can be.
fn key(k: &str) -> String {
    let mut chars = k.chars();
    let bare = chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_' || c == '$')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$');
    if bare { k.to_owned() } else { quote(k) }
}

/// An Extended JSON value in the shell's syntax (`ObjectId("…")`,
/// `ISODate("…")`, `MinKey`), or `None` for a plain document.
fn wrapper(members: &[(String, J)]) -> Option<String> {
    let [(k, v)] = members else {
        if let [(p, J::Str(pattern)), (o, J::Str(options))] = members
            && p == "$regex"
            && o == "$options"
        {
            return Some(format!("/{pattern}/{options}"));
        }
        return None;
    };
    Some(match (k.as_str(), v) {
        ("$oid", J::Str(s)) => format!("ObjectId({})", quote(s)),
        ("$date", J::Str(s)) => format!("ISODate({})", quote(s)),
        ("$date", d) => format!("new Date({})", plain_number(number(d)?)),
        ("$numberLong" | "$numberInt" | "$numberDouble", J::Str(s)) if s.parse::<f64>().is_ok() => {
            s.clone()
        }
        ("$numberDecimal", J::Str(s)) => format!("NumberDecimal({})", quote(s)),
        ("$minKey", _) => "MinKey".into(),
        ("$maxKey", _) => "MaxKey".into(),
        ("$undefined", _) => "undefined".into(),
        ("$symbol", J::Str(s)) => quote(s),
        ("$regularExpression", r) => {
            format!(
                "/{}/{}",
                text(r, "pattern")?,
                text(r, "options").unwrap_or("")
            )
        }
        ("$timestamp", t) => format!(
            "Timestamp({}, {})",
            plain_number(num(t, "t")?),
            plain_number(num(t, "i")?)
        ),
        ("$binary", b) => format!(
            "BinData({}, {})",
            u8::from_str_radix(text(b, "subType")?, 16).ok()?,
            quote(text(b, "base64")?)
        ),
        _ => return None,
    })
}

fn write_short(v: &J, out: &mut String) {
    match v {
        J::Null => out.push_str("null"),
        J::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        J::Num(n) => out.push_str(&plain_number(*n)),
        J::Str(s) => out.push_str(&quote(s)),
        J::Arr(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                write_short(item, out);
            }
            out.push(']');
        }
        J::Obj(members) => {
            if let Some(w) = wrapper(members) {
                out.push_str(&w);
                return;
            }
            out.push('{');
            for (i, (k, v)) in members.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                out.push_str(&key(k));
                out.push_str(": ");
                write_short(v, out);
            }
            out.push('}');
        }
    }
}

/// A value in the shell's syntax on one line, cut at [`LONG`]
/// characters.
fn short(v: &J) -> String {
    let mut out = String::new();
    write_short(v, &mut out);
    cut(out)
}

/// `s` cut at [`LONG`] characters.
fn cut(s: String) -> String {
    match s.char_indices().nth(LONG) {
        Some((at, _)) => format!("{}…", &s[..at]),
        None => s,
    }
}

/// An index's bounds: `status ["a", "a"]; total [MaxKey, MinKey]`, or a
/// count scan's `{status: "a"} to {status: "a"}`.
fn bounds(v: &J) -> Option<String> {
    if let (Some(start), Some(end)) = (v.get("startKey"), v.get("endKey")) {
        return Some(format!("{} to {}", short(start), short(end)));
    }
    let fields: Vec<String> = v
        .members()
        .iter()
        .map(|(field, intervals)| {
            let intervals = match intervals {
                J::Arr(items) => items
                    .iter()
                    .map(|i| match i {
                        J::Str(s) => s.clone(),
                        other => short(other),
                    })
                    .collect::<Vec<_>>()
                    .join(", "),
                other => short(other),
            };
            format!("{} {intervals}", key(field))
        })
        .collect();
    // A geospatial index's bounds are cells by the dozen.
    (!fields.is_empty()).then(|| cut(fields.join("; ")))
}

/// What a stage does, in words; its name goes beside them.
fn words(stage: &str) -> Option<&'static str> {
    Some(match stage {
        "COLLSCAN" => "reads every document",
        "IXSCAN" => "index scan",
        "FETCH" => "fetches the documents",
        "SORT" => "sorts in memory",
        "SORT_KEY_GENERATOR" => "computes the sort keys",
        "PROJECTION_COVERED" => "covered projection, from the index alone",
        "PROJECTION_SIMPLE" | "PROJECTION_DEFAULT" => "projection",
        "LIMIT" => "limit",
        "SKIP" => "skip",
        "COUNT" => "counts",
        "COUNT_SCAN" => "counts index keys",
        "RECORD_STORE_FAST_COUNT" => "count from the collection's metadata",
        "DISTINCT_SCAN" => "distinct values from the index",
        "OR" => "combines the branches",
        "SUBPLAN" => "plans each branch of the $or",
        "AND_SORTED" => "intersects sorted index scans",
        "AND_HASH" => "intersects index scans by hash",
        "SORT_MERGE" => "merges sorted branches",
        "SHARD_MERGE" => "merges the shards' results",
        "SHARD_MERGE_SORT" => "merges the shards' sorted results",
        "SINGLE_SHARD" => "one shard's result",
        "SHARDING_FILTER" => "keeps the documents this shard owns",
        "IDHACK" => "_id lookup",
        "EXPRESS_IXSCAN" => "express index lookup",
        "EXPRESS_CLUSTERED_IXSCAN" => "express lookup by the clustered _id",
        "EOF" => "nothing to read",
        "TEXT_MATCH" => "text search",
        "TEXT_OR" => "text index terms",
        "GEO_NEAR_2DSPHERE" | "GEO_NEAR_2D" => "nearest first",
        "CLUSTERED_IXSCAN" => "clustered scan by _id",
        "GROUP" => "groups",
        "EQ_LOOKUP" => "joins",
        "EQ_LOOKUP_UNWIND" => "joins and unwinds",
        "UNWIND" => "unwinds",
        "REPLACE_ROOT" => "replaces the root",
        "MATCH" => "filters",
        "WINDOW" => "window functions",
        "CACHED_PLAN" => "cached plan",
        "MULTI_PLAN" => "tries plans",
        s if s.starts_with("EXPRESS_") => "express plan",
        _ => return None,
    })
}

/// The figures of a stage that ran.
#[derive(Debug, Default, Clone, Copy)]
struct Stats {
    returned: Option<f64>,
    /// Its time, its inputs' included.
    time: Option<f64>,
    docs: Option<f64>,
    keys: Option<f64>,
}

fn add(a: Option<f64>, b: Option<f64>) -> Option<f64> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a + b),
        (a, b) => a.or(b),
    }
}

/// The slot-based engine's figures by `planNodeId`: the first stage met
/// with an id is the step's result and time; the keys and the documents
/// (`numReads` of a `scan` or a `seek`) of every stage with it are added.
/// Depth: the JSON's.
fn sbe_stats(v: &J, out: &mut HashMap<i64, Stats>) {
    if let Some(id) = num(v, "planNodeId") {
        let id = id as i64;
        let first = !out.contains_key(&id);
        let s = out.entry(id).or_default();
        if first {
            s.returned = num(v, "nReturned");
            s.time = num(v, "executionTimeMillisEstimate");
        }
        s.keys = add(s.keys, num(v, "keysExamined"));
        if matches!(text(v, "stage"), Some("scan" | "seek")) {
            s.docs = add(s.docs, num(v, "numReads"));
        }
    }
    for (_, m) in v.members() {
        match m {
            J::Obj(_) => sbe_stats(m, out),
            J::Arr(items) => items.iter().for_each(|i| sbe_stats(i, out)),
            _ => {}
        }
    }
}

/// One plan step before the heaviest is chosen.
struct Step {
    label: String,
    detail: Vec<String>,
    /// Its time, its inputs' included (0 when not known).
    whole: f64,
    /// Its own time and the documents and keys it examined.
    time: f64,
    work: f64,
    children: Vec<Step>,
}

impl Step {
    fn new(label: String, detail: Vec<String>, stats: Stats, children: Vec<Step>) -> Self {
        let whole = stats.time.unwrap_or(0.0);
        let below: f64 = children.iter().map(|c| c.whole).sum();
        Step {
            label,
            detail,
            whole,
            time: (whole - below).max(0.0),
            work: stats.docs.unwrap_or(0.0) + stats.keys.unwrap_or(0.0),
            children,
        }
    }

    /// The largest own time in the tree.
    fn most_time(&self) -> f64 {
        self.children
            .iter()
            .map(Step::most_time)
            .fold(self.time, f64::max)
    }

    fn node(self, by_time: Option<bool>) -> Node {
        Node {
            label: self.label,
            detail: self.detail.join(" · "),
            own: match by_time {
                Some(true) => self.time,
                Some(false) => self.work,
                None => 0.0,
            },
            children: self.children.into_iter().map(|c| c.node(by_time)).collect(),
        }
    }
}

/// The figures shown for a stage that ran.
fn figures(s: Stats) -> Vec<String> {
    let mut d = Vec::new();
    if let Some(t) = s.time {
        d.push(format!("{} ms", plain_number(t)));
    }
    if let Some(n) = s.returned {
        d.push(format!("{} returned", plain_number(n)));
    }
    if let Some(n) = s.docs {
        d.push(format!("{} examined", counted(n, "document")));
    }
    if let Some(n) = s.keys {
        d.push(format!("{} examined", counted(n, "key")));
    }
    d
}

/// Whether a filter's conditions are all of a kind an index answers
/// (equality, a range, `$in`): its fields, or `None`.
fn indexable(filter: &J) -> Option<Vec<String>> {
    let mut fields = Vec::new();
    for (k, cond) in filter.members() {
        if k == "$and" {
            let J::Arr(items) = cond else { return None };
            for item in items {
                for f in indexable(item)? {
                    if !fields.contains(&f) {
                        fields.push(f);
                    }
                }
            }
            continue;
        }
        if k.starts_with('$') || k == "_id" {
            return None;
        }
        let ok = match cond {
            // A regular expression is answered by an index only when it
            // is anchored at the start: not said.
            J::Obj(ops)
                if ops
                    .iter()
                    .any(|(op, _)| op == "$regex" || op == "$regularExpression") =>
            {
                false
            }
            J::Obj(ops) if wrapper(ops).is_none() => ops.iter().all(|(op, _)| {
                matches!(op.as_str(), "$eq" | "$gt" | "$gte" | "$lt" | "$lte" | "$in")
            }),
            J::Arr(_) => false,
            _ => true,
        };
        if !ok {
            return None;
        }
        if !fields.contains(k) {
            fields.push(k.clone());
        }
    }
    (!fields.is_empty()).then_some(fields)
}

/// A `COLLSCAN` in a plan, if there is one. Depth: the JSON's.
fn collscan(v: &J) -> Option<&J> {
    if text(v, "stage") == Some("COLLSCAN") {
        return Some(v);
    }
    v.members().iter().find_map(|(_, m)| match m {
        J::Obj(_) => collscan(m),
        J::Arr(items) => items.iter().find_map(collscan),
        _ => None,
    })
}

/// Reads one reply.
struct Reader {
    analyze: bool,
    /// Lines above the tree and under it.
    above: Vec<String>,
    notes: Vec<String>,
    /// Stages of pipelines read so far.
    stages: usize,
    /// The statement names the index to use (`hint`): a collection scan
    /// may be what it asked for.
    hinted: bool,
    /// How long the statement took, all of it.
    time: Option<f64>,
}

impl Reader {
    /// The figures of a stage that ran; `sbe` holds the slot-based
    /// engine's, by `planNodeId`.
    fn stats(&self, v: &J, sbe: Option<&HashMap<i64, Stats>>) -> Stats {
        match sbe {
            _ if !self.analyze => Stats::default(),
            Some(map) => num(v, "planNodeId")
                .and_then(|id| map.get(&(id as i64)).copied())
                .unwrap_or_default(),
            None => Stats {
                returned: num(v, "nReturned"),
                time: num(v, "executionTimeMillisEstimate"),
                docs: num(v, "docsExamined"),
                keys: num(v, "keysExamined"),
            },
        }
    }

    /// A stage of a query's plan and its inputs. Depth: the JSON's.
    fn stage(&self, v: &J, sbe: Option<&HashMap<i64, Stats>>) -> Step {
        let name = text(v, "stage").unwrap_or("");
        let stats = self.stats(v, sbe);
        let mut children = Vec::new();
        for (k, m) in v.members() {
            if INPUTS.contains(&k.as_str()) && matches!(m, J::Obj(_)) {
                children.push(self.stage(m, sbe));
            } else if k == "inputStages"
                && let J::Arr(items) = m
            {
                children.extend(
                    items
                        .iter()
                        .filter(|i| matches!(i, J::Obj(_)))
                        .map(|i| self.stage(i, sbe)),
                );
            }
        }
        let mut label = match (name, words(name)) {
            ("", _) => "a stage without a name".to_owned(),
            (n, Some(w)) => format!("{w} ({n})"),
            (n, None) => n.to_owned(),
        };
        let mut detail = if self.analyze {
            figures(stats)
        } else {
            Vec::new()
        };
        match (text(v, "foreignCollection"), text(v, "indexName")) {
            // A join: `shop.customers`, the collection read, in the same
            // database, by the index of its side.
            (Some(from), index) => {
                let _ = write!(
                    label,
                    " from {}",
                    from.split_once('.').map_or(from, |(_, c)| c)
                );
                if let Some(index) = index {
                    detail.push(format!("using {index}"));
                }
            }
            (None, Some(index)) => {
                let _ = write!(label, " on {index}");
            }
            (None, None) => {}
        }
        if self.analyze
            && let Some(n) = num(v, "nCounted")
        {
            detail.push(format!("counted {}", plain_number(n)));
        }
        if words(name).is_none() {
            // Not known here: its fields as they are.
            for (k, m) in v.members() {
                if !HIDDEN.contains(&k.as_str()) && !(k == "indexName" || k == "foreignCollection")
                {
                    detail.push(format!("{k} {}", short(m)));
                }
            }
        } else {
            detail.extend(specifics(v));
        }
        Step::new(label, detail, stats, children)
    }

    /// A query's plan (`{queryPlanner, executionStats}`, a reply or a
    /// `$cursor` stage). `top` for the statement's own query, whose
    /// figures are said beside the tree. `None` if it isn't one, or is
    /// a sharded plan.
    fn query(&mut self, d: &J, top: bool) -> Option<Step> {
        let qp = d.get("queryPlanner")?;
        let wp = qp.get("winningPlan").filter(|w| matches!(w, J::Obj(_)))?;
        if wp.get("shards").is_some() {
            return None;
        }
        let es = d.get("executionStats");
        let stages = es
            .and_then(|e| e.get("executionStages"))
            .filter(|s| matches!(s, J::Obj(_)));
        // The tree drawn, and the slot-based engine's figures.
        let (tree, sbe) = match wp.get("queryPlan").filter(|q| matches!(q, J::Obj(_))) {
            Some(plan) => {
                let mut map = HashMap::new();
                if let Some(s) = stages {
                    sbe_stats(s, &mut map);
                }
                (plan, Some(map))
            }
            None => match stages {
                Some(s) if self.analyze => (s, None),
                _ => (wp, None),
            },
        };
        let step = self.stage(tree, sbe.as_ref());
        if !top {
            return Some(step);
        }
        let engine = if sbe.is_some() {
            "slot-based"
        } else {
            "classic"
        };
        self.notes.push(format!("Engine: {engine}"));
        let rejected = match qp.get("rejectedPlans") {
            Some(J::Arr(r)) => r.len(),
            _ => 0,
        };
        if rejected > 0 {
            let plans = if rejected == 1 { "plan" } else { "plans" };
            self.notes
                .insert(0, format!("Rejected: {rejected} other {plans} (not drawn)"));
        }
        if let Some(t) = es.and_then(|es| num(es, "executionTimeMillis")) {
            self.time = Some(t);
        }
        // A collection scan that keeps few of the documents it reads.
        if let Some(scan) = collscan(tree) {
            let s = self.stats(scan, sbe.as_ref());
            if let (Some(examined), Some(returned)) = (s.docs, s.returned)
                && examined >= MANY
                && returned * 10.0 <= examined
            {
                let mut line = format!(
                    "Reads {} documents to return {}",
                    grouped(examined),
                    grouped(returned)
                );
                // A collection scan is the winning plan alone when no index
                // serves the filter (the planner doesn't weigh one against
                // the other): one that would is named when the filter is of
                // a kind an index answers, and the scan wasn't asked for.
                if rejected == 0
                    && !self.hinted
                    && let Some(fields) = scan.get("filter").and_then(indexable)
                {
                    let names: Vec<String> = fields.iter().map(|f| format!("`{f}`")).collect();
                    let _ = write!(line, ": an index on {} would help", names.join(" and "));
                }
                self.above.push(line);
            }
        }
        Some(step)
    }

    /// A pipeline's stages as a chain, the last at the top; `top` for the
    /// statement's own. `depth` is the levels above it.
    fn pipeline(&mut self, stages: &[J], top: bool, depth: usize) -> Option<Step> {
        self.stages += stages.len();
        if self.stages + depth > MAX_STAGES {
            return None;
        }
        let mut below: Option<Step> = None;
        for (i, s) in stages.iter().enumerate() {
            // The stage is its member named with a `$`.
            let (name, spec) = s
                .members()
                .iter()
                .find(|(k, _)| k.starts_with('$'))
                .map(|(k, v)| (k.as_str(), v))?;
            if name == "$cursor" && i == 0 {
                let mut cursor = self.query(spec, top)?;
                // The stage's own figure, when the plan's root has none.
                if let Some(t) = num(s, "executionTimeMillisEstimate") {
                    cursor.whole = cursor.whole.max(t);
                }
                below = Some(cursor);
                continue;
            }
            let depth = depth + i + 1;
            let mut extra = Vec::new();
            match name {
                "$facet" => {
                    for (facet, chain) in spec.members() {
                        let J::Arr(chain) = chain else { continue };
                        let inner = self.pipeline(chain, false, depth + 1)?;
                        let whole = inner.whole;
                        let mut f = Step::new(
                            format!("facet {}", key(facet)),
                            Vec::new(),
                            Stats::default(),
                            vec![inner],
                        );
                        f.whole = whole;
                        extra.push(f);
                    }
                }
                "$unionWith" | "$lookup" => {
                    if let Some(J::Arr(chain)) = spec.get("pipeline")
                        && chain.iter().any(|c| c.get("$cursor").is_some())
                    {
                        extra.push(self.pipeline(chain, false, depth)?);
                    }
                }
                _ => {}
            }
            let stats = Stats {
                returned: num(s, "nReturned"),
                time: num(s, "executionTimeMillisEstimate"),
                docs: num(s, "totalDocsExamined"),
                keys: num(s, "totalKeysExamined"),
            };
            let (label, mut detail) = pipeline_stage(name, spec);
            if self.analyze {
                let mut f = figures(stats);
                if let Some(n) = num(s, "collectionScans").filter(|n| *n > 0.0) {
                    f.push(format!("{} collection scans", plain_number(n)));
                }
                if let Some(J::Arr(used)) = s.get("indexesUsed")
                    && !used.is_empty()
                {
                    let names: Vec<String> = used
                        .iter()
                        .map(|u| match u {
                            J::Str(s) => s.clone(),
                            other => short(other),
                        })
                        .collect();
                    f.push(format!("using {}", names.join(", ")));
                }
                if matches!(s.get("usedDisk"), Some(J::Bool(true))) {
                    f.push("spilled to disk".into());
                }
                f.append(&mut detail);
                detail = f;
            }
            let mut children: Vec<Step> = below.take().into_iter().collect();
            children.extend(extra);
            below = Some(Step::new(label, detail, stats, children));
        }
        // A stage's time is the pipeline's up to it: the last one's is the
        // whole statement's.
        if top
            && let Some(t) = stages
                .last()
                .and_then(|s| num(s, "executionTimeMillisEstimate"))
        {
            self.time = Some(t);
        }
        below
    }
}

/// What a stage of a query's plan says beyond its name.
fn specifics(v: &J) -> Vec<String> {
    let mut d = Vec::new();
    match v.get("keyPattern") {
        Some(J::Str(s)) => d.push(format!("keys {}", s.trim())),
        Some(k @ J::Obj(_)) => d.push(format!("keys {}", short(k))),
        _ => {}
    }
    if let Some(b) = v.get("indexBounds").and_then(bounds) {
        d.push(format!("bounds {b}"));
    }
    if matches!(v.get("isMultiKey"), Some(J::Bool(true))) {
        d.push("multikey".into());
    }
    if text(v, "direction") == Some("backward") || text(v, "scanDirection") == Some("backward") {
        d.push("backward".into());
    }
    if let (Some(local), Some(foreign)) = (text(v, "localField"), text(v, "foreignField")) {
        d.push(format!("{local} = {foreign}"));
    }
    if let Some(a) = text(v, "asField") {
        d.push(format!("as {a}"));
    }
    if let Some(s) = text(v, "strategy") {
        d.push(s.to_owned());
    }
    if let Some(p) = v.get("sortPattern") {
        d.push(format!("by {}", short(p)));
    }
    for (k, what) in [
        ("limitAmount", "limit"),
        ("skipAmount", "skip"),
        ("minRecord", "_id from"),
        ("maxRecord", "_id to"),
    ] {
        if let Some(n) = v.get(k) {
            d.push(format!("{what} {}", short(n)));
        }
    }
    if let Some(t) = v.get("transformBy") {
        d.push(short(t));
    }
    if let Some(q) = v.get("parsedTextQuery") {
        for k in ["terms", "negatedTerms", "phrases", "negatedPhrases"] {
            if let Some(list @ J::Arr(items)) = q.get(k)
                && !items.is_empty()
            {
                d.push(format!("{k} {}", short(list)));
            }
        }
    }
    if let Some(t) = text(v, "type").filter(|_| text(v, "stage") == Some("EOF")) {
        d.push(t.to_owned());
    }
    if let Some(f) = v.get("filter").filter(|f| !f.members().is_empty()) {
        d.push(format!("filter {}", short(f)));
    }
    d
}

/// The label and details of a stage of a pipeline (`$group`, `$lookup`,
/// …) from its specification.
fn pipeline_stage(name: &str, spec: &J) -> (String, Vec<String>) {
    let mut d = Vec::new();
    let words = match name {
        "$group" => {
            if let Some(id) = spec.get("_id") {
                d.push(format!("by {}", short(id)));
            }
            let fields: Vec<&str> = spec
                .members()
                .iter()
                .map(|(k, _)| k.as_str())
                .filter(|k| *k != "_id")
                .collect();
            if !fields.is_empty() {
                d.push(format!("computes {}", fields.join(", ")));
            }
            "groups"
        }
        "$lookup" => {
            if let (Some(local), Some(foreign)) =
                (text(spec, "localField"), text(spec, "foreignField"))
            {
                d.push(format!("{local} = {foreign}"));
            }
            if let Some(a) = text(spec, "as") {
                d.push(format!("as {a}"));
            }
            if spec.get("unwinding").is_some() {
                d.push("and unwinds".into());
            }
            let from = text(spec, "from").map_or_else(
                || spec.get("from").map(short).unwrap_or_default(),
                str::to_owned,
            );
            return (format!("joins ($lookup) from {from}"), d);
        }
        "$graphLookup" => {
            let from = text(spec, "from").unwrap_or("");
            return (format!("joins recursively ($graphLookup) from {from}"), d);
        }
        "$unionWith" => {
            let coll = text(spec, "coll")
                .map(str::to_owned)
                .or_else(|| match spec {
                    J::Str(s) => Some(s.clone()),
                    _ => None,
                })
                .unwrap_or_default();
            return (format!("adds the documents of {coll} ($unionWith)"), d);
        }
        "$unwind" => {
            let path = match spec {
                J::Str(s) => s.clone(),
                other => text(other, "path").map_or_else(|| short(other), str::to_owned),
            };
            return (format!("unwinds ($unwind) {path}"), d);
        }
        "$sort" => {
            if let Some(k) = spec.get("sortKey") {
                d.push(format!("by {}", short(k)));
            } else {
                d.push(format!("by {}", short(spec)));
            }
            if let Some(l) = spec.get("limit") {
                d.push(format!("limit {}", short(l)));
            }
            "sorts"
        }
        "$facet" => "facets",
        "$internalFacetTeeConsumer" => return ("the $facet's input".into(), d),
        // Their plan only: a statement that writes is never run here.
        "$out" | "$merge" => {
            let into = match spec {
                J::Str(s) => s.clone(),
                other => text(other, "coll")
                    .or_else(|| text(other, "into"))
                    .map_or_else(|| short(other), str::to_owned),
            };
            let words = if name == "$out" {
                "writes the documents to"
            } else {
                "merges the documents into"
            };
            d.push(short(spec));
            return (format!("{words} {into} ({name})"), d);
        }
        _ => {
            let words = match name {
                "$project" => "projection",
                "$match" => "filters",
                "$limit" => "limit",
                "$skip" => "skip",
                "$count" => "counts",
                "$addFields" | "$set" => "adds fields",
                "$unset" => "removes fields",
                "$replaceRoot" | "$replaceWith" => "replaces the root",
                "$sample" => "samples",
                "$sortByCount" => "counts by value",
                "$bucket" | "$bucketAuto" => "buckets",
                "$setWindowFields" => "window functions",
                "$redact" => "redacts",
                "$densify" => "densifies",
                "$fill" => "fills",
                "$geoNear" => "nearest first",
                _ => "",
            };
            if !matches!(spec, J::Obj(m) if m.is_empty()) {
                d.push(short(spec));
            }
            if words.is_empty() {
                return (name.to_owned(), d);
            }
            words
        }
    };
    (format!("{words} ({name})"), d)
}

/// What a plan says: lines above the tree, the tree, lines under it.
pub(super) struct Plan {
    pub above: Vec<String>,
    pub nodes: Vec<Node>,
    pub notes: Vec<String>,
}

/// A reply as plan steps, or `None` when it isn't of a shape read here.
pub(super) fn plan(json: &str, analyze: bool) -> Option<Plan> {
    let doc: J = serde_json::from_str(json).ok()?;
    if !matches!(doc, J::Obj(_)) || doc.get("shards").is_some() {
        return None;
    }
    let mut r = Reader {
        analyze,
        above: Vec::new(),
        notes: Vec::new(),
        stages: 0,
        hinted: doc.get("command").and_then(|c| c.get("hint")).is_some(),
        time: None,
    };
    let root = match doc.get("stages") {
        Some(J::Arr(stages)) => r.pipeline(stages, true, 0)?,
        Some(_) => return None,
        None => r.query(&doc, true)?,
    };
    if analyze && let Some(t) = r.time {
        r.notes
            .insert(0, format!("Execution time: {} ms", plain_number(t)));
    }
    // The heaviest step is the one that took the most time of its own;
    // when no step took a millisecond (the server counts whole ones), the
    // one that examined the most documents and keys.
    let by_time = analyze.then(|| root.most_time() > 0.0);
    Some(Plan {
        above: r.above,
        nodes: vec![root.node(by_time)],
        notes: r.notes,
    })
}

/// JSON indented, its members in their order; text that isn't JSON as it
/// is.
pub(super) fn indented(json: &str) -> String {
    /// Depth: the JSON's.
    fn write(v: &J, indent: usize, out: &mut String) {
        let pad = "  ".repeat(indent + 1);
        match v {
            J::Arr(items) if !items.is_empty() => {
                out.push_str("[\n");
                for (i, item) in items.iter().enumerate() {
                    out.push_str(&pad);
                    write(item, indent + 1, out);
                    out.push_str(if i + 1 < items.len() { ",\n" } else { "\n" });
                }
                out.push_str(&"  ".repeat(indent));
                out.push(']');
            }
            J::Obj(members) if !members.is_empty() => {
                out.push_str("{\n");
                for (i, (k, m)) in members.iter().enumerate() {
                    out.push_str(&pad);
                    out.push_str(&quote(k));
                    out.push_str(": ");
                    write(m, indent + 1, out);
                    out.push_str(if i + 1 < members.len() { ",\n" } else { "\n" });
                }
                out.push_str(&"  ".repeat(indent));
                out.push('}');
            }
            J::Arr(_) => out.push_str("[]"),
            J::Obj(_) => out.push_str("{}"),
            J::Str(s) => out.push_str(&quote(s)),
            J::Num(n) => out.push_str(&plain_number(*n)),
            J::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            J::Null => out.push_str("null"),
        }
    }
    match serde_json::from_str::<J>(json) {
        Ok(v) => {
            let mut out = String::new();
            write(&v, 0, &mut out);
            out
        }
        Err(_) => json.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    /// A captured reply and the tree expected of it.
    macro_rules! plan {
        ($name:literal) => {
            (
                $name,
                include_str!(concat!("mongodb_plans/", $name, ".json")),
                include_str!(concat!("mongodb_plans/", $name, ".txt")),
            )
        };
    }

    /// Replies of `{explain: …, verbosity: …}` as the adapter sends it:
    /// `<version>-<statement>-<engine>-<estimated|analyzed>.json` in
    /// `mongodb_plans/`, with `queryPlanner` and `executionStats`
    /// verbosity, from MongoDB 6.0.28, 7.0.48 and 8.0.38 (standalone, in
    /// containers), each with the tree expected beside it (`.txt`).
    /// Written by `mongosh` (`EJSON.stringify(reply, null, 1)`, relaxed
    /// Extended JSON), `serverParameters` and the server's host name left
    /// out. Each statement ran with the server's default engine, then with
    /// `internalQueryFrameworkControl: "trySbeEngine"` on 7.0 and 8.0;
    /// the file's name says which engine the reply is in (its
    /// `explainVersion`). 7.0.48's default is the classic engine
    /// (`forceClassicEngine`); 6.0.28 runs only the `$group` here in the
    /// slot-based engine, and `find` in the classic one whatever it is
    /// told.
    ///
    /// The data, in a database `shop`: 20,000 `orders` (`_id` 1 to 20000,
    /// `status` one of four, "returned" for one in 50, `customer_id` 1 to
    /// 500, `total`, `placed`, `note` "fragile parcel" for one in 100,
    /// `loc` a point), indexes `{status: 1}`, `{customer_id: 1, total:
    /// -1}`, `{note: "text"}`, `{loc: "2dsphere"}`; 500 `customers` (`_id`,
    /// `name`, `city`); 5,000 `events` in a collection clustered by `_id`.
    /// The statements, as commands:
    ///
    /// - collscan: `{find: "orders", filter: {total: {$gt: 998}}}`
    /// - ixscan: `{find: "orders", filter: {status: "returned"}}`
    /// - ixsort: `{find: "orders", filter: {status: "returned"}, sort: {total: -1}, limit: 10}`
    /// - covered: `{find: "orders", filter: {status: "returned"}, projection: {_id: 0, status: 1}}`
    /// - indexsort: `{find: "orders", filter: {customer_id: 42}, sort: {total: -1}}`
    /// - memsort: `{find: "orders", filter: {}, sort: {total: 1}, limit: 5}`
    /// - count: `{count: "orders", query: {status: "returned"}}`
    /// - countdocs: `{aggregate: "orders", pipeline: [{$match: {status: "returned"}},
    ///   {$group: {_id: 1, n: {$sum: 1}}}], cursor: {}}` (`countDocuments`)
    /// - estimated: `{count: "orders"}` (`estimatedDocumentCount`)
    /// - distinct: `{distinct: "orders", key: "status"}`
    /// - or: `{find: "orders", filter: {$or: [{status: "returned"}, {customer_id: 7}]}}`
    /// - id: `{find: "orders", filter: {_id: 123}}`
    /// - group: `{aggregate: "orders", pipeline: [{$group: {_id: "$status", n: {$sum: 1},
    ///   total: {$sum: "$total"}}}], cursor: {}}`
    /// - lookup: `{aggregate: "orders", pipeline: [{$match: {status: "returned"}},
    ///   {$lookup: {from: "customers", localField: "customer_id", foreignField: "_id",
    ///   as: "customer"}}, {$unwind: "$customer"}, {$group: {_id: "$customer.city",
    ///   n: {$sum: 1}}}, {$sort: {n: -1}}], cursor: {}}`
    /// - pushed: `{aggregate: "orders", pipeline: [{$match: {status: "returned"}},
    ///   {$sort: {total: -1}}, {$limit: 5}], cursor: {}}` (all in the query)
    /// - facet: `{aggregate: "orders", pipeline: [{$match: {customer_id: {$lt: 20}}},
    ///   {$facet: {by_status: [{$group: {_id: "$status", n: {$sum: 1}}}],
    ///   top: [{$sort: {total: -1}}, {$limit: 3}, {$project: {total: 1}}]}}], cursor: {}}`
    /// - union: `{aggregate: "customers", pipeline: [{$match: {city: "north"}},
    ///   {$project: {name: 1}}, {$unionWith: {coll: "orders", pipeline:
    ///   [{$match: {status: "returned"}}, {$project: {name: "$status"}}]}}], cursor: {}}`
    /// - text: `{find: "orders", filter: {$text: {$search: "fragile"}}}`
    /// - geo: `{find: "orders", filter: {loc: {$near: {$geometry: {type: "Point",
    ///   coordinates: [10, 10]}, $maxDistance: 500000}}}}`
    /// - clustered: `{find: "events", filter: {_id: {$gte: 100, $lt: 200}}}`
    /// - eof: `{find: "nothing_here", filter: {a: 1}}` (no such collection)
    const PLANS: &[(&str, &str, &str)] = &[
        plan!("6.0-collscan-classic-analyzed"),
        plan!("6.0-collscan-classic-estimated"),
        plan!("6.0-count-classic-analyzed"),
        plan!("6.0-count-classic-estimated"),
        plan!("6.0-covered-classic-analyzed"),
        plan!("6.0-covered-classic-estimated"),
        plan!("6.0-distinct-classic-analyzed"),
        plan!("6.0-distinct-classic-estimated"),
        plan!("6.0-group-sbe-analyzed"),
        plan!("6.0-group-sbe-estimated"),
        plan!("6.0-id-classic-analyzed"),
        plan!("6.0-id-classic-estimated"),
        plan!("6.0-ixsort-classic-analyzed"),
        plan!("6.0-ixsort-classic-estimated"),
        plan!("6.0-lookup-classic-analyzed"),
        plan!("6.0-lookup-classic-estimated"),
        plan!("6.0-memsort-classic-analyzed"),
        plan!("6.0-memsort-classic-estimated"),
        plan!("7.0-collscan-classic-analyzed"),
        plan!("7.0-collscan-classic-estimated"),
        plan!("7.0-collscan-sbe-analyzed"),
        plan!("7.0-collscan-sbe-estimated"),
        plan!("7.0-count-classic-analyzed"),
        plan!("7.0-count-classic-estimated"),
        plan!("7.0-covered-classic-analyzed"),
        plan!("7.0-covered-classic-estimated"),
        plan!("7.0-covered-sbe-analyzed"),
        plan!("7.0-covered-sbe-estimated"),
        plan!("7.0-distinct-classic-analyzed"),
        plan!("7.0-distinct-classic-estimated"),
        plan!("7.0-group-classic-analyzed"),
        plan!("7.0-group-classic-estimated"),
        plan!("7.0-group-sbe-analyzed"),
        plan!("7.0-group-sbe-estimated"),
        plan!("7.0-id-classic-analyzed"),
        plan!("7.0-id-classic-estimated"),
        plan!("7.0-ixsort-classic-analyzed"),
        plan!("7.0-ixsort-classic-estimated"),
        plan!("7.0-ixsort-sbe-analyzed"),
        plan!("7.0-ixsort-sbe-estimated"),
        plan!("7.0-lookup-classic-analyzed"),
        plan!("7.0-lookup-classic-estimated"),
        plan!("7.0-lookup-sbe-analyzed"),
        plan!("7.0-lookup-sbe-estimated"),
        plan!("7.0-memsort-classic-analyzed"),
        plan!("7.0-memsort-classic-estimated"),
        plan!("8.0-clustered-classic-analyzed"),
        plan!("8.0-clustered-classic-estimated"),
        plan!("8.0-collscan-classic-analyzed"),
        plan!("8.0-collscan-classic-estimated"),
        plan!("8.0-collscan-sbe-analyzed"),
        plan!("8.0-collscan-sbe-estimated"),
        plan!("8.0-count-classic-analyzed"),
        plan!("8.0-count-classic-estimated"),
        plan!("8.0-countdocs-sbe-analyzed"),
        plan!("8.0-countdocs-sbe-estimated"),
        plan!("8.0-covered-classic-analyzed"),
        plan!("8.0-covered-classic-estimated"),
        plan!("8.0-covered-sbe-analyzed"),
        plan!("8.0-covered-sbe-estimated"),
        plan!("8.0-distinct-classic-analyzed"),
        plan!("8.0-distinct-classic-estimated"),
        plan!("8.0-eof-classic-analyzed"),
        plan!("8.0-eof-classic-estimated"),
        plan!("8.0-estimated-classic-analyzed"),
        plan!("8.0-estimated-classic-estimated"),
        plan!("8.0-facet-classic-analyzed"),
        plan!("8.0-facet-classic-estimated"),
        plan!("8.0-geo-classic-analyzed"),
        plan!("8.0-geo-classic-estimated"),
        plan!("8.0-group-sbe-analyzed"),
        plan!("8.0-group-sbe-estimated"),
        plan!("8.0-id-classic-analyzed"),
        plan!("8.0-id-classic-estimated"),
        plan!("8.0-indexsort-classic-analyzed"),
        plan!("8.0-indexsort-classic-estimated"),
        plan!("8.0-ixscan-classic-analyzed"),
        plan!("8.0-ixscan-classic-estimated"),
        plan!("8.0-ixsort-classic-analyzed"),
        plan!("8.0-ixsort-classic-estimated"),
        plan!("8.0-ixsort-sbe-analyzed"),
        plan!("8.0-ixsort-sbe-estimated"),
        plan!("8.0-lookup-classic-analyzed"),
        plan!("8.0-lookup-classic-estimated"),
        plan!("8.0-lookup-sbe-analyzed"),
        plan!("8.0-lookup-sbe-estimated"),
        plan!("8.0-memsort-classic-analyzed"),
        plan!("8.0-memsort-classic-estimated"),
        plan!("8.0-or-classic-analyzed"),
        plan!("8.0-or-classic-estimated"),
        plan!("8.0-pushed-classic-analyzed"),
        plan!("8.0-pushed-classic-estimated"),
        plan!("8.0-pushed-sbe-analyzed"),
        plan!("8.0-pushed-sbe-estimated"),
        plan!("8.0-text-classic-analyzed"),
        plan!("8.0-text-classic-estimated"),
        plan!("8.0-union-classic-analyzed"),
        plan!("8.0-union-classic-estimated"),
    ];

    fn tree(json: &str, analyze: bool) -> String {
        super::super::mongodb_text(json, analyze)
    }

    /// Each captured reply draws as the tree beside it, whole: labels,
    /// figures, the line above and the notes under it, the step marked.
    /// Every one is read (none falls back to text), an analysed plan has
    /// its heaviest step marked unless nothing in it read anything, an
    /// estimated one has no mark.
    #[test]
    fn captured_plans_become_trees() {
        for (name, json, expected) in PLANS {
            let analyze = name.ends_with("-analyzed");
            let text = tree(json, analyze);
            assert_eq!(text, expected.trim_end(), "{name}");
            assert!(super::plan(json, analyze).is_some(), "{name}");
            let nothing_read = name.contains("-eof-") || name.contains("-estimated-classic");
            assert_eq!(
                text.contains("◀ most work"),
                analyze && !nothing_read,
                "{name}"
            );
            let engine = if name.contains("-sbe-") {
                "Engine: slot-based"
            } else {
                "Engine: classic"
            };
            assert!(text.ends_with(engine), "{name}");
        }
    }

    /// A stage not known here, in a query's plan or a pipeline, is drawn
    /// under its own name with its fields, never dropped.
    #[test]
    fn stages_not_known_are_drawn_with_their_fields() {
        let json = r#"{"explainVersion": "1", "queryPlanner": {"winningPlan": {"stage": "WARP_SCAN",
            "speed": 9, "where": {"a": {"$gt": {"$numberLong": "1"}}, "at": {"$date": "2026-12-09T00:00:00Z"}},
            "works": 3, "inputStage": {"stage": "IXSCAN", "indexName": "a_1",
            "keyPattern": {"a": 1, "b.c": -1}, "direction": "backward"}}, "rejectedPlans": [{}, {}]}}"#;
        assert_eq!(
            tree(json, false),
            "WARP_SCAN  (speed 9 · where {a: {$gt: 1}, at: ISODate(\"2026-12-09T00:00:00Z\")})\n\
             └─ index scan (IXSCAN) on a_1  (keys {a: 1, \"b.c\": -1} · backward)\n\n\
             Rejected: 2 other plans (not drawn)\nEngine: classic"
        );
        let json = r#"{"stages": [{"$cursor": {"queryPlanner": {"winningPlan": {"stage": "EOF"}}}},
            {"$vectorDance": {"steps": 3}, "nReturned": 2, "executionTimeMillisEstimate": 5},
            {"$limit": {"$numberLong": "2"}, "nReturned": 2, "executionTimeMillisEstimate": 5}]}"#;
        assert_eq!(
            tree(json, true),
            "limit ($limit)  (5 ms · 2 returned · 2)\n\
             └─ $vectorDance  (5 ms · 2 returned · {steps: 3})  ◀ most work\n   \
                └─ nothing to read (EOF)\n\n\
             Execution time: 5 ms\nEngine: classic"
        );
    }

    /// Names, filters and fields from the plan are data: an escape
    /// sequence in one is drawn as text, on the step's line.
    #[test]
    fn escape_sequences_are_drawn_as_text() {
        let json = r#"{"queryPlanner": {"winningPlan": {"stage": "X\u001b[2J", "indexName": "i\u0007",
            "inputStage": {"stage": "FETCH", "filter": {"a\nb": "\u009b31m"}}}}}"#;
        let text = tree(json, false);
        assert!(
            !text.chars().any(|c| c.is_control() && c != '\n'),
            "{text:?}"
        );
        assert_eq!(text.lines().count(), 4, "{text}");
        let json = r#"{"queryPlanner": {"winningPlan": {"stage": "COLLSCAN", "filter": {"a": 1}}},
            "executionStats": {"executionStages": {"stage": "COLLSCAN", "filter": {"f\u001b]0;x\u0007": 1},
            "nReturned": 1, "docsExamined": 5000}}}"#;
        let text = tree(json, true);
        assert!(
            !text.chars().any(|c| c.is_control() && c != '\n'),
            "{text:?}"
        );
        assert!(
            text.starts_with("Reads 5,000 documents to return 1: an index on `f"),
            "{text}"
        );
    }

    #[test]
    fn numbers_in_sentences_are_grouped() {
        assert_eq!(super::grouped(0.0), "0");
        assert_eq!(super::grouped(999.0), "999");
        assert_eq!(super::grouped(1000.0), "1,000");
        assert_eq!(super::grouped(1_234_567.0), "1,234,567");
        assert_eq!(super::grouped(-20_000.0), "-20,000");
    }

    /// The index named is one whose fields the filter compares as an
    /// index answers; anything else names none.
    #[test]
    fn an_index_is_named_only_for_what_one_answers() {
        let fields = |json: &str| {
            let j: super::J = serde_json::from_str(json).expect("JSON");
            super::indexable(&j)
        };
        assert_eq!(
            fields(r#"{"total": {"$gt": 9}}"#),
            Some(vec!["total".into()])
        );
        assert_eq!(
            fields(r#"{"$and": [{"status": {"$eq": "a"}}, {"total": {"$lt": 3, "$gte": 1}}]}"#),
            Some(vec!["status".into(), "total".into()])
        );
        assert_eq!(
            fields(r#"{"at": {"$date": "2026-01-01T00:00:00Z"}}"#),
            Some(vec!["at".into()])
        );
        for json in [
            r#"{}"#,
            r#"{"$or": [{"a": 1}, {"b": 2}]}"#,
            r#"{"a": {"$ne": 1}}"#,
            r#"{"a": {"$regex": "x", "$options": ""}}"#,
            r#"{"$expr": {"$gt": ["$a", "$b"]}}"#,
            r#"{"a": {"$exists": false}}"#,
            r#"{"_id": {"$gt": 1}}"#,
            r#"{"$and": [{"a": 1}, {"b": {"$nin": [1]}}]}"#,
        ] {
            assert_eq!(fields(json), None, "{json}");
        }
    }

    /// What the milestone asks of the captured plans, on each version: a
    /// collection scan, an index scan, a covered query, a sort in memory,
    /// a `$lookup` and a `$group`, each with its words and the server's
    /// name.
    #[test]
    fn each_version_draws_the_plans_asked_for() {
        for version in ["6.0", "7.0", "8.0"] {
            for (statement, words) in [
                ("collscan", "reads every document (COLLSCAN)"),
                ("ixsort", "index scan (IXSCAN) on status_1"),
                ("ixsort", "fetches the documents (FETCH)"),
                (
                    "covered",
                    "covered projection, from the index alone (PROJECTION_COVERED)",
                ),
                ("memsort", "sorts in memory (SORT)"),
                ("lookup", "from customers"),
                ("group", "groups ("),
            ] {
                for verbosity in ["estimated", "analyzed"] {
                    let found = PLANS.iter().any(|(name, _, expected)| {
                        name.starts_with(&format!("{version}-{statement}-"))
                            && name.ends_with(verbosity)
                            && expected.contains(words)
                    });
                    assert!(found, "{version} {statement} {verbosity}: {words}");
                }
            }
        }
    }
}
