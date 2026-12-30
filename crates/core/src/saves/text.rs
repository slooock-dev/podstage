//! The text forms 0.10 wrote: UTC stamps and Python reprs in log lines
//! (the bytes of `json.dumps` are `crate::pyjson`'s). A log line that
//! differs in a byte from the reference's breaks nothing in the engine,
//! but the vault is shared with 0.10 and its readers compare names and
//! lines as text.

use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;

/// [`crate::sys::unix_secs`] as the `i64` the stamp writers take: a time
/// before the epoch is 0, one past `i64::MAX` seconds is that.
pub(crate) fn unix_secs_i64(t: SystemTime) -> i64 {
    i64::try_from(crate::sys::unix_secs(t)).unwrap_or(i64::MAX)
}

/// Seconds since the epoch of `t` as a float, Python's `time.time()`.
pub(crate) fn unix_f64(t: SystemTime) -> f64 {
    t.duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

/// Civil date of `days` since 1970-01-01 (proleptic Gregorian).
fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month as u32, day as u32)
}

/// Days since 1970-01-01 of a civil date.
pub(crate) fn days(year: i64, month: u32, day: u32) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let m = i64::from(month);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// `(year, month, day, hour, minute, second)` in UTC of `secs`.
pub(crate) fn fields(secs: i64) -> (i64, u32, u32, i64, i64, i64) {
    let (y, mo, d) = civil(secs.div_euclid(86_400));
    let t = secs.rem_euclid(86_400);
    (y, mo, d, t / 3600, t / 60 % 60, t % 60)
}

/// `%Y-%m-%dT%H:%M:%S` in UTC followed by `offset` (`+00:00` or `+0000`,
/// the two spellings the session files use).
pub(crate) fn iso_utc(secs: i64, offset: &str) -> String {
    let (y, mo, d, h, mi, s) = fields(secs);
    format!("{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{s:02}{offset}")
}

/// `%Y-%m-%dT%H:%M:%SZ`, the stamp of a log line.
pub(crate) fn log_stamp(secs: i64) -> String {
    let (y, mo, d, h, mi, s) = fields(secs);
    format!("{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{s:02}Z")
}

/// `%Y%m%dT%H%M%SZ`, the stamp of a snapshot name.
pub(crate) fn snapshot_stamp(secs: i64) -> String {
    let (y, mo, d, h, mi, s) = fields(secs);
    format!("{y:04}{mo:02}{d:02}T{h:02}{mi:02}{s:02}Z")
}

/// The seconds of a snapshot stamp, None for any other text: exactly
/// `YYYYmmddTHHMMSSZ` of a valid date and time.
pub(crate) fn parse_snapshot_stamp(text: &str) -> Option<i64> {
    let b = text.as_bytes();
    if b.len() != 16 || b[8] != b'T' || b[15] != b'Z' {
        return None;
    }
    let num = |r: std::ops::Range<usize>| -> Option<u32> {
        let part = text.get(r)?;
        part.bytes()
            .all(|c| c.is_ascii_digit())
            .then(|| part.parse().ok())?
    };
    let (year, month, day) = (num(0..4)?, num(4..6)?, num(6..8)?);
    let (hour, minute, second) = (num(9..11)?, num(11..13)?, num(13..15)?);
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let month_days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return None,
    };
    if year == 0 || day == 0 || day > month_days || hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    let d = days(i64::from(year), month, day);
    Some(d * 86_400 + i64::from(hour * 3600 + minute * 60 + second))
}

/// Python's `repr` of a text: single quotes unless the text holds one and
/// no double quote; backslash, the quote, `\n`, `\r`, `\t` and the other
/// control characters escaped.
pub(crate) fn py_repr(s: &str) -> String {
    let quote = if s.contains('\'') && !s.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::with_capacity(s.len() + 2);
    out.push(quote);
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c if (c as u32) < 0x20 || (0x7f..0xa0).contains(&(c as u32)) => {
                out.push_str(&format!("\\x{:02x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

/// Python's `repr` of a JSON value as `json.loads` gives it.
pub(crate) fn py_repr_value(v: &Value) -> String {
    match v {
        Value::Null => "None".to_owned(),
        Value::Bool(true) => "True".to_owned(),
        Value::Bool(false) => "False".to_owned(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => py_repr(s),
        Value::Array(items) => {
            let parts: Vec<String> = items.iter().map(py_repr_value).collect();
            format!("[{}]", parts.join(", "))
        }
        Value::Object(map) => {
            let parts: Vec<String> = map
                .iter()
                .map(|(k, v)| format!("{}: {}", py_repr(k), py_repr_value(v)))
                .collect();
            format!("{{{}}}", parts.join(", "))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_stamps_round_trip() {
        assert_eq!(log_stamp(981_173_106), "2001-02-03T04:05:06Z");
        assert_eq!(snapshot_stamp(981_173_106), "20010203T040506Z");
        assert_eq!(snapshot_stamp(0), "19700101T000000Z");
        assert_eq!(snapshot_stamp(951_782_400), "20000229T000000Z");
        assert_eq!(parse_snapshot_stamp("20010203T040506Z"), Some(981_173_106));
        assert_eq!(parse_snapshot_stamp("20000229T000000Z"), Some(951_782_400));
        for bad in [
            "20010230T000000Z",
            "2001023T0405060Z",
            "copy-by-hand",
            "20010203T240000Z",
        ] {
            assert_eq!(parse_snapshot_stamp(bad), None, "{bad}");
        }
    }

    #[test]
    fn test_python_forms() {
        assert_eq!(py_repr("example-game"), "'example-game'");
        assert_eq!(py_repr("it's"), "\"it's\"");
        assert_eq!(py_repr("a'\"b\n"), "'a\\'\"b\\n'");
        let v: Value = serde_json::json!(["/a", 1, null, true]);
        assert_eq!(py_repr_value(&v), "['/a', 1, None, True]");
    }
}
