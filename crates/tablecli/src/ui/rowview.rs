//! Sorting and filtering of loaded result rows, in memory.
//!
//! A filter is plain text (matches any cell, ignoring case) or one column
//! compared to a value: `age > 30`, `name ~ ada` (contains), `id = 7`,
//! `email is null`. Values compare as numbers when both sides are numbers,
//! else as text ignoring case. NULL sorts last in both directions.

use std::cmp::Ordering;

use tablecli_core::{Column, Row, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Op {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    Contains,
}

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
            let rest = rest.trim_start();
            let lower = rest.to_ascii_lowercase();
            if lower == "is null" || lower == "is not null" {
                return Some(Self::Null {
                    col,
                    negate: lower.contains("not"),
                });
            }
            if let Some((op_text, op)) = OPS.iter().find(|(t, _)| rest.starts_with(t)) {
                let value = rest[op_text.len()..].trim();
                let value = value
                    .strip_prefix('\'')
                    .and_then(|v| v.strip_suffix('\''))
                    .unwrap_or(value);
                return Some(Self::Compare {
                    col,
                    op: *op,
                    value: value.to_owned(),
                });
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
                let ord = match (cell.trim().parse::<f64>(), value.parse::<f64>()) {
                    (Ok(a), Ok(b)) => a.partial_cmp(&b).unwrap_or(Ordering::Equal),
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

fn strip_prefix_ci<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    let head = text.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &text[prefix.len()..])
}

/// A sort key: numbers before text would mix types, so a column sorts as
/// numbers only when every non-null value is one.
#[derive(Debug, Clone, PartialEq, PartialOrd)]
enum Key {
    Num(f64),
    Text(String),
}

fn key(v: &Value, numeric: bool) -> Option<Key> {
    if v.is_null() {
        return None;
    }
    let text = v.to_string();
    if numeric && let Ok(n) = text.trim().parse::<f64>() {
        return Some(Key::Num(n));
    }
    Some(Key::Text(text.to_lowercase()))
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
            v.is_null() || v.is_numeric() || v.to_string().trim().parse::<f64>().is_ok()
        });
        let mut keyed: Vec<(Option<Key>, usize)> =
            index.iter().map(|&i| (key(cell(i), numeric), i)).collect();
        keyed.sort_by(|(a, _), (b, _)| match (a, b) {
            (None, None) => Ordering::Equal,
            (None, Some(_)) => Ordering::Greater,
            (Some(_), None) => Ordering::Less,
            (Some(a), Some(b)) => {
                let ord = a.partial_cmp(b).unwrap_or(Ordering::Equal);
                if desc { ord.reverse() } else { ord }
            }
        });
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
}
