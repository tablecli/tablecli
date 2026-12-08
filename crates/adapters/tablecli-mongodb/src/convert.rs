//! Documents as rows: BSON values as cells, nested values as JSON.
//!
//! The columns are `_id`, then the top-level fields of the first batch in
//! the order first seen; a field first seen in a later batch is added then
//! (`RowSink::add_columns`), and a field a document doesn't have is
//! `Value::Absent`, not null (ADR 0023). A nested
//! document or an array is a JSON cell, written as relaxed Extended JSON
//! v2 so that no type is lost (`{"$oid": "…"}`, `{"$date": "…"}`, the
//! form `mongoexport` writes and `mongoimport` reads), except that a long
//! is written in the canonical form (`{"$numberLong": "2"}`), which keeps it
//! a long. A top-level value whose type the core variant doesn't keep in
//! JSON (an ObjectId shown as its 24 characters, a long, a date, …) is a
//! `Value::Exact` carrying that Extended JSON too, which a JSON export
//! writes (ADR 0024).

use std::fmt::Write as _;

use mongodb::bson::spec::BinarySubtype;
use mongodb::bson::{Binary, Bson, Document};
use tablecli_core::Value;

/// The columns of a batch of documents: `_id` first when any has one,
/// then the other top-level fields in the order first seen.
pub(crate) fn columns_of(docs: &[Document]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    if docs.iter().any(|d| d.contains_key("_id")) {
        out.push("_id".to_owned());
    }
    for doc in docs {
        for key in doc.keys() {
            if !out.iter().any(|c| c == key) {
                out.push(key.clone());
            }
        }
    }
    out
}

/// The top-level fields of `docs` that aren't among `columns`, in the
/// order first seen.
pub(crate) fn new_fields(columns: &[String], docs: &[Document]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for key in docs.iter().flat_map(Document::keys) {
        if !columns.contains(key) && !out.contains(key) {
            out.push(key.clone());
        }
    }
    out
}

/// The BSON type's name, as `$type` and the shell call it.
pub(crate) fn type_name(v: &Bson) -> &'static str {
    match v {
        Bson::Double(_) => "double",
        Bson::String(_) => "string",
        Bson::Array(_) => "array",
        Bson::Document(_) => "object",
        Bson::Boolean(_) => "bool",
        Bson::Null => "null",
        Bson::RegularExpression(_) => "regex",
        Bson::JavaScriptCode(_) => "javascript",
        Bson::JavaScriptCodeWithScope(_) => "javascriptWithScope",
        Bson::Int32(_) => "int",
        Bson::Int64(_) => "long",
        Bson::Timestamp(_) => "timestamp",
        Bson::Binary(_) => "binData",
        Bson::ObjectId(_) => "objectId",
        Bson::DateTime(_) => "date",
        Bson::Symbol(_) => "symbol",
        Bson::Decimal128(_) => "decimal",
        Bson::Undefined => "undefined",
        Bson::MaxKey => "maxKey",
        Bson::MinKey => "minKey",
        Bson::DbPointer(_) => "dbPointer",
    }
}

/// A BSON value as a cell: the core variant that keeps its meaning, as a
/// `Value::Exact` carrying its Extended JSON when plain JSON written from
/// that variant would read back as another type (an ObjectId, a long, a
/// date, a decimal, binary, a double without a fraction…), so that a JSON
/// export is read back by `mongoimport` as the same value.
pub(crate) fn value(v: &Bson) -> Value {
    let cell = shown(v);
    let plain_is_exact = match v {
        Bson::String(_)
        | Bson::Boolean(_)
        | Bson::Null
        | Bson::Int32(_)
        | Bson::Array(_)
        | Bson::Document(_)
        // Deprecated, and its parts are private in the driver: written as
        // its text either way.
        | Bson::DbPointer(_) => true,
        // A JSON export writes a float as Rust shows it: with a fraction
        // it reads back as a double, without one (`2`, or a large number
        // in full) as an integer.
        Bson::Double(f) => f.is_finite() && f.to_string().contains('.'),
        _ => false,
    };
    if plain_is_exact {
        cell
    } else {
        Value::exact(cell, json(v))
    }
}

/// What the grid shows for a BSON value.
fn shown(v: &Bson) -> Value {
    match v {
        Bson::Double(f) => Value::Float(*f),
        Bson::String(s) | Bson::Symbol(s) => Value::Text(s.as_str().into()),
        Bson::Array(_) | Bson::Document(_) => Value::Json(json(v).into()),
        Bson::Boolean(b) => Value::Bool(*b),
        Bson::Null | Bson::Undefined => Value::Null,
        Bson::RegularExpression(r) => Value::Other(format!("/{}/{}", r.pattern, r.options).into()),
        Bson::JavaScriptCode(code) => Value::Other(code.as_str().into()),
        Bson::JavaScriptCodeWithScope(c) => Value::Other(c.code.as_str().into()),
        Bson::Int32(i) => Value::Int(i64::from(*i)),
        Bson::Int64(i) => Value::Int(*i),
        Bson::Timestamp(t) => {
            Value::Other(format!("Timestamp({}, {})", t.time, t.increment).into())
        }
        Bson::Binary(b) => match uuid(b) {
            Some(u) => Value::Uuid(u.into()),
            None => Value::Bytes(b.bytes.as_slice().into()),
        },
        Bson::ObjectId(oid) => Value::Other(oid.to_hex().into()),
        Bson::DateTime(d) => match d.timestamp_millis().checked_mul(1000) {
            Some(micros) => {
                Value::TimestampTz(tablecli_core::temporal::format_timestamp(micros, true).into())
            }
            None => Value::Other(json(v).into()),
        },
        Bson::Decimal128(d) => Value::Decimal(d.to_string().into()),
        Bson::MaxKey => Value::Other("MaxKey".into()),
        Bson::MinKey => Value::Other("MinKey".into()),
        Bson::DbPointer(_) => Value::Other(json(v).into()),
    }
}

/// A binary of the UUID subtype (4) as its canonical text. The legacy
/// subtype 3 is left as bytes: its byte order depends on the driver that
/// wrote it.
fn uuid(b: &Binary) -> Option<String> {
    if b.subtype != BinarySubtype::Uuid || b.bytes.len() != 16 {
        return None;
    }
    let mut s = String::with_capacity(36);
    for (i, byte) in b.bytes.iter().enumerate() {
        if matches!(i, 4 | 6 | 8 | 10) {
            s.push('-');
        }
        let _ = write!(s, "{byte:02x}");
    }
    Some(s)
}

/// A value as relaxed Extended JSON v2.
pub(crate) fn json(v: &Bson) -> String {
    let mut out = String::new();
    write_json(v, &mut out);
    out
}

fn write_json(v: &Bson, out: &mut String) {
    match v {
        Bson::Double(f) => {
            if f.is_finite() {
                // Keeps the value a double when read back (`1.0`, not `1`).
                let text = format!("{f:?}");
                out.push_str(&text);
            } else {
                let text = if f.is_nan() {
                    "NaN"
                } else if *f > 0.0 {
                    "Infinity"
                } else {
                    "-Infinity"
                };
                wrapped(out, "$numberDouble", |o| string(text, o));
            }
        }
        Bson::String(s) => string(s, out),
        Bson::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                write_json(item, out);
            }
            out.push(']');
        }
        Bson::Document(doc) => {
            out.push('{');
            for (i, (k, v)) in doc.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                string(k, out);
                out.push_str(": ");
                write_json(v, out);
            }
            out.push('}');
        }
        Bson::Boolean(b) => out.push_str(if *b { "true" } else { "false" }),
        Bson::Null => out.push_str("null"),
        Bson::RegularExpression(r) => wrapped(out, "$regularExpression", |o| {
            o.push_str("{\"pattern\": ");
            string(r.pattern.as_str(), o);
            o.push_str(", \"options\": ");
            string(r.options.as_str(), o);
            o.push('}');
        }),
        Bson::JavaScriptCode(code) => wrapped(out, "$code", |o| string(code, o)),
        Bson::JavaScriptCodeWithScope(c) => {
            out.push_str("{\"$code\": ");
            string(&c.code, out);
            out.push_str(", \"$scope\": ");
            write_json(&Bson::Document(c.scope.clone()), out);
            out.push('}');
        }
        Bson::Int32(i) => {
            let _ = write!(out, "{i}");
        }
        // Canonical rather than relaxed: a plain number would read back as
        // an int, and the long would be lost.
        Bson::Int64(i) => {
            let _ = write!(out, "{{\"$numberLong\": \"{i}\"}}");
        }
        Bson::Timestamp(t) => {
            let _ = write!(
                out,
                "{{\"$timestamp\": {{\"t\": {}, \"i\": {}}}}}",
                t.time, t.increment
            );
        }
        Bson::Binary(b) => wrapped(out, "$binary", |o| {
            o.push_str("{\"base64\": ");
            string(&base64(&b.bytes), o);
            let _ = write!(o, ", \"subType\": \"{:02x}\"}}", u8::from(b.subtype));
        }),
        Bson::ObjectId(oid) => wrapped(out, "$oid", |o| string(&oid.to_hex(), o)),
        Bson::DateTime(d) => {
            let ms = d.timestamp_millis();
            // Relaxed form: an ISO date for years 1970 to 9999.
            match (0..253_402_300_800_000)
                .contains(&ms)
                .then(|| d.try_to_rfc3339_string().ok())
                .flatten()
            {
                Some(iso) => wrapped(out, "$date", |o| string(&iso, o)),
                None => {
                    let _ = write!(out, "{{\"$date\": {{\"$numberLong\": \"{ms}\"}}}}");
                }
            }
        }
        Bson::Symbol(s) => wrapped(out, "$symbol", |o| string(s, o)),
        Bson::Decimal128(d) => wrapped(out, "$numberDecimal", |o| string(&d.to_string(), o)),
        Bson::Undefined => out.push_str("{\"$undefined\": true}"),
        Bson::MaxKey => out.push_str("{\"$maxKey\": 1}"),
        Bson::MinKey => out.push_str("{\"$minKey\": 1}"),
        // Deprecated, and its parts are private in the driver: its debug
        // text, as a string.
        Bson::DbPointer(p) => string(&format!("{p:?}"), out),
    }
}

fn wrapped(out: &mut String, key: &str, inner: impl FnOnce(&mut String)) {
    out.push('{');
    string(key, out);
    out.push_str(": ");
    inner(out);
    out.push('}');
}

fn string(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(ALPHABET[((n >> (18 - 6 * i)) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// The widest a value is written on one line by [`shell`] before it is
/// laid out over several.
const SHELL_WIDTH: usize = 76;

/// A value in the shell's syntax, as the adapter's parser and `mongosh`
/// read it back as the same value and type: keys bare where they are
/// names, `ObjectId("…")`, `ISODate("…")`, `NumberLong("…")`,
/// `NumberDecimal("…")`, `UUID("…")`, `BinData(…)`, `/re/i`. On one line
/// when it fits from column `at` within [`SHELL_WIDTH`], else one field
/// or element a line, indented by `indent` and two more for each level.
pub(crate) fn shell(v: &Bson, indent: usize, at: usize) -> String {
    let flat = shell_line(v);
    if at + flat.chars().count() <= SHELL_WIDTH {
        return flat;
    }
    let pad = " ".repeat(indent + 2);
    let (open, close, lines): (&str, &str, Vec<String>) = match v {
        Bson::Array(items) if !items.is_empty() => (
            "[",
            "]",
            items
                .iter()
                .map(|i| format!("{pad}{}", shell(i, indent + 2, indent + 2)))
                .collect(),
        ),
        Bson::Document(d) if !d.is_empty() => (
            "{",
            "}",
            d.iter()
                .map(|(k, v)| {
                    let key = shell_key(k);
                    let at = indent + 2 + key.chars().count() + 2;
                    format!("{pad}{key}: {}", shell(v, indent + 2, at))
                })
                .collect(),
        ),
        _ => return flat,
    };
    format!(
        "{open}\n{}\n{}{close}",
        lines.join(",\n"),
        " ".repeat(indent)
    )
}

/// A key as the shell writes it: bare when it is a name, else quoted.
pub(crate) fn shell_key(k: &str) -> String {
    let mut chars = k.chars();
    let bare = chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_' || c == '$')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$');
    if bare {
        k.to_owned()
    } else {
        let mut out = String::new();
        string(k, &mut out);
        out
    }
}

/// [`shell`] on one line.
fn shell_line(v: &Bson) -> String {
    let quoted = |s: &str| {
        let mut out = String::new();
        string(s, &mut out);
        out
    };
    match v {
        Bson::Document(d) if d.is_empty() => "{}".to_owned(),
        Bson::Document(d) => {
            let fields: Vec<String> = d
                .iter()
                .map(|(k, v)| format!("{}: {}", shell_key(k), shell_line(v)))
                .collect();
            format!("{{{}}}", fields.join(", "))
        }
        Bson::Array(items) => {
            let items: Vec<String> = items.iter().map(shell_line).collect();
            format!("[{}]", items.join(", "))
        }
        Bson::String(s) => quoted(s),
        Bson::Int32(i) => i.to_string(),
        Bson::Int64(i) => format!("NumberLong(\"{i}\")"),
        Bson::Double(f) if f.is_finite() => format!("{f:?}"),
        Bson::Double(f) if f.is_nan() => "NaN".to_owned(),
        Bson::Double(f) if *f > 0.0 => "Infinity".to_owned(),
        Bson::Double(_) => "-Infinity".to_owned(),
        Bson::Boolean(b) => b.to_string(),
        Bson::Null => "null".to_owned(),
        Bson::ObjectId(oid) => format!("ObjectId(\"{}\")", oid.to_hex()),
        Bson::DateTime(d) => match d.try_to_rfc3339_string() {
            Ok(iso) if (0..253_402_300_800_000).contains(&d.timestamp_millis()) => {
                format!("ISODate(\"{iso}\")")
            }
            _ => format!("new Date({})", d.timestamp_millis()),
        },
        Bson::Decimal128(d) => format!("NumberDecimal(\"{d}\")"),
        Bson::Binary(b) => match uuid(b) {
            Some(u) => format!("UUID(\"{u}\")"),
            None => format!("BinData({}, \"{}\")", u8::from(b.subtype), base64(&b.bytes)),
        },
        Bson::RegularExpression(r) => {
            // A slash ends the expression unless escaped.
            let mut pattern = String::new();
            let mut escaped = false;
            for c in r.pattern.as_str().chars() {
                if c == '/' && !escaped {
                    pattern.push('\\');
                }
                escaped = c == '\\' && !escaped;
                pattern.push(c);
            }
            format!("/{pattern}/{}", r.options)
        }
        Bson::Timestamp(t) => format!("Timestamp({}, {})", t.time, t.increment),
        Bson::MinKey => "MinKey".to_owned(),
        Bson::MaxKey => "MaxKey".to_owned(),
        // No form of their own in what the parser reads: Extended JSON.
        other => json(other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_in_the_shells_syntax_read_back_the_same() {
        let v = Bson::Document(doc! {
            "a": 1, "b.c": 5_i64, "$gt": 1.5, "whole": 2.0,
            "id": mongodb::bson::oid::ObjectId::parse_str("0123456789abcdef01234567").expect("oid"),
            "at": mongodb::bson::DateTime::from_millis(0),
            "d": "1.10".parse::<mongodb::bson::Decimal128>().expect("decimal"),
            "re": mongodb::bson::Regex { pattern: "^a.b".try_into().expect("a pattern"), options: "i".try_into().expect("options") },
            "s": "x\"y", "n": null, "list": [1, "two"],
        });
        let text = shell(&v, 0, 0);
        assert!(text.contains("\"b.c\": NumberLong(\"5\")"), "{text}");
        assert!(text.contains("$gt: 1.5"), "{text}");
        assert!(text.contains("whole: 2.0"), "{text}");
        assert!(text.contains("ISODate(\"1970-01-01T00:00:00Z\")"), "{text}");
        assert!(text.contains("NumberDecimal(\"1.10\")"), "{text}");
        let back = crate::parse::parse_value(&text).expect("read back");
        assert_eq!(back, v, "{text}");
        // A slash in an expression is escaped, once.
        let re = |p: &str| {
            shell_line(&Bson::RegularExpression(mongodb::bson::Regex {
                pattern: p.try_into().expect("a pattern"),
                options: "".try_into().expect("options"),
            }))
        };
        assert_eq!(re("a/b"), r"/a\/b/");
        assert_eq!(re(r"a\/b"), r"/a\/b/");
        // Laid out over lines when long.
        let long = Bson::Document(doc! {"k": "x".repeat(70), "l": [1, 2]});
        assert_eq!(
            shell(&long, 0, 0),
            format!("{{\n  k: \"{}\",\n  l: [1, 2]\n}}", "x".repeat(70))
        );
    }
    use crate::parse::parse_value;
    use mongodb::bson::doc;

    #[test]
    fn columns_put_the_id_first() {
        let docs = [doc! {"a": 1, "_id": 1}, doc! {"b": 2, "a": 3}];
        assert_eq!(columns_of(&docs), ["_id", "a", "b"]);
        assert_eq!(columns_of(&[doc! {"ok": 1}]), ["ok"]);
        assert!(columns_of(&[]).is_empty());
        let columns = ["_id".to_owned(), "a".to_owned()];
        let later = [doc! {"_id": 2, "c": 1}, doc! {"b": 1, "c": 2}];
        assert_eq!(new_fields(&columns, &later), ["c", "b"]);
        assert!(new_fields(&columns, &[doc! {"a": 1}]).is_empty());
    }

    /// Values that plain JSON would read back as another type carry their
    /// Extended JSON; the others are plain.
    #[test]
    fn values_carry_their_extended_json_where_plain_json_would_lose_it() {
        let json_of = |s: &str| match value(&parse_value(s).expect("value")) {
            Value::Exact(e) => Some(e.json.to_string()),
            _ => None,
        };
        assert_eq!(
            json_of("ObjectId('65a1b2c3d4e5f60718293a4b')").as_deref(),
            Some(r#"{"$oid": "65a1b2c3d4e5f60718293a4b"}"#)
        );
        assert_eq!(
            json_of("NumberLong(5)").as_deref(),
            Some(r#"{"$numberLong": "5"}"#)
        );
        assert_eq!(json_of("2.0").as_deref(), Some("2.0"));
        assert_eq!(json_of("1e300").as_deref(), Some("1e300"));
        assert_eq!(
            json_of("-Infinity").as_deref(),
            Some(r#"{"$numberDouble": "-Infinity"}"#)
        );
        assert_eq!(
            json_of("ISODate('2026-12-08T10:30:00Z')").as_deref(),
            Some(r#"{"$date": "2026-12-08T10:30:00Z"}"#)
        );
        assert_eq!(
            json_of("NumberDecimal('1.10')").as_deref(),
            Some(r#"{"$numberDecimal": "1.10"}"#)
        );
        assert_eq!(json_of("MaxKey").as_deref(), Some(r#"{"$maxKey": 1}"#));
        assert_eq!(
            json_of("BinData(5, 'aGk=')").as_deref(),
            Some(r#"{"$binary": {"base64": "aGk=", "subType": "05"}}"#)
        );
        for plain in [
            "1.5",
            "5",
            "'x'",
            "true",
            "null",
            "{a: NumberLong(1)}",
            "[1]",
        ] {
            assert_eq!(json_of(plain), None, "{plain}");
        }
    }

    #[test]
    fn values_keep_their_meaning() {
        let v = |s: &str| value(&parse_value(s).expect("value")).plain().clone();
        assert_eq!(
            v("ObjectId('65a1b2c3d4e5f60718293a4b')"),
            Value::Other("65a1b2c3d4e5f60718293a4b".into())
        );
        assert_eq!(
            v("ISODate('2026-12-08T10:30:00.5Z')"),
            Value::TimestampTz("2026-12-08 10:30:00.5+00".into())
        );
        assert_eq!(v("NumberDecimal('12.50')"), Value::Decimal("12.50".into()));
        assert_eq!(v("NumberLong(5)"), Value::Int(5));
        assert_eq!(v("1.5"), Value::Float(1.5));
        assert_eq!(
            v("UUID('123e4567-e89b-12d3-a456-426614174000')"),
            Value::Uuid("123e4567-e89b-12d3-a456-426614174000".into())
        );
        assert_eq!(
            v("BinData(0, 'aGk=')"),
            Value::Bytes(b"hi".as_slice().into())
        );
        assert_eq!(v("/a/i"), Value::Other("/a/i".into()));
        assert_eq!(v("Timestamp(1, 2)"), Value::Other("Timestamp(1, 2)".into()));
        assert_eq!(v("null"), Value::Null);
    }

    #[test]
    fn nested_values_are_extended_json() {
        let src = "{a: [1, NumberLong(2), 1.0, 'x\"'], b: {c: ObjectId('65a1b2c3d4e5f60718293a4b'), \
                   d: ISODate('2026-12-08T10:30:00Z'), e: BinData(0, 'aGVsbG8='), \
                   f: NumberDecimal('1.10'), g: Infinity, h: MinKey, i: /x/m, \
                   j: new Date(-1)}}";
        let Value::Json(text) = value(&parse_value(src).expect("value")) else {
            panic!("json")
        };
        assert_eq!(
            &*text,
            r#"{"a": [1, {"$numberLong": "2"}, 1.0, "x\""], "b": {"c": {"$oid": "65a1b2c3d4e5f60718293a4b"}, "d": {"$date": "2026-12-08T10:30:00Z"}, "e": {"$binary": {"base64": "aGVsbG8=", "subType": "00"}}, "f": {"$numberDecimal": "1.10"}, "g": {"$numberDouble": "Infinity"}, "h": {"$minKey": 1}, "i": {"$regularExpression": {"pattern": "x", "options": "m"}}, "j": {"$date": {"$numberLong": "-1"}}}}"#
        );
        // What is written reads back as the same value.
        assert_eq!(
            parse_value(&text).expect("reads back"),
            parse_value(src).expect("value")
        );
    }

    #[test]
    fn base64_pads() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"h"), "aA==");
        assert_eq!(base64(b"hi"), "aGk=");
        assert_eq!(base64(b"hey"), "aGV5");
    }
}
