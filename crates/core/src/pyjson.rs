//! The bytes of Python's `json.dumps`, as 0.10 wrote the vault files and
//! the seccomp profile: `ensure_ascii` always, `indent=1` or the default
//! one-line separators. A file that differs in a byte from the
//! reference's breaks no reader here, but the vault is shared with 0.10,
//! whose readers compare its files as text; the recordings under
//! `tests/golden` pin both.
//!
//! Key order is the serialisation's: a struct's field order, a
//! `serde_json::Value`'s map sorted by key (code point order, as Python
//! sorts str keys). That map sorts only while serde_json's
//! `preserve_order` feature is off in the whole build; on, every sorted
//! writer here keeps insertion order instead, silently but for the
//! recordings.

use serde::Serialize;
use serde_json::ser::{Formatter, PrettyFormatter, Serializer};

/// `json.dumps(value, indent=1, sort_keys=True)`: the bytes of
/// `state.json`, no trailing LF.
pub(crate) fn json_indent1<T: Serialize>(value: &T) -> serde_json::Result<Vec<u8>> {
    let value = serde_json::to_value(value)?; // a Value's map sorts its keys
    let mut out = Vec::new();
    value.serialize(&mut Serializer::with_formatter(
        &mut out,
        PrettyFormatter::with_indent(b" "),
    ))?;
    Ok(ascii_only(out))
}

/// `json.dumps(value, indent=1)`: keys in the order of `value`'s
/// serialisation (a struct's field order), no trailing LF. The bytes of
/// `pairs.json` before its LF.
pub(crate) fn json_indent1_ordered<T: Serialize>(value: &T) -> serde_json::Result<Vec<u8>> {
    let mut out = Vec::new();
    value.serialize(&mut Serializer::with_formatter(
        &mut out,
        PrettyFormatter::with_indent(b" "),
    ))?;
    Ok(ascii_only(out))
}

/// `json.dumps(value)`: one line, `", "` and `": "` between items, keys
/// in the order of `value`'s serialisation, a float as Python's `repr`.
pub(crate) fn json_compact<T: Serialize>(value: &T) -> serde_json::Result<Vec<u8>> {
    let mut out = Vec::new();
    value.serialize(&mut Serializer::with_formatter(&mut out, PythonCompact))?;
    Ok(ascii_only(out))
}

/// Python's default separators on one line, its float `repr`.
struct PythonCompact;

impl Formatter for PythonCompact {
    fn begin_array_value<W: ?Sized + std::io::Write>(
        &mut self,
        writer: &mut W,
        first: bool,
    ) -> std::io::Result<()> {
        if first {
            Ok(())
        } else {
            writer.write_all(b", ")
        }
    }

    fn begin_object_key<W: ?Sized + std::io::Write>(
        &mut self,
        writer: &mut W,
        first: bool,
    ) -> std::io::Result<()> {
        if first {
            Ok(())
        } else {
            writer.write_all(b", ")
        }
    }

    fn begin_object_value<W: ?Sized + std::io::Write>(
        &mut self,
        writer: &mut W,
    ) -> std::io::Result<()> {
        writer.write_all(b": ")
    }

    /// serde_json hands a finite value only (NaN and infinity are `null`).
    fn write_f64<W: ?Sized + std::io::Write>(
        &mut self,
        writer: &mut W,
        value: f64,
    ) -> std::io::Result<()> {
        writer.write_all(py_float(value).as_bytes())
    }
}

/// A float as Python's `repr`: the shortest digits that read back, fixed
/// notation while the decimal exponent lies in -4 < e <= 16 (with `.0`
/// for a whole number), else `d.ddde+XX`.
fn py_float(f: f64) -> String {
    // Rust's `{:e}` gives the same shortest digits: `-1.5e-7`, `1e16`.
    let sci = format!("{f:e}");
    let (mantissa, exp) = sci.split_once('e').unwrap_or((&sci, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    let (sign, mantissa) = match mantissa.strip_prefix('-') {
        Some(m) => ("-", m),
        None => ("", mantissa),
    };
    let digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    let point = exp + 1;
    let mut out = String::from(sign);
    if -4 < point && point <= 16 {
        let len = i32::try_from(digits.len()).unwrap_or(i32::MAX);
        if point <= 0 {
            out.push_str("0.");
            out.push_str(&"0".repeat(point.unsigned_abs() as usize));
            out.push_str(&digits);
        } else if point >= len {
            out.push_str(&digits);
            out.push_str(&"0".repeat((point - len) as usize));
            out.push_str(".0");
        } else {
            let (whole, frac) = digits.split_at(point as usize);
            out.push_str(whole);
            out.push('.');
            out.push_str(frac);
        }
    } else {
        let (first, rest) = digits.split_at(1.min(digits.len()));
        out.push_str(first);
        if !rest.is_empty() {
            out.push('.');
            out.push_str(rest);
        }
        let e = point - 1;
        out.push_str(&format!("e{}{:02}", if e < 0 { '-' } else { '+' }, e.abs()));
    }
    out
}

/// `ensure_ascii`: every character outside space to `~` as `\uXXXX`
/// (lower-case hex, a surrogate pair above the BMP). serde_json escapes
/// `"`, `\`, `\b`, `\f`, `\n`, `\r`, `\t` and the other control
/// characters (`\u00xx`) as Python does; outside strings the output holds
/// ASCII only, so the whole text can be rewritten.
fn ascii_only(bytes: Vec<u8>) -> Vec<u8> {
    let Ok(text) = String::from_utf8(bytes) else {
        return Vec::new(); // serde_json writes UTF-8 only
    };
    if text.bytes().all(|b| b != 0x7f && b < 0x80) {
        return text.into_bytes();
    }
    let mut out = String::with_capacity(text.len() + 16);
    for c in text.chars() {
        if c.is_ascii() && c != '\x7f' {
            out.push(c);
        } else {
            let mut units = [0u16; 2];
            for unit in c.encode_utf16(&mut units) {
                out.push_str(&format!("\\u{unit:04x}"));
            }
        }
    }
    out.into_bytes()
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn compact(v: &Value) -> String {
        String::from_utf8(json_compact(v).unwrap()).unwrap()
    }

    #[test]
    fn test_python_json_text() {
        podstage_testkit::covers!("R-RUN-17");
        let v = json!({"b": [1, "ä"], "a": 1.5});
        assert_eq!(compact(&v), r#"{"a": 1.5, "b": [1, "\u00e4"]}"#);
        assert_eq!(
            json_indent1(&v).unwrap(),
            b"{\n \"a\": 1.5,\n \"b\": [\n  1,\n  \"\\u00e4\"\n ]\n}"
        );
        assert_eq!(
            compact(&json!({"b": [1, -2, true, null], "a": {}, "c": []})),
            r#"{"a": {}, "b": [1, -2, true, null], "c": []}"#
        );
        assert_eq!(
            compact(&json!("tab\t \"q\" \\ \u{7f} \u{e9} \u{1F600} \u{1}")),
            r#""tab\t \"q\" \\ \u007f \u00e9 \ud83d\ude00 \u0001""#
        );
        // repr(float) for the values Python spells differently from Rust.
        let cases = [
            (0.0, "0.0"),
            (-0.0, "-0.0"),
            (1.0, "1.0"),
            (1.5, "1.5"),
            (0.0001, "0.0001"),
            (0.00001, "1e-05"),
            (1.5e-7, "1.5e-07"),
            (123456789.125, "123456789.125"),
            (1e15, "1000000000000000.0"),
            (1e16, "1e+16"),
            (1.25e100, "1.25e+100"),
            (-2.5e-300, "-2.5e-300"),
        ];
        for (f, want) in cases {
            assert_eq!(py_float(f), want, "{f:e}");
            assert_eq!(compact(&json!([f])), format!("[{want}]"), "{f:e}");
        }
    }
}
