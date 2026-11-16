//! TDS values to tablecli values.
//!
//! Dates and times are formatted here from the wire representation (days
//! and 100 ns increments) rather than through a date-time crate (ADR 0004),
//! keeping SQL Server's full 7-digit fraction.

use tablecli_core::Value;
use tablecli_core::temporal::format_date;
use tiberius::numeric::Numeric;
use tiberius::time::{Date, DateTime2, Time};
use tiberius::{ColumnData, ColumnType};

/// Days from 0001-01-01 (the `date`/`datetime2` epoch) to 1970-01-01.
const DAYS_TO_UNIX_FROM_YEAR_1: i64 = 719_162;
/// Days from 1900-01-01 (the `datetime` epoch) to 1970-01-01.
const DAYS_TO_UNIX_FROM_1900: i64 = 25_567;
/// 100 ns ticks per day.
const TICKS_PER_DAY: i64 = 864_000_000_000;

/// The type name shown for a result column.
pub(crate) fn type_label(ty: ColumnType) -> &'static str {
    use ColumnType as T;
    match ty {
        T::Null => "",
        T::Bit | T::Bitn => "bit",
        T::Int1 => "tinyint",
        T::Int2 => "smallint",
        T::Int4 | T::Intn => "int",
        T::Int8 => "bigint",
        T::Float4 => "real",
        T::Float8 | T::Floatn => "float",
        T::Money => "money",
        T::Money4 => "smallmoney",
        T::Datetime | T::Datetimen => "datetime",
        T::Datetime4 => "smalldatetime",
        T::Decimaln => "decimal",
        T::Numericn => "numeric",
        T::Daten => "date",
        T::Timen => "time",
        T::Datetime2 => "datetime2",
        T::DatetimeOffsetn => "datetimeoffset",
        T::Guid => "uniqueidentifier",
        T::BigVarBin => "varbinary",
        T::BigBinary => "binary",
        T::BigVarChar => "varchar",
        T::BigChar => "char",
        T::NVarchar => "nvarchar",
        T::NChar => "nchar",
        T::Xml => "xml",
        T::Udt => "udt",
        T::Text => "text",
        T::NText => "ntext",
        T::Image => "image",
        T::SSVariant => "sql_variant",
    }
}

/// A cell of a column of type `ty`.
pub(crate) fn convert(data: ColumnData<'static>, ty: ColumnType) -> Value {
    match data {
        ColumnData::U8(v) => v.map_or(Value::Null, |n| Value::Int(n.into())),
        ColumnData::I16(v) => v.map_or(Value::Null, |n| Value::Int(n.into())),
        ColumnData::I32(v) => v.map_or(Value::Null, |n| Value::Int(n.into())),
        ColumnData::I64(v) => v.map_or(Value::Null, Value::Int),
        // Through the shortest decimal form, so a `real` 1.1 shows as 1.1
        // and not 1.100000023841858.
        ColumnData::F32(v) => v.map_or(Value::Null, |f| {
            Value::Float(f.to_string().parse().unwrap_or(f64::from(f)))
        }),
        ColumnData::F64(v) => v.map_or(Value::Null, |f| match ty {
            ColumnType::Money | ColumnType::Money4 => Value::Decimal(money(f).into()),
            _ => Value::Float(f),
        }),
        ColumnData::Bit(v) => v.map_or(Value::Null, Value::Bool),
        ColumnData::String(v) => v.map_or(Value::Null, |s| Value::Text(s.into_owned().into())),
        ColumnData::Guid(v) => v.map_or(Value::Null, |g| Value::Uuid(g.to_string().into())),
        ColumnData::Binary(v) => v.map_or(Value::Null, |b| Value::Bytes(b.into_owned().into())),
        ColumnData::Numeric(v) => v.map_or(Value::Null, |n| Value::Decimal(numeric(n).into())),
        ColumnData::Xml(v) => v.map_or(Value::Null, |x| {
            Value::Text(x.into_owned().into_string().into())
        }),
        ColumnData::DateTime(v) => v.map_or(Value::Null, |d| {
            // 1/300 s units, shown to the millisecond as SQL Server does.
            let ms = (i64::from(d.seconds_fragments()) * 10 + 1) / 3;
            let ticks = ms * 10_000;
            Value::Timestamp(
                timestamp(i64::from(d.days()) - DAYS_TO_UNIX_FROM_1900, ticks, 3).into(),
            )
        }),
        ColumnData::SmallDateTime(v) => v.map_or(Value::Null, |d| {
            let ticks = i64::from(d.seconds_fragments()) * 60 * 10_000_000;
            Value::Timestamp(
                timestamp(i64::from(d.days()) - DAYS_TO_UNIX_FROM_1900, ticks, 0).into(),
            )
        }),
        ColumnData::Date(v) => v.map_or(Value::Null, |d| {
            Value::Date(format_date(unix_days(d)).into())
        }),
        ColumnData::Time(v) => v.map_or(Value::Null, |t| {
            Value::Time(clock(ticks(t), t.scale()).into())
        }),
        ColumnData::DateTime2(v) => {
            v.map_or(Value::Null, |d| Value::Timestamp(datetime2(d, 0).into()))
        }
        ColumnData::DateTimeOffset(v) => v.map_or(Value::Null, |d| {
            let offset = d.offset();
            let sign = if offset < 0 { '-' } else { '+' };
            let abs = offset.unsigned_abs();
            Value::TimestampTz(
                format!(
                    "{} {sign}{:02}:{:02}",
                    datetime2(d.datetime2(), offset),
                    abs / 60,
                    abs % 60
                )
                .into(),
            )
        }),
    }
}

/// Days since 1970-01-01 of a `date`.
fn unix_days(d: Date) -> i64 {
    i64::from(d.days()) - DAYS_TO_UNIX_FROM_YEAR_1
}

/// A `time` as 100 ns ticks since midnight.
fn ticks(t: Time) -> i64 {
    let scale = u32::from(t.scale().min(7));
    let increments = i64::try_from(t.increments()).unwrap_or(i64::MAX / 2);
    increments.saturating_mul(10_i64.pow(7 - scale))
}

/// `YYYY-MM-DD HH:MM:SS[.f…]` of a `datetime2` (UTC on the wire) shifted
/// by `offset_minutes`.
fn datetime2(d: DateTime2, offset_minutes: i16) -> String {
    let total = unix_days(d.date()) * TICKS_PER_DAY
        + ticks(d.time())
        + i64::from(offset_minutes) * 60 * 10_000_000;
    timestamp(
        total.div_euclid(TICKS_PER_DAY),
        total.rem_euclid(TICKS_PER_DAY),
        d.time().scale(),
    )
}

fn timestamp(unix_days: i64, ticks: i64, scale: u8) -> String {
    format!("{} {}", format_date(unix_days), clock(ticks, scale))
}

/// `HH:MM:SS` with `scale` fractional digits (SQL Server's own display).
fn clock(ticks: i64, scale: u8) -> String {
    let secs = ticks / 10_000_000;
    let mut s = format!(
        "{:02}:{:02}:{:02}",
        secs / 3600,
        (secs / 60) % 60,
        secs % 60
    );
    let scale = usize::from(scale.min(7));
    if scale > 0 {
        let frac = format!("{:07}", ticks % 10_000_000);
        s.push('.');
        s.push_str(&frac[..scale]);
    }
    s
}

/// An exact decimal string of a `decimal`/`numeric`.
fn numeric(n: Numeric) -> String {
    decimal_text(n.value(), u32::from(n.scale()))
}

fn decimal_text(value: i128, scale: u32) -> String {
    let digits = value.unsigned_abs().to_string();
    let scale = scale as usize;
    let sign = if value < 0 { "-" } else { "" };
    if scale == 0 {
        return format!("{sign}{digits}");
    }
    let padded = format!("{digits:0>width$}", width = scale + 1);
    let (int, frac) = padded.split_at(padded.len() - scale);
    format!("{sign}{int}.{frac}")
}

/// `money` arrives as a float (the driver divides the wire's scaled
/// integer by 10 000); scaling back recovers the exact value for amounts
/// below about 900 billion.
fn money(f: f64) -> String {
    if !f.is_finite() {
        return f.to_string();
    }
    #[allow(clippy::cast_possible_truncation)]
    let scaled = (f * 10_000.0).round() as i128;
    decimal_text(scaled, 4)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::borrow::Cow;
    use tiberius::time::{DateTime, DateTimeOffset, SmallDateTime};

    #[test]
    fn numbers() {
        assert_eq!(
            convert(ColumnData::U8(Some(255)), ColumnType::Int1),
            Value::Int(255)
        );
        assert_eq!(
            convert(ColumnData::I32(None), ColumnType::Intn),
            Value::Null
        );
        assert_eq!(
            convert(ColumnData::F32(Some(1.1)), ColumnType::Float4),
            Value::Float(1.1)
        );
        assert_eq!(
            convert(
                ColumnData::Numeric(Some(Numeric::new_with_scale(-1250, 2))),
                ColumnType::Decimaln
            ),
            Value::Decimal("-12.50".into())
        );
        assert_eq!(decimal_text(5, 3), "0.005");
        assert_eq!(decimal_text(-5, 3), "-0.005");
        assert_eq!(
            convert(ColumnData::F64(Some(19.99)), ColumnType::Money),
            Value::Decimal("19.9900".into())
        );
        assert_eq!(
            convert(ColumnData::F64(Some(-0.0001)), ColumnType::Money4),
            Value::Decimal("-0.0001".into())
        );
    }

    #[test]
    fn text_and_bytes() {
        assert_eq!(
            convert(
                ColumnData::String(Some(Cow::Borrowed("héllo"))),
                ColumnType::NVarchar
            ),
            Value::text("héllo")
        );
        assert_eq!(
            convert(
                ColumnData::Binary(Some(Cow::Owned(vec![0xde, 0xad]))),
                ColumnType::BigVarBin
            ),
            Value::Bytes(vec![0xde, 0xad].into())
        );
        assert_eq!(
            convert(ColumnData::Bit(Some(true)), ColumnType::Bitn),
            Value::Bool(true)
        );
    }

    #[test]
    fn dates_and_times() {
        // 2026-11-16 is day 739935 since 0001-01-01.
        let date = Date::new(739_935);
        assert_eq!(
            convert(ColumnData::Date(Some(date)), ColumnType::Daten),
            Value::Date("2026-11-16".into())
        );
        let time = Time::new(370_212_345_678, 7); // 10:17:01.2345678
        assert_eq!(
            convert(ColumnData::Time(Some(time)), ColumnType::Timen),
            Value::Time("10:17:01.2345678".into())
        );
        assert_eq!(
            convert(
                ColumnData::DateTime2(Some(DateTime2::new(date, Time::new(37_021, 1)))),
                ColumnType::Datetime2
            ),
            Value::Timestamp("2026-11-16 01:01:42.1".into())
        );
        // 23:30 UTC at +01:00 is 00:30 the next day.
        let utc = DateTime2::new(date, Time::new(23 * 3600 + 30 * 60, 0));
        assert_eq!(
            convert(
                ColumnData::DateTimeOffset(Some(DateTimeOffset::new(utc, 60))),
                ColumnType::DatetimeOffsetn
            ),
            Value::TimestampTz("2026-11-17 00:30:00 +01:00".into())
        );
        assert_eq!(
            convert(
                ColumnData::DateTimeOffset(Some(DateTimeOffset::new(utc, -330))),
                ColumnType::DatetimeOffsetn
            ),
            Value::TimestampTz("2026-11-16 18:00:00 -05:30".into())
        );
        // datetime: days since 1900-01-01, 1/300 s; 0.5 s = 150.
        let dt = DateTime::new(46_340, 300 * 3600 + 150);
        assert_eq!(
            convert(ColumnData::DateTime(Some(dt)), ColumnType::Datetimen),
            Value::Timestamp("2026-11-16 01:00:00.500".into())
        );
        let sdt = SmallDateTime::new(46_340, 61);
        assert_eq!(
            convert(ColumnData::SmallDateTime(Some(sdt)), ColumnType::Datetime4),
            Value::Timestamp("2026-11-16 01:01:00".into())
        );
    }
}
