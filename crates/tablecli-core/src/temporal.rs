//! Formatting of dates, times and intervals without a date-time crate
//! (ADR 0004). Adapters convert driver-specific epochs and units to the
//! inputs below; output matches `psql` conventions.

/// Microseconds per second.
const USEC_PER_SEC: i64 = 1_000_000;
/// Microseconds per day.
const USEC_PER_DAY: i64 = 86_400 * USEC_PER_SEC;

/// Proleptic Gregorian `(year, month, day)` from days since 1970-01-01
/// (Howard Hinnant's `civil_from_days`).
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

/// `YYYY-MM-DD` (or `YYYY-MM-DD BC`) from days since 1970-01-01.
pub fn format_date(days_since_unix_epoch: i64) -> String {
    let (y, m, d) = civil_from_days(days_since_unix_epoch);
    if y <= 0 {
        // Astronomical year 0 is 1 BC.
        format!("{:04}-{m:02}-{d:02} BC", 1 - y)
    } else {
        format!("{y:04}-{m:02}-{d:02}")
    }
}

/// `HH:MM:SS[.ffffff]` from microseconds since midnight, trailing fractional
/// zeros removed.
pub fn format_time(micros: i64) -> String {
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

/// `YYYY-MM-DD HH:MM:SS[.ffffff]` from microseconds since 1970-01-01 UTC.
/// With `utc`, a `+00` suffix marks the value as a UTC instant.
pub fn format_timestamp(micros_since_unix_epoch: i64, utc: bool) -> String {
    let days = micros_since_unix_epoch.div_euclid(USEC_PER_DAY);
    let rest = micros_since_unix_epoch.rem_euclid(USEC_PER_DAY);
    let date = format_date(days);
    let zone = if utc { "+00" } else { "" };
    match date.strip_suffix(" BC") {
        Some(d) => format!("{d} {}{zone} BC", format_time(rest)),
        None => format!("{date} {}{zone}", format_time(rest)),
    }
}

/// psql-style interval: `1 year 2 mons 3 days 04:05:06`.
pub fn format_interval(months: i32, days: i32, micros: i64) -> String {
    let unit = |n: i32, one: &str, many: &str| {
        format!("{n} {}", if n.unsigned_abs() == 1 { one } else { many })
    };
    let mut parts = Vec::new();
    let (years, mons) = (months / 12, months % 12);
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
        parts.push(format!("{sign}{}", format_time(micros.saturating_abs())));
    }
    parts.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates() {
        assert_eq!(format_date(0), "1970-01-01");
        assert_eq!(format_date(20_401), "2025-11-09");
        assert_eq!(format_date(-719_162), "0001-01-01");
        assert_eq!(format_date(-719_163), "0001-12-31 BC");
        assert_eq!(format_date(11_016), "2000-02-29");
    }

    #[test]
    fn times_and_timestamps() {
        assert_eq!(format_time(3_723_000_000), "01:02:03");
        assert_eq!(format_time(1_500_000), "00:00:01.5");
        assert_eq!(format_timestamp(0, false), "1970-01-01 00:00:00");
        assert_eq!(format_timestamp(-1, true), "1969-12-31 23:59:59.999999+00");
    }

    #[test]
    fn intervals() {
        let micros = 4 * 3_600_000_000 + 5 * 60_000_000 + 6_000_000;
        assert_eq!(
            format_interval(14, 3, micros),
            "1 year 2 mons 3 days 04:05:06"
        );
        assert_eq!(format_interval(0, 0, 0), "00:00:00");
        assert_eq!(
            format_interval(-1, -1, -1_000_000),
            "-1 mon -1 day -00:00:01"
        );
    }
}
