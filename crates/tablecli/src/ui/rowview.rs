//! Sorting and filtering of loaded result rows, in memory.
//!
//! A filter is plain text (matches any cell, ignoring case) or one column
//! compared to a value: `age > 30`, `name ~ ada` (contains), `id = 7`,
//! `email is null`. Values compare as numbers when both sides are numbers,
//! else as text ignoring case. NULL sorts last in both directions, and NaN
//! just before it, also in both directions.

use std::cmp::Ordering;

use tablecli_core::{Column, Row, Value};

/// A filter's comparison: the same as a filter written on the server
/// (`browse.rs`).
pub(crate) use tablecli_core::Op;

/// A parsed filter.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Filter {
    /// Any cell contains this (lower-case) text.
    Text(String),
    Compare {
        col: usize,
        op: Op,
        value: String,
    },
    Null {
        col: usize,
        negate: bool,
    },
}

/// Operators, longest first so `>=` isn't read as `>`.
const OPS: &[(&str, Op)] = &[
    (">=", Op::Ge),
    ("<=", Op::Le),
    ("!=", Op::Ne),
    ("<>", Op::Ne),
    ("=", Op::Eq),
    (">", Op::Gt),
    ("<", Op::Lt),
    ("~", Op::Contains),
];

impl Filter {
    /// Parses `text` against the result's columns; `None` when empty.
    pub(crate) fn parse(text: &str, columns: &[Column]) -> Option<Self> {
        let text = text.trim();
        if text.is_empty() {
            return None;
        }
        // The longest column name the text starts with (names may have
        // spaces), optionally in double quotes.
        let mut names: Vec<(usize, &str)> = columns
            .iter()
            .enumerate()
            .map(|(i, c)| (i, c.name.as_str()))
            .collect();
        names.sort_by_key(|(_, n)| std::cmp::Reverse(n.len()));
        for (col, name) in names {
            let rest = strip_prefix_ci(text, &format!("\"{name}\""))
                .or_else(|| strip_prefix_ci(text, name));
            let Some(rest) = rest else { continue };
            match comparison(rest) {
                Some(Comparison::Null { negate }) => return Some(Self::Null { col, negate }),
                Some(Comparison::Compare { op, value }) => {
                    return Some(Self::Compare { col, op, value });
                }
                None => {}
            }
        }
        Some(Self::Text(text.to_lowercase()))
    }

    pub(crate) fn matches(&self, row: &Row) -> bool {
        match self {
            Self::Text(needle) => row
                .iter()
                .any(|v| !v.is_null() && v.to_string().to_lowercase().contains(needle)),
            Self::Null { col, negate } => {
                let null = row.get(*col).is_none_or(Value::is_null);
                null != *negate
            }
            Self::Compare { col, op, value } => {
                let Some(cell) = row.get(*col).filter(|v| !v.is_null()) else {
                    return false;
                };
                let cell = cell.to_string();
                if *op == Op::Contains {
                    return cell.to_lowercase().contains(&value.to_lowercase());
                }
                let ord = match (number_text(&cell), number_text(value)) {
                    (Some(a), Some(b)) => a.partial_cmp(&b).unwrap_or(Ordering::Equal),
                    _ => cell.to_lowercase().cmp(&value.to_lowercase()),
                };
                match op {
                    Op::Eq => ord == Ordering::Equal,
                    Op::Ne => ord != Ordering::Equal,
                    Op::Lt => ord == Ordering::Less,
                    Op::Le => ord != Ordering::Greater,
                    Op::Gt => ord == Ordering::Greater,
                    Op::Ge => ord != Ordering::Less,
                    Op::Contains => unreachable!("handled above"),
                }
            }
        }
    }
}

/// What follows a field's name in a filter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Comparison {
    /// `is null`, `is not null`.
    Null { negate: bool },
    /// An operator and a value (single quotes around it taken off).
    Compare { op: Op, value: String },
}

/// Reads `rest`, the text after a field's name: `is [not] null`, or an
/// operator and a value; `None` for anything else.
pub(crate) fn comparison(rest: &str) -> Option<Comparison> {
    let rest = rest.trim_start();
    let lower = rest.to_ascii_lowercase();
    if lower == "is null" || lower == "is not null" {
        return Some(Comparison::Null {
            negate: lower.contains("not"),
        });
    }
    let (op_text, op) = OPS.iter().find(|(t, _)| rest.starts_with(t))?;
    let value = rest[op_text.len()..].trim();
    let value = value
        .strip_prefix('\'')
        .and_then(|v| v.strip_suffix('\''))
        .unwrap_or(value);
    Some(Comparison::Compare {
        op: *op,
        value: value.to_owned(),
    })
}

fn strip_prefix_ci<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    let head = text.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &text[prefix.len()..])
}

/// A sort key: numbers before text would mix types, so a column sorts as
/// numbers only when every non-null value is one.
#[derive(Debug, Clone, PartialEq)]
enum Key {
    /// A number, never NaN.
    Num(f64),
    /// NaN, or a typed number that can't be read: after the numbers.
    NaN,
    Text(String),
}

impl Key {
    /// Where the key sorts whatever the direction: values, then NaN (NULL
    /// comes after both).
    fn rank(&self) -> u8 {
        match self {
            Self::Num(_) | Self::Text(_) => 0,
            Self::NaN => 1,
        }
    }
}

/// Text that is a number as written in SQL or a CSV: digits, a sign, a
/// point, an exponent. Not `nan`, `inf` or `infinity`, which Rust reads
/// as numbers but are words in a text column.
fn number_text(text: &str) -> Option<f64> {
    let text = text.trim();
    let digits = text
        .bytes()
        .all(|b| b.is_ascii_digit() || matches!(b, b'+' | b'-' | b'.' | b'e' | b'E'));
    if digits { text.parse().ok() } else { None }
}

/// Whether `v` sorts as a number: a typed number, or text that is one.
fn is_number(v: &Value) -> bool {
    v.is_numeric() || number_text(&v.to_string()).is_some()
}

fn key(v: &Value, numeric: bool) -> Option<Key> {
    let number = |n: f64| if n.is_nan() { Key::NaN } else { Key::Num(n) };
    match v.plain() {
        // An absent field sorts with the NULLs.
        Value::Null | Value::Absent => None,
        Value::Float(f) if numeric => Some(number(*f)),
        // A typed decimal may be `NaN` or `Infinity` (Postgres NUMERIC).
        Value::Decimal(d) if numeric => Some(d.trim().parse().map_or(Key::NaN, number)),
        v => {
            let text = v.to_string();
            match number_text(&text).filter(|_| numeric) {
                Some(n) => Some(number(n)),
                None => Some(Key::Text(text.to_lowercase())),
            }
        }
    }
}

/// The order of two cells' keys: values in `desc` order, then NaN, then
/// NULL, the last two in that place both ways. A total order (as
/// `sort_by` requires, else it panics), NaN included.
fn compare(a: Option<&Key>, b: Option<&Key>, desc: bool) -> Ordering {
    let (a, b) = match (a, b) {
        (None, None) => return Ordering::Equal,
        (None, Some(_)) => return Ordering::Greater,
        (Some(_), None) => return Ordering::Less,
        (Some(a), Some(b)) => (a, b),
    };
    let ord = match (a, b) {
        _ if a.rank() != b.rank() => return a.rank().cmp(&b.rank()),
        (Key::NaN, Key::NaN) => return Ordering::Equal,
        // No NaN here, so the order is total; -0 and 0 are equal.
        (Key::Num(x), Key::Num(y)) => x.partial_cmp(y).unwrap_or(Ordering::Equal),
        (Key::Text(x), Key::Text(y)) => x.cmp(y),
        // Only when a column mixes them, which `view` doesn't do: numbers
        // first, so the order stays total.
        (Key::Num(_), _) => Ordering::Less,
        (_, Key::Num(_)) => Ordering::Greater,
        _ => Ordering::Equal,
    };
    if desc { ord.reverse() } else { ord }
}

/// Indices of `rows` that pass `filter`, in `sort` order (column,
/// descending). Stable: equal keys keep their original order.
pub(crate) fn view(
    rows: &[Row],
    sort: Option<(usize, bool)>,
    filter: Option<&Filter>,
) -> Vec<usize> {
    let mut index: Vec<usize> = (0..rows.len())
        .filter(|&i| filter.is_none_or(|f| f.matches(&rows[i])))
        .collect();
    if let Some((col, desc)) = sort {
        let cell = |i: usize| rows[i].get(col).unwrap_or(&Value::Null);
        let numeric = index.iter().all(|&i| {
            let v = cell(i);
            v.is_null() || is_number(v)
        });
        let mut keyed: Vec<(Option<Key>, usize)> =
            index.iter().map(|&i| (key(cell(i), numeric), i)).collect();
        keyed.sort_by(|(a, _), (b, _)| compare(a.as_ref(), b.as_ref(), desc));
        index = keyed.into_iter().map(|(_, i)| i).collect();
    }
    index
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cols(names: &[&str]) -> Vec<Column> {
        names
            .iter()
            .map(|n| Column {
                name: (*n).into(),
                type_name: String::new(),
            })
            .collect()
    }

    fn row(values: Vec<Value>) -> Row {
        values.into_boxed_slice()
    }

    fn rows() -> Vec<Row> {
        vec![
            row(vec![Value::Int(10), Value::text("Ada")]),
            row(vec![Value::Int(9), Value::text("grace")]),
            row(vec![Value::Null, Value::text("Linus")]),
            row(vec![Value::Int(100), Value::Null]),
        ]
    }

    #[test]
    fn parses_filters() {
        let c = cols(&["id", "first name"]);
        assert_eq!(
            Filter::parse("id >= 10", &c),
            Some(Filter::Compare {
                col: 0,
                op: Op::Ge,
                value: "10".into()
            })
        );
        assert_eq!(
            Filter::parse("First Name ~ 'ad'", &c),
            Some(Filter::Compare {
                col: 1,
                op: Op::Contains,
                value: "ad".into()
            })
        );
        assert_eq!(
            Filter::parse("id is not null", &c),
            Some(Filter::Null {
                col: 0,
                negate: true
            })
        );
        assert_eq!(Filter::parse("Ada", &c), Some(Filter::Text("ada".into())));
        // A column name alone, or followed by text, is plain text.
        assert_eq!(
            Filter::parse("identity", &c),
            Some(Filter::Text("identity".into()))
        );
        assert_eq!(Filter::parse("  ", &c), None);
    }

    #[test]
    fn filters_and_sorts() {
        let c = cols(&["id", "name"]);
        let r = rows();
        let f = Filter::parse("id > 9", &c);
        assert_eq!(view(&r, None, f.as_ref()), vec![0, 3], "numbers, not text");
        let f = Filter::parse("a", &c);
        assert_eq!(view(&r, None, f.as_ref()), vec![0, 1]);
        let f = Filter::parse("name is null", &c);
        assert_eq!(view(&r, None, f.as_ref()), vec![3]);
        // NULL last both ways; numbers as numbers.
        assert_eq!(view(&r, Some((0, false)), None), vec![1, 0, 3, 2]);
        assert_eq!(view(&r, Some((0, true)), None), vec![3, 0, 1, 2]);
        // Text ignores case.
        assert_eq!(view(&r, Some((1, false)), None), vec![0, 1, 2, 3]);
    }

    /// The order of the values in `col` after sorting `rows` by it.
    fn sorted(rows: &[Row], desc: bool) -> Vec<String> {
        view(rows, Some((0, desc)), None)
            .into_iter()
            .map(|i| rows[i][0].to_string())
            .collect()
    }

    #[test]
    fn nan_sorts_in_one_place_and_the_text_nan_is_text() {
        // Floats from Postgres or DuckDB: NaN after the numbers, before
        // NULL, both ways; infinities are numbers.
        let mut rows: Vec<Row> = Vec::new();
        for i in 0..60 {
            let v = match i % 6 {
                0 | 3 => Value::Float(f64::NAN),
                1 => Value::Float(f64::from(i) - 30.0),
                2 => Value::Null,
                4 => Value::Float(if i % 4 == 0 {
                    f64::INFINITY
                } else {
                    f64::NEG_INFINITY
                }),
                _ => Value::Int(i64::from(i)),
            };
            rows.push(row(vec![v]));
        }
        for desc in [false, true] {
            let order = sorted(&rows, desc);
            let nan = order.iter().position(|v| v == "NaN").expect("NaN");
            let null = order.iter().position(|v| v == "NULL").expect("NULL");
            assert!(order[nan..null].iter().all(|v| v == "NaN"), "{order:?}");
            assert!(order[null..].iter().all(|v| v == "NULL"), "{order:?}");
            assert_eq!(order[nan..null].len(), 20, "{order:?}");
            let numbers: Vec<f64> = order[..nan]
                .iter()
                .map(|v| v.parse().expect("a number"))
                .collect();
            let mut want = numbers.clone();
            want.sort_by(f64::total_cmp);
            if desc {
                want.reverse();
            }
            assert_eq!(numbers, want, "desc {desc}");
            assert_eq!(
                numbers.first().copied(),
                Some(if desc {
                    f64::INFINITY
                } else {
                    f64::NEG_INFINITY
                })
            );
        }
        // Text where every third value is `nan`: a text column, sorted as
        // text (Rust would read `nan` and `inf` as numbers).
        let rows: Vec<Row> = (0..60)
            .map(|i| {
                let v = match i % 3 {
                    0 => "nan".to_owned(),
                    1 => "inf".to_owned(),
                    _ => format!("{}", 1000 - i * 9),
                };
                row(vec![Value::text(v)])
            })
            .collect();
        let order = sorted(&rows, false);
        let mut want = order.clone();
        want.sort();
        assert_eq!(order, want, "as text");
        assert_eq!(order.last().map(String::as_str), Some("nan"));
        // Postgres writes a NUMERIC NaN as `NaN`: a number column still.
        let rows = vec![
            row(vec![Value::Decimal("NaN".into())]),
            row(vec![Value::Decimal("10.5".into())]),
            row(vec![Value::Decimal("9".into())]),
        ];
        assert_eq!(sorted(&rows, false), ["9", "10.5", "NaN"]);
        assert_eq!(sorted(&rows, true), ["10.5", "9", "NaN"]);
    }

    /// Mixed values (numbers, NaN, infinities, NULL, numbers as text,
    /// words, `nan` as text), many times over: sorting ends, gives every
    /// row once, and the same order whatever order the rows came in.
    #[test]
    fn sorting_any_mix_of_values_is_consistent() {
        // A fixed xorshift sequence: the same cases every run.
        let mut seed = 0x2545_f491_4f6c_dd1d_u64;
        let mut next = move |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % n
        };
        let pool = || -> Vec<Value> {
            vec![
                Value::Null,
                Value::Int(-3),
                Value::Int(7),
                Value::UInt(u64::MAX),
                Value::Float(f64::NAN),
                Value::Float(-f64::NAN),
                Value::Float(f64::INFINITY),
                Value::Float(f64::NEG_INFINITY),
                Value::Float(-0.0),
                Value::Float(0.0),
                Value::Float(2.5),
                Value::Decimal("NaN".into()),
                Value::Decimal("-1.25".into()),
                Value::text("12"),
                Value::text(" 4 "),
                Value::text("1e3"),
                Value::text("nan"),
                Value::text("NaN"),
                Value::text("inf"),
                Value::text("-infinity"),
                Value::text("Ada"),
                Value::text("ada"),
                Value::text(""),
            ]
        };
        let pool = pool();
        // The comparison itself, on every pair and triple of keys: the
        // same both ways round, and transitive.
        for numeric in [false, true] {
            let keys: Vec<Option<Key>> = pool.iter().map(|v| key(v, numeric)).collect();
            for desc in [false, true] {
                let cmp = |a: &Option<Key>, b: &Option<Key>| compare(a.as_ref(), b.as_ref(), desc);
                for a in &keys {
                    for b in &keys {
                        assert_eq!(cmp(a, b), cmp(b, a).reverse(), "{a:?} {b:?}");
                        for c in &keys {
                            if cmp(a, b) != Ordering::Greater && cmp(b, c) != Ordering::Greater {
                                assert_ne!(cmp(a, c), Ordering::Greater, "{a:?} {b:?} {c:?}");
                            }
                        }
                    }
                }
            }
        }
        for case in 0..400 {
            let len = 1 + next(40) as usize;
            // Some cases only numbers, so the numeric order is exercised.
            let span = if case % 2 == 0 { 13 } else { pool.len() as u64 };
            let rows: Vec<Row> = (0..len)
                .map(|_| row(vec![pool[next(span) as usize].clone()]))
                .collect();
            for desc in [false, true] {
                let order = view(&rows, Some((0, desc)), None);
                let mut seen = order.clone();
                seen.sort_unstable();
                assert_eq!(seen, (0..len).collect::<Vec<_>>(), "every row once");
                let shown: Vec<String> = order.iter().map(|&i| rows[i][0].to_string()).collect();
                let reversed: Vec<Row> = rows.iter().rev().cloned().collect();
                let again: Vec<String> = view(&reversed, Some((0, desc)), None)
                    .iter()
                    .map(|&i| reversed[i][0].to_string())
                    .collect();
                // Equal keys keep the input's order: `Ada` and `ada`, -0
                // and 0 may change places.
                let same = |v: &[String]| -> Vec<String> {
                    v.iter()
                        .map(|s| {
                            if s == "-0" {
                                "0".into()
                            } else {
                                s.to_lowercase()
                            }
                        })
                        .collect()
                };
                assert_eq!(
                    same(&shown),
                    same(&again),
                    "case {case}, desc {desc}: the order doesn't depend on the input's"
                );
                // NULL last; nothing that isn't NULL after it.
                if let Some(first) = shown.iter().position(|v| v == "NULL") {
                    assert!(shown[first..].iter().all(|v| v == "NULL"), "{shown:?}");
                }
            }
        }
    }
}
