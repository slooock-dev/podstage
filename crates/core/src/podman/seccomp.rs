//! The seccomp profile of a session container (R-RUN-17): podman's
//! default with `kcmp(2)` allowed and nothing else changed.
//!
//! The stream server inside needs `kcmp`; podman's default allows it only
//! with CAP_SYS_PTRACE, and that capability cannot be granted: bubblewrap,
//! which every Steam and Proton start goes through, refuses to run with a
//! capability it did not expect. The profile is derived anew at each
//! start, so a podman update of its default carries over, and written
//! only when its content changes, through a temp sibling and a rename: a
//! `podman run` reading it at that moment sees the old or the new file.
//!
//! The text is the one 0.10 wrote: JSON with sorted keys, `", "` and
//! `": "` as separators and every character outside printable ASCII
//! escaped (Python's `json.dumps(sort_keys=True)`). The recordings under
//! `tests/golden/seccomp` pin it byte for byte.
//!
//! Without podman's default no profile can be derived, and the start is
//! refused: podman's default as it is would gate `kcmp`, and the stream
//! server's frame import cache would fall back to comparing inodes,
//! silently. podman reads the default where podman runs. A local podman
//! shares this file system, so a named file that is not here refuses. A
//! remote service (podman-remote, as in the control container) reads the
//! host's file, which this file system need not hold: its path is taken
//! as named and the bytes come through the service, from a throwaway
//! container of the session image that binds the file read-only. The
//! derived file's path holds on either side: the control container mounts
//! the data folder at its host path.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use podstage_proto::Code;
use serde::Deserialize;
use serde_json::{Map, Value};

use super::calls::{answer, decode};
use crate::error::{Error, Result};
use crate::fsx;
use crate::run::{Cmd, Ctx};

/// podman's built-in location, used when `podman info` names none.
const FALLBACK: &str = "/usr/share/containers/seccomp.json";

const INFO_TIMEOUT: Duration = Duration::from_secs(15);

/// Where the throwaway container of a remote read sees podman's default.
const REMOTE_TARGET: &str = "/run/podstage-seccomp-default.json";

/// What the remote read waits: a container start and one `cat`.
const READ_TIMEOUT: Duration = Duration::from_secs(30);

/// Writes the derived profile to `data_dir/setup/seccomp-kcmp.json` and
/// returns that path, for `--security-opt seccomp=<path>`. podman's
/// default is the file `podman info` names (containers.conf can point
/// elsewhere), else `/usr/share/containers/seccomp.json`, below `root`
/// (the folder the host's `/usr` lies below) for a local podman; a remote
/// service's is read through it (module doc). Errors: `Code::NoAnswer`
/// when podman is silent; no default profile, one that is no JSON or not
/// shaped as a profile, and a failed write. A refusal leaves the derived
/// file as it was.
///
/// With the path comes podman's cgroup manager as the same `podman info`
/// names it: a session start asks podman once for both.
pub fn profile_and_manager(ctx: &Ctx, root: &Path) -> Result<(PathBuf, Option<String>)> {
    let (source, bytes, manager) = default_profile(ctx, root)?;
    let invalid = |why: String| {
        Error::new(
            Code::Internal,
            format!("podman's seccomp profile {} {why}", source.display()),
        )
        .with("path", source.to_string_lossy().into_owned())
    };
    let parsed: Value =
        serde_json::from_slice(&bytes).map_err(|e| invalid(format!("is no JSON: {e}")))?;
    let derived = allow_kcmp(parsed).map_err(|why| invalid(why.to_owned()))?;
    let mut text = String::new();
    write_value(&derived, &mut text);
    let path = ctx.paths.data_dir.join("setup").join("seccomp-kcmp.json");
    fsx::write_if_changed(&path, text.as_bytes())?;
    Ok((path, manager))
}

/// The default profile podman applies, asked for rather than assumed:
/// its path and its bytes, with podman's cgroup manager. A local podman's
/// is read here, a remote service's through the service ([`read_remote`]).
fn default_profile(ctx: &Ctx, root: &Path) -> Result<(PathBuf, Vec<u8>, Option<String>)> {
    let cmd = Cmd::new("podman")
        .args(["info", "--format", "json"])
        .timeout(INFO_TIMEOUT);
    let info: Info = decode(&cmd, &answer(ctx, &cmd)?)?;
    let host = info.host.unwrap_or_default();
    let manager = host.cgroup_manager;
    let named = host
        .security
        .and_then(|s| s.seccomp_profile_path)
        .filter(|p| !p.is_empty())
        .map(PathBuf::from);
    if host.service_is_remote {
        let source = named.unwrap_or_else(|| PathBuf::from(FALLBACK));
        let bytes = read_remote(ctx, &source)?;
        return Ok((source, bytes, manager));
    }
    let fallback = root.join(FALLBACK.trim_start_matches('/'));
    let source = named
        .into_iter()
        .chain([fallback.clone()])
        .find(|p| p.is_file())
        .ok_or_else(|| {
            Error::new(
                Code::Internal,
                format!(
                    "podman names no seccomp profile that exists, and {} does not exist",
                    fallback.display()
                ),
            )
        })?;
    let bytes = fs::read(&source).map_err(|e| Error::io("read", &source, &e))?;
    Ok((source, bytes, manager))
}

/// The bytes of `source` on the remote service's side: `podman run` of the
/// session image (which a start has checked to exist; never pulled), no
/// network, `source` bound read-only and printed by `cat`. A file the
/// service cannot bind or read refuses with podman's words; a path a bind
/// cannot spell (relative, not UTF-8, holding `:`) refuses before any
/// container runs.
fn read_remote(ctx: &Ctx, source: &Path) -> Result<Vec<u8>> {
    let spelled = source
        .to_str()
        .filter(|s| s.starts_with('/') && !s.contains(':'))
        .ok_or_else(|| {
            Error::new(
                Code::Invalid,
                format!(
                    "podman's service names the seccomp profile {}, which a bind cannot carry",
                    source.display()
                ),
            )
        })?;
    let cmd = Cmd::new("podman")
        .args([
            "run",
            "--rm",
            "--pull=never",
            "--network=none",
            "--security-opt",
            "label=disable",
            "--volume",
        ])
        .arg(format!("{spelled}:{REMOTE_TARGET}:ro"))
        .args(["--entrypoint", "cat"])
        .arg(ctx.paths.session_image())
        .arg(REMOTE_TARGET)
        .timeout(READ_TIMEOUT);
    match answer(ctx, &cmd) {
        Ok(out) => Ok(out.into_bytes()),
        Err(mut e) => {
            e.detail = format!(
                "podman's service names the seccomp profile {spelled} and does not read it: {}",
                e.detail
            );
            Err(e.with("path", spelled.to_owned()))
        }
    }
}

/// `profile` with `kcmp` removed from every rule, a rule left without
/// names dropped (an empty `names` list is invalid), and one rule allowing
/// `kcmp` appended. A rule with the legacy single `name` and no `names`
/// stays as it is (dropped only when it names `kcmp`): dropped, the calls
/// it allows would be denied in the container. Everything else stays as
/// it is.
fn allow_kcmp(mut profile: Value) -> std::result::Result<Value, &'static str> {
    let Value::Object(map) = &mut profile else {
        return Err("is no JSON object");
    };
    let rules = match map.remove("syscalls") {
        None => Vec::new(),
        Some(Value::Array(rules)) => rules,
        Some(_) => return Err("has a \"syscalls\" that is no list"),
    };
    let mut kept = Vec::with_capacity(rules.len() + 1);
    for rule in rules {
        let Value::Object(mut rule) = rule else {
            return Err("has a syscall rule that is no object");
        };
        if !rule.contains_key("names")
            && let Some(name) = rule.get("name")
        {
            if name.as_str() != Some("kcmp") {
                kept.push(Value::Object(rule));
            }
            continue;
        }
        let names = match rule.remove("names") {
            None => Vec::new(),
            Some(Value::Array(names)) => names,
            Some(_) => return Err("has a syscall rule whose \"names\" is no list"),
        };
        let names: Vec<Value> = names
            .into_iter()
            .filter(|n| n.as_str() != Some("kcmp"))
            .collect();
        if !names.is_empty() {
            rule.insert("names".into(), Value::Array(names));
            kept.push(Value::Object(rule));
        }
    }
    let mut allow = Map::new();
    allow.insert("names".into(), Value::Array(vec![Value::from("kcmp")]));
    allow.insert("action".into(), Value::from("SCMP_ACT_ALLOW"));
    kept.push(Value::Object(allow));
    map.insert("syscalls".into(), Value::Array(kept));
    Ok(profile)
}

/// Appends `v` as `json.dumps(v, sort_keys=True)` writes it. An integer
/// past the 64-bit range is read as a float by serde_json and written as
/// one; podman's profiles hold none.
fn write_value(v: &Value, out: &mut String) {
    match v {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => match (n.as_i64(), n.as_u64(), n.as_f64()) {
            (Some(i), _, _) => out.push_str(&i.to_string()),
            (None, Some(u), _) => out.push_str(&u.to_string()),
            (None, None, Some(f)) => write_float(f, out),
            (None, None, None) => out.push_str(&n.to_string()),
        },
        Value::String(s) => write_string(s, out),
        Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                write_value(item, out);
            }
            out.push(']');
        }
        Value::Object(map) => {
            // Code point order, as Python sorts str keys; UTF-8 byte order
            // is the same order.
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            out.push('{');
            for (i, key) in keys.into_iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                write_string(key, out);
                out.push_str(": ");
                if let Some(value) = map.get(key) {
                    write_value(value, out);
                }
            }
            out.push('}');
        }
    }
}

/// A JSON string with Python's ASCII escapes: `\"`, `\\`, `\b`, `\f`,
/// `\n`, `\r`, `\t`, and `\uXXXX` (lowercase, surrogate pairs past the
/// BMP) for every other character outside space to `~`.
fn write_string(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            ' '..='~' => out.push(c),
            _ => {
                let mut units = [0u16; 2];
                for unit in c.encode_utf16(&mut units) {
                    out.push_str(&format!("\\u{unit:04x}"));
                }
            }
        }
    }
    out.push('"');
}

/// A float as Python's `repr`: the shortest digits that read back, fixed
/// notation while the decimal exponent lies in -4 < e <= 16 (with `.0`
/// for a whole number), else `d.ddde+XX`.
fn write_float(f: f64, out: &mut String) {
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
    out.push_str(sign);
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
}

/// The part of `podman info --format json` read here.
#[derive(Deserialize)]
struct Info {
    host: Option<Host>,
}

#[derive(Deserialize, Default)]
struct Host {
    /// podman-remote: files the service reads lie on its side.
    #[serde(rename = "serviceIsRemote", default)]
    service_is_remote: bool,
    security: Option<Security>,
    #[serde(rename = "cgroupManager")]
    cgroup_manager: Option<String>,
}

#[derive(Deserialize)]
struct Security {
    #[serde(rename = "seccompProfilePath")]
    seccomp_profile_path: Option<String>,
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{write_float, write_value};

    fn py(v: serde_json::Value) -> String {
        let mut out = String::new();
        write_value(&v, &mut out);
        out
    }

    fn float(f: f64) -> String {
        let mut out = String::new();
        write_float(f, &mut out);
        out
    }

    #[test]
    fn test_python_json_text() {
        podstage_testkit::covers!("R-RUN-17");
        assert_eq!(
            py(json!({"b": [1, -2, true, null], "a": {}, "c": []})),
            r#"{"a": {}, "b": [1, -2, true, null], "c": []}"#
        );
        assert_eq!(
            py(json!("tab\t \"q\" \\ \u{7f} \u{e9} \u{1F600} \u{1}")),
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
            assert_eq!(float(f), want, "{f:e}");
        }
    }
}
