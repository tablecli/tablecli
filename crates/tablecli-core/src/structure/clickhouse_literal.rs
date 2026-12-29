//! ClickHouse: a composite value (an `Array`, `Map`, `Tuple`, `Nested`)
//! as a literal of its column's type. The adapter reads such a value as
//! the server's own JSON (`["a","b"]`, `{"k":5}`, `[3,"x"]`), which is
//! not how ClickHouse writes it (`['a','b']`, `{'k':5}`, `(3,'x')`): read
//! back as a string, the server can't parse a string inside it. This
//! writes the JSON again by the type, with every string quoted by
//! [`quote_literal`] and every number checked to be a plain number, so
//! nothing in the value is ever written as SQL of its own.

use super::quote_literal;
use crate::dialect::Dialect;

const D: Dialect = Dialect::ClickHouse;

/// A parsed JSON value; numbers keep their text (128- and 256-bit
/// integers, decimals).
#[derive(Debug, Clone, PartialEq)]
enum Json {
    Null,
    Bool(bool),
    Number(String),
    Text(String),
    Array(Vec<Json>),
    Object(Vec<(String, Json)>),
}

/// `json`, a value of a column of type `ty`, as a ClickHouse literal;
/// `None` when it isn't JSON of that shape (the caller quotes it as
/// text then, for the server to parse or refuse).
pub(super) fn literal(ty: &str, json: &str) -> Option<String> {
    let mut p = Parser {
        s: json.as_bytes(),
        i: 0,
    };
    let value = p.value()?;
    p.space();
    if p.i != p.s.len() {
        return None;
    }
    let mut out = String::new();
    write(ty, &value, &mut out)?;
    Some(out)
}

/// `Nullable(LowCardinality(String))` → `String`.
fn base(ty: &str) -> &str {
    let mut t = ty.trim();
    loop {
        let inner = ["Nullable(", "LowCardinality("]
            .iter()
            .find_map(|w| t.strip_prefix(w).and_then(|r| r.strip_suffix(')')));
        match inner {
            Some(i) => t = i.trim(),
            None => return t,
        }
    }
}

/// `Map(String, UInt8)` → (`Map`, [`String`, `UInt8`]); a type without
/// arguments has none.
fn type_args(ty: &str) -> (&str, Vec<&str>) {
    let Some(open) = ty.find('(') else {
        return (ty, Vec::new());
    };
    let Some(inner) = ty[open + 1..].strip_suffix(')') else {
        return (ty, Vec::new());
    };
    let mut args = Vec::new();
    let (mut depth, mut quote, mut escaped, mut start) = (0usize, None::<u8>, false, 0);
    for (i, b) in inner.bytes().enumerate() {
        if let Some(q) = quote {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == q {
                quote = None;
            }
            continue;
        }
        match b {
            b'\'' | b'"' | b'`' => quote = Some(b),
            b'(' => depth += 1,
            b')' => depth = depth.saturating_sub(1),
            b',' if depth == 0 => {
                args.push(inner[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
    }
    args.push(inner[start..].trim());
    (&ty[..open], args)
}

/// A tuple element's `name Type` as (name, type); `Type` alone has no name.
fn element(arg: &str) -> (Option<String>, &str) {
    if let Some(rest) = arg.strip_prefix('`') {
        let mut name = String::new();
        let mut chars = rest.char_indices();
        while let Some((i, c)) = chars.next() {
            match c {
                '\\' => {
                    if let Some((_, n)) = chars.next() {
                        name.push(n);
                    }
                }
                '`' => return (Some(name), rest[i + 1..].trim()),
                c => name.push(c),
            }
        }
        return (None, arg);
    }
    // A name is a word followed by a space before any bracket.
    let space = arg.find(char::is_whitespace);
    let bracket = arg.find('(');
    match space {
        Some(s) if bracket.is_none_or(|b| s < b) => (Some(arg[..s].to_owned()), arg[s..].trim()),
        _ => (None, arg),
    }
}

/// Whether values of the scalar type `ty` are numbers.
fn numeric(ty: &str) -> bool {
    let name = base(ty).split('(').next().unwrap_or_default();
    name.contains("Int") || name.starts_with("Float") || name.starts_with("Decimal")
}

/// `t` when it is a plain number (an optional `-`, digits with at most
/// one `.`, an optional exponent): nothing else is written unquoted.
fn plain_number(t: &str) -> Option<&str> {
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

fn write(ty: &str, v: &Json, out: &mut String) -> Option<()> {
    if *v == Json::Null {
        out.push_str("NULL");
        return Some(());
    }
    let ty = base(ty);
    let (name, args) = type_args(ty);
    match (name, v) {
        ("Array", Json::Array(items)) => {
            let inner = args.first().copied().unwrap_or("String");
            list(out, '[', ']', items.iter().map(|i| (inner, i)))?;
        }
        ("Nested", Json::Array(items)) => {
            let tuple = format!("Tuple({})", args.join(", "));
            list(out, '[', ']', items.iter().map(|i| (tuple.as_str(), i)))?;
        }
        ("Map", Json::Object(pairs)) => {
            let (k, val) = (args.first()?, args.get(1)?);
            out.push('{');
            for (n, (key, value)) in pairs.iter().enumerate() {
                if n > 0 {
                    out.push_str(", ");
                }
                write(k, &Json::Text(key.clone()), out)?;
                out.push_str(": ");
                write(val, value, out)?;
            }
            out.push('}');
        }
        ("Tuple", Json::Array(items)) => {
            if items.len() != args.len() {
                return None;
            }
            let elements: Vec<&str> = args.iter().map(|a| element(a).1).collect();
            tuple(out, elements.into_iter().zip(items))?;
        }
        ("Tuple", Json::Object(pairs)) => {
            if pairs.len() != args.len() {
                return None;
            }
            let elements: Vec<(Option<String>, &str)> = args.iter().map(|a| element(a)).collect();
            // By name where the type names them, else in order.
            let mut values = Vec::with_capacity(elements.len());
            for (i, (name, ty)) in elements.iter().enumerate() {
                let v = match name {
                    Some(n) => &pairs.iter().find(|(k, _)| k == n)?.1,
                    None => &pairs.get(i)?.1,
                };
                values.push((*ty, v));
            }
            tuple(out, values.into_iter())?;
        }
        ("Array" | "Nested" | "Map" | "Tuple", _) => return None,
        (_, Json::Array(_) | Json::Object(_)) => {
            // `JSON`, `Dynamic`, `Variant` and what else holds a document:
            // the document as text, which the server parses.
            out.push_str(&quote_literal(D, &to_json(v)).ok()?);
        }
        (_, Json::Bool(b)) => out.push_str(if *b { "true" } else { "false" }),
        (_, Json::Number(n)) => match plain_number(n) {
            Some(n) if numeric(ty) => out.push_str(n),
            _ => out.push_str(&quote_literal(D, n).ok()?),
        },
        (_, Json::Text(t)) => match plain_number(t) {
            // A key of a `Map(UInt8, …)` (JSON keys are text), a 64-bit
            // integer the server quoted.
            Some(n) if numeric(ty) => out.push_str(n),
            _ => out.push_str(&quote_literal(D, t).ok()?),
        },
        (_, Json::Null) => out.push_str("NULL"),
    }
    Some(())
}

fn list<'a>(
    out: &mut String,
    open: char,
    close: char,
    items: impl Iterator<Item = (&'a str, &'a Json)>,
) -> Option<()> {
    out.push(open);
    for (n, (ty, v)) in items.enumerate() {
        if n > 0 {
            out.push_str(", ");
        }
        write(ty, v, out)?;
    }
    out.push(close);
    Some(())
}

/// `(a, b)`; one element as `tuple(a)`, which `(a)` is not.
fn tuple<'a>(out: &mut String, items: impl Iterator<Item = (&'a str, &'a Json)>) -> Option<()> {
    let mut inner = String::new();
    let mut count = 0;
    for (n, (ty, v)) in items.enumerate() {
        if n > 0 {
            inner.push_str(", ");
        }
        write(ty, v, &mut inner)?;
        count += 1;
    }
    if count == 1 {
        out.push_str("tuple");
    }
    out.push('(');
    out.push_str(&inner);
    out.push(')');
    Some(())
}

/// The value as JSON text again.
fn to_json(v: &Json) -> String {
    fn text(s: &str, out: &mut String) {
        out.push('"');
        for c in s.chars() {
            match c {
                '"' => out.push_str("\\\""),
                '\\' => out.push_str("\\\\"),
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
                c => out.push(c),
            }
        }
        out.push('"');
    }
    fn go(v: &Json, out: &mut String) {
        match v {
            Json::Null => out.push_str("null"),
            Json::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            Json::Number(n) => out.push_str(n),
            Json::Text(s) => text(s, out),
            Json::Array(items) => {
                out.push('[');
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    go(item, out);
                }
                out.push(']');
            }
            Json::Object(pairs) => {
                out.push('{');
                for (i, (k, item)) in pairs.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    text(k, out);
                    out.push(':');
                    go(item, out);
                }
                out.push('}');
            }
        }
    }
    let mut out = String::new();
    go(v, &mut out);
    out
}

/// Most levels of nesting read: deeper is not taken as JSON (no stack
/// overflow on a hostile value).
const MAX_DEPTH: usize = 64;

struct Parser<'a> {
    s: &'a [u8],
    i: usize,
}

impl Parser<'_> {
    fn space(&mut self) {
        while self.s.get(self.i).is_some_and(u8::is_ascii_whitespace) {
            self.i += 1;
        }
    }

    fn value(&mut self) -> Option<Json> {
        self.nested(0)
    }

    fn nested(&mut self, depth: usize) -> Option<Json> {
        if depth > MAX_DEPTH {
            return None;
        }
        self.space();
        match *self.s.get(self.i)? {
            b'n' => self.word("null", Json::Null),
            b't' => self.word("true", Json::Bool(true)),
            b'f' => self.word("false", Json::Bool(false)),
            b'"' => self.string().map(Json::Text),
            b'[' => {
                self.i += 1;
                let mut items = Vec::new();
                self.space();
                if self.s.get(self.i) == Some(&b']') {
                    self.i += 1;
                    return Some(Json::Array(items));
                }
                loop {
                    items.push(self.nested(depth + 1)?);
                    self.space();
                    match *self.s.get(self.i)? {
                        b',' => self.i += 1,
                        b']' => {
                            self.i += 1;
                            return Some(Json::Array(items));
                        }
                        _ => return None,
                    }
                }
            }
            b'{' => {
                self.i += 1;
                let mut pairs = Vec::new();
                self.space();
                if self.s.get(self.i) == Some(&b'}') {
                    self.i += 1;
                    return Some(Json::Object(pairs));
                }
                loop {
                    self.space();
                    if self.s.get(self.i) != Some(&b'"') {
                        return None;
                    }
                    let key = self.string()?;
                    self.space();
                    if self.s.get(self.i) != Some(&b':') {
                        return None;
                    }
                    self.i += 1;
                    pairs.push((key, self.nested(depth + 1)?));
                    self.space();
                    match *self.s.get(self.i)? {
                        b',' => self.i += 1,
                        b'}' => {
                            self.i += 1;
                            return Some(Json::Object(pairs));
                        }
                        _ => return None,
                    }
                }
            }
            _ => {
                let start = self.i;
                while self
                    .s
                    .get(self.i)
                    .is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'+' | b'.'))
                {
                    self.i += 1;
                }
                let n = std::str::from_utf8(&self.s[start..self.i]).ok()?;
                (!n.is_empty()).then(|| Json::Number(n.to_owned()))
            }
        }
    }

    fn word(&mut self, w: &str, v: Json) -> Option<Json> {
        if self.s[self.i..].starts_with(w.as_bytes()) {
            self.i += w.len();
            Some(v)
        } else {
            None
        }
    }

    /// The string whose opening quote is at the cursor.
    fn string(&mut self) -> Option<String> {
        self.i += 1;
        let mut out: Vec<u8> = Vec::new();
        loop {
            let c = *self.s.get(self.i)?;
            self.i += 1;
            match c {
                b'"' => return Some(String::from_utf8_lossy(&out).into_owned()),
                b'\\' => {
                    let e = *self.s.get(self.i)?;
                    self.i += 1;
                    match e {
                        b'"' | b'\\' | b'/' => out.push(e),
                        b'b' => out.push(0x08),
                        b'f' => out.push(0x0c),
                        b'n' => out.push(b'\n'),
                        b'r' => out.push(b'\r'),
                        b't' => out.push(b'\t'),
                        b'u' => {
                            let first = self.hex4()?;
                            let code = if (0xd800..0xdc00).contains(&first)
                                && self.s.get(self.i..self.i + 2) == Some(b"\\u")
                            {
                                self.i += 2;
                                let second = self.hex4()?;
                                0x10000 + ((first - 0xd800) << 10) + (second.wrapping_sub(0xdc00))
                            } else {
                                first
                            };
                            let ch = char::from_u32(code).unwrap_or(char::REPLACEMENT_CHARACTER);
                            out.extend_from_slice(ch.encode_utf8(&mut [0; 4]).as_bytes());
                        }
                        _ => return None,
                    }
                }
                c => out.push(c),
            }
        }
    }

    fn hex4(&mut self) -> Option<u32> {
        let h = std::str::from_utf8(self.s.get(self.i..self.i + 4)?).ok()?;
        self.i += 4;
        u32::from_str_radix(h, 16).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::literal;

    #[test]
    fn composite_values_are_written_as_clickhouse_literals() {
        for (ty, json, written) in [
            ("Array(String)", r#"["a","b"]"#, "['a', 'b']"),
            ("Array(UInt8)", "[1,2]", "[1, 2]"),
            ("Array(Nullable(String))", r#"[null,"x"]"#, "[NULL, 'x']"),
            ("Map(String, UInt8)", r#"{"k":5}"#, "{'k': 5}"),
            ("Map(UInt8, String)", r#"{"1":"x"}"#, "{1: 'x'}"),
            ("Tuple(UInt8, String)", r#"[3,"x"]"#, "(3, 'x')"),
            (
                "Tuple(a UInt8, b Array(String))",
                r#"{"b":["q"],"a":1}"#,
                "(1, ['q'])",
            ),
            ("Tuple(String)", r#"["x"]"#, "tuple('x')"),
            (
                "Array(Tuple(DateTime64(3, 'UTC'), Decimal(9, 2)))",
                r#"[["2026-01-02 03:04:05.678",12.50]]"#,
                "[('2026-01-02 03:04:05.678', 12.50)]",
            ),
            (
                "Array(Int128)",
                "[-170141183460469231731687303715884105728]",
                "[-170141183460469231731687303715884105728]",
            ),
            ("Nested(x UInt8, y String)", r#"[[1,"a"]]"#, "[(1, 'a')]"),
            (
                "Array(String)",
                r#"["it's \\ \"q\"","é😀"]"#,
                r#"['it\'s \\ "q"', 'é😀']"#,
            ),
            ("JSON", r#"{"a":[1,"x"]}"#, r#"'{"a":[1,"x"]}'"#),
            ("LowCardinality(Nullable(String))", "null", "NULL"),
        ] {
            assert_eq!(literal(ty, json).as_deref(), Some(written), "{ty} {json}");
        }
    }

    #[test]
    fn what_is_not_json_of_the_type_is_refused() {
        for (ty, json) in [
            ("Array(String)", r#"["a""#),
            ("Array(String)", r#"["a"] x"#),
            ("Tuple(UInt8, String)", "[1]"),
            ("Map(String, UInt8)", "[1]"),
            ("Array(UInt8)", "[1); DROP TABLE t; --]"),
        ] {
            assert_eq!(literal(ty, json), None, "{ty} {json}");
        }
        // A number that isn't plain is quoted, never written bare.
        assert_eq!(
            literal("Array(UInt8)", "[1e5x]").as_deref(),
            Some("['1e5x']")
        );
        let deep = format!("{}{}", "[".repeat(100), "]".repeat(100));
        assert_eq!(literal("Array(String)", &deep), None);
    }
}
