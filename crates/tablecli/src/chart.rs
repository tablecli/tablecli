//! Charts of a result (milestone 29): what a column holds, and the first
//! chart of a result, guessed from its columns so that one click draws
//! something sensible. Nothing here draws: `ui/chart.rs` does.

// Used from the next step (the switch); until then only by its tests.
#![allow(dead_code)]

use tablecli_core::{Column, Value};

/// The most columns drawn up at once: one colour of the theme each.
pub(crate) const MAX_UP: usize = 6;

/// Rows looked at to tell what a column holds (as the grid sizes its
/// columns from a sample).
pub(crate) const KIND_SAMPLE: usize = 1000;

/// What a column holds, as far as a chart cares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// Integers, floats or decimals (nulls aside).
    Number,
    /// Dates or timestamps, with or without a zone.
    Time,
    /// Text. A text column whose every value reads as a number is still
    /// text: the database said what it is.
    Text,
    /// Anything else (booleans, bytes, JSON, a mix of kinds).
    Other,
}

/// The kind of a column from its non-null values; with none, from its
/// type's name (a column of nulls typed `integer` still holds numbers).
pub(crate) fn kind_of<'a>(values: impl IntoIterator<Item = &'a Value>, type_name: &str) -> Kind {
    let mut kind = None;
    for v in values {
        let k = match v {
            Value::Null => continue,
            Value::Int(_) | Value::UInt(_) | Value::Float(_) | Value::Decimal(_) => Kind::Number,
            Value::Date(_) | Value::Timestamp(_) | Value::TimestampTz(_) => Kind::Time,
            Value::Text(_) => Kind::Text,
            _ => Kind::Other,
        };
        match kind {
            None => kind = Some(k),
            Some(seen) if seen == k => {}
            Some(_) => return Kind::Other,
        }
    }
    kind.unwrap_or_else(|| kind_of_type(type_name))
}

/// A column's kind from its type's name alone.
fn kind_of_type(type_name: &str) -> Kind {
    let t = type_name.to_ascii_lowercase();
    if t.is_empty() {
        Kind::Other
    } else if t.starts_with("date") || t.starts_with("timestamp") {
        Kind::Time
    } else if crate::ui::results::is_numeric_type(&t)
        && !t.contains("interval")
        && !t.contains("point")
    {
        Kind::Number
    } else if ["char", "text", "string", "varchar", "name"]
        .iter()
        .any(|n| t.contains(n))
    {
        Kind::Text
    } else {
        Kind::Other
    }
}

/// How the chart draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Shape {
    /// A line per column up, over the values across.
    #[default]
    Lines,
    /// A horizontal bar per row, named by the value across.
    Bars,
}

impl Shape {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Lines => "lines",
            Self::Bars => "bars",
        }
    }
}

/// What runs across the chart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Across {
    /// The row's position in the grid.
    Position,
    /// A column, by index in the result.
    Column(usize),
}

/// A chart's choices: what goes across, what goes up, and how it draws.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Settings {
    pub(crate) across: Across,
    /// Columns drawn up, by index, in the result's order; at most
    /// [`MAX_UP`]. Bars draw one.
    pub(crate) up: Vec<usize>,
    pub(crate) shape: Shape,
}

/// A number not for drawing: a key column (the grid marks it `PK` or
/// `→ table`), or one named `id` or ending in `_id`. Left out of the guess,
/// still a choice by hand.
pub(crate) fn not_for_drawing(column: &Column, key: bool) -> bool {
    let name = column.name.to_ascii_lowercase();
    key || name == "id" || name.ends_with("_id")
}

/// The first chart of a result, from its columns, what they hold and which
/// are keys (`keys[i]`: the grid marks column `i` as a key). `None` when
/// no column holds numbers: then there is no chart to offer.
///
/// | The result has | Across | Up | As |
/// |---|---|---|---|
/// | a time column and numbers | the first time column | every number, at most six | lines |
/// | a text column and numbers, no time | the first text column | the first number | bars |
/// | numbers only, two or more | the first | the others, at most six | lines |
/// | one number, nothing to put across | the row's position | it | lines |
///
/// Numbers [not for drawing](not_for_drawing) are left out; when that
/// leaves none, nothing goes up until one is chosen.
pub(crate) fn guess(columns: &[Column], kinds: &[Kind], keys: &[bool]) -> Option<Settings> {
    let kind = |i: usize| kinds.get(i).copied().unwrap_or(Kind::Other);
    let all = 0..columns.len().min(kinds.len());
    if !all.clone().any(|i| kind(i) == Kind::Number) {
        return None;
    }
    let numbers: Vec<usize> = all
        .clone()
        .filter(|&i| kind(i) == Kind::Number)
        .filter(|&i| !not_for_drawing(&columns[i], keys.get(i).copied().unwrap_or(false)))
        .collect();
    let first = |k: Kind| all.clone().find(|&i| kind(i) == k);
    let settings = if let Some(time) = first(Kind::Time) {
        Settings {
            across: Across::Column(time),
            up: numbers.iter().copied().take(MAX_UP).collect(),
            shape: Shape::Lines,
        }
    } else if let Some(text) = first(Kind::Text) {
        Settings {
            across: Across::Column(text),
            up: numbers.first().copied().into_iter().collect(),
            shape: Shape::Bars,
        }
    } else if let [first, rest @ ..] = numbers.as_slice()
        && !rest.is_empty()
    {
        Settings {
            across: Across::Column(*first),
            up: rest.iter().copied().take(MAX_UP).collect(),
            shape: Shape::Lines,
        }
    } else {
        Settings {
            across: Across::Position,
            up: numbers,
            shape: Shape::Lines,
        }
    };
    Some(settings)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Columns from `name:kind` pairs (`n` number, `t` time, `s` text, `o`
    /// other); a `!` after the kind marks a key.
    fn result(spec: &str) -> (Vec<Column>, Vec<Kind>, Vec<bool>) {
        let mut columns = Vec::new();
        let mut kinds = Vec::new();
        let mut keys = Vec::new();
        for part in spec.split_whitespace() {
            let (name, kind) = part.split_once(':').expect("name:kind");
            columns.push(Column::new(name, ""));
            keys.push(kind.ends_with('!'));
            kinds.push(match kind.trim_end_matches('!') {
                "n" => Kind::Number,
                "t" => Kind::Time,
                "s" => Kind::Text,
                _ => Kind::Other,
            });
        }
        (columns, kinds, keys)
    }

    /// A row of the table: the result's columns, and what is guessed.
    type Case = (&'static str, Option<(Across, &'static [usize], Shape)>);

    #[test]
    fn the_first_chart_follows_the_table_of_the_plan() {
        use Across::{Column as C, Position};
        use Shape::{Bars, Lines};
        let cases: &[Case] = &[
            // A time column and numbers: lines over the first time column,
            // every number up.
            ("day:t revenue:n orders:n", Some((C(0), &[1, 2], Lines))),
            ("n:n day:t other:t m:n", Some((C(1), &[0, 3], Lines))),
            // Text and time: time wins.
            ("name:s day:t n:n", Some((C(1), &[2], Lines))),
            // At most six up.
            (
                "d:t a:n b:n c:n e:n f:n g:n h:n",
                Some((C(0), &[1, 2, 3, 4, 5, 6], Lines)),
            ),
            // A text column and numbers: bars of the first number.
            ("country:s total:n avg:n", Some((C(0), &[1], Bars))),
            ("total:n country:s city:s", Some((C(1), &[0], Bars))),
            // Numbers only: the first across, the others up.
            ("x:n y:n", Some((C(0), &[1], Lines))),
            ("x:n y:n z:n flag:o", Some((C(0), &[1, 2], Lines))),
            // One number, nothing to put across.
            ("n:n", Some((Position, &[0], Lines))),
            ("n:n flag:o", Some((Position, &[0], Lines))),
            // No number: no chart.
            ("name:s day:t", None),
            ("", None),
            ("flag:o", None),
            // Keys and ids are left out of the guess.
            ("id:n name:s total:n", Some((C(1), &[2], Bars))),
            ("user_id:n n:n", Some((Position, &[1], Lines))),
            ("ID:n Order_Id:n day:t amount:n", Some((C(2), &[3], Lines))),
            ("code:n! name:s total:n", Some((C(1), &[2], Bars))),
            ("parent:n! x:n y:n", Some((C(1), &[2], Lines))),
            // `idea` and `paid` are not ids.
            ("idea:n paid:n", Some((C(0), &[1], Lines))),
            // Only keys: a chart is offered, nothing is guessed up.
            ("id:n name:s", Some((C(1), &[], Bars))),
            ("id:n", Some((Position, &[], Lines))),
        ];
        for (spec, want) in cases {
            let (columns, kinds, keys) = result(spec);
            let got = guess(&columns, &kinds, &keys);
            let want = want.map(|(across, up, shape)| Settings {
                across,
                up: up.to_vec(),
                shape,
            });
            assert_eq!(got, want, "{spec}");
        }
    }

    #[test]
    fn kinds_come_from_values_then_from_the_type() {
        let d = |s: &str| Value::Decimal(s.into());
        assert_eq!(
            kind_of(&[Value::Null, Value::Int(1), d("2.5")], "text"),
            Kind::Number,
            "values win over the type"
        );
        assert_eq!(kind_of(&[Value::Float(f64::NAN)], ""), Kind::Number);
        assert_eq!(kind_of(&[Value::UInt(1)], ""), Kind::Number);
        assert_eq!(
            kind_of(
                &[
                    Value::Date("2026-01-01".into()),
                    Value::TimestampTz("2026-01-01 00:00:00+00".into()),
                    Value::Timestamp("2026-01-01 10:00:00".into()),
                ],
                ""
            ),
            Kind::Time
        );
        assert_eq!(
            kind_of(&[Value::text("12"), Value::text("3.5")], "integer"),
            Kind::Text,
            "text that reads as numbers is text"
        );
        assert_eq!(kind_of(&[Value::Int(1), Value::text("a")], ""), Kind::Other);
        assert_eq!(kind_of(&[Value::Bool(true)], ""), Kind::Other);
        assert_eq!(kind_of(&[Value::Time("10:00:00".into())], ""), Kind::Other);
        // Only nulls: the type says.
        assert_eq!(kind_of(&[Value::Null], "integer"), Kind::Number);
        assert_eq!(kind_of(&[Value::Null], "numeric(10,2)"), Kind::Number);
        assert_eq!(
            kind_of(&[Value::Null], "timestamp with time zone"),
            Kind::Time
        );
        assert_eq!(kind_of(&[Value::Null], "DATE"), Kind::Time);
        assert_eq!(kind_of(&[Value::Null], "varchar(20)"), Kind::Text);
        assert_eq!(kind_of(&[Value::Null], "interval"), Kind::Other);
        assert_eq!(kind_of(&[Value::Null], ""), Kind::Other);
        assert_eq!(kind_of(&[], "bool"), Kind::Other);
    }
}
