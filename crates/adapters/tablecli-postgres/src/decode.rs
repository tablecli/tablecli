//! Decodes Postgres binary-format values into [`Value`]s.
//!
//! tokio-postgres always requests binary results, so every type we want to
//! show needs a binary decoder. We implement them here (dates, numerics,
//! intervals, arrays, inet...) instead of enabling `chrono`/`rust_decimal`
//! features, keeping dependencies small and output close to `psql`.
//!
//! A type without a decoder ([`decodable`] says which) never reaches
//! [`decode`]: the statement is changed to cast such a column to `text`
//! ([`text_cast`]), so the server writes it in its own text form, which
//! [`text_form`] marks as [`Value::Other`]. Where the statement can't be
//! changed, it runs with the simple query protocol and every value is read
//! from text by [`from_text`]. The binary form of those types (ranges,
//! records, `tsvector`, bits, `reg*`, geometry, extension types) is not
//! text, and was shown as whatever the bytes happened to be.

use std::error::Error as StdError;
use std::fmt::Write as _;

use fallible_iterator::FallibleIterator;
use postgres_protocol::types as pg;
use tablecli_core::{Value, temporal};
use tokio_postgres::types::{FromSql, Kind, Type};

type DecodeResult<T> = Result<T, Box<dyn StdError + Sync + Send>>;

thread_local! {
    /// The session time zone `timestamptz` values are shown in (`None`:
    /// UTC). Set by [`with_zone`] around the decoding of a row: decoding is
    /// synchronous, so the row can't move to another thread meanwhile.
    static ZONE: std::cell::RefCell<Option<jiff::tz::TimeZone>> =
        const { std::cell::RefCell::new(None) };
}

/// Runs `f` (which decodes cells) with `timestamptz` shown in `zone`.
pub(crate) fn with_zone<T>(zone: Option<&jiff::tz::TimeZone>, f: impl FnOnce() -> T) -> T {
    let previous = ZONE.with(|z| z.replace(zone.cloned()));
    let out = f();
    ZONE.with(|z| *z.borrow_mut() = previous);
    out
}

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

/// Days between 1970-01-01 and 2000-01-01 (the Postgres epoch).
const DAYS_1970_TO_2000: i64 = 10_957;
const USEC_PER_DAY: i64 = 86_400 * 1_000_000;

pub(crate) fn decode(ty: &Type, raw: &[u8]) -> DecodeResult<Value> {
    Ok(match *ty {
        Type::BOOL => Value::Bool(pg::bool_from_sql(raw)?),
        Type::INT2 => Value::Int(i64::from(pg::int2_from_sql(raw)?)),
        Type::INT4 => Value::Int(i64::from(pg::int4_from_sql(raw)?)),
        Type::INT8 => Value::Int(pg::int8_from_sql(raw)?),
        Type::OID | Type::XID | Type::CID => Value::UInt(u64::from(pg::oid_from_sql(raw)?)),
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
        Type::TIME => Value::Time(temporal::format_time(pg::time_from_sql(raw)?).into()),
        Type::TIMETZ => {
            // 8-byte time + 4-byte zone offset in seconds *west* of UTC.
            let (t, z) = raw.split_at_checked(8).ok_or("invalid timetz")?;
            let micros = pg::time_from_sql(t)?;
            let west = pg::int4_from_sql(z)?;
            Value::Time(format!("{}{}", temporal::format_time(micros), offset(-west)).into())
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
        // `SELECT pg_sleep(1)`: nothing to show.
        Type::VOID => Value::Other("".into()),
        _ => match ty.kind() {
            Kind::Array(elem) => array(elem, raw)?,
            Kind::Domain(base) => decode(base, raw)?,
            Kind::Enum(_) => Value::Text(pg::text_from_sql(raw)?.into()),
            // Not reached: such a column is read as text (see the module
            // comment). Its bytes are not shown as if they were text.
            _ => return Err(format!("no decoder for type {}", ty.name()).into()),
        },
    })
}

/// Whether [`decode`] reads `ty` from the binary format.
pub(crate) fn decodable(ty: &Type) -> bool {
    match ty.kind() {
        Kind::Array(elem) => decodable(elem),
        Kind::Domain(base) => decodable(base),
        Kind::Enum(_) => true,
        _ => matches!(
            *ty,
            Type::BOOL
                | Type::INT2
                | Type::INT4
                | Type::INT8
                | Type::OID
                | Type::XID
                | Type::CID
                | Type::FLOAT4
                | Type::FLOAT8
                | Type::NUMERIC
                | Type::MONEY
                | Type::CHAR
                | Type::TEXT
                | Type::VARCHAR
                | Type::BPCHAR
                | Type::NAME
                | Type::UNKNOWN
                | Type::XML
                | Type::BYTEA
                | Type::JSON
                | Type::JSONB
                | Type::UUID
                | Type::DATE
                | Type::TIME
                | Type::TIMETZ
                | Type::TIMESTAMP
                | Type::TIMESTAMPTZ
                | Type::INTERVAL
                | Type::INET
                | Type::CIDR
                | Type::VOID
        ),
    }
}

/// The type a column of `ty` (one [`decodable`] refuses) is cast to so
/// the server writes it as text: `text`, or `text[]` for an array (of any
/// dimension), so it still shows as a list.
pub(crate) fn text_cast(ty: &Type) -> &'static str {
    match ty.kind() {
        Kind::Array(_) => "text[]",
        Kind::Domain(base) => text_cast(base),
        _ => "text",
    }
}

/// A value the server wrote as text for a type without a decoder:
/// [`Value::Other`], in lists too.
pub(crate) fn text_form(value: Value) -> Value {
    match value {
        Value::Text(s) => Value::Other(s),
        Value::List(items) => Value::List(items.into_vec().into_iter().map(text_form).collect()),
        other => other,
    }
}

/// A value of type `ty` from Postgres' text form (the simple query
/// protocol, used for a statement that returns a type without a decoder
/// and can't be changed to cast it). Numbers, booleans, `bytea`, JSON,
/// dates and arrays come out as from the binary format; everything else as
/// the server wrote it.
pub(crate) fn from_text(ty: &Type, text: Option<&str>) -> Value {
    let Some(text) = text else {
        return Value::Null;
    };
    match ty.kind() {
        Kind::Array(elem) => {
            return match parse_array(text, if *elem == Type::BOX { ';' } else { ',' }) {
                Some(items) => array_from_text(elem, items),
                None => Value::Other(text.into()),
            };
        }
        Kind::Domain(base) => return from_text(base, Some(text)),
        Kind::Enum(_) => return Value::Text(text.into()),
        _ => {}
    }
    match *ty {
        Type::BOOL => Value::Bool(text == "t"),
        Type::INT2 | Type::INT4 | Type::INT8 => text
            .parse()
            .map_or_else(|_| Value::Text(text.into()), Value::Int),
        Type::OID | Type::XID | Type::CID => text
            .parse()
            .map_or_else(|_| Value::Text(text.into()), Value::UInt),
        Type::FLOAT4 | Type::FLOAT8 => text
            .parse()
            .map_or_else(|_| Value::Text(text.into()), Value::Float),
        Type::NUMERIC => match text {
            "NaN" => Value::Float(f64::NAN),
            "Infinity" => Value::Float(f64::INFINITY),
            "-Infinity" => Value::Float(f64::NEG_INFINITY),
            _ => Value::Decimal(text.into()),
        },
        // In the session's `lc_monetary` format (`$12.50`).
        Type::MONEY => Value::Decimal(text.into()),
        Type::BYTEA => bytea_from_text(text)
            .map_or_else(|| Value::Other(text.into()), |b| Value::Bytes(b.into())),
        Type::JSON | Type::JSONB => Value::Json(text.into()),
        Type::UUID => Value::Uuid(text.into()),
        Type::DATE => Value::Date(text.into()),
        Type::TIME | Type::TIMETZ => Value::Time(text.into()),
        Type::TIMESTAMP => Value::Timestamp(text.into()),
        Type::TIMESTAMPTZ => Value::TimestampTz(text.into()),
        Type::INTERVAL => Value::Interval(text.into()),
        Type::VOID => Value::Other("".into()),
        _ if decodable(ty) => Value::Text(text.into()),
        _ => Value::Other(text.into()),
    }
}

/// An array literal's elements, nested.
enum Item {
    Null,
    Text(String),
    List(Vec<Item>),
}

fn array_from_text(elem: &Type, items: Vec<Item>) -> Value {
    Value::List(
        items
            .into_iter()
            .map(|item| match item {
                Item::Null => Value::Null,
                Item::Text(s) => from_text(elem, Some(&s)),
                Item::List(inner) => array_from_text(elem, inner),
            })
            .collect(),
    )
}

/// Parses an array literal (`{1,NULL,"a b",{2,3}}`, with an optional
/// `[1:2]=` bounds prefix); `None` if it isn't one.
fn parse_array(text: &str, delimiter: char) -> Option<Vec<Item>> {
    let text = match text.find("={") {
        Some(i) if text.starts_with('[') => &text[i + 1..],
        _ => text,
    };
    let mut chars = text.chars().peekable();
    let items = parse_list(&mut chars, delimiter)?;
    chars.next().is_none().then_some(items)
}

fn parse_list(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    delimiter: char,
) -> Option<Vec<Item>> {
    if chars.next()? != '{' {
        return None;
    }
    let mut items = Vec::new();
    if chars.peek() == Some(&'}') {
        chars.next();
        return Some(items);
    }
    loop {
        let item = match chars.peek()? {
            '{' => Item::List(parse_list(chars, delimiter)?),
            '"' => {
                chars.next();
                let mut s = String::new();
                loop {
                    match chars.next()? {
                        '"' => break,
                        '\\' => s.push(chars.next()?),
                        c => s.push(c),
                    }
                }
                Item::Text(s)
            }
            _ => {
                let mut s = String::new();
                while let Some(&c) = chars.peek() {
                    if c == delimiter || c == '}' {
                        break;
                    }
                    s.push(c);
                    chars.next();
                }
                if s.eq_ignore_ascii_case("NULL") {
                    Item::Null
                } else {
                    Item::Text(s)
                }
            }
        };
        items.push(item);
        match chars.next()? {
            '}' => return Some(items),
            c if c == delimiter => {}
            _ => return None,
        }
    }
}

/// `bytea` in either output format: `\x` and hex digits, or escaped
/// (backslash and three octal digits, `\\` for a backslash).
fn bytea_from_text(text: &str) -> Option<Vec<u8>> {
    if let Some(hex) = text.strip_prefix("\\x") {
        let digits = hex.as_bytes();
        if digits.len() % 2 != 0 {
            return None;
        }
        return digits
            .chunks(2)
            .map(|pair| {
                let pair = std::str::from_utf8(pair).ok()?;
                u8::from_str_radix(pair, 16).ok()
            })
            .collect();
    }
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'\\' {
            out.push(bytes[i]);
            i += 1;
        } else if bytes.get(i + 1) == Some(&b'\\') {
            out.push(b'\\');
            i += 2;
        } else {
            let octal = std::str::from_utf8(bytes.get(i + 1..i + 4)?).ok()?;
            out.push(u8::from_str_radix(octal, 8).ok()?);
            i += 4;
        }
    }
    Some(out)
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

fn date(days_since_2000: i32) -> String {
    match days_since_2000 {
        i32::MAX => "infinity".into(),
        i32::MIN => "-infinity".into(),
        d => temporal::format_date(i64::from(d) + DAYS_1970_TO_2000),
    }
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

/// Timestamps are microseconds since 2000-01-01. `timestamptz` values are
/// UTC instants, shown in the session time zone with its offset at that
/// instant (`+01`, `+05:30`), as `psql` does; `+00` in UTC.
fn timestamp(micros: i64, tz: bool) -> String {
    let unix = match micros {
        i64::MAX => return "infinity".into(),
        i64::MIN => return "-infinity".into(),
        m => m.saturating_add(DAYS_1970_TO_2000 * USEC_PER_DAY),
    };
    if !tz {
        return temporal::format_timestamp(unix, false);
    }
    let east = ZONE.with(|z| {
        let zone = z.borrow();
        let zone = zone.as_ref()?;
        let at = jiff::Timestamp::from_microsecond(unix).ok()?;
        Some(zone.to_offset(at).seconds())
    });
    match east {
        None | Some(0) => temporal::format_timestamp(unix, true),
        Some(east) => {
            let local = temporal::format_timestamp(unix + i64::from(east) * 1_000_000, false);
            let suffix = offset(east);
            match local.strip_suffix(" BC") {
                Some(d) => format!("{d}{suffix} BC"),
                None => format!("{local}{suffix}"),
            }
        }
    }
}

/// The time zone named by Postgres' `TimeZone` setting: an IANA name
/// (`Europe/Paris`) or a POSIX rule (`<+02>-02`). `None` for UTC or a name
/// the system's time zone database doesn't know (values then show in UTC).
pub(crate) fn zone_named(name: &str) -> Option<jiff::tz::TimeZone> {
    let zone = jiff::tz::TimeZone::get(name)
        .or_else(|_| jiff::tz::TimeZone::posix(name))
        .ok()?;
    let utc = zone.to_offset(jiff::Timestamp::now()).seconds() == 0
        && zone
            .to_offset(jiff::Timestamp::from_second(1_752_000_000).ok()?)
            .seconds()
            == 0;
    (!utc).then_some(zone)
}

/// Binary interval: microseconds (i64), days (i32), months (i32).
fn interval(raw: &[u8]) -> DecodeResult<String> {
    let (t, rest) = raw.split_at_checked(8).ok_or("invalid interval")?;
    let (d, m) = rest.split_at_checked(4).ok_or("invalid interval")?;
    Ok(temporal::format_interval(
        pg::int4_from_sql(m)?,
        pg::int4_from_sql(d)?,
        pg::int8_from_sql(t)?,
    ))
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
    fn zones_by_name() {
        assert!(zone_named("UTC").is_none());
        assert!(zone_named("Etc/UTC").is_none());
        assert!(zone_named("Africa/Abidjan").is_none(), "always UTC");
        assert!(zone_named("Europe/London").is_some(), "UTC only in winter");
        assert!(zone_named("Europe/Paris").is_some());
        assert!(zone_named("<+02>-02").is_some(), "a POSIX rule");
        assert!(zone_named("Not/AZone").is_none());
        let paris = zone_named("Europe/Paris");
        let shown = with_zone(paris.as_ref(), || timestamp(0, true));
        assert_eq!(shown, "2000-01-01 01:00:00+01");
        assert_eq!(
            timestamp(0, true),
            "2000-01-01 00:00:00+00",
            "UTC outside with_zone"
        );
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
        assert_eq!(temporal::format_time(3_723_000_000), "01:02:03");
        assert_eq!(temporal::format_time(1_500_000), "00:00:01.5");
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
    fn values_from_text() {
        let show = |ty: &Type, s: &str| from_text(ty, Some(s)).to_string();
        assert_eq!(from_text(&Type::INT4, Some("42")), Value::Int(42));
        assert_eq!(from_text(&Type::INT4, None), Value::Null);
        assert_eq!(from_text(&Type::BOOL, Some("f")), Value::Bool(false));
        assert_eq!(from_text(&Type::FLOAT8, Some("1.5")), Value::Float(1.5));
        assert!(
            matches!(from_text(&Type::FLOAT8, Some("-Infinity")), Value::Float(f) if f == f64::NEG_INFINITY)
        );
        assert_eq!(
            from_text(&Type::NUMERIC, Some("12.50")),
            Value::Decimal("12.50".into())
        );
        assert_eq!(
            from_text(&Type::BYTEA, Some("\\xdead")),
            Value::Bytes(vec![0xde, 0xad].into())
        );
        assert_eq!(
            from_text(&Type::BYTEA, Some("a\\\\\\001")),
            Value::Bytes(vec![b'a', b'\\', 1].into())
        );
        assert_eq!(
            from_text(&Type::INT4_RANGE, Some("[1,10)")),
            Value::Other("[1,10)".into())
        );
        assert_eq!(show(&Type::INT4_ARRAY, "{1,NULL,3}"), "[1, NULL, 3]");
        assert_eq!(
            show(&Type::TEXT_ARRAY, "{{a,\"b c\"},{\"d\\\"e\",NULL}}"),
            "[[a, b c], [d\"e, NULL]]"
        );
        assert_eq!(show(&Type::TEXT_ARRAY, "[0:1]={x,y}"), "[x, y]");
        assert_eq!(show(&Type::TEXT_ARRAY, "{}"), "[]");
        assert_eq!(
            from_text(&Type::INT4_RANGE_ARRAY, Some("{\"[1,2)\",NULL}")),
            Value::List(vec![Value::Other("[1,2)".into()), Value::Null].into())
        );
        assert_eq!(
            from_text(&Type::BOX_ARRAY, Some("{(1,1),(0,0);(2,2),(1,1)}")),
            Value::List(
                vec![
                    Value::Other("(1,1),(0,0)".into()),
                    Value::Other("(2,2),(1,1)".into())
                ]
                .into()
            )
        );
        assert_eq!(
            from_text(&Type::INT4_ARRAY, Some("{1,2")),
            Value::Other("{1,2".into()),
            "not an array literal"
        );
    }

    #[test]
    fn what_is_read_as_text() {
        assert!(decodable(&Type::INT4_ARRAY));
        assert!(decodable(&Type::VOID));
        for ty in [
            Type::INT4_RANGE,
            Type::RECORD,
            Type::TS_VECTOR,
            Type::BIT,
            Type::REGCLASS,
            Type::PG_LSN,
            Type::POINT,
        ] {
            assert!(!decodable(&ty), "{ty}");
            assert_eq!(text_cast(&ty), "text");
        }
        assert!(!decodable(&Type::INT4_RANGE_ARRAY));
        assert_eq!(text_cast(&Type::INT4_RANGE_ARRAY), "text[]");
        assert!(decode(&Type::POINT, &[0; 16]).is_err(), "bytes aren't text");
        assert_eq!(
            text_form(Value::List(
                vec![Value::Text("a".into()), Value::Null].into()
            )),
            Value::List(vec![Value::Other("a".into()), Value::Null].into())
        );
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
