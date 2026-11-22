//! Cells from DuckDB's Arrow result chunks.
//!
//! The driver's own row API (`Row::get`) panics on Arrow types it has no
//! conversion for, at any depth: a NULL-typed part of a list or struct
//! (`select [null]`), `TIME_NS`, string views, list views, and more. A panic
//! there ends the plugin, or the whole app when DuckDB is built in. So the
//! adapter reads the chunks itself and converts every Arrow type here: the
//! ones DuckDB produces explicitly, anything else through Arrow's own
//! formatter, and what even that can't show as its type name. Nothing in
//! this module panics on data.
//!
//! Arrow alone can't tell some DuckDB types apart (HUGEINT, UHUGEINT and
//! DECIMAL(38,0) share one shape; BIT, BIGNUM and GEOMETRY arrive as bytes),
//! so each column carries its DuckDB type tree, a [`Shape`], down to the
//! nested parts.

use std::fmt::Write as _;

use duckdb::arrow::array::{Array, ArrayRef, AsArray};
use duckdb::arrow::datatypes::{
    DataType, Date32Type, Decimal32Type, Decimal64Type, Decimal128Type, Decimal256Type,
    DecimalType, Float32Type, Float64Type, Int8Type, Int16Type, Int32Type, Int64Type,
    IntervalDayTimeType, IntervalMonthDayNanoType, IntervalUnit, IntervalYearMonthType,
    Time32MillisecondType, Time32SecondType, Time64MicrosecondType, Time64NanosecondType, TimeUnit,
    TimestampMicrosecondType, TimestampMillisecondType, TimestampNanosecondType,
    TimestampSecondType, UInt8Type, UInt16Type, UInt32Type, UInt64Type,
};
use duckdb::arrow::util::display::{ArrayFormatter, FormatOptions};
use duckdb::core::{LogicalTypeHandle, LogicalTypeId};
use tablecli_core::{Value, temporal};

/// The DuckDB type of a column or of a part of one.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Shape {
    pub(crate) id: LogicalTypeId,
    /// Element (lists, arrays), key and value (maps), fields (structs) or
    /// members (unions), in DuckDB's order.
    children: Vec<Shape>,
}

impl Shape {
    pub(crate) fn of(ty: &LogicalTypeHandle) -> Self {
        let id = ty.id();
        // `num_children` is 0 for anything that has none, including types
        // this version of the driver doesn't know; `child` is only asked
        // for indexes below it.
        let children = (0..ty.num_children())
            .map(|i| Self::of(&ty.child(i)))
            .collect();
        Self { id, children }
    }

    fn child(&self, i: usize) -> &Shape {
        self.children.get(i).unwrap_or(&UNKNOWN)
    }
}

/// The shape of a part DuckDB's type tree doesn't describe.
static UNKNOWN: Shape = Shape {
    id: LogicalTypeId::Any,
    children: Vec::new(),
};

/// The value in `row` of `array`. `row` is below `array.len()`.
pub(crate) fn cell(array: &dyn Array, row: usize, shape: &Shape) -> Value {
    if array.is_null(row) {
        return Value::Null;
    }
    known(array, row, shape).unwrap_or_else(|| formatted(array, row))
}

/// Arrow types DuckDB produces; `None` for anything else.
fn known(array: &dyn Array, row: usize, shape: &Shape) -> Option<Value> {
    use LogicalTypeId as L;
    Some(match array.data_type() {
        // An untyped NULL (`[null]`): its array has no validity buffer, so
        // `is_null` doesn't see it.
        DataType::Null => Value::Null,
        DataType::Boolean => Value::Bool(array.as_boolean_opt()?.value(row)),
        DataType::Int8 => int(array.as_primitive_opt::<Int8Type>()?.value(row)),
        DataType::Int16 => int(array.as_primitive_opt::<Int16Type>()?.value(row)),
        DataType::Int32 => int(array.as_primitive_opt::<Int32Type>()?.value(row)),
        DataType::Int64 => int(array.as_primitive_opt::<Int64Type>()?.value(row)),
        DataType::UInt8 => int(array.as_primitive_opt::<UInt8Type>()?.value(row)),
        DataType::UInt16 => int(array.as_primitive_opt::<UInt16Type>()?.value(row)),
        DataType::UInt32 => int(array.as_primitive_opt::<UInt32Type>()?.value(row)),
        DataType::UInt64 => Value::UInt(array.as_primitive_opt::<UInt64Type>()?.value(row)),
        DataType::Float32 => Value::Float(f64::from(
            array.as_primitive_opt::<Float32Type>()?.value(row),
        )),
        DataType::Float64 => Value::Float(array.as_primitive_opt::<Float64Type>()?.value(row)),
        DataType::Decimal128(_, scale) => {
            let v = array.as_primitive_opt::<Decimal128Type>()?.value(row);
            match shape.id {
                L::Hugeint => i64::try_from(v).map_or_else(|_| decimal_text(v), Value::Int),
                // Two's complement carries the unsigned value.
                L::UHugeint => {
                    let v = v as u128;
                    u64::try_from(v).map_or_else(|_| decimal_text(v), Value::UInt)
                }
                _ => Value::Decimal(Decimal128Type::format_decimal(v, 0, *scale).into()),
            }
        }
        DataType::Decimal32(_, s) => decimal::<Decimal32Type>(array, row, *s)?,
        DataType::Decimal64(_, s) => decimal::<Decimal64Type>(array, row, *s)?,
        DataType::Decimal256(_, s) => decimal::<Decimal256Type>(array, row, *s)?,
        DataType::Utf8 => text(array.as_string_opt::<i32>()?.value(row), shape),
        DataType::LargeUtf8 => text(array.as_string_opt::<i64>()?.value(row), shape),
        DataType::Utf8View => text(array.as_string_view_opt()?.value(row), shape),
        DataType::Binary => bytes(array.as_binary_opt::<i32>()?.value(row), shape),
        DataType::LargeBinary => bytes(array.as_binary_opt::<i64>()?.value(row), shape),
        DataType::BinaryView => bytes(array.as_binary_view_opt()?.value(row), shape),
        DataType::FixedSizeBinary(_) => bytes(array.as_fixed_size_binary_opt()?.value(row), shape),
        DataType::Date32 => {
            let days = array.as_primitive_opt::<Date32Type>()?.value(row);
            Value::Date(temporal::format_date(i64::from(days)).into())
        }
        DataType::Time32(TimeUnit::Second) => {
            let s = array.as_primitive_opt::<Time32SecondType>()?.value(row);
            time(i64::from(s).saturating_mul(1_000_000))
        }
        DataType::Time32(TimeUnit::Millisecond) => {
            let ms = array
                .as_primitive_opt::<Time32MillisecondType>()?
                .value(row);
            time(i64::from(ms).saturating_mul(1_000))
        }
        DataType::Time64(TimeUnit::Microsecond) => time(
            array
                .as_primitive_opt::<Time64MicrosecondType>()?
                .value(row),
        ),
        // `TIME_NS`, shown to the microsecond like the other times.
        DataType::Time64(TimeUnit::Nanosecond) => {
            time(array.as_primitive_opt::<Time64NanosecondType>()?.value(row) / 1_000)
        }
        DataType::Timestamp(unit, tz) => {
            let micros = match unit {
                TimeUnit::Second => array
                    .as_primitive_opt::<TimestampSecondType>()?
                    .value(row)
                    .saturating_mul(1_000_000),
                TimeUnit::Millisecond => array
                    .as_primitive_opt::<TimestampMillisecondType>()?
                    .value(row)
                    .saturating_mul(1_000),
                TimeUnit::Microsecond => array
                    .as_primitive_opt::<TimestampMicrosecondType>()?
                    .value(row),
                TimeUnit::Nanosecond => {
                    array
                        .as_primitive_opt::<TimestampNanosecondType>()?
                        .value(row)
                        / 1_000
                }
            };
            // DuckDB gives every time-zone-aware timestamp in UTC.
            let utc = tz.is_some();
            let s = temporal::format_timestamp(micros, utc).into();
            if utc {
                Value::TimestampTz(s)
            } else {
                Value::Timestamp(s)
            }
        }
        DataType::Interval(IntervalUnit::MonthDayNano) => {
            let v = array
                .as_primitive_opt::<IntervalMonthDayNanoType>()?
                .value(row);
            interval(v.months, v.days, v.nanoseconds / 1_000)
        }
        DataType::Interval(IntervalUnit::DayTime) => {
            let v = array.as_primitive_opt::<IntervalDayTimeType>()?.value(row);
            interval(0, v.days, i64::from(v.milliseconds).saturating_mul(1_000))
        }
        DataType::Interval(IntervalUnit::YearMonth) => {
            let months = array
                .as_primitive_opt::<IntervalYearMonthType>()?
                .value(row);
            interval(months, 0, 0)
        }
        DataType::List(_) => items(&array.as_list_opt::<i32>()?.value(row), shape),
        DataType::LargeList(_) => items(&array.as_list_opt::<i64>()?.value(row), shape),
        DataType::ListView(_) => items(&array.as_list_view_opt::<i32>()?.value(row), shape),
        DataType::LargeListView(_) => items(&array.as_list_view_opt::<i64>()?.value(row), shape),
        DataType::FixedSizeList(..) => items(&array.as_fixed_size_list_opt()?.value(row), shape),
        DataType::Struct(_) => {
            let a = array.as_struct_opt()?;
            let mut out = String::from("{");
            for (i, (name, column)) in a.column_names().iter().zip(a.columns()).enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                let _ = write!(
                    out,
                    "{name}: {}",
                    cell(column.as_ref(), row, shape.child(i))
                );
            }
            out.push('}');
            Value::Other(out.into())
        }
        DataType::Map(..) => {
            let a = array.as_map_opt()?;
            let offsets = a.value_offsets();
            let start = usize::try_from(*offsets.get(row)?).ok()?;
            let end = usize::try_from(*offsets.get(row + 1)?).ok()?;
            let (keys, values) = (a.keys(), a.values());
            let mut out = String::from("{");
            for (n, i) in (start..end).enumerate() {
                if n > 0 {
                    out.push_str(", ");
                }
                let _ = write!(
                    out,
                    "{}={}",
                    cell(keys.as_ref(), i, shape.child(0)),
                    cell(values.as_ref(), i, shape.child(1))
                );
            }
            out.push('}');
            Value::Other(out.into())
        }
        DataType::Union(fields, _) => {
            let a = array.as_union_opt()?;
            let type_id = a.type_id(row);
            // The member's position, which is also its place in DuckDB's
            // type; `child` would panic on an id the union doesn't have.
            let member = fields.iter().position(|(id, _)| id == type_id)?;
            cell(
                a.child(type_id).as_ref(),
                a.value_offset(row),
                shape.child(member),
            )
        }
        DataType::Dictionary(..) => {
            let a = array.as_any_dictionary_opt()?;
            let key = key_at(a.keys(), row)?;
            if key >= a.values().len() {
                return None;
            }
            cell(a.values().as_ref(), key, shape)
        }
        _ => return None,
    })
}

fn int(v: impl Into<i64>) -> Value {
    Value::Int(v.into())
}

fn decimal_text(v: impl ToString) -> Value {
    Value::Decimal(v.to_string().into())
}

fn decimal<T: DecimalType>(array: &dyn Array, row: usize, scale: i8) -> Option<Value> {
    let v = array.as_primitive_opt::<T>()?.value(row);
    Some(Value::Decimal(T::format_decimal(v, 0, scale).into()))
}

fn text(s: &str, shape: &Shape) -> Value {
    if shape.id == LogicalTypeId::Uuid {
        Value::Uuid(s.into())
    } else {
        Value::Text(s.into())
    }
}

/// BLOB and GEOMETRY are bytes; BIT and BIGNUM arrive in DuckDB's internal
/// encoding and are shown as DuckDB shows them. With
/// `arrow_lossless_conversion` set, UUID, HUGEINT and UHUGEINT arrive as 16
/// bytes too.
fn bytes(b: &[u8], shape: &Shape) -> Value {
    use LogicalTypeId as L;
    let sixteen = <[u8; 16]>::try_from(b).ok();
    match (shape.id, sixteen) {
        (L::Bit, _) => bit_string(b).map(|s| Value::Other(s.into())),
        (L::Bignum, _) => bignum_string(b).map(|s| Value::Other(s.into())),
        (L::Uuid, Some(u)) => Some(Value::Uuid(uuid_string(u).into())),
        (L::Hugeint, Some(v)) => {
            let v = i128::from_le_bytes(v);
            Some(i64::try_from(v).map_or_else(|_| decimal_text(v), Value::Int))
        }
        (L::UHugeint, Some(v)) => {
            let v = u128::from_le_bytes(v);
            Some(u64::try_from(v).map_or_else(|_| decimal_text(v), Value::UInt))
        }
        _ => None,
    }
    .unwrap_or_else(|| Value::Bytes(b.into()))
}

fn uuid_string(u: [u8; 16]) -> String {
    let mut out = String::with_capacity(36);
    for (i, byte) in u.iter().enumerate() {
        if matches!(i, 4 | 6 | 8 | 10) {
            out.push('-');
        }
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn time(micros: i64) -> Value {
    Value::Time(temporal::format_time(micros).into())
}

fn interval(months: i32, days: i32, micros: i64) -> Value {
    Value::Interval(temporal::format_interval(months, days, micros).into())
}

/// A list's (or array's) elements, which are all of `items`.
fn items(items: &ArrayRef, list: &Shape) -> Value {
    Value::List(
        (0..items.len())
            .map(|i| cell(items.as_ref(), i, list.child(0)))
            .collect(),
    )
}

/// The dictionary key in `row` of a dictionary's keys.
fn key_at(keys: &dyn Array, row: usize) -> Option<usize> {
    match keys.data_type() {
        DataType::UInt8 => Some(usize::from(
            keys.as_primitive_opt::<UInt8Type>()?.value(row),
        )),
        DataType::UInt16 => Some(usize::from(
            keys.as_primitive_opt::<UInt16Type>()?.value(row),
        )),
        DataType::UInt32 => usize::try_from(keys.as_primitive_opt::<UInt32Type>()?.value(row)).ok(),
        DataType::UInt64 => usize::try_from(keys.as_primitive_opt::<UInt64Type>()?.value(row)).ok(),
        DataType::Int8 => usize::try_from(keys.as_primitive_opt::<Int8Type>()?.value(row)).ok(),
        DataType::Int16 => usize::try_from(keys.as_primitive_opt::<Int16Type>()?.value(row)).ok(),
        DataType::Int32 => usize::try_from(keys.as_primitive_opt::<Int32Type>()?.value(row)).ok(),
        DataType::Int64 => usize::try_from(keys.as_primitive_opt::<Int64Type>()?.value(row)).ok(),
        _ => None,
    }
}

/// A type DuckDB doesn't produce today (it may after a setting such as
/// `arrow_output_list_view`, or in a later version), in Arrow's text form.
fn formatted(array: &dyn Array, row: usize) -> Value {
    let options = FormatOptions::default().with_null("NULL");
    let text = ArrayFormatter::try_new(array, &options)
        .ok()
        .and_then(|f| f.value(row).try_to_string().ok())
        .unwrap_or_else(|| format!("<{}>", array.data_type()));
    Value::Other(text.into())
}

/// DuckDB's BIT: a byte holding how many leading bits of the next byte are
/// padding, then the bits, most significant first.
fn bit_string(b: &[u8]) -> Option<String> {
    let (&padding, bits) = b.split_first()?;
    let padding = usize::from(padding);
    if padding > 7 || bits.is_empty() {
        return None;
    }
    let mut out = String::with_capacity(bits.len() * 8 - padding);
    for (i, byte) in bits.iter().enumerate() {
        let skip = if i == 0 { padding } else { 0 };
        for bit in (0..8 - skip).rev() {
            out.push(if byte >> bit & 1 == 1 { '1' } else { '0' });
        }
    }
    Some(out)
}

/// DuckDB's BIGNUM: a 3-byte header (the top bit set for a number that
/// isn't negative), then the magnitude in big-endian bytes; a negative
/// number has every byte inverted.
fn bignum_string(b: &[u8]) -> Option<String> {
    if b.len() < 4 {
        return None;
    }
    let negative = b[0] & 0x80 == 0;
    let mut magnitude: Vec<u8> = b[3..]
        .iter()
        .map(|&x| if negative { !x } else { x })
        .collect();
    // Decimal digits by repeated division by 10 (quadratic, but a number
    // that's long enough for that to matter isn't read in a grid anyway).
    let mut digits = Vec::new();
    while magnitude.iter().any(|&x| x != 0) {
        let mut rem = 0u16;
        for x in &mut magnitude {
            let cur = rem << 8 | u16::from(*x);
            *x = (cur / 10) as u8;
            rem = cur % 10;
        }
        digits.push(b'0' + rem as u8);
    }
    if digits.is_empty() {
        digits.push(b'0');
    }
    if negative && digits != b"0" {
        digits.push(b'-');
    }
    digits.reverse();
    String::from_utf8(digits).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bits() {
        assert_eq!(bit_string(&[5, 0xfd]).as_deref(), Some("101"));
        assert_eq!(bit_string(&[0, 0xf0]).as_deref(), Some("11110000"));
        assert_eq!(
            bit_string(&[4, 0xf1, 0x80]).as_deref(),
            Some("000110000000")
        );
        assert_eq!(bit_string(&[]), None);
        assert_eq!(bit_string(&[9, 0]), None);
    }

    #[test]
    fn bignums() {
        assert_eq!(bignum_string(&[0x80, 0, 1, 0x7b]).as_deref(), Some("123"));
        assert_eq!(bignum_string(&[0x80, 0, 1, 0]).as_deref(), Some("0"));
        assert_eq!(
            bignum_string(&[0x7f, 0xff, 0xfe, !0x7b]).as_deref(),
            Some("-123")
        );
        assert_eq!(
            bignum_string(&[0x80, 0, 2, 0x01, 0x00]).as_deref(),
            Some("256")
        );
        assert_eq!(bignum_string(&[0x80]), None);
    }
}
