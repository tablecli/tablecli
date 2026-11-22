//! ClickHouse JSON rows to tablecli values, by column type.
//!
//! A row line is split into its cells' raw bytes here instead of going
//! through `serde_json`, for two reasons. ClickHouse writes a `String` as
//! the bytes it holds, which need not be UTF-8 (a hash from `MD5`, say):
//! such a cell is shown as bytes, and the rest of the row as usual. And it
//! writes integers of 128 and 256 bits as bare numbers (with
//! `output_format_json_quote_64bit_integers=0`), which `serde_json` would
//! read as `f64`, losing digits: a number keeps the text the server wrote,
//! alone and inside arrays, tuples and maps.

use tablecli_core::Value;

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

/// The cells of one `JSONCompactEachRow` line (`[1, "a", [2]]`), each as the
/// bytes the server wrote for it; `None` if the line isn't such an array.
pub(crate) fn cells(line: &[u8]) -> Option<Vec<&[u8]>> {
    let mut i = skip_space(line, 0);
    if line.get(i) != Some(&b'[') {
        return None;
    }
    i = skip_space(line, i + 1);
    let mut out = Vec::new();
    if line.get(i) == Some(&b']') {
        return (skip_space(line, i + 1) == line.len()).then_some(out);
    }
    loop {
        let end = skip_value(line, i)?;
        out.push(&line[i..end]);
        i = skip_space(line, end);
        match line.get(i)? {
            b',' => i = skip_space(line, i + 1),
            b']' => return (skip_space(line, i + 1) == line.len()).then_some(out),
            _ => return None,
        }
    }
}

fn skip_space(b: &[u8], mut i: usize) -> usize {
    while b.get(i).is_some_and(u8::is_ascii_whitespace) {
        i += 1;
    }
    i
}

/// The end of the value starting at `i`.
fn skip_value(b: &[u8], mut i: usize) -> Option<usize> {
    match b.get(i)? {
        b'"' => skip_string(b, i),
        b'[' | b'{' => {
            let mut depth = 0usize;
            loop {
                match b.get(i)? {
                    b'"' => {
                        i = skip_string(b, i)?;
                        continue;
                    }
                    b'[' | b'{' => depth += 1,
                    b']' | b'}' => {
                        depth -= 1;
                        if depth == 0 {
                            return Some(i + 1);
                        }
                    }
                    _ => {}
                }
                i += 1;
            }
        }
        // A number, `true`, `false` or `null`.
        _ => {
            let start = i;
            while b
                .get(i)
                .is_some_and(|c| !matches!(c, b',' | b']' | b'}') && !c.is_ascii_whitespace())
            {
                i += 1;
            }
            (i > start).then_some(i)
        }
    }
}

/// The end of the string whose opening quote is at `i`.
fn skip_string(b: &[u8], mut i: usize) -> Option<usize> {
    i += 1;
    loop {
        match b.get(i)? {
            b'\\' => i += 2,
            b'"' => return Some(i + 1),
            _ => i += 1,
        }
    }
}

/// The bytes of a JSON string (`raw` includes the quotes). Bytes that
/// aren't escapes are kept as they are, valid UTF-8 or not.
fn string_bytes(raw: &[u8]) -> Option<Vec<u8>> {
    let inner = raw.strip_prefix(b"\"")?.strip_suffix(b"\"")?;
    let mut out = Vec::with_capacity(inner.len());
    let mut i = 0;
    while let Some(&c) = inner.get(i) {
        i += 1;
        if c != b'\\' {
            out.push(c);
            continue;
        }
        let e = *inner.get(i)?;
        i += 1;
        match e {
            b'"' | b'\\' | b'/' => out.push(e),
            b'b' => out.push(0x08),
            b'f' => out.push(0x0c),
            b'n' => out.push(b'\n'),
            b'r' => out.push(b'\r'),
            b't' => out.push(b'\t'),
            b'u' => {
                let hex = |at: usize| {
                    std::str::from_utf8(inner.get(at..at + 4)?)
                        .ok()
                        .and_then(|h| u32::from_str_radix(h, 16).ok())
                };
                let first = hex(i)?;
                i += 4;
                let code = if (0xd800..0xdc00).contains(&first)
                    && inner.get(i..i + 2) == Some(b"\\u")
                    && hex(i + 2).is_some_and(|s| (0xdc00..0xe000).contains(&s))
                {
                    let second = hex(i + 2)?;
                    i += 6;
                    0x10000 + ((first - 0xd800) << 10) + (second - 0xdc00)
                } else {
                    first
                };
                let ch = char::from_u32(code).unwrap_or(char::REPLACEMENT_CHARACTER);
                out.extend_from_slice(ch.encode_utf8(&mut [0; 4]).as_bytes());
            }
            _ => return None,
        }
    }
    Some(out)
}

/// A cell of a column of type `ty`, as the bytes the server wrote for it.
pub(crate) fn convert(raw: &[u8], ty: &str) -> Value {
    let t = base(ty);
    let name = t.split('(').next().unwrap_or(t);
    let lossy = || String::from_utf8_lossy(raw).into_owned();
    match raw.first() {
        None => return Value::Null,
        _ if raw == b"null" => return Value::Null,
        _ if matches!(
            name,
            "Array" | "Map" | "Tuple" | "JSON" | "Object" | "Nested" | "Variant" | "Dynamic"
        ) =>
        {
            // The server's own JSON, so every digit stays; a string inside
            // that isn't UTF-8 is marked.
            return Value::Json(lossy().into());
        }
        Some(b'"') => {}
        Some(b'[' | b'{') => return Value::Json(lossy().into()),
        _ if raw == b"true" => return Value::Bool(true),
        _ if raw == b"false" => return Value::Bool(false),
        _ => return number(std::str::from_utf8(raw).unwrap_or_default(), name),
    }
    let Some(bytes) = string_bytes(raw) else {
        return Value::text(lossy());
    };
    let s = match String::from_utf8(bytes) {
        Ok(s) => s,
        Err(e) => return Value::Bytes(e.into_bytes().into()),
    };
    match name {
        "Date" | "Date32" => Value::Date(s.into()),
        "DateTime" | "DateTime64" => Value::Timestamp(s.into()),
        "UUID" => Value::Uuid(s.into()),
        n if n.starts_with("Decimal") || n.contains("Int") => Value::Decimal(s.into()),
        n if n.starts_with("Float") => s
            .parse::<f64>()
            .map_or_else(|_| Value::text(s), Value::Float),
        _ => Value::text(s),
    }
}

/// A bare number of a column of type `name`, as written.
fn number(text: &str, name: &str) -> Value {
    if !name.starts_with("Float")
        && let Some(v) = text
            .parse::<i64>()
            .map(Value::Int)
            .or_else(|_| text.parse::<u64>().map(Value::UInt))
            .ok()
    {
        return v;
    }
    if name.contains("Int") || name.starts_with("Decimal") {
        // 128 and 256 bits: every digit, as text.
        return Value::Decimal(text.into());
    }
    text.parse::<f64>()
        .map_or_else(|_| Value::text(text), Value::Float)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Lines as ClickHouse 25.8 writes them for
    /// `JSONCompactEachRowWithNamesAndTypes` with the adapter's settings.
    #[test]
    fn splits_rows_into_cells() {
        let line = br#"[170141183460469231731687303715884105727, [-1,2], [3,"x"], {"k":-5}, 5, "1", null, "1.50", true, "a\"b,]"]"#;
        let row = cells(line).expect("row");
        let shown: Vec<&str> = row
            .iter()
            .map(|c| std::str::from_utf8(c).expect("utf-8"))
            .collect();
        assert_eq!(
            shown,
            [
                "170141183460469231731687303715884105727",
                "[-1,2]",
                r#"[3,"x"]"#,
                r#"{"k":-5}"#,
                "5",
                r#""1""#,
                "null",
                r#""1.50""#,
                "true",
                r#""a\"b,]""#,
            ]
        );
        assert_eq!(cells(b"[]").expect("empty"), Vec::<&[u8]>::new());
        assert!(cells(b"[1, 2").is_none());
        assert!(cells(b"Code: 60. DB::Exception").is_none());
        assert!(cells(br#"["a"] x"#).is_none());
        // A String that isn't UTF-8 is written as its bytes.
        let line = b"[0, \"\xcf\xcd \x84\", \"ok\"]";
        assert_eq!(cells(line).expect("row").len(), 3);
    }

    #[test]
    fn converts_by_type() {
        assert_eq!(convert(b"5", "UInt8"), Value::Int(5));
        assert_eq!(
            convert(b"18446744073709551615", "UInt64"),
            Value::UInt(u64::MAX)
        );
        assert_eq!(
            convert(b"-9223372036854775808", "Int64"),
            Value::Int(i64::MIN)
        );
        assert_eq!(
            convert(b"170141183460469231731687303715884105727", "Int128"),
            Value::Decimal("170141183460469231731687303715884105727".into())
        );
        assert_eq!(
            convert(
                b"340282366920938463463374607431768211455",
                "Nullable(UInt128)"
            ),
            Value::Decimal("340282366920938463463374607431768211455".into())
        );
        assert_eq!(convert(b"7", "Int256"), Value::Int(7));
        assert_eq!(
            convert(br#""12.50""#, "Decimal(10, 2)"),
            Value::Decimal("12.50".into())
        );
        assert_eq!(convert(b"null", "Nullable(String)"), Value::Null);
        assert_eq!(
            convert(br#""x""#, "LowCardinality(Nullable(String))"),
            Value::text("x")
        );
        assert_eq!(
            convert(br#""2026-11-16 10:00:00""#, "DateTime('UTC')"),
            Value::Timestamp("2026-11-16 10:00:00".into())
        );
        assert_eq!(
            convert(b"[1,2]", "Array(UInt8)"),
            Value::Json("[1,2]".into())
        );
        assert_eq!(
            convert(
                b"[-170141183460469231731687303715884105728]",
                "Array(Int128)"
            ),
            Value::Json("[-170141183460469231731687303715884105728]".into())
        );
        assert_eq!(convert(b"1.5", "Float64"), Value::Float(1.5));
        assert_eq!(convert(b"1", "Float64"), Value::Float(1.0));
        assert_eq!(convert(br#""inf""#, "Float64"), Value::Float(f64::INFINITY));
        assert_eq!(convert(b"true", "Bool"), Value::Bool(true));
        assert_eq!(
            convert(br#""Variant""#, "Variant(String, UInt8)"),
            Value::Json(r#""Variant""#.into())
        );
        assert_eq!(
            convert(br#""h\u00e9 \"q\" \\ \n \ud83d\ude00""#, "String"),
            Value::text("hé \"q\" \\ \n \u{1f600}")
        );
        assert_eq!(
            convert(b"\"\xff\\u0000\"", "String"),
            Value::Bytes([0xff, 0].into())
        );
        assert_eq!(
            convert(b"\"\xcf\xcd\"", "FixedString(16)"),
            Value::Bytes([0xcf, 0xcd].into())
        );
        assert_eq!(
            convert(b"[\"\xfe\",\"ok\"]", "Array(String)"),
            Value::Json("[\"\u{fffd}\",\"ok\"]".into())
        );
    }
}
