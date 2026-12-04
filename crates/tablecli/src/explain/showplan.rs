//! SQL Server showplan XML (`SET SHOWPLAN_XML` / `SET STATISTICS XML`) as
//! plan steps: each statement, then its operators (`RelOp`) nested as they
//! run.
//!
//! The documents are machine-written, so a small element reader does: tags,
//! attributes and the five entities plus character references. Text content,
//! comments, CDATA and processing instructions are skipped.

use std::fmt::Write as _;

use super::Node;

/// An XML element: its name (without a namespace prefix), attributes and
/// child elements.
#[derive(Debug, Default)]
struct Element {
    name: String,
    attrs: Vec<(String, String)>,
    children: Vec<Element>,
}

impl Element {
    fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    fn num(&self, name: &str) -> Option<f64> {
        self.attr(name)?.parse().ok()
    }

    /// The first descendant named `name` that belongs to this operator, not
    /// to a nested one.
    fn own(&self, name: &str) -> Option<&Element> {
        self.children.iter().find_map(|c| {
            if c.name == name {
                Some(c)
            } else if c.name == "RelOp" {
                None
            } else {
                c.own(name)
            }
        })
    }
}

/// Replaces `&lt;`, `&gt;`, `&amp;`, `&quot;`, `&apos;` and `&#…;`.
fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        rest = &rest[amp..];
        let Some(semi) = rest.find(';') else {
            break;
        };
        let entity = &rest[1..semi];
        let c = match entity {
            "lt" => Some('<'),
            "gt" => Some('>'),
            "amp" => Some('&'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => entity
                .strip_prefix("#x")
                .map(|h| u32::from_str_radix(h, 16).ok())
                .unwrap_or_else(|| entity.strip_prefix('#').and_then(|d| d.parse().ok()))
                .and_then(char::from_u32),
        };
        match c {
            Some(c) => {
                out.push(c);
                rest = &rest[semi + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// `name="value" name='value' …` up to the end of a tag.
fn attributes(s: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut rest = s.trim_start();
    while let Some(eq) = rest.find('=') {
        let name = rest[..eq].trim();
        let after = rest[eq + 1..].trim_start();
        let Some(quote) = after.chars().next().filter(|c| *c == '"' || *c == '\'') else {
            break;
        };
        let Some(close) = after[1..].find(quote) else {
            break;
        };
        out.push((local(name).to_owned(), unescape(&after[1..=close])));
        rest = after[close + 2..].trim_start();
    }
    out
}

/// `ns:name` → `name`.
fn local(name: &str) -> &str {
    name.rsplit(':').next().unwrap_or(name)
}

/// How deep elements may nest. Each operator is a `RelOp` and the element
/// of its kind (`NestedLoops`, `Hash`, …), below a handful of wrappers: so
/// about 600 operators, one inside the other. That is far more than a real
/// plan has, and little enough that reading one, which recurses through
/// the operators, fits in a tokio worker's 2 MiB stack even in a debug
/// build (the tests read 600 on such a stack). It bounds the recursion of
/// everything here that walks the elements (and of their drop).
const MAX_ELEMENTS_DEEP: usize = 1216;

/// The root element of `xml`. Reading is a loop, not a recursion; a
/// document nested deeper than [`MAX_ELEMENTS_DEEP`] is refused.
fn parse(xml: &str) -> Result<Element, String> {
    let mut stack: Vec<Element> = vec![Element::default()];
    let mut rest = xml;
    while let Some(lt) = rest.find('<') {
        rest = &rest[lt..];
        let skip_to = |end: &str| rest.find(end).map(|i| i + end.len());
        let consumed = if rest.starts_with("<!--") {
            skip_to("-->")
        } else if rest.starts_with("<![CDATA[") {
            skip_to("]]>")
        } else if rest.starts_with("<?") {
            skip_to("?>")
        } else if rest.starts_with("<!") {
            skip_to(">")
        } else {
            // A tag: `>` can't appear inside a quoted attribute value here
            // (the server escapes it), but be safe and skip quoted runs.
            let mut quote = None;
            let end = rest.char_indices().skip(1).find_map(|(i, c)| {
                match (quote, c) {
                    (None, '"' | '\'') => quote = Some(c),
                    (Some(q), c) if c == q => quote = None,
                    (None, '>') => return Some(i),
                    _ => {}
                }
                None
            });
            let Some(end) = end else {
                return Err("unterminated tag in the plan".into());
            };
            let tag = &rest[1..end];
            if let Some(name) = tag.strip_prefix('/') {
                let done = stack.pop().filter(|_| !stack.is_empty());
                let (Some(done), Some(parent)) = (done, stack.last_mut()) else {
                    return Err(format!("unexpected </{}> in the plan", name.trim()));
                };
                parent.children.push(done);
            } else {
                let (tag, closed) = match tag.strip_suffix('/') {
                    Some(t) => (t, true),
                    None => (tag, false),
                };
                let name_end = tag
                    .find(|c: char| c.is_ascii_whitespace())
                    .unwrap_or(tag.len());
                let element = Element {
                    name: local(&tag[..name_end]).to_owned(),
                    attrs: attributes(&tag[name_end..]),
                    children: Vec::new(),
                };
                if closed {
                    if let Some(parent) = stack.last_mut() {
                        parent.children.push(element);
                    }
                } else if stack.len() > MAX_ELEMENTS_DEEP {
                    return Err("the plan is nested too deeply".into());
                } else {
                    stack.push(element);
                }
            }
            Some(end + 1)
        };
        let Some(consumed) = consumed else {
            return Err("unterminated markup in the plan".into());
        };
        rest = &rest[consumed..];
    }
    if stack.len() != 1 {
        return Err("the plan ended early".into());
    }
    stack
        .pop()
        .and_then(|doc| doc.children.into_iter().next())
        .ok_or_else(|| "empty plan".into())
}

/// `0.00673492` → `0.0067`; `1234.5` → `1235`: about three significant
/// digits, as costs span many orders of magnitude.
pub(super) fn cost(c: f64) -> String {
    if c >= 100.0 {
        format!("{c:.0}")
    } else if c >= 1.0 {
        format!("{c:.2}")
    } else if c == 0.0 {
        "0".into()
    } else {
        let digits = (-c.log10()).ceil().clamp(0.0, 12.0) as usize + 2;
        format!("{c:.digits$}")
    }
}

/// `n` and what it counts: `1 row`, `2 rows`, `0.5 rows`.
pub(super) fn counted(n: f64, what: &str) -> String {
    let n = rows(n);
    let s = if n == "1" { "" } else { "s" };
    format!("{n} {what}{s}")
}

pub(super) fn rows(r: f64) -> String {
    if r.fract() == 0.0 || r >= 100.0 {
        format!("{r:.0}")
    } else {
        format!("{r:.1}")
    }
}

/// `[dbo].[orders] [o]`, `using [ix]` from an operator's `Object`.
fn object_label(object: &Element) -> String {
    let mut out = String::new();
    let name: Vec<&str> = ["Schema", "Table"]
        .iter()
        .filter_map(|k| object.attr(k))
        .collect();
    if !name.is_empty() {
        let _ = write!(out, " on {}", name.join("."));
    }
    if let Some(alias) = object.attr("Alias")
        && Some(alias) != object.attr("Table")
    {
        let _ = write!(out, " {alias}");
    }
    if let Some(index) = object.attr("Index") {
        let _ = write!(out, " using {index}");
    }
    out
}

/// How the heaviest step is weighed: by estimated cost, or (in an actual
/// plan that has times) by time.
#[derive(Clone, Copy)]
struct Weigh {
    analyze: bool,
    by_time: bool,
}

/// An operator, and its whole figure (cost or time, with what is below
/// it).
///
/// Times: an operator in row mode gives the time with the operators below
/// it, one in batch mode its own alone (`ActualExecutionMode`); across
/// threads, the longest.
fn relop(op: &Element, w: Weigh) -> (Node, f64) {
    let physical = op.attr("PhysicalOp").unwrap_or("?");
    let mut label = physical.to_owned();
    if let Some(logical) = op.attr("LogicalOp").filter(|l| *l != physical) {
        let _ = write!(label, " ({logical})");
    }
    if let Some(object) = op.own("Object") {
        label.push_str(&object_label(object));
    }
    let total = op.num("EstimatedTotalSubtreeCost").unwrap_or(0.0);
    let mut detail = Vec::new();
    let (mut ms, mut batch) = (None::<f64>, false);
    if w.analyze
        && let Some(runtime) = op.own("RunTimeInformation")
    {
        let threads = runtime
            .children
            .iter()
            .filter(|t| t.name == "RunTimeCountersPerThread");
        let mut actual = 0.0;
        for t in threads {
            actual += t.num("ActualRows").unwrap_or(0.0);
            if let Some(e) = t.num("ActualElapsedms") {
                ms = Some(ms.map_or(e, |m| m.max(e)));
            }
            batch |= t.attr("ActualExecutionMode") == Some("Batch");
        }
        detail.push(counted(actual, "row"));
        if let Some(ms) = ms {
            detail.push(format!("{ms} ms"));
        }
    }
    detail.push(format!("cost {}", cost(total)));
    if let Some(r) = op.num("EstimateRows") {
        detail.push(format!("~{}", counted(r, "row")));
    }
    if let Some(filter) = op
        .own("Predicate")
        .and_then(|p| p.children.first())
        .and_then(|s| s.attr("ScalarString"))
    {
        detail.push(format!("where {filter}"));
    }
    let (children, wholes): (Vec<Node>, Vec<f64>) = steps(op, w).into_iter().unzip();
    let below: f64 = wholes.iter().sum();
    let (own, whole) = if !w.by_time {
        ((total - children_costs(op)).max(0.0), total)
    } else {
        match ms {
            Some(ms) if batch => (ms, ms + below),
            Some(ms) => ((ms - below).max(0.0), ms.max(below)),
            None => (0.0, below),
        }
    };
    let node = Node {
        label,
        detail: detail.join(" · "),
        own,
        children,
    };
    (node, whole)
}

/// Subtree costs of the operators directly below `el`.
fn children_costs(el: &Element) -> f64 {
    el.children
        .iter()
        .map(|c| {
            if c.name == "RelOp" {
                c.num("EstimatedTotalSubtreeCost").unwrap_or(0.0)
            } else {
                children_costs(c)
            }
        })
        .sum()
}

/// A statement: its type, estimated cost and rows, then its plan.
fn statement(stmt: &Element, w: Weigh) -> (Node, f64) {
    let mut detail = Vec::new();
    if let Some(c) = stmt.num("StatementSubTreeCost") {
        detail.push(format!("cost {}", cost(c)));
    }
    if let Some(r) = stmt.num("StatementEstRows") {
        detail.push(format!("~{}", counted(r, "row")));
    }
    let (children, wholes): (Vec<Node>, Vec<f64>) = steps(stmt, w).into_iter().unzip();
    let node = Node {
        label: stmt.attr("StatementType").unwrap_or("statement").to_owned(),
        detail: detail.join(" · "),
        own: 0.0,
        children,
    };
    (node, wholes.iter().sum())
}

/// The statements and operators directly below `el` (looking through
/// wrapper elements such as `QueryPlan` or `NestedLoops`).
fn steps(el: &Element, w: Weigh) -> Vec<(Node, f64)> {
    let mut out = Vec::new();
    for c in &el.children {
        if c.name == "RelOp" {
            out.push(relop(c, w));
        } else if c.name.starts_with("Stmt") && c.attr("StatementType").is_some() {
            out.push(statement(c, w));
        } else {
            out.extend(steps(c, w));
        }
    }
    out
}

/// Whether any operator below `el` took a measurable time.
fn has_times(el: &Element) -> bool {
    (el.name == "RunTimeCountersPerThread" && el.num("ActualElapsedms").is_some_and(|t| t > 0.0))
        || el.children.iter().any(has_times)
}

/// Plan steps from showplan documents: one root per statement, or the plan
/// itself for a single statement (its top operator has the same cost and
/// rows). An actual plan marks the step that took the most time, an
/// estimated one (or an actual one where nothing took a millisecond) the
/// costliest.
pub(super) fn nodes(docs: &[String], analyze: bool) -> Result<Vec<Node>, String> {
    fn is_statement(el: &Element) -> bool {
        el.name.starts_with("Stmt") && el.attr("StatementType").is_some()
    }
    fn statements(el: &Element) -> usize {
        usize::from(is_statement(el)) + el.children.iter().map(statements).sum::<usize>()
    }
    let roots = docs
        .iter()
        .map(|doc| parse(doc))
        .collect::<Result<Vec<_>, _>>()?;
    let w = Weigh {
        analyze,
        by_time: analyze && roots.iter().any(has_times),
    };
    let mut out = Vec::new();
    let mut count = 0;
    for root in &roots {
        count += statements(root);
        out.extend(steps(root, w).into_iter().map(|(n, _)| n));
    }
    if count == 1 && out.len() == 1 && !out[0].children.is_empty() {
        out = std::mem::take(&mut out[0].children);
    }
    if out.is_empty() {
        return Err("no plan".into());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_elements_attributes_and_entities() {
        let root = parse(
            "<?xml version=\"1.0\"?><!-- c --><a x=\"1 &lt; 2 &amp;&#65;&#x42;\" y='q\"'>\
             text<b/><p:c z=\"&gt;\"></p:c></a>",
        )
        .expect("parsed");
        assert_eq!(root.name, "a");
        assert_eq!(root.attr("x"), Some("1 < 2 &AB"));
        assert_eq!(root.attr("y"), Some("q\""));
        assert_eq!(root.children.len(), 2);
        assert_eq!(root.children[1].name, "c");
        assert_eq!(root.children[1].attr("z"), Some(">"));
        assert!(parse("<a><b></a>").is_err());
        assert!(parse("<a").is_err());
        assert!(parse("</a>").is_err());
        assert!(parse("").is_err());
        assert_eq!(unescape("a & b &bogus; c"), "a & b &bogus; c");
    }

    #[test]
    fn costs_keep_three_digits() {
        assert_eq!(cost(0.00673492), "0.00673");
        assert_eq!(cost(0.5), "0.500");
        assert_eq!(cost(12.3456), "12.35");
        assert_eq!(cost(1234.4), "1234");
        assert_eq!(cost(0.0), "0");
        assert_eq!(rows(2.0), "2");
        assert_eq!(rows(1.53), "1.5");
        assert_eq!(counted(1.0, "row"), "1 row");
        assert_eq!(counted(0.0, "row"), "0 rows");
        assert_eq!(counted(2.0, "worker"), "2 workers");
        assert_eq!(counted(0.5, "row"), "0.5 rows");
        assert_eq!(counted(1.04, "row"), "1.0 rows");
    }
}
