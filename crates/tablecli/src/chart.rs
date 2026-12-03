//! Charts of a result (milestone 29): what a column holds, the first chart
//! of a result (guessed from its columns, so one click draws something
//! sensible), a result set's chart state, and the numbers it draws, read
//! from the rows the grid shows. Nothing here draws: `ui/chart.rs` does.
//!
//! A chart is a way to look at one result set, so its state is a field of
//! that set's [`Results`]: each page of a script has its own, and it goes
//! when the set does. While shown it is the results pane's view
//! ([`crate::view::PaneView`], reached through `Tab::pane`), so keys,
//! clicks, the wheel, zoom and scrollbars work as for the diagram.

use tablecli_core::{Column, Value};

use crate::app::{App, Focus, Outcome};
use crate::ui::results::Results;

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
///
/// Text whose every value is an ISO 8601 date, timestamp or month
/// ([`iso_text`]) counts as time: SQLite has no date type, and a query
/// that formats a date itself (`strftime`, `DATE_FORMAT`, `to_char`)
/// returns text on any database, so for dates the database often cannot
/// say what the column is. Numbers held as text stay text: a database
/// that has number types said what the column is.
pub(crate) fn kind_of<'a>(values: impl IntoIterator<Item = &'a Value>, type_name: &str) -> Kind {
    let mut kind = None;
    let mut all_iso = true;
    for v in values {
        let k = match v {
            Value::Null => continue,
            Value::Int(_) | Value::UInt(_) | Value::Float(_) | Value::Decimal(_) => Kind::Number,
            Value::Date(_) | Value::Timestamp(_) | Value::TimestampTz(_) => Kind::Time,
            Value::Text(s) => {
                all_iso = all_iso && iso_text(s).is_some();
                Kind::Text
            }
            _ => Kind::Other,
        };
        match kind {
            None => kind = Some(k),
            Some(seen) if seen == k => {}
            Some(_) => return Kind::Other,
        }
    }
    match kind {
        Some(Kind::Text) if all_iso => Kind::Time,
        Some(k) => k,
        None => kind_of_type(type_name),
    }
}

/// Text that is an ISO 8601 date or time, strictly, as seconds since 1970
/// UTC: `YYYY-MM-DD`; `YYYY-MM-DD HH:MM[:SS[.fff]]` (or with `T`); either
/// with a zone (`Z`, `+02`, `+02:00`); or `YYYY-MM`, a month, placed at its
/// first day. The date must exist (`2024-02-30` is text). Nothing looser:
/// not a year alone, not `01/02/2024`, not a time of day alone.
pub(crate) fn iso_text(text: &str) -> Option<f64> {
    let b = text.as_bytes();
    let digits =
        |r: std::ops::Range<usize>| b.get(r).is_some_and(|s| s.iter().all(u8::is_ascii_digit));
    let num = |r: std::ops::Range<usize>| -> i64 {
        b[r].iter().fold(0, |n, d| n * 10 + i64::from(d - b'0'))
    };
    // `YYYY-MM`, then `-DD`.
    if !(digits(0..4) && b.get(4) == Some(&b'-') && digits(5..7)) {
        return None;
    }
    let (y, m) = (num(0..4), num(5..7));
    if !(1..=12).contains(&m) {
        return None;
    }
    if b.len() == 7 {
        return Some(days_from_civil(y, m, 1) as f64 * 86_400.0);
    }
    if !(b.get(7) == Some(&b'-') && digits(8..10)) {
        return None;
    }
    let d = num(8..10);
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let days = match m {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    if !(1..=days).contains(&d) {
        return None;
    }
    if b.len() > 10 {
        // ` HH:MM` or `THH:MM`, `:SS`, `.fff`, a zone.
        if !(matches!(b[10], b' ' | b'T')
            && digits(11..13)
            && b.get(13) == Some(&b':')
            && digits(14..16))
        {
            return None;
        }
        let mut i = 16;
        if b.get(i) == Some(&b':') {
            if !digits(i + 1..i + 3) {
                return None;
            }
            i += 3;
            if b.get(i) == Some(&b'.') {
                let start = i + 1;
                i = start;
                while b.get(i).is_some_and(u8::is_ascii_digit) {
                    i += 1;
                }
                if i == start {
                    return None;
                }
            }
        }
        let zone = &b[i..];
        let zone_ok = match zone {
            [] | [b'Z'] => true,
            [b'+' | b'-', h1, h2] => h1.is_ascii_digit() && h2.is_ascii_digit(),
            [b'+' | b'-', h1, h2, b':', m1, m2] => {
                [h1, h2, m1, m2].iter().all(|c| c.is_ascii_digit())
            }
            _ => false,
        };
        if !zone_ok || num(11..13) > 23 || num(14..16) > 59 {
            return None;
        }
    }
    parse_time(text)
}

/// A column's kind from its type's name alone.
fn kind_of_type(type_name: &str) -> Kind {
    let t = type_name.to_ascii_lowercase();
    if t.is_empty() {
        Kind::Other
    } else if t.starts_with("date") || t.starts_with("timestamp") {
        Kind::Time
    } else if crate::ui::results::is_numeric_type(&t) {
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

/// The most characters of a name or value kept for drawing.
const MAX_TEXT: usize = 200;

/// `text` as it may go on screen: control characters made visible (a
/// column named by an escape sequence moves no cursor), at most
/// [`MAX_TEXT`] characters.
pub(crate) fn clean(text: &str) -> String {
    text.chars()
        .take(MAX_TEXT)
        .map(crate::ui::printable)
        .collect()
}

/// A number in a readable unit, for labels: `950`, `12.5`, `0.0012`,
/// `12k`, `1.2M`, `3.4G`, `-7T`. Exact values are what the grid and the
/// line under the labels show.
pub(crate) fn human(v: f64) -> String {
    if !v.is_finite() {
        return if v.is_nan() {
            "NaN".into()
        } else if v > 0.0 {
            "∞".into()
        } else {
            "-∞".into()
        };
    }
    let a = v.abs();
    if a > 0.0 && a < 1e-3 {
        // Tiny: `1.5e-7`, not a string of zeros.
        let text = format!("{v:.1e}");
        return text.replace(".0e", "e");
    }
    // Thousands from 10,000 on: 1234 reads better as it is.
    let (scaled, unit) = [
        (1e15, 1e15, "P"),
        (1e12, 1e12, "T"),
        (1e9, 1e9, "G"),
        (1e6, 1e6, "M"),
        (1e4, 1e3, "k"),
    ]
    .into_iter()
    .find(|(from, ..)| a >= *from)
    .map_or((v, ""), |(_, d, u)| (v / d, u));
    let decimals = if unit.is_empty() {
        // Up to three significant digits after the point for small values.
        let a = scaled.abs();
        if a == 0.0 || a >= 100.0 {
            0
        } else if a >= 1.0 {
            2
        } else {
            (2 - a.log10().floor() as i32).clamp(0, 6) as usize
        }
    } else if scaled.abs() >= 100.0 {
        0
    } else {
        1
    };
    let mut text = format!("{scaled:.decimals$}");
    if text.contains('.') {
        text = text.trim_end_matches('0').trim_end_matches('.').to_owned();
    }
    if text == "-0" {
        text = "0".into();
    }
    text + unit
}

/// `v` rounded for an axis label on an axis spanning `span`: to a
/// hundredth of the span's order of magnitude, so labels say no more than
/// the axis can show, and a value that is zero at that precision (the
/// middle of -100…100 computed as `-0.000001`) is `0`.
pub(crate) fn axis_value(v: f64, span: f64) -> f64 {
    if !v.is_finite() || !span.is_finite() || span <= 0.0 {
        return v;
    }
    let exponent = span.log10().floor() - 2.0;
    let step = 10f64.powf(exponent);
    // Dividing by a power of ten when below 1 keeps `1234.6` from coming
    // out as `1234.6000000000001`.
    let rounded = if exponent < 0.0 {
        let per = 10f64.powf(-exponent);
        (v * per).round() / per
    } else {
        (v / step).round() * step
    };
    if rounded.abs() < step / 2.0 {
        0.0
    } else {
        rounded
    }
}

/// A value as a number to draw: integers, floats and decimals (a decimal
/// becomes a float for drawing only). `None` for null and anything else;
/// NaN and infinities come back as they are, for the caller to count.
pub(crate) fn number(v: &Value) -> Option<f64> {
    match v {
        Value::Int(i) => Some(*i as f64),
        Value::UInt(u) => Some(*u as f64),
        Value::Float(f) => Some(*f),
        Value::Decimal(d) => {
            let d = d.trim();
            match d.to_ascii_lowercase().as_str() {
                "nan" => Some(f64::NAN),
                "infinity" | "inf" | "+infinity" => Some(f64::INFINITY),
                "-infinity" | "-inf" => Some(f64::NEG_INFINITY),
                _ => d.parse().ok(),
            }
        }
        _ => None,
    }
}

/// A date or timestamp as seconds since 1970-01-01 UTC; a value with a
/// zone is placed by its instant.
pub(crate) fn instant(v: &Value) -> Option<f64> {
    match v {
        Value::Date(s) | Value::Timestamp(s) | Value::TimestampTz(s) => parse_time(s),
        // Text that counts as time (see `kind_of`).
        Value::Text(s) => iso_text(s),
        _ => None,
    }
}

/// Reads the ISO 8601 text core gives for dates and timestamps:
/// `2026-11-09`, then optionally ` ` or `T`, `16:15[:00[.123456]]`, then
/// optionally `Z`, `+01`, `+0100` or `+01:00[:00]`. Seconds since 1970 UTC;
/// `None` for anything else (`infinity`, a year before Christ).
pub(crate) fn parse_time(text: &str) -> Option<f64> {
    let s = text.trim();
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let int = |s: &str| -> Option<i64> { digits(s).then(|| s.parse().ok()).flatten() };
    let (date, rest) = s.split_at(s.find([' ', 'T']).unwrap_or(s.len()));
    let mut parts = date.splitn(3, '-');
    let (y, m, d) = (
        int(parts.next()?)?,
        int(parts.next()?)?,
        int(parts.next()?)?,
    );
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let mut secs = days_from_civil(y, m, d) as f64 * 86_400.0;
    let rest = rest.get(1..).unwrap_or("").trim_start();
    if rest.is_empty() {
        return Some(secs);
    }
    // The time of day, up to a zone.
    let zone_at = rest.find(['Z', 'z', '+', '-']).unwrap_or(rest.len());
    let (clock, zone) = rest.split_at(zone_at);
    let clock = clock.trim();
    let mut hms = clock.splitn(3, ':');
    let h = int(hms.next()?)?;
    let min = int(hms.next()?)?;
    let sec: f64 = match hms.next() {
        Some(s) => {
            let (whole, frac) = s.split_once('.').unwrap_or((s, ""));
            if !digits(whole) || !(frac.is_empty() || digits(frac)) {
                return None;
            }
            s.parse().ok()?
        }
        None => 0.0,
    };
    if h > 24 || min > 59 || sec >= 61.0 {
        return None;
    }
    secs += (h * 3600 + min * 60) as f64 + sec;
    let zone = zone.trim();
    let offset = match zone.chars().next() {
        None | Some('Z' | 'z') if zone.len() <= 1 => 0,
        Some(sign @ ('+' | '-')) => {
            let body = &zone[1..];
            let mut f = body.split(':');
            let first = f.next()?;
            let (zh, zm) = if first.len() == 4 && f.clone().next().is_none() {
                (int(&first[..2])?, int(&first[2..])?)
            } else {
                (int(first)?, f.next().map_or(Some(0), int)?)
            };
            let zs = f.next().map_or(Some(0), int)?;
            let total = zh * 3600 + zm * 60 + zs;
            if sign == '-' { -total } else { total }
        }
        _ => return None,
    };
    Some(secs - offset as f64)
}

/// Days from 1970-01-01 to a date of the proleptic Gregorian calendar
/// (Howard Hinnant's `days_from_civil`).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The date of a day counted from 1970-01-01 (Howard Hinnant's
/// `civil_from_days`).
fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// How much of a time an axis label shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TimeForm {
    /// `2026-11`, for lines whose every point is a month (`Data::months`).
    Month,
    /// `2026-11-09`
    Date,
    /// `2026-11-09 16:15`
    DateMinute,
    /// `2026-11-09 16:15:30`
    DateSecond,
    /// `16:15`
    Minute,
    /// `16:15:30`
    Second,
}

/// The shortest form that tells the times `ts` (seconds since 1970 UTC)
/// apart: a date when they fall on different days, a time when on the
/// same one, else both.
pub(crate) fn time_form(ts: &[f64]) -> TimeForm {
    let day = |t: f64| (t / 86_400.0).floor() as i64;
    let minute = |t: f64| (t / 60.0).floor() as i64;
    let distinct = |key: &dyn Fn(f64) -> i64| {
        let mut keys: Vec<i64> = ts.iter().map(|&t| key(t)).collect();
        keys.sort_unstable();
        keys.windows(2).all(|w| w[0] != w[1])
    };
    let same_day = ts.windows(2).all(|w| day(w[0]) == day(w[1]));
    if distinct(&day) {
        TimeForm::Date
    } else if same_day {
        if distinct(&minute) {
            TimeForm::Minute
        } else {
            TimeForm::Second
        }
    } else if distinct(&minute) {
        TimeForm::DateMinute
    } else {
        TimeForm::DateSecond
    }
}

/// The form of the axis labels `ts` of lines over time: months when every
/// point is a month (`months`) and the labels fall in different months,
/// else [`time_form`].
pub(crate) fn axis_time_form(ts: &[f64], months: bool) -> TimeForm {
    let month = |t: f64| {
        let (y, m, _) = civil_from_days((t / 86_400.0).floor() as i64);
        y * 12 + m
    };
    let mut keys: Vec<i64> = ts.iter().map(|&t| month(t)).collect();
    keys.sort_unstable();
    if months && keys.windows(2).all(|w| w[0] != w[1]) {
        TimeForm::Month
    } else {
        time_form(ts)
    }
}

/// A time (seconds since 1970 UTC) as `form` shows it, in UTC.
pub(crate) fn time_label(t: f64, form: TimeForm) -> String {
    if !t.is_finite() {
        return String::new();
    }
    let secs = t.floor() as i64;
    let (days, of_day) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    let (y, m, d) = civil_from_days(days);
    let (h, min, s) = (of_day / 3600, of_day / 60 % 60, of_day % 60);
    match form {
        TimeForm::Month => format!("{y:04}-{m:02}"),
        TimeForm::Date => format!("{y:04}-{m:02}-{d:02}"),
        TimeForm::DateMinute => format!("{y:04}-{m:02}-{d:02} {h:02}:{min:02}"),
        TimeForm::DateSecond => format!("{y:04}-{m:02}-{d:02} {h:02}:{min:02}:{s:02}"),
        TimeForm::Minute => format!("{h:02}:{min:02}"),
        TimeForm::Second => format!("{h:02}:{min:02}:{s:02}"),
    }
}

/// A line's points thinned to what `buckets` columns of dots can show:
/// in each column the first, lowest, highest and last value, in their
/// order, so the drawn line keeps every peak of 100,000 points. Fewer
/// points than four per column are kept as they are. `None` breaks the
/// line (a null), as in the input.
pub(crate) fn thin(
    xs: &[f64],
    ys: &[Option<f64>],
    range: (f64, f64),
    buckets: usize,
) -> Vec<Option<(f64, f64)>> {
    let n = xs.len().min(ys.len());
    if n <= buckets.saturating_mul(4) || buckets == 0 {
        return (0..n).map(|i| ys[i].map(|y| (xs[i], y))).collect();
    }
    let span = (range.1 - range.0).max(f64::MIN_POSITIVE);
    let bucket = |x: f64| (((x - range.0) / span * buckets as f64) as usize).min(buckets - 1);
    let mut out = Vec::with_capacity(buckets * 4);
    // The run of points in the current column since the last break:
    // indices of the first, lowest, highest and last.
    let mut run: Option<[usize; 4]> = None;
    let flush = |run: &mut Option<[usize; 4]>, out: &mut Vec<Option<(f64, f64)>>| {
        if let Some([first, lo, hi, last]) = run.take() {
            let (a, b) = if lo <= hi { (lo, hi) } else { (hi, lo) };
            let mut last_pushed = usize::MAX;
            for i in [first, a, b, last] {
                if i != last_pushed {
                    if let Some(y) = ys[i] {
                        out.push(Some((xs[i], y)));
                    }
                    last_pushed = i;
                }
            }
        }
    };
    let mut current = usize::MAX;
    for i in 0..n {
        let b = bucket(xs[i]);
        if b != current {
            flush(&mut run, &mut out);
            current = b;
        }
        match ys[i] {
            None => {
                flush(&mut run, &mut out);
                if out.last().is_some_and(Option::is_some) {
                    out.push(None);
                }
            }
            Some(y) => {
                run = Some(match run {
                    None => [i, i, i, i],
                    Some([first, lo, hi, _]) => {
                        let lo = if y < ys[lo].unwrap_or(f64::INFINITY) {
                            i
                        } else {
                            lo
                        };
                        let hi = if y > ys[hi].unwrap_or(f64::NEG_INFINITY) {
                            i
                        } else {
                            hi
                        };
                        [first, lo, hi, i]
                    }
                });
            }
        }
    }
    flush(&mut run, &mut out);
    out
}

/// A point of the chart: where it is across, and the shown row (in the
/// grid's order) it comes from.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Point {
    pub(crate) x: f64,
    pub(crate) row: usize,
}

/// The numbers a chart draws, read from the rows the grid shows.
#[derive(Debug, Default)]
pub(crate) struct Data {
    /// Across is time (seconds since 1970 UTC).
    pub(crate) time: bool,
    /// In drawing order: the grid's for bars; for lines, by the value
    /// across, so a line never runs backwards.
    pub(crate) points: Vec<Point>,
    /// Per column up, per point: its value; `None` where it is null (a
    /// line breaks there), not a number, NaN or infinite.
    pub(crate) series: Vec<Vec<Option<f64>>>,
    /// Bars: each point's name, the value across as the grid shows it.
    pub(crate) names: Vec<String>,
    /// Values left out for being NaN or infinite.
    pub(crate) skipped: usize,
    /// Least and greatest value across (lines), and of the values up.
    pub(crate) x: (f64, f64),
    pub(crate) y: (f64, f64),
    /// Values drawn (not null, finite).
    pub(crate) drawn: usize,
    /// Lines over time whose every point is a month's first day (or a
    /// `YYYY-MM`): labelled as months.
    pub(crate) months: bool,
}

/// Reads what `settings` draw from `rows` shown rows; `value(i, col)` is
/// shown row `i`'s value in column `col`, as the grid shows it.
pub(crate) fn build<'a>(
    rows: usize,
    value: impl Fn(usize, usize) -> &'a Value,
    settings: &Settings,
    kinds: &[Kind],
) -> Data {
    let time = matches!(settings.across, Across::Column(c) if kinds.get(c) == Some(&Kind::Time));
    let mut data = Data {
        time,
        ..Data::default()
    };
    let across = |i: usize| -> Option<f64> {
        match settings.across {
            Across::Position => Some(i as f64),
            Across::Column(c) if time => instant(value(i, c)),
            Across::Column(c) => number(value(i, c)),
        }
    };
    match settings.shape {
        Shape::Bars => {
            data.points = (0..rows).map(|row| Point { x: row as f64, row }).collect();
            data.names = (0..rows)
                .map(|i| match settings.across {
                    Across::Position => (i + 1).to_string(),
                    Across::Column(c) => clean(&value(i, c).to_string()),
                })
                .collect();
        }
        Shape::Lines => {
            let mut points: Vec<Point> = (0..rows)
                .filter_map(|row| match across(row) {
                    Some(x) if x.is_finite() => Some(Point { x, row }),
                    // A null across is left out as a null up is; a value
                    // that can't be placed (NaN, a text date past the rows
                    // sampled that doesn't read as one) is left out and
                    // counted.
                    None if matches!(
                        settings.across,
                        Across::Column(c) if value(row, c).is_null()
                    ) =>
                    {
                        None
                    }
                    _ => {
                        data.skipped += 1;
                        None
                    }
                })
                .collect();
            // Stable: rows with the same value across keep the grid's order.
            points.sort_by(|a, b| a.x.total_cmp(&b.x));
            // Every point a month's first day: axis labels read as months.
            data.months = time
                && points.len() > 1
                && points.iter().all(|p| {
                    let (_, _, d) = civil_from_days((p.x / 86_400.0).floor() as i64);
                    d == 1 && p.x.rem_euclid(86_400.0) == 0.0
                });
            data.points = points;
        }
    }
    let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
    for &col in &settings.up {
        let series: Vec<Option<f64>> = data
            .points
            .iter()
            .map(|p| {
                let v = number(value(p.row, col))?;
                if v.is_finite() {
                    lo = lo.min(v);
                    hi = hi.max(v);
                    data.drawn += 1;
                    Some(v)
                } else {
                    data.skipped += 1;
                    None
                }
            })
            .collect();
        data.series.push(series);
    }
    data.y = if lo <= hi { (lo, hi) } else { (0.0, 0.0) };
    data.x = match (data.points.first(), data.points.last()) {
        (Some(a), Some(b)) => (a.x.min(b.x), a.x.max(b.x)),
        _ => (0.0, 0.0),
    };
    data
}

/// A result set's chart: whether it is shown instead of the grid, what it
/// draws, and what it has read and drawn (caches, so a frame of 100,000
/// rows recomputes nothing that did not change).
#[derive(Debug, Default)]
pub(crate) struct Chart {
    /// Drawn instead of the grid.
    pub(crate) shown: bool,
    /// What goes across and up; `None` before the result has a number.
    pub(crate) settings: Option<Settings>,
    /// Chosen by hand: no longer guessed again as rows arrive.
    pub(crate) by_hand: bool,
    /// What each column holds, and which are keys, as last read.
    pub(crate) kinds: Vec<Kind>,
    keys: Vec<bool>,
    /// Column names, cleaned for drawing.
    pub(crate) names: Vec<String>,
    /// The rows sampled and columns `kinds` were read from.
    kinds_at: Option<(usize, usize)>,
    /// The numbers drawn, read at this version with these settings.
    pub(crate) data: Data,
    data_at: Option<(u64, Settings)>,
    /// Bumped each time `data` is read again (for the drawing's caches).
    pub(crate) generation: u64,
    /// The point the marker is on (an index into `data.points`).
    pub(crate) marker: Option<usize>,
    /// At the marker: the value across and each value up, as the grid
    /// shows them, as (column name, value).
    pub(crate) readout: Vec<(String, String)>,
    readout_at: Option<(u64, usize)>,
    /// What the last frame drew where (`ui/chart.rs`).
    pub(crate) drawn: crate::ui::chart::Drawn,
}

impl Chart {
    /// Whether the result has a number column, as last read: the switch
    /// is offered.
    pub(crate) fn offered(&self) -> bool {
        self.kinds.contains(&Kind::Number)
    }

    /// Shown, and there is something to draw it from.
    pub(crate) fn is_drawn(&self) -> bool {
        self.shown && self.offered()
    }

    /// Catches up with what the result's columns hold and which are keys
    /// (and the guess, until chosen by hand). They depend only on the
    /// first [`KIND_SAMPLE`] rows loaded, so this is cheap: the result
    /// calls it as rows arrive and marks change.
    pub(crate) fn sync_kinds(&mut self, r: &Results) {
        let sample = r.loaded_rows().min(KIND_SAMPLE);
        let at = (sample, r.columns().len());
        let keys = (0..r.columns().len()).map(|i| r.marks().get(i).is_some_and(Option::is_some));
        if self.kinds_at != Some(at) || !keys.clone().eq(self.keys.iter().copied()) {
            self.keys = keys.collect();
            self.kinds = r
                .columns()
                .iter()
                .enumerate()
                .map(|(c, col)| {
                    kind_of(
                        (0..sample).filter_map(|raw| r.original(raw).and_then(|row| row.get(c))),
                        &col.type_name,
                    )
                })
                .collect();
            self.names = r.columns().iter().map(|c| clean(&c.name)).collect();
            self.kinds_at = Some(at);
            if !self.by_hand {
                self.settings = guess(r.columns(), &self.kinds, &self.keys);
            }
        }
    }

    /// Catches up with the result set: [`Chart::sync_kinds`], and when
    /// shown the numbers drawn and the values at the marker. Cheap when
    /// nothing changed: the numbers are read again only when the result's
    /// version or the settings did.
    pub(crate) fn sync(&mut self, r: &Results) {
        self.sync_kinds(r);
        if !self.shown {
            return;
        }
        let version = r.version();
        let Some(settings) = &self.settings else {
            self.data = Data::default();
            self.data_at = None;
            self.marker = None;
            return;
        };
        let at = (version, settings.clone());
        if self.data_at.as_ref() != Some(&at) {
            self.data = build(
                r.row_count(),
                |i, c| r.shown_value(i, c),
                settings,
                &self.kinds,
            );
            self.data_at = Some(at);
            self.generation = self.generation.wrapping_add(1);
            let last = self.data.points.len().checked_sub(1);
            self.marker = self.marker.and_then(|m| last.map(|l| m.min(l)));
        }
        match self.marker {
            Some(m) if self.readout_at != Some((self.generation, m)) => {
                self.readout = self.read_at(r, m);
                self.readout_at = Some((self.generation, m));
            }
            Some(_) => {}
            None => {
                self.readout.clear();
                self.readout_at = None;
            }
        }
    }

    /// The values at point `m`, as the grid shows them.
    fn read_at(&self, r: &Results, m: usize) -> Vec<(String, String)> {
        let (Some(settings), Some(point)) = (&self.settings, self.data.points.get(m)) else {
            return Vec::new();
        };
        let name = |c: usize| self.names.get(c).cloned().unwrap_or_default();
        let text = |c: usize| clean(&r.shown_value(point.row, c).to_string());
        let mut out = vec![match settings.across {
            Across::Position => ("row".to_owned(), (point.row + 1).to_string()),
            Across::Column(c) => (name(c), text(c)),
        }];
        out.extend(settings.up.iter().map(|&c| (name(c), text(c))));
        out
    }

    /// What a run of the same tab keeps: shown or not, and the choices if
    /// the new result has the same columns (else they are guessed again).
    pub(crate) fn kept(&self, same_columns: bool) -> Self {
        Self {
            shown: self.shown,
            settings: if same_columns {
                self.settings.clone()
            } else {
                None
            },
            by_hand: same_columns && self.by_hand,
            ..Self::default()
        }
    }

    /// The shown row the marker is on, if any.
    pub(crate) fn marked_row(&self) -> Option<usize> {
        Some(self.data.points.get(self.marker?)?.row)
    }

    /// What `pick` offers, in order (see [`choices`]).
    pub(crate) fn choices(&self, pick: Pick) -> Vec<Choice> {
        match &self.settings {
            Some(settings) => choices(pick, &self.names, &self.kinds, settings),
            None => Vec::new(),
        }
    }

    /// Takes `choice` (see [`apply`]); now chosen by hand.
    pub(crate) fn choose(&mut self, choice: Choice) -> Result<(), String> {
        let settings = self.settings.as_mut().ok_or("Nothing to chart yet")?;
        apply(settings, choice.value, &self.kinds)?;
        self.by_hand = true;
        Ok(())
    }
}

/// What a label of the chart lets one choose.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Pick {
    Across,
    Up,
    As,
}

/// One entry of a chart's list.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Choice {
    /// A column's name (cleaned), or what it is.
    pub(crate) label: String,
    /// What the column holds, said briefly.
    pub(crate) hint: &'static str,
    /// The current choice (ticked, for `Up`).
    pub(crate) chosen: bool,
    pub(crate) value: ChoiceValue,
}

/// What choosing an entry does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChoiceValue {
    Across(Across),
    /// Ticks or unticks a column up.
    Up(usize),
    As(Shape),
}

fn kind_hint(kind: Kind) -> &'static str {
    match kind {
        Kind::Number => "number",
        Kind::Time => "time",
        Kind::Text => "text",
        Kind::Other => "",
    }
}

/// The entries of `pick`'s list: for `Across`, the row's position, then
/// the columns that can go across (numbers and times for lines; any for
/// bars, which name a bar by its value); for `Up`, the number columns,
/// ticked when drawn; for `As`, lines and bars.
pub(crate) fn choices(
    pick: Pick,
    names: &[String],
    kinds: &[Kind],
    settings: &Settings,
) -> Vec<Choice> {
    let kind = |c: usize| kinds.get(c).copied().unwrap_or(Kind::Other);
    let columns = 0..names.len().min(kinds.len());
    match pick {
        Pick::Across => {
            let mut out = vec![Choice {
                label: "the row's position".into(),
                hint: "1, 2, 3…",
                chosen: settings.across == Across::Position,
                value: ChoiceValue::Across(Across::Position),
            }];
            out.extend(
                columns
                    .filter(|&c| {
                        settings.shape == Shape::Bars
                            || matches!(kind(c), Kind::Number | Kind::Time)
                    })
                    .map(|c| Choice {
                        label: names[c].clone(),
                        hint: kind_hint(kind(c)),
                        chosen: settings.across == Across::Column(c),
                        value: ChoiceValue::Across(Across::Column(c)),
                    }),
            );
            out
        }
        Pick::Up => columns
            .filter(|&c| kind(c) == Kind::Number)
            .map(|c| Choice {
                label: names[c].clone(),
                hint: kind_hint(Kind::Number),
                chosen: settings.up.contains(&c),
                value: ChoiceValue::Up(c),
            })
            .collect(),
        Pick::As => [Shape::Lines, Shape::Bars]
            .into_iter()
            .map(|shape| Choice {
                label: shape.label().into(),
                hint: match shape {
                    Shape::Lines => "over time or a number",
                    Shape::Bars => "one per row, named",
                },
                chosen: settings.shape == shape,
                value: ChoiceValue::As(shape),
            })
            .collect(),
    }
}

/// Changes `settings` by `value`. Bars draw one column up, so ticking one
/// replaces it; lines draw at most [`MAX_UP`]. Lines need a number or a
/// time across: drawn as lines, a chart across text goes by the row's
/// position.
pub(crate) fn apply(
    settings: &mut Settings,
    value: ChoiceValue,
    kinds: &[Kind],
) -> Result<(), String> {
    let kind = |c: usize| kinds.get(c).copied().unwrap_or(Kind::Other);
    match value {
        ChoiceValue::Across(across) => settings.across = across,
        ChoiceValue::Up(c) if settings.up.contains(&c) => settings.up.retain(|&u| u != c),
        ChoiceValue::Up(c) if settings.shape == Shape::Bars => settings.up = vec![c],
        ChoiceValue::Up(_) if settings.up.len() >= MAX_UP => {
            return Err(format!("At most {MAX_UP} lines: untick one first"));
        }
        ChoiceValue::Up(c) => {
            settings.up.push(c);
            settings.up.sort_unstable();
        }
        ChoiceValue::As(shape) => {
            settings.shape = shape;
            match shape {
                Shape::Bars => settings.up.truncate(1),
                Shape::Lines => {
                    if let Across::Column(c) = settings.across
                        && !matches!(kind(c), Kind::Number | Kind::Time)
                    {
                        settings.across = Across::Position;
                    }
                }
            }
        }
    }
    Ok(())
}

impl App {
    /// Opens the list of `pick` for the shown chart (showing it first).
    pub(crate) fn open_chart_pick(&mut self, pick: Pick) {
        if !self.tabs[self.tab].chart_shown() {
            self.show_chart(true);
            if !self.tabs[self.tab].chart_shown() {
                return;
            }
        }
        let choices = self.tabs[self.tab].results().chart.choices(pick);
        let selected = choices.iter().position(|c| c.chosen).unwrap_or(0);
        self.push_overlay(crate::app::Overlay::ChartPick { pick, selected });
    }

    /// The list of a chart's label: ↑↓ select, Enter (or a click) picks;
    /// in `Up`, Space (or a click) ticks and Enter closes.
    pub(crate) fn on_chart_pick_key(&mut self, key: crossterm::event::KeyEvent) {
        use crossterm::event::KeyCode;
        let Some(crate::app::Overlay::ChartPick { pick, selected }) = &mut self.overlay else {
            return;
        };
        let pick = *pick;
        let n = self.tabs[self.tab].results().chart.choices(pick).len();
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => self.close_overlay(),
            KeyCode::Down | KeyCode::Char('j') => {
                *selected = (*selected + 1).min(n.saturating_sub(1))
            }
            KeyCode::Up | KeyCode::Char('k') => *selected = selected.saturating_sub(1),
            KeyCode::Home | KeyCode::Char('g') => *selected = 0,
            KeyCode::End | KeyCode::Char('G') => *selected = n.saturating_sub(1),
            KeyCode::Char(' ') if pick == Pick::Up => {
                let i = *selected;
                self.take_chart_choice(pick, i);
            }
            KeyCode::Enter if pick == Pick::Up => self.close_overlay(),
            KeyCode::Enter => {
                let i = *selected;
                self.take_chart_choice(pick, i);
            }
            _ => {}
        }
    }

    /// A click on entry `i` of a chart's list.
    pub(crate) fn click_chart_pick(&mut self, i: usize) {
        let Some(crate::app::Overlay::ChartPick { pick, selected }) = &mut self.overlay else {
            return;
        };
        *selected = i;
        let pick = *pick;
        self.take_chart_choice(pick, i);
    }

    /// Takes entry `i` of `pick`'s list; the lists of `Across` and `As`
    /// close on it, `Up`'s stays open for more ticks.
    fn take_chart_choice(&mut self, pick: Pick, i: usize) {
        let chart = &mut self.tabs[self.tab].results_mut().chart;
        let Some(choice) = chart.choices(pick).get(i).cloned() else {
            return;
        };
        if let Err(e) = chart.choose(choice) {
            self.status = Some(Outcome::Error(e));
        }
        self.tabs[self.tab].results_mut().sync_chart();
        if pick != Pick::Up {
            self.close_overlay();
        }
    }

    /// `Enter` on a chart: the grid, on the row the marker is on.
    pub(crate) fn chart_row(&mut self) {
        let r = self.tabs[self.tab].results_mut();
        let Some(row) = r.chart.marked_row() else {
            self.status = Some(Outcome::Info(
                "Put the marker on a point first: ← → or a click".into(),
            ));
            return;
        };
        let col = r.cursor_col();
        r.jump_to(row, col);
        r.chart.shown = false;
        self.set_focus(Focus::Results);
    }
}

impl App {
    /// Shows the chart of the shown result set (`on`), or its grid. Says
    /// why when there is no chart to show.
    pub(crate) fn show_chart(&mut self, on: bool) {
        let tab = &mut self.tabs[self.tab];
        if !on {
            tab.results_mut().chart.shown = false;
            return;
        }
        if !tab.results().has_result_set() || !tab.on_result_page() {
            self.status = Some(Outcome::Error("No rows here to chart".into()));
            return;
        }
        tab.results_mut().sync_chart();
        if !tab.results().chart.offered() {
            self.status = Some(Outcome::Error("No number column to chart".into()));
            return;
        }
        tab.results_mut().chart.shown = true;
        tab.results_mut().sync_chart();
        self.set_focus(Focus::Results);
    }

    /// The grid or the chart, whichever isn't shown.
    pub(crate) fn toggle_chart(&mut self) {
        let shown = self.tabs[self.tab].chart_shown();
        self.show_chart(!shown);
    }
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

    /// Rows of (across, up) values, built into a chart's numbers.
    fn built(rows: &[[Value; 2]], settings: &Settings, kinds: &[Kind]) -> Data {
        build(rows.len(), |i, c| &rows[i][c], settings, kinds)
    }

    #[test]
    fn lines_run_in_the_order_across_and_skip_what_is_not_a_number() {
        let d = |s: &str| Value::Date(s.into());
        let rows = [
            [d("2026-01-03"), Value::Int(3)],
            [d("2026-01-01"), Value::Decimal("1.5".into())],
            [Value::Null, Value::Int(9)],
            [d("2026-01-02"), Value::Null],
            [d("2026-01-04"), Value::Float(f64::NAN)],
            [d("2026-01-05"), Value::Float(f64::INFINITY)],
            [d("2026-01-06"), Value::Decimal("NaN".into())],
            [d("2026-01-07"), Value::Int(-2)],
        ];
        let lines = Settings {
            across: Across::Column(0),
            up: vec![1],
            shape: Shape::Lines,
        };
        let data = built(&rows, &lines, &[Kind::Time, Kind::Number]);
        assert!(data.time);
        // The row without a date is left out; the others by date.
        let order: Vec<usize> = data.points.iter().map(|p| p.row).collect();
        assert_eq!(order, [1, 3, 0, 4, 5, 6, 7]);
        assert_eq!(
            data.series[0],
            [Some(1.5), None, Some(3.0), None, None, None, Some(-2.0)],
            "a null breaks the line; NaN and infinities are left out"
        );
        assert_eq!(data.skipped, 3, "NaN, ∞ and a decimal NaN, counted");
        assert_eq!(data.drawn, 3);
        assert_eq!(data.y, (-2.0, 3.0));
        assert_eq!(data.x.0, parse_time("2026-01-01").expect("date"));

        // Bars: one per row in the grid's order, named as the grid shows
        // the value across; nothing is added up.
        let bars = Settings {
            across: Across::Column(0),
            up: vec![1],
            shape: Shape::Bars,
        };
        let data = built(&rows, &bars, &[Kind::Time, Kind::Number]);
        assert_eq!(data.points.len(), rows.len());
        assert_eq!(data.names[0], "2026-01-03");
        assert_eq!(data.names[2], "NULL");
        assert_eq!(data.series[0][2], Some(9.0));
        // By position: rows numbered from 1.
        let by_row = Settings {
            across: Across::Position,
            ..bars
        };
        let data = built(&rows, &by_row, &[Kind::Time, Kind::Number]);
        assert_eq!(data.names[..2], ["1", "2"]);
        // Only nulls: nothing drawn, no range.
        let nulls = [[Value::Null, Value::Null], [Value::Null, Value::Null]];
        let data = built(&nulls, &by_row, &[Kind::Other, Kind::Number]);
        assert_eq!((data.drawn, data.y), (0, (0.0, 0.0)));
    }

    #[test]
    fn times_are_read_from_iso_text_and_placed_by_their_instant() {
        let t = |s: &str| parse_time(s);
        assert_eq!(t("1970-01-01"), Some(0.0));
        assert_eq!(t("1970-01-02"), Some(86_400.0));
        assert_eq!(t("2000-03-01"), Some(951_868_800.0));
        assert_eq!(t("1969-12-31"), Some(-86_400.0));
        assert_eq!(t("1970-01-01 01:02:03"), Some(3723.0));
        assert_eq!(t("1970-01-01T01:02:03.5"), Some(3723.5));
        assert_eq!(t("1970-01-01 00:00"), Some(0.0));
        // With a zone: the same instant, whatever the offset.
        let utc = t("2026-11-09 16:15:00Z");
        assert_eq!(t("2026-11-09 17:15:00+01"), utc);
        assert_eq!(t("2026-11-09 17:15:00+0100"), utc);
        assert_eq!(t("2026-11-09 17:15:00+01:00"), utc);
        assert_eq!(t("2026-11-09 11:15:00-05:00"), utc);
        assert_eq!(t("2026-11-09 16:15:00+00"), utc);
        assert_eq!(
            t("2026-11-09 16:15:00.000001+00").map(|v| v > 0.0),
            Some(true)
        );
        for bad in [
            "",
            "infinity",
            "-infinity",
            "2026-13-01",
            "2026-01-32",
            "0044-03-15 BC",
            "2026-01-01 12:00:00 BC",
            "2026-01-01 25:00",
            "2026/01/01",
            "today",
            "2026-01-01 12:00:00+xx",
        ] {
            assert_eq!(t(bad), None, "{bad}");
        }
        assert_eq!(
            instant(&Value::text("1970-01-02")),
            Some(86_400.0),
            "ISO text"
        );
        assert_eq!(instant(&Value::text("tomorrow")), None);
        assert_eq!(instant(&Value::Date("1970-01-02".into())), Some(86_400.0));
        assert_eq!(number(&Value::Decimal(" 12.50 ".into())), Some(12.5));
        assert_eq!(
            number(&Value::Decimal("-Infinity".into())),
            Some(f64::NEG_INFINITY)
        );
        assert_eq!(number(&Value::UInt(u64::MAX)), Some(u64::MAX as f64));
        assert_eq!(number(&Value::text("12")), None);
        assert_eq!(number(&Value::Null), None);
    }

    #[test]
    fn time_labels_tell_their_values_apart_in_the_fewest_characters() {
        let t = |s: &str| parse_time(s).expect(s);
        let form = |texts: &[&str]| time_form(&texts.iter().map(|s| t(s)).collect::<Vec<_>>());
        use TimeForm::*;
        assert_eq!(form(&["2026-01-01", "2026-01-15", "2026-02-01"]), Date);
        assert_eq!(form(&["2026-01-01 10:00", "2026-01-02 09:00"]), Date);
        assert_eq!(form(&["2026-01-01 10:00", "2026-01-01 16:30"]), Minute);
        assert_eq!(
            form(&["2026-01-01 10:00:01", "2026-01-01 10:00:59"]),
            Second
        );
        assert_eq!(
            form(&["2026-01-01 12:00", "2026-01-02 00:00", "2026-01-02 12:00"]),
            DateMinute
        );
        assert_eq!(
            form(&[
                "2026-01-01 23:59:10",
                "2026-01-02 00:00:00",
                "2026-01-02 00:00:20"
            ]),
            DateSecond
        );
        let at = t("2026-11-09 16:15:30");
        assert_eq!(time_label(at, Date), "2026-11-09");
        assert_eq!(time_label(at, DateMinute), "2026-11-09 16:15");
        assert_eq!(time_label(at, DateSecond), "2026-11-09 16:15:30");
        assert_eq!(time_label(at, Minute), "16:15");
        assert_eq!(time_label(at, Second), "16:15:30");
        assert_eq!(
            time_label(t("1969-12-31 23:00"), DateMinute),
            "1969-12-31 23:00"
        );
        assert_eq!(time_label(f64::NAN, Date), "");
        // Dates go there and back over four centuries.
        for days in (-150_000..150_000).step_by(37) {
            let (y, m, d) = civil_from_days(days);
            assert_eq!(days_from_civil(y, m, d), days);
        }
    }

    #[test]
    fn thinning_keeps_every_peak_and_every_break() {
        let xs: Vec<f64> = (0..10_000).map(f64::from).collect();
        let mut ys: Vec<Option<f64>> = xs.iter().map(|x| Some((x / 100.0).sin())).collect();
        ys[5_000] = Some(50.0);
        ys[7_000] = Some(-50.0);
        ys[2_000] = None;
        let thinned = thin(&xs, &ys, (0.0, 9_999.0), 100);
        assert!(thinned.len() <= 100 * 4 + 2, "{}", thinned.len());
        let values: Vec<f64> = thinned.iter().flatten().map(|p| p.1).collect();
        assert!(
            values.contains(&50.0) && values.contains(&-50.0),
            "peaks kept"
        );
        assert_eq!(
            thinned.iter().filter(|p| p.is_none()).count(),
            1,
            "the break"
        );
        // In order across.
        let across: Vec<f64> = thinned.iter().flatten().map(|p| p.0).collect();
        assert!(across.windows(2).all(|w| w[0] <= w[1]));
        // Few points: as they are.
        let few = thin(&xs[..10], &ys[..10], (0.0, 9.0), 100);
        assert_eq!(few.len(), 10);
        assert_eq!(thin(&[], &[], (0.0, 0.0), 10), Vec::new());
        assert_eq!(thin(&xs, &ys, (0.0, 9_999.0), 0).len(), xs.len());
    }

    #[test]
    fn the_lists_offer_what_fits_and_choosing_keeps_settings_sound() {
        let names: Vec<String> = ["name", "day", "a", "b", "flag"]
            .iter()
            .map(|s| (*s).to_owned())
            .collect();
        let kinds = [
            Kind::Text,
            Kind::Time,
            Kind::Number,
            Kind::Number,
            Kind::Other,
        ];
        let mut s = Settings {
            across: Across::Column(1),
            up: vec![2],
            shape: Shape::Lines,
        };
        let labels = |pick, s: &Settings| -> Vec<(String, bool)> {
            choices(pick, &names, &kinds, s)
                .into_iter()
                .map(|c| (c.label, c.chosen))
                .collect()
        };
        // Lines go across a number or a time; bars across anything.
        assert_eq!(
            labels(Pick::Across, &s),
            [
                ("the row's position".into(), false),
                ("day".into(), true),
                ("a".into(), false),
                ("b".into(), false)
            ]
        );
        assert_eq!(
            labels(Pick::Up, &s),
            [("a".into(), true), ("b".into(), false)]
        );
        assert_eq!(
            labels(Pick::As, &s),
            [("lines".into(), true), ("bars".into(), false)]
        );
        // Ticking: in the result's order; unticking.
        apply(&mut s, ChoiceValue::Up(3), &kinds).expect("tick");
        assert_eq!(s.up, [2, 3]);
        apply(&mut s, ChoiceValue::Up(2), &kinds).expect("untick");
        assert_eq!(s.up, [3]);
        // Bars draw one: as bars the first stays; a tick replaces it.
        apply(&mut s, ChoiceValue::Up(2), &kinds).expect("tick");
        apply(&mut s, ChoiceValue::As(Shape::Bars), &kinds).expect("bars");
        assert_eq!(s.up, [2]);
        apply(&mut s, ChoiceValue::Up(3), &kinds).expect("replace");
        assert_eq!(s.up, [3]);
        assert_eq!(
            choices(Pick::Across, &names, &kinds, &s).len(),
            6,
            "any column"
        );
        // Bars across text, then lines: across goes by position.
        apply(&mut s, ChoiceValue::Across(Across::Column(0)), &kinds).expect("text");
        apply(&mut s, ChoiceValue::As(Shape::Lines), &kinds).expect("lines");
        assert_eq!(s.across, Across::Position);
        // At most six lines.
        let mut wide = Settings {
            across: Across::Position,
            up: (0..6).collect(),
            shape: Shape::Lines,
        };
        let kinds = [Kind::Number; 8];
        assert!(apply(&mut wide, ChoiceValue::Up(7), &kinds).is_err());
        assert_eq!(wide.up.len(), 6);
    }

    #[test]
    fn axis_values_are_rounded_relative_to_the_span() {
        assert_eq!(axis_value(-0.000_001, 200.0), 0.0);
        assert_eq!(axis_value(47.993, 296.0), 48.0);
        assert_eq!(axis_value(1234.5678, 10.0), 1234.6);
        assert_eq!(axis_value(0.002_04, 0.002), 0.002_04);
        assert_eq!(axis_value(1e-9, 0.002), 0.0);
        assert_eq!(human(axis_value(-1e-7, 2.0)), "0");
        assert_eq!(axis_value(5.0, 0.0), 5.0, "no span: as it is");
    }

    #[test]
    fn numbers_read_in_a_unit() {
        for (v, want) in [
            (0.0, "0"),
            (-0.0, "0"),
            (7.0, "7"),
            (950.0, "950"),
            (1234.0, "1234"),
            (9999.0, "9999"),
            (12.5, "12.5"),
            (4.56789, "4.57"),
            (0.5, "0.5"),
            (0.001234, "0.00123"),
            (0.000_15, "1.5e-4"),
            (-1e-7, "-1e-7"),
            (12_345.0, "12.3k"),
            (600_000.0, "600k"),
            (1_234_567.0, "1.2M"),
            (-1_234_567.0, "-1.2M"),
            (3.4e9, "3.4G"),
            (7e12, "7T"),
            (2.5e18, "2500P"),
            (f64::NAN, "NaN"),
            (f64::INFINITY, "∞"),
            (f64::NEG_INFINITY, "-∞"),
        ] {
            assert_eq!(human(v), want, "{v}");
        }
    }

    #[test]
    fn names_from_the_database_are_made_harmless() {
        assert_eq!(clean("a\x1b]0;x\x07b\nc"), "a�]0;x�b↵c");
        assert_eq!(clean(&"w".repeat(1000)).chars().count(), MAX_TEXT);
    }

    #[test]
    fn iso_dates_in_text_read_strictly() {
        let t = |s: &str| iso_text(s);
        assert_eq!(t("1970-01-02"), Some(86_400.0));
        assert_eq!(
            t("1970-02"),
            Some(31.0 * 86_400.0),
            "a month: its first day"
        );
        assert_eq!(t("1970-01-01 01:02"), Some(3720.0));
        assert_eq!(t("1970-01-01T01:02:03"), Some(3723.0));
        assert_eq!(t("1970-01-01 01:02:03.25"), Some(3723.25));
        assert_eq!(t("1970-01-01 02:00Z"), Some(7200.0));
        assert_eq!(t("1970-01-01 02:00+02"), Some(0.0));
        assert_eq!(t("1970-01-01T02:00:00+02:00"), Some(0.0));
        assert_eq!(t("1970-01-01 00:00-01:30"), Some(5400.0));
        assert_eq!(
            t("2024-02-29"),
            Some(parse_time("2024-02-29").expect("leap"))
        );
        for text in [
            "",
            "2024",
            "24-01-01",
            "2024-1-01",
            "2024-01-1",
            "01/02/2024",
            "2024/01/02",
            "12:30",
            "12:30:00",
            "2024-13-01",
            "2024-13-40",
            "2023-02-29",
            "2024-04-31",
            "2024-00",
            "2024-01-00",
            "2024-01-01 24:00",
            "2024-01-01 12:60",
            "2024-01-01 12",
            "2024-01-01 12:00:0",
            "2024-01-01 12:00:00.",
            "2024-01-01 12:00 +02",
            "2024-01-01 12:00+2",
            "2024-01-01 12:00+0200",
            "2024-01-01x",
            " 2024-01-01",
            "2024-01-01 ",
            "2024-01-01 12:00 BC",
            "２０２４-01-01",
            "infinity",
        ] {
            assert_eq!(t(text), None, "{text:?}");
        }
    }

    /// The guess on text that holds dates, as SQLite and formatted dates
    /// give them.
    #[test]
    fn text_of_iso_dates_counts_as_time() {
        let text = |values: &[&str]| -> Vec<Value> {
            values
                .iter()
                .map(|v| {
                    if v.is_empty() {
                        Value::Null
                    } else {
                        Value::text(*v)
                    }
                })
                .collect()
        };
        let guess_of = |across: &[Value], type_name: &str| {
            let kinds = [kind_of(across, type_name), Kind::Number];
            let columns = [Column::new("week", type_name), Column::new("revenue", "")];
            guess(&columns, &kinds, &[false, false])
        };
        let lines = |across| {
            Some(Settings {
                across,
                up: vec![1],
                shape: Shape::Lines,
            })
        };
        let bars = Some(Settings {
            across: Across::Column(0),
            up: vec![1],
            shape: Shape::Bars,
        });
        // Dates as text, a null among them: lines over them.
        let weeks = text(&["2024-01-01", "", "2024-01-08", "2024-01-15 00:00:00"]);
        assert_eq!(kind_of(&weeks, ""), Kind::Time);
        assert_eq!(guess_of(&weeks, ""), lines(Across::Column(0)));
        // Months as text: lines.
        let months = text(&["2024-01", "2024-02", "2024-03"]);
        assert_eq!(guess_of(&months, ""), lines(Across::Column(0)));
        // Mixed text stays text: bars.
        let mixed = text(&["2024-01-01", "soon", "2024-01-08"]);
        assert_eq!(kind_of(&mixed, ""), Kind::Text);
        assert_eq!(guess_of(&mixed, ""), bars);
        let wrong = text(&["2024-13-40", "2024-01-08"]);
        assert_eq!(guess_of(&wrong, ""), bars, "not a real date");
        // A sample of nulls is not time (no type: nothing to put across).
        let nulls = text(&["", ""]);
        assert_eq!(kind_of(&nulls, ""), Kind::Other);
        assert_eq!(guess_of(&nulls, ""), lines(Across::Position));
        // Numbers held as text are still text.
        assert_eq!(kind_of(&text(&["12", "3.5"]), ""), Kind::Text);
        // A column typed as a date is unchanged.
        let dates = [Value::Date("2024-01-01".into())];
        assert_eq!(kind_of(&dates, "date"), Kind::Time);
        // The Across list says what it holds.
        let names = ["week".to_owned(), "revenue".to_owned()];
        let settings = lines(Across::Column(0)).expect("settings");
        let hints: Vec<&str> =
            choices(Pick::Across, &names, &[Kind::Time, Kind::Number], &settings)
                .iter()
                .map(|c| c.hint)
                .collect();
        assert_eq!(hints, ["1, 2, 3…", "time", "number"]);
    }

    /// A text date past the rows sampled that doesn't read as one is left
    /// out and counted, not put anywhere.
    #[test]
    fn a_text_date_that_does_not_read_is_left_out_and_counted() {
        let rows = [
            [Value::text("2024-01-02"), Value::Int(2)],
            [Value::text("someday"), Value::Int(9)],
            [Value::Null, Value::Int(7)],
            [Value::text("2024-01-01"), Value::Int(1)],
        ];
        let settings = Settings {
            across: Across::Column(0),
            up: vec![1],
            shape: Shape::Lines,
        };
        let data = built(&rows, &settings, &[Kind::Time, Kind::Number]);
        let order: Vec<usize> = data.points.iter().map(|p| p.row).collect();
        assert_eq!(
            order,
            [3, 0],
            "by date, the unreadable and the null left out"
        );
        assert_eq!(data.skipped, 1, "the unreadable one counted, not the null");
        assert!(!data.months);
        // Months: flagged for month labels.
        let months = [
            [Value::text("2024-01"), Value::Int(1)],
            [Value::text("2024-03"), Value::Int(3)],
        ];
        assert!(built(&months, &settings, &[Kind::Time, Kind::Number]).months);
        let t = |s: &str| iso_text(s).expect(s);
        let ts = [
            t("2024-01"),
            (t("2024-01") + t("2024-12")) / 2.0,
            t("2024-12"),
        ];
        assert_eq!(axis_time_form(&ts, true), TimeForm::Month);
        assert_eq!(axis_time_form(&ts, false), TimeForm::Date);
        assert_eq!(time_label(t("2024-12"), TimeForm::Month), "2024-12");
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
