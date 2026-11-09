//! Decodes Postgres binary-format values into [`Value`]s.
//!
//! tokio-postgres always requests binary results, so every type we want to
//! show needs a binary decoder. We implement them here (dates, numerics,
//! intervals, arrays, inet...) instead of enabling `chrono`/`rust_decimal`
//! features, keeping dependencies small and output close to `psql`.
//! Unknown types fall back to UTF-8 text when possible, else raw bytes.

use std::error::Error as StdError;
use std::fmt::Write as _;

use fallible_iterator::FallibleIterator;
use postgres_protocol::types as pg;
use tablecli_core::Value;
use tokio_postgres::types::{FromSql, Kind, Type};

type DecodeResult<T> = Result<T, Box<dyn StdError + Sync + Send>>;

/// A cell decoded from any Postgres type.
#[derive(Debug)]
pub(crate) struct Cell(pub(crate) Value);

impl<'a> FromSql<'a> for Cell {
    fn from_sql(ty: &Type, raw: &'a [u8]) -> DecodeResult<Self> {
        decode(ty, raw).map(Cell)
    }

    fn from_sql_null(_ty: &Type) -> DecodeResult<Self> {
        Ok(Cell(Value::Null))
    }

    fn accepts(_ty: &Type) -> bool {
        true
    }
}

/// Microseconds between 1970-01-01 and 2000-01-01 (the Postgres epoch).
const DAYS_1970_TO_2000: i64 = 10_957;
const USEC_PER_SEC: i64 = 1_000_000;
const USEC_PER_DAY: i64 = 86_400 * USEC_PER_SEC;

pub(crate) fn decode(ty: &Type, raw: &[u8]) -> DecodeResult<Value> {
    Ok(match *ty {
        Type::BOOL => Value::Bool(pg::bool_from_sql(raw)?),
        Type::INT2 => Value::Int(i64::from(pg::int2_from_sql(raw)?)),
        Type::INT4 => Value::Int(i64::from(pg::int4_from_sql(raw)?)),
        Type::INT8 => Value::Int(pg::int8_from_sql(raw)?),
        Type::OID | Type::XID | Type::CID | Type::REGCLASS | Type::REGTYPE | Type::REGPROC => {
            Value::UInt(u64::from(pg::oid_from_sql(raw)?))
        }
        Type::FLOAT4 => Value::Float(f64::from(pg::float4_from_sql(raw)?)),
        Type::FLOAT8 => Value::Float(pg::float8_from_sql(raw)?),
        Type::NUMERIC => numeric(raw)?,
        Type::MONEY => {
            let cents = pg::int8_from_sql(raw)?;
            let sign = if cents < 0 { "-" } else { "" };
            let abs = cents.unsigned_abs();
            Value::Decimal(format!("{sign}{}.{:02}", abs / 100, abs % 100).into())
        }
        Type::CHAR => Value::Text(
            char::from(raw.first().copied().unwrap_or(0))
                .to_string()
                .into(),
        ),
        Type::TEXT | Type::VARCHAR | Type::BPCHAR | Type::NAME | Type::UNKNOWN | Type::XML => {
            Value::Text(pg::text_from_sql(raw)?.into())
        }
        Type::BYTEA => Value::Bytes(pg::bytea_from_sql(raw).into()),
        Type::JSON => Value::Json(pg::text_from_sql(raw)?.into()),
        Type::JSONB => {
            // Version byte (1) followed by the JSON text.
            let text = raw.split_first().map_or(&[][..], |(_, t)| t);
            Value::Json(std::str::from_utf8(text)?.into())
        }
        Type::UUID => Value::Uuid(uuid(pg::uuid_from_sql(raw)?).into()),
        Type::DATE => Value::Date(date(pg::date_from_sql(raw)?).into()),
        Type::TIME => Value::Time(time_of_day(pg::time_from_sql(raw)?).into()),
        Type::TIMETZ => {
            // 8-byte time + 4-byte zone offset in seconds *west* of UTC.
            let (t, z) = raw.split_at_checked(8).ok_or("invalid timetz")?;
            let micros = pg::time_from_sql(t)?;
            let west = pg::int4_from_sql(z)?;
            Value::Time(format!("{}{}", time_of_day(micros), offset(-west)).into())
        }
        Type::TIMESTAMP => Value::Timestamp(timestamp(pg::timestamp_from_sql(raw)?, false).into()),
        Type::TIMESTAMPTZ => {
            Value::TimestampTz(timestamp(pg::timestamp_from_sql(raw)?, true).into())
        }
        Type::INTERVAL => Value::Interval(interval(raw)?.into()),
        Type::INET | Type::CIDR => {
            let inet = pg::inet_from_sql(raw)?;
            let full = if inet.addr().is_ipv4() { 32 } else { 128 };
            let text = if *ty == Type::CIDR || inet.netmask() != full {
                format!("{}/{}", inet.addr(), inet.netmask())
            } else {
                inet.addr().to_string()
            };
            Value::Text(text.into())
        }
        _ => match ty.kind() {
            Kind::Array(elem) => array(elem, raw)?,
            Kind::Domain(base) => decode(base, raw)?,
            Kind::Enum(_) => Value::Text(pg::text_from_sql(raw)?.into()),
            // Extension types (citext, ltree, …) are text in binary format too;
            // anything else we show as bytes rather than failing the query.
            _ => match std::str::from_utf8(raw) {
                Ok(s) => Value::Other(s.into()),
                Err(_) => Value::Bytes(raw.into()),
            },
        },
    })
}

fn array(elem: &Type, raw: &[u8]) -> DecodeResult<Value> {
    let arr = pg::array_from_sql(raw)?;
    let dims: Vec<i32> = arr.dimensions().map(|d| Ok(d.len)).collect()?;
    let values: Vec<Value> = arr
        .values()
        .map(Ok)
        .collect::<Vec<Option<&[u8]>>>()?
        .into_iter()
        .map(|v| v.map_or(Ok(Value::Null), |b| decode(elem, b)))
        .collect::<DecodeResult<_>>()?;
    if dims.len() <= 1 {
        return Ok(Value::List(values.into_boxed_slice()));
    }
    // Nest innermost dimensions first: [2][3] → 2 lists of 3.
    let mut level = values;
    for &len in dims.iter().skip(1).rev() {
        let size = usize::try_from(len).unwrap_or(0).max(1);
        level = level
            .chunks(size)
            .map(|chunk| Value::List(chunk.to_vec().into_boxed_slice()))
            .collect();
    }
    Ok(Value::List(level.into_boxed_slice()))
}

/// Binary NUMERIC: ndigits, weight, sign, dscale, then base-10000 digits.
fn numeric(raw: &[u8]) -> DecodeResult<Value> {
    let word = |i: usize| -> DecodeResult<u16> {
        raw.get(i * 2..i * 2 + 2)
            .map(|b| u16::from_be_bytes([b[0], b[1]]))
            .ok_or_else(|| "invalid numeric".into())
    };
    let ndigits = usize::from(word(0)?);
    let weight = i32::from(word(1)? as i16);
    let sign = word(2)?;
    let dscale = usize::from(word(3)?);
    match sign {
        0xC000 => return Ok(Value::Float(f64::NAN)),
        0xD000 => return Ok(Value::Float(f64::INFINITY)),
        0xF000 => return Ok(Value::Float(f64::NEG_INFINITY)),
        _ => {}
    }
    let digits: Vec<u16> = (0..ndigits)
        .map(|i| word(4 + i))
        .collect::<DecodeResult<_>>()?;
    let digit = |idx: i32| -> u16 {
        usize::try_from(idx)
            .ok()
            .and_then(|i| digits.get(i).copied())
            .unwrap_or(0)
    };
    let mut s = String::new();
    if sign == 0x4000 {
        s.push('-');
    }
    if weight < 0 {
        s.push('0');
    } else {
        for i in 0..=weight {
            if i == 0 {
                let _ = write!(s, "{}", digit(i));
            } else {
                let _ = write!(s, "{:04}", digit(i));
            }
        }
    }
    if dscale > 0 {
        s.push('.');
        let mut frac = String::new();
        let groups = dscale.div_ceil(4) as i32;
        for k in 1..=groups {
            let _ = write!(frac, "{:04}", digit(weight + k));
        }
        frac.truncate(dscale);
        s.push_str(&frac);
    }
    Ok(Value::Decimal(s.into()))
}

fn uuid(b: [u8; 16]) -> String {
    let mut s = String::with_capacity(36);
    for (i, byte) in b.iter().enumerate() {
        if matches!(i, 4 | 6 | 8 | 10) {
            s.push('-');
        }
        let _ = write!(s, "{byte:02x}");
    }
    s
}

/// Proleptic Gregorian date from days since 1970-01-01 (Howard Hinnant's
/// `civil_from_days`).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

fn format_date(days_since_1970: i64) -> String {
    let (y, m, d) = civil_from_days(days_since_1970);
    if y <= 0 {
        // Year 0 is 1 BC in Postgres output.
        format!("{:04}-{m:02}-{d:02} BC", 1 - y)
    } else {
        format!("{y:04}-{m:02}-{d:02}")
    }
}

fn date(days_since_2000: i32) -> String {
    match days_since_2000 {
        i32::MAX => "infinity".into(),
        i32::MIN => "-infinity".into(),
        d => format_date(i64::from(d) + DAYS_1970_TO_2000),
    }
}

/// `HH:MM:SS[.ffffff]` with trailing fractional zeros removed.
fn time_of_day(micros: i64) -> String {
    let secs = micros.div_euclid(USEC_PER_SEC);
    let frac = micros.rem_euclid(USEC_PER_SEC);
    let mut s = format!(
        "{:02}:{:02}:{:02}",
        secs / 3600,
        (secs / 60) % 60,
        secs % 60
    );
    if frac > 0 {
        let f = format!("{frac:06}");
        s.push('.');
        s.push_str(f.trim_end_matches('0'));
    }
    s
}

/// `+HH[:MM]` for an offset in seconds east of UTC.
fn offset(east: i32) -> String {
    let sign = if east < 0 { '-' } else { '+' };
    let abs = east.unsigned_abs();
    let (h, m) = (abs / 3600, (abs / 60) % 60);
    if m == 0 {
        format!("{sign}{h:02}")
    } else {
        format!("{sign}{h:02}:{m:02}")
    }
}

/// Timestamps are microseconds since 2000-01-01. `timestamptz` values are in
/// UTC and rendered with a `+00` suffix.
fn timestamp(micros: i64, tz: bool) -> String {
    match micros {
        i64::MAX => return "infinity".into(),
        i64::MIN => return "-infinity".into(),
        _ => {}
    }
    let days = micros.div_euclid(USEC_PER_DAY);
    let rest = micros.rem_euclid(USEC_PER_DAY);
    let date = format_date(days + DAYS_1970_TO_2000);
    let (date, bc) = match date.strip_suffix(" BC") {
        Some(d) => (d.to_owned(), " BC"),
        None => (date, ""),
    };
    let zone = if tz { "+00" } else { "" };
    format!("{date} {}{zone}{bc}", time_of_day(rest))
}

/// psql-style interval: `1 year 2 mons 3 days 04:05:06`.
fn interval(raw: &[u8]) -> DecodeResult<String> {
    let (t, rest) = raw.split_at_checked(8).ok_or("invalid interval")?;
    let (d, m) = rest.split_at_checked(4).ok_or("invalid interval")?;
    let micros = pg::int8_from_sql(t)?;
    let days = pg::int4_from_sql(d)?;
    let months = pg::int4_from_sql(m)?;
    let mut parts = Vec::new();
    let (years, mons) = (months / 12, months % 12);
    let unit =
        |n: i32, one: &str, many: &str| format!("{n} {}", if n.abs() == 1 { one } else { many });
    if years != 0 {
        parts.push(unit(years, "year", "years"));
    }
    if mons != 0 {
        parts.push(unit(mons, "mon", "mons"));
    }
    if days != 0 {
        parts.push(unit(days, "day", "days"));
    }
    if micros != 0 || parts.is_empty() {
        let sign = if micros < 0 { "-" } else { "" };
        parts.push(format!("{sign}{}", time_of_day(micros.abs())));
    }
    Ok(parts.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn numeric_bytes(weight: i16, sign: u16, dscale: u16, digits: &[u16]) -> Vec<u8> {
        let mut v = Vec::new();
        for w in [digits.len() as u16, weight as u16, sign, dscale] {
            v.extend_from_slice(&w.to_be_bytes());
        }
        for d in digits {
            v.extend_from_slice(&d.to_be_bytes());
        }
        v
    }

    fn num(weight: i16, sign: u16, dscale: u16, digits: &[u16]) -> String {
        numeric(&numeric_bytes(weight, sign, dscale, digits))
            .expect("numeric")
            .to_string()
    }

    #[test]
    fn numerics() {
        assert_eq!(num(0, 0, 2, &[12, 5000]), "12.50");
        assert_eq!(num(1, 0x4000, 0, &[1, 2345]), "-12345");
        assert_eq!(num(-1, 0, 4, &[1234]), "0.1234");
        assert_eq!(num(-2, 0, 6, &[1200]), "0.000012");
        assert_eq!(num(-2, 0, 8, &[12]), "0.00000012");
        assert_eq!(num(0, 0, 0, &[]), "0");
        assert_eq!(num(2, 0, 0, &[1]), "100000000");
        assert_eq!(num(0, 0xC000, 0, &[]), "NaN");
    }

    #[test]
    fn dates_and_times() {
        assert_eq!(date(0), "2000-01-01");
        assert_eq!(date(9_444), "2025-11-09");
        assert_eq!(date(-730_119), "0001-01-01");
        assert_eq!(date(-730_120), "0001-12-31 BC");
        assert_eq!(date(i32::MAX), "infinity");
        assert_eq!(time_of_day(3_723_000_000), "01:02:03");
        assert_eq!(time_of_day(1_500_000), "00:00:01.5");
        assert_eq!(timestamp(0, false), "2000-01-01 00:00:00");
        assert_eq!(timestamp(-1, true), "1999-12-31 23:59:59.999999+00");
        assert_eq!(offset(3600 * 5 + 1800), "+05:30");
        assert_eq!(offset(-3600), "-01");
    }

    #[test]
    fn intervals() {
        let mut raw = Vec::new();
        raw.extend_from_slice(&(4 * 3_600_000_000i64 + 5 * 60_000_000 + 6_000_000).to_be_bytes());
        raw.extend_from_slice(&3i32.to_be_bytes());
        raw.extend_from_slice(&14i32.to_be_bytes());
        assert_eq!(
            interval(&raw).expect("interval"),
            "1 year 2 mons 3 days 04:05:06"
        );
        let zero = [0u8; 16];
        assert_eq!(interval(&zero).expect("interval"), "00:00:00");
    }

    #[test]
    fn uuids() {
        let b = [
            0x12, 0x34, 0x56, 0x78, 0x9a, 0xbc, 0xde, 0xf0, 0x12, 0x34, 0x56, 0x78, 0x9a, 0xbc,
            0xde, 0xf0,
        ];
        assert_eq!(uuid(b), "12345678-9abc-def0-1234-56789abcdef0");
    }
}
