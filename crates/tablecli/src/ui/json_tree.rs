//! The cell viewer's JSON tree: objects and arrays fold and unfold, a value
//! or its path (`.items[2].name`) can be copied.
//!
//! JSON is parsed here rather than with `serde_json`, which would sort keys
//! and rewrite numbers (`1.10` → `1.1`): the tree shows keys in their order
//! and scalars exactly as stored.

use std::collections::HashSet;

use crossterm::event::KeyCode;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;

use crate::ui::theme::Theme;

/// A parsed JSON value. Keys keep their quotes and escapes as written;
/// scalars are their source text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Node {
    Object(Vec<(String, Node)>),
    Array(Vec<Node>),
    Scalar(String),
    /// A MongoDB Extended JSON value (`{"$oid": "…"}`) read as what it
    /// stands for, in the shell's syntax (`ObjectId("…")`): one line in
    /// the tree, copied as shown; its JSON is kept for the document
    /// around it (see [`read_extended`]).
    Typed {
        shown: String,
        json: Box<Node>,
    },
}

/// `node` with each MongoDB Extended JSON value in it (`{"$oid": …}`,
/// `{"$date": …}`, `{"$numberLong": …}`, …) made a [`Node::Typed`] in the
/// shell's syntax, for a MongoDB result: a server's reply full of longs
/// and dates reads as values, not as objects of one key.
pub(crate) fn read_extended(node: Node) -> Node {
    match node {
        Node::Object(fields) => match shell_form(&fields) {
            Some(shown) => Node::Typed {
                shown,
                json: Box::new(Node::Object(fields)),
            },
            None => Node::Object(
                fields
                    .into_iter()
                    .map(|(k, v)| (k, read_extended(v)))
                    .collect(),
            ),
        },
        Node::Array(items) => Node::Array(items.into_iter().map(read_extended).collect()),
        other => other,
    }
}

/// The shell's way of writing the Extended JSON value `fields` (an
/// object of one `$` key), or `None` if it isn't one.
fn shell_form(fields: &[(String, Node)]) -> Option<String> {
    let [(key, value)] = fields else {
        return None;
    };
    // A string scalar's text, unquoted.
    let text = |n: &Node| match n {
        Node::Scalar(s) if s.starts_with('"') => Some(unquote(s)),
        _ => None,
    };
    // A string scalar as written (quoted, escaped).
    let quoted = |n: &Node| match n {
        Node::Scalar(s) if s.starts_with('"') => Some(s.clone()),
        _ => None,
    };
    let field = |n: &Node, name: &str| match n {
        Node::Object(f) => f
            .iter()
            .find(|(k, _)| unquote(k) == name)
            .map(|(_, v)| v.clone()),
        _ => None,
    };
    Some(match unquote(key).as_str() {
        "$oid" => format!("ObjectId({})", quoted(value)?),
        "$date" => match value {
            Node::Scalar(s) if s.starts_with('"') => format!("ISODate({s})"),
            n => format!("new Date({})", text(&field(n, "$numberLong")?)?),
        },
        "$numberLong" => format!("NumberLong({})", quoted(value)?),
        "$numberInt" => format!("NumberInt({})", quoted(value)?),
        "$numberDecimal" => format!("NumberDecimal({})", quoted(value)?),
        "$numberDouble" => text(value)?,
        "$binary" => {
            let base64 = text(&field(value, "base64")?)?;
            let subtype = text(&field(value, "subType")?)?;
            match base64_bytes(&base64).filter(|b| subtype == "04" && b.len() == 16) {
                Some(b) => {
                    let hex: String = b.iter().map(|x| format!("{x:02x}")).collect();
                    format!(
                        "UUID(\"{}-{}-{}-{}-{}\")",
                        &hex[..8],
                        &hex[8..12],
                        &hex[12..16],
                        &hex[16..20],
                        &hex[20..]
                    )
                }
                None => format!(
                    "BinData({}, \"{base64}\")",
                    u8::from_str_radix(&subtype, 16).ok()?
                ),
            }
        }
        "$regularExpression" => format!(
            "/{}/{}",
            text(&field(value, "pattern")?)?,
            text(&field(value, "options")?)?
        ),
        "$timestamp" => match (field(value, "t")?, field(value, "i")?) {
            (Node::Scalar(t), Node::Scalar(i)) => format!("Timestamp({t}, {i})"),
            _ => return None,
        },
        "$minKey" => "MinKey".to_owned(),
        "$maxKey" => "MaxKey".to_owned(),
        "$undefined" => "undefined".to_owned(),
        "$symbol" => quoted(value)?,
        _ => return None,
    })
}

/// Standard base64 (with padding) as bytes; `None` if it isn't.
fn base64_bytes(text: &str) -> Option<Vec<u8>> {
    let digit = |c: u8| -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        } as u32)
    };
    let body = text.trim_end_matches('=');
    let mut out = Vec::with_capacity(body.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0);
    for c in body.bytes() {
        acc = (acc << 6) | digit(c)?;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// Parses `text` if it is one JSON object or array.
pub(crate) fn parse(text: &str) -> Option<Node> {
    let mut p = Parser {
        s: text.as_bytes(),
        i: 0,
        text,
    };
    p.ws();
    if !matches!(p.peek()?, b'{' | b'[') {
        return None;
    }
    let node = p.value(0)?;
    p.ws();
    (p.i == p.s.len()).then_some(node)
}

struct Parser<'a> {
    s: &'a [u8],
    i: usize,
    text: &'a str,
}

/// Deeper nesting than this isn't shown as a tree (and can't overflow the
/// stack).
const MAX_DEPTH: usize = 256;

impl Parser<'_> {
    fn peek(&self) -> Option<u8> {
        self.s.get(self.i).copied()
    }

    fn ws(&mut self) {
        while self.peek().is_some_and(|c| c.is_ascii_whitespace()) {
            self.i += 1;
        }
    }

    fn eat(&mut self, c: u8) -> Option<()> {
        self.ws();
        (self.peek()? == c).then(|| self.i += 1)
    }

    fn value(&mut self, depth: usize) -> Option<Node> {
        if depth > MAX_DEPTH {
            return None;
        }
        self.ws();
        match self.peek()? {
            b'{' => {
                self.i += 1;
                let mut fields = Vec::new();
                self.ws();
                if self.peek()? == b'}' {
                    self.i += 1;
                    return Some(Node::Object(fields));
                }
                loop {
                    self.ws();
                    let key = self.string()?;
                    self.eat(b':')?;
                    fields.push((key, self.value(depth + 1)?));
                    self.ws();
                    match self.peek()? {
                        b',' => self.i += 1,
                        b'}' => {
                            self.i += 1;
                            return Some(Node::Object(fields));
                        }
                        _ => return None,
                    }
                }
            }
            b'[' => {
                self.i += 1;
                let mut items = Vec::new();
                self.ws();
                if self.peek()? == b']' {
                    self.i += 1;
                    return Some(Node::Array(items));
                }
                loop {
                    items.push(self.value(depth + 1)?);
                    self.ws();
                    match self.peek()? {
                        b',' => self.i += 1,
                        b']' => {
                            self.i += 1;
                            return Some(Node::Array(items));
                        }
                        _ => return None,
                    }
                }
            }
            b'"' => self.string().map(Node::Scalar),
            _ => {
                let start = self.i;
                while self
                    .peek()
                    .is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'+' | b'.'))
                {
                    self.i += 1;
                }
                let raw = &self.text[start..self.i];
                let ok = matches!(raw, "true" | "false" | "null")
                    || (!raw.is_empty() && raw.parse::<f64>().is_ok() && !raw.starts_with('+'));
                ok.then(|| Node::Scalar(raw.to_owned()))
            }
        }
    }

    /// A string with its quotes, as written.
    fn string(&mut self) -> Option<String> {
        if self.peek()? != b'"' {
            return None;
        }
        let start = self.i;
        self.i += 1;
        loop {
            match self.peek()? {
                b'\\' => self.i += 2,
                b'"' => {
                    self.i += 1;
                    return Some(self.text.get(start..self.i)?.to_owned());
                }
                c if c < 0x20 => return None,
                _ => self.i += 1,
            }
        }
    }
}

/// A key's text without quotes and escapes.
fn unquote(raw: &str) -> String {
    serde_json::from_str::<String>(raw).unwrap_or_else(|_| raw.trim_matches('"').to_owned())
}

impl Node {
    fn children(&self) -> usize {
        match self {
            Node::Object(f) => f.len(),
            Node::Array(i) => i.len(),
            Node::Scalar(_) | Node::Typed { .. } => 0,
        }
    }

    fn child(&self, i: usize) -> Option<&Node> {
        match self {
            Node::Object(f) => f.get(i).map(|(_, n)| n),
            Node::Array(items) => items.get(i),
            Node::Scalar(_) | Node::Typed { .. } => None,
        }
    }

    fn is_container(&self) -> bool {
        !matches!(self, Node::Scalar(_) | Node::Typed { .. })
    }

    /// The value as JSON: indented, or on one line.
    pub(crate) fn to_json(&self, indent: bool) -> String {
        let mut out = String::new();
        self.write(&mut out, indent, 0);
        out
    }

    fn write(&self, out: &mut String, indent: bool, depth: usize) {
        let newline = |out: &mut String, depth: usize| {
            if indent {
                out.push('\n');
                out.extend(std::iter::repeat_n("  ", depth));
            }
        };
        match self {
            Node::Scalar(s) => out.push_str(s),
            Node::Typed { json, .. } => json.write(out, indent, depth),
            Node::Object(f) if f.is_empty() => out.push_str("{}"),
            Node::Array(i) if i.is_empty() => out.push_str("[]"),
            Node::Object(fields) => {
                out.push('{');
                for (n, (k, v)) in fields.iter().enumerate() {
                    if n > 0 {
                        out.push(',');
                    }
                    newline(out, depth + 1);
                    out.push_str(k);
                    out.push_str(if indent { ": " } else { ":" });
                    v.write(out, indent, depth + 1);
                }
                newline(out, depth);
                out.push('}');
            }
            Node::Array(items) => {
                out.push('[');
                for (n, v) in items.iter().enumerate() {
                    if n > 0 {
                        out.push(',');
                    }
                    newline(out, depth + 1);
                    v.write(out, indent, depth + 1);
                }
                newline(out, depth);
                out.push(']');
            }
        }
    }
}

/// The tree's state in the cell viewer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct JsonTree {
    root: Node,
    /// Folded nodes, by path (child indices from the root).
    collapsed: HashSet<Vec<usize>>,
    selected: usize,
    offset: usize,
    /// Rows shown at the last draw, for paging.
    page: usize,
    /// Show the indented text instead (`t`).
    pub(crate) show_text: bool,
}

/// One visible line.
struct Row<'a> {
    path: Vec<usize>,
    depth: usize,
    /// `"name"` in an object, `[3]` in an array, none for the root.
    key: Option<String>,
    node: &'a Node,
}

/// What a key asks the viewer to do.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum TreeAction {
    None,
    /// Copy this text; the label says what it is.
    Copy(String, &'static str),
}

/// Trees with fewer nodes than this open fully expanded; bigger ones show
/// two levels.
const EXPAND_ALL_BELOW: usize = 300;

impl JsonTree {
    pub(crate) fn new(root: Node) -> Self {
        let mut tree = Self {
            root,
            collapsed: HashSet::new(),
            selected: 0,
            offset: 0,
            page: 10,
            show_text: false,
        };
        if count(&tree.root) >= EXPAND_ALL_BELOW {
            tree.collapse_below(2);
        }
        tree
    }

    fn collapse_below(&mut self, depth: usize) {
        fn walk(n: &Node, path: &mut Vec<usize>, depth: usize, out: &mut HashSet<Vec<usize>>) {
            if !n.is_container() {
                return;
            }
            if path.len() >= depth && n.children() > 0 {
                out.insert(path.clone());
            }
            for i in 0..n.children() {
                path.push(i);
                if let Some(c) = n.child(i) {
                    walk(c, path, depth, out);
                }
                path.pop();
            }
        }
        self.collapsed.clear();
        walk(&self.root, &mut Vec::new(), depth, &mut self.collapsed);
    }

    fn rows(&self) -> Vec<Row<'_>> {
        fn walk<'a>(
            tree: &JsonTree,
            node: &'a Node,
            key: Option<String>,
            path: &mut Vec<usize>,
            out: &mut Vec<Row<'a>>,
        ) {
            out.push(Row {
                path: path.clone(),
                depth: path.len(),
                key,
                node,
            });
            if tree.collapsed.contains(path) {
                return;
            }
            match node {
                Node::Object(fields) => {
                    for (i, (k, v)) in fields.iter().enumerate() {
                        path.push(i);
                        walk(tree, v, Some(k.clone()), path, out);
                        path.pop();
                    }
                }
                Node::Array(items) => {
                    for (i, v) in items.iter().enumerate() {
                        path.push(i);
                        walk(tree, v, Some(format!("[{i}]")), path, out);
                        path.pop();
                    }
                }
                Node::Scalar(_) | Node::Typed { .. } => {}
            }
        }
        let mut out = Vec::new();
        walk(self, &self.root, None, &mut Vec::new(), &mut out);
        out
    }

    fn node_at(&self, path: &[usize]) -> Option<&Node> {
        path.iter().try_fold(&self.root, |n, &i| n.child(i))
    }

    /// The jq-style path of a node: `.items[2].name`, `."odd key"`.
    fn path_text(&self, path: &[usize]) -> String {
        let mut out = String::new();
        let mut node = &self.root;
        for &i in path {
            match node {
                Node::Object(fields) => {
                    let Some((k, v)) = fields.get(i) else { break };
                    let name = unquote(k);
                    let plain = name
                        .chars()
                        .next()
                        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
                        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
                    if plain {
                        out.push('.');
                        out.push_str(&name);
                    } else {
                        out.push('.');
                        out.push_str(k);
                    }
                    node = v;
                }
                Node::Array(items) => {
                    out.push_str(&format!("[{i}]"));
                    let Some(v) = items.get(i) else { break };
                    node = v;
                }
                Node::Scalar(_) | Node::Typed { .. } => break,
            }
        }
        if out.is_empty() { ".".into() } else { out }
    }

    pub(crate) fn on_key(&mut self, code: KeyCode) -> TreeAction {
        let rows = self.rows();
        let last = rows.len().saturating_sub(1);
        let Some(row) = rows.get(self.selected.min(last)) else {
            return TreeAction::None;
        };
        let path = row.path.clone();
        let container = row.node.is_container() && row.node.children() > 0;
        let open = container && !self.collapsed.contains(&path);
        match code {
            KeyCode::Down | KeyCode::Char('j') => self.selected = (self.selected + 1).min(last),
            KeyCode::Up | KeyCode::Char('k') => self.selected = self.selected.saturating_sub(1),
            KeyCode::PageDown => self.selected = (self.selected + self.page).min(last),
            KeyCode::PageUp => self.selected = self.selected.saturating_sub(self.page),
            KeyCode::Home | KeyCode::Char('g') => self.selected = 0,
            KeyCode::End | KeyCode::Char('G') => self.selected = last,
            // Right: unfold, or step into an open node.
            KeyCode::Right | KeyCode::Char('l') => {
                if container && !open {
                    self.collapsed.remove(&path);
                } else if open {
                    self.selected = (self.selected + 1).min(last);
                }
            }
            // Left: fold, or go to the parent.
            KeyCode::Left | KeyCode::Char('h') => {
                if open {
                    self.collapsed.insert(path);
                } else if !path.is_empty() {
                    let parent = &path[..path.len() - 1];
                    if let Some(i) = rows.iter().position(|r| r.path == parent) {
                        self.selected = i;
                    }
                }
            }
            KeyCode::Enter | KeyCode::Char(' ') if container => {
                if !self.collapsed.remove(&path) {
                    self.collapsed.insert(path);
                }
            }
            KeyCode::Char('+') => self.collapsed.clear(),
            KeyCode::Char('-') => {
                self.collapse_below(1);
                self.selected = 0;
            }
            KeyCode::Char('y') => {
                return match self.node_at(&path) {
                    Some(Node::Scalar(s)) if s.starts_with('"') => {
                        TreeAction::Copy(unquote(s), "value")
                    }
                    // As shown: `ObjectId("…")` pastes into a query.
                    Some(Node::Typed { shown, .. }) => TreeAction::Copy(shown.clone(), "value"),
                    Some(n) => TreeAction::Copy(n.to_json(true), "value"),
                    None => TreeAction::None,
                };
            }
            KeyCode::Char('p') => return TreeAction::Copy(self.path_text(&path), "path"),
            _ => {}
        }
        TreeAction::None
    }

    /// The path of the selected node (for the footer).
    pub(crate) fn selected_path(&self) -> String {
        let rows = self.rows();
        rows.get(self.selected.min(rows.len().saturating_sub(1)))
            .map(|r| self.path_text(&r.path))
            .unwrap_or_default()
    }

    /// Selects the visible row at `y` in the area last drawn (a click).
    pub(crate) fn click(&mut self, area: Rect, y: u16) {
        if y >= area.y && y < area.bottom() {
            let i = self.offset + usize::from(y - area.y);
            self.selected = i.min(self.rows().len().saturating_sub(1));
        }
    }

    pub(crate) fn render(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme) {
        let total = self.rows().len();
        let height = usize::from(area.height);
        self.page = height.max(1);
        self.selected = self.selected.min(total.saturating_sub(1));
        if self.selected < self.offset {
            self.offset = self.selected;
        } else if self.selected >= self.offset + height {
            self.offset = self.selected + 1 - height;
        }
        let rows = self.rows();
        for (n, row) in rows.iter().enumerate().skip(self.offset).take(height) {
            let y = area.y + (n - self.offset) as u16;
            let mut x = area.x;
            let right = area.right();
            let mut put = |x: &mut u16, text: &str, style: Style| {
                if *x < right {
                    let (nx, _) = buf.set_stringn(*x, y, text, usize::from(right - *x), style);
                    *x = nx;
                }
            };
            put(&mut x, &"  ".repeat(row.depth), Style::default());
            let has_children = row.node.children() > 0;
            let folded = self.collapsed.contains(&row.path);
            let marker = match (has_children, folded) {
                (false, _) => "  ",
                (true, true) => "▶ ",
                (true, false) => "▼ ",
            };
            put(&mut x, marker, Style::default());
            if let Some(k) = &row.key {
                if k.starts_with('"') {
                    put(&mut x, &unquote(k), theme.syntax.quoted_identifier);
                } else {
                    put(&mut x, k, theme.dim);
                }
                put(&mut x, ": ", theme.dim);
            }
            match row.node {
                Node::Scalar(s) => {
                    let style = match s.as_bytes().first() {
                        Some(b'"') => theme.syntax.string,
                        Some(b't' | b'f') => theme.boolean,
                        Some(b'n') => theme.null,
                        _ => theme.syntax.number,
                    };
                    put(&mut x, s, style);
                }
                Node::Typed { shown, .. } => put(&mut x, shown, theme.syntax.function),
                Node::Object(f) => {
                    let summary = match (f.len(), folded) {
                        (0, _) => "{}".to_owned(),
                        (1, true) => "{…} 1 key".to_owned(),
                        (n, true) => format!("{{…}} {n} keys"),
                        (n, false) => format!("{{ {n} }}"),
                    };
                    put(&mut x, &summary, theme.dim);
                }
                Node::Array(items) => {
                    let summary = match (items.len(), folded) {
                        (0, _) => "[]".to_owned(),
                        (1, true) => "[…] 1 item".to_owned(),
                        (n, true) => format!("[…] {n} items"),
                        (n, false) => format!("[ {n} ]"),
                    };
                    put(&mut x, &summary, theme.dim);
                }
            }
            if n == self.selected {
                buf.set_style(Rect::new(area.x, y, area.width, 1), theme.list_selected);
            }
        }
    }
}

fn count(n: &Node) -> usize {
    1 + match n {
        Node::Object(f) => f.iter().map(|(_, v)| count(v)).sum(),
        Node::Array(i) => i.iter().map(count).sum(),
        Node::Scalar(_) | Node::Typed { .. } => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOC: &str =
        r#"{"name": "ada", "tags": ["a", "b"], "n": 1.10, "odd key": {"x": null}, "e": {}}"#;

    #[test]
    fn parses_keeping_order_and_number_text() {
        let Some(Node::Object(f)) = parse(DOC) else {
            panic!("an object");
        };
        let keys: Vec<&str> = f.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(
            keys,
            [r#""name""#, r#""tags""#, r#""n""#, r#""odd key""#, r#""e""#]
        );
        assert_eq!(f[2].1, Node::Scalar("1.10".into()));
        assert!(parse("{\"a\": 1} trailing").is_none());
        assert!(parse("\"just a string\"").is_none());
        assert!(parse("{\"a\": tru}").is_none());
        assert!(parse("[1, 2,]").is_none());
        let deep = "[".repeat(300) + &"]".repeat(300);
        assert!(parse(&deep).is_none(), "too deep for a tree");
        let round = parse(DOC).expect("parse").to_json(false);
        assert_eq!(parse(&round), parse(DOC));
    }

    #[test]
    fn folds_moves_and_copies_values_and_paths() {
        let mut t = JsonTree::new(parse(DOC).expect("json"));
        // root, name, tags, [0], [1], n, odd key, x, e
        assert_eq!(t.rows().len(), 9);
        t.on_key(KeyCode::Down);
        t.on_key(KeyCode::Down);
        assert_eq!(t.selected_path(), ".tags");
        t.on_key(KeyCode::Left);
        assert_eq!(t.rows().len(), 7, "tags folded");
        t.on_key(KeyCode::Right);
        t.on_key(KeyCode::Right);
        assert_eq!(t.selected_path(), ".tags[0]");
        assert_eq!(
            t.on_key(KeyCode::Char('y')),
            TreeAction::Copy("a".into(), "value"),
            "strings are copied without quotes"
        );
        t.on_key(KeyCode::Left);
        assert_eq!(t.selected_path(), ".tags", "left goes to the parent");
        assert_eq!(
            t.on_key(KeyCode::Char('y')),
            TreeAction::Copy("[\n  \"a\",\n  \"b\"\n]".into(), "value")
        );
        t.on_key(KeyCode::End);
        t.on_key(KeyCode::Up);
        t.on_key(KeyCode::Up);
        assert_eq!(
            t.on_key(KeyCode::Char('p')),
            TreeAction::Copy(r#"."odd key""#.into(), "path")
        );
        t.on_key(KeyCode::Char('-'));
        assert_eq!(t.rows().len(), 6, "children of the root only");
        t.on_key(KeyCode::Char('+'));
        assert_eq!(t.rows().len(), 9);
    }

    /// A MongoDB document's Extended JSON values read in the shell's
    /// syntax, one line each, copied as shown; copying the document
    /// around them gives its Extended JSON back.
    #[test]
    fn extended_json_reads_in_the_shells_syntax() {
        let doc = r#"{"_id": {"$oid": "65a1b2c3d4e5f60718293a4b"}, "n": {"$numberLong": "5"}, "at": {"$date": "2026-12-08T10:30:00Z"}, "old": {"$date": {"$numberLong": "-1"}}, "d": {"$numberDecimal": "1.10"}, "inf": {"$numberDouble": "-Infinity"}, "id": {"$binary": {"base64": "Ej5FZ+ibEtOkVkJmFBdAAA==", "subType": "04"}}, "b": {"$binary": {"base64": "aGk=", "subType": "80"}}, "re": {"$regularExpression": {"pattern": "^a", "options": "i"}}, "ts": {"$timestamp": {"t": 1, "i": 2}}, "lo": {"$minKey": 1}, "nested": {"x": [{"$numberLong": "7"}], "$oid": "not alone"}, "two": {"$oid": "a", "b": 1}}"#;
        let root = read_extended(parse(doc).expect("json"));
        let mut t = JsonTree::new(root);
        let shown: Vec<String> = t
            .rows()
            .iter()
            .filter_map(|r| match r.node {
                Node::Typed { shown, .. } => Some(shown.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(
            shown,
            [
                r#"ObjectId("65a1b2c3d4e5f60718293a4b")"#,
                r#"NumberLong("5")"#,
                r#"ISODate("2026-12-08T10:30:00Z")"#,
                "new Date(-1)",
                r#"NumberDecimal("1.10")"#,
                "-Infinity",
                r#"UUID("123e4567-e89b-12d3-a456-426614174000")"#,
                r#"BinData(128, "aGk=")"#,
                "/^a/i",
                "Timestamp(1, 2)",
                "MinKey",
                r#"NumberLong("7")"#,
            ]
        );
        // `_id` is one line, copied as the shell writes it.
        t.on_key(KeyCode::Down);
        assert_eq!(t.selected_path(), "._id");
        assert_eq!(
            t.on_key(KeyCode::Char('y')),
            TreeAction::Copy(r#"ObjectId("65a1b2c3d4e5f60718293a4b")"#.into(), "value")
        );
        // The document as JSON is its Extended JSON, unchanged.
        t.on_key(KeyCode::Home);
        let TreeAction::Copy(text, _) = t.on_key(KeyCode::Char('y')) else {
            panic!("copied");
        };
        assert_eq!(parse(&text), parse(doc));
    }

    #[test]
    fn big_documents_open_two_levels_deep() {
        let doc = format!(
            "[{}]",
            (0..200)
                .map(|i| format!(r#"{{"id": {i}, "v": [{i}]}}"#))
                .collect::<Vec<_>>()
                .join(",")
        );
        let t = JsonTree::new(parse(&doc).expect("json"));
        assert_eq!(
            t.rows().len(),
            1 + 200 * 3,
            "items open, their arrays folded"
        );
    }
}
