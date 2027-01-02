//! Reading and writing `podstage.toml`.
//!
//! A file that does not read as a config of this schema is an error,
//! never the defaults: the defaults hold no sandbox and no game, and the
//! next write would drop every one of them (R-CFG-03). The error names the
//! file, the key and what was expected, never a value from the file.

use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use podstage_proto::{Code, Sid};
use serde_json::{Map, Value};

use crate::error::{Error, Result};
use crate::fsx;
use crate::locks;
use crate::paths::Paths;
use crate::run::Ctx;

use super::schema::{Config, SandboxConfig};
use super::validate::PORT_BASE_DEFAULT;

/// The schema this program reads and writes. A file of another schema is
/// refused before any other key is looked at: a newer program's file
/// would otherwise be refused for a key it added, or rewritten without
/// it.
const SCHEMA: i64 = 1;

/// How long [`update`] waits for another writer.
const LOCK_WAIT: Duration = Duration::from_secs(5);

const SEED_NAME: &str = "sandbox-steam";
const SEED_RESOLUTION: &str = "1080p60";

/// The config as the file says, defaults where it is silent, settled and
/// validated. No file: the defaults, plus the seed sandbox
/// `sandbox-steam` and `host.close_desktop_steam` off unless an old
/// `config.toml` exists; nothing is written.
/// A file that does not parse, has an unknown key, a value of another
/// type, another `schema`, or fails [`Config::validate_for`] is
/// `Code::ConfigInvalid` with the file in `path` and the key in `fields`;
/// a file that cannot be read is `Code::Internal`.
pub fn load(ctx: &Ctx) -> Result<Config> {
    read(ctx).map(|(cfg, _)| cfg)
}

/// The only writer of the file. Takes `podstage.toml.lock` (waits 5 s,
/// then `Code::Busy`), reads the file fresh under it, runs `f` on it,
/// settles and validates the result and writes it with
/// `fsx::write_atomic`; returns what `f` returned. Nothing is written when
/// the file is refused (`f` is not called), when `f` fails, or when the
/// result fails [`Config::validate_for`] (`Code::Invalid` with `fields`).
/// Content equal to the file is not written again.
///
/// `f` runs under the lock: a slow `f` makes every other writer answer
/// busy after 5 s, so callers do slow work before or after, never inside.
/// Not reentrant: an update inside `f` waits out the 5 s and fails busy.
/// The file is rewritten from the typed model: comments and a hand-made
/// key order do not survive an update.
pub fn update<T>(ctx: &Ctx, f: impl FnOnce(&mut Config) -> Result<T>) -> Result<T> {
    let path = ctx.paths.config_file();
    let _lock = locks::file_lock_ranked(&lock_path(&path), LOCK_WAIT, locks::Rank::ConfigFile)?;
    let (mut cfg, before) = read(ctx)?;
    let out = f(&mut cfg)?;
    cfg.settle();
    cfg.validate_for(&ctx.paths)?;
    let text = render(&cfg)?;
    if before.as_deref() != Some(text.as_bytes()) {
        fsx::write_atomic(&path, text.as_bytes())?;
    }
    Ok(out)
}

/// True while the config file of 0.10 and older exists. Only its
/// directory entry is looked at; the file is never opened. A look that
/// fails for another reason than a missing file counts as present: no
/// seed beside an install that cannot be seen.
pub fn old_config_present(ctx: &Ctx) -> bool {
    match fs::symlink_metadata(ctx.paths.old_config_file()) {
        Ok(_) => true,
        Err(e) => e.kind() != io::ErrorKind::NotFound,
    }
}

/// Changes whenever what [`load`] answers can change: a 64-bit FNV-1a hash
/// of the file's bytes; without a file, whether the old config exists
/// (it decides the seed); a file that cannot be read has a value of its
/// own. A hash, not mtime and size: two writes within one timestamp tick
/// that keep the size (a port 47800 to 47801) leave both equal, and the
/// rename of the next write can reuse the inode number. A change is
/// missed only when two contents collide in 64 bits.
pub fn revision(ctx: &Ctx) -> u64 {
    match fs::read(ctx.paths.config_file()) {
        Ok(bytes) => fnv1a(&bytes),
        Err(e) if e.kind() == io::ErrorKind::NotFound => u64::from(old_config_present(ctx)),
        Err(_) => u64::MAX,
    }
}

/// The config and the bytes it was read from; None for no file.
fn read(ctx: &Ctx) -> Result<(Config, Option<Vec<u8>>)> {
    let path = ctx.paths.config_file();
    match fs::read(&path) {
        Ok(bytes) => Ok((parse(&path, &bytes, &ctx.paths)?, Some(bytes))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok((fresh(ctx)?, None)),
        Err(e) => Err(Error::io("read", &path, &e)),
    }
}

/// The config of an install without `podstage.toml`. A new install, one
/// without an old `config.toml` either, leaves the desktop Steam open: the
/// first write puts `host.close_desktop_steam = false` into the file, since
/// a file without the key closes it.
fn fresh(ctx: &Ctx) -> Result<Config> {
    let mut cfg = Config::default();
    if !old_config_present(ctx) {
        cfg.host.close_desktop_steam = false;
        let name = Sid::parse(SEED_NAME).map_err(|e| Error::new(Code::Internal, e.to_string()))?;
        cfg.sandboxes.push(SandboxConfig {
            resolution: SEED_RESOLUTION.to_owned(),
            ..SandboxConfig::new(name, PORT_BASE_DEFAULT)
        });
    }
    Ok(cfg)
}

/// Settings no build reads any more. A file that holds one loads as if it
/// did not, and the next write drops it: refused as unknown, it would take
/// every other setting with it.
const RETIRED: &[(&str, &str)] = &[("host", "direct_start")];

fn parse(path: &Path, bytes: &[u8], paths: &Paths) -> Result<Config> {
    let text =
        std::str::from_utf8(bytes).map_err(|e| refused(path, None, &format!("not UTF-8: {e}")))?;
    let mut table: toml::Table =
        toml::from_str(text).map_err(|e| refused(path, None, &syntax(text, &e)))?;
    check_schema(path, table.remove("schema"))?;
    for (section, key) in RETIRED {
        if let Some(toml::Value::Table(section)) = table.get_mut(*section) {
            section.remove(*key);
        }
    }
    let mut cfg: Config =
        serde_path_to_error::deserialize(toml::Value::Table(table)).map_err(|e| {
            let message = e.inner().message();
            let key = full_key(&e.path().to_string(), message);
            refused(path, key.as_deref(), &without_value(message))
        })?;
    cfg.settle();
    cfg.validate_for(paths).map_err(|e| {
        Error {
            code: Code::ConfigInvalid,
            detail: format!("{}: {}; {KEPT}", path.display(), e.detail),
            extra: e.extra,
        }
        .with("path", path.to_string_lossy().into_owned())
    })?;
    Ok(cfg)
}

fn check_schema(path: &Path, schema: Option<toml::Value>) -> Result<()> {
    let problem = match schema {
        Some(toml::Value::Integer(SCHEMA)) => return Ok(()),
        Some(toml::Value::Integer(n)) if n > SCHEMA => {
            format!("a newer podstage wrote this file; this version reads only schema {SCHEMA}")
        }
        Some(toml::Value::Integer(_)) => format!("unknown schema, expected {SCHEMA}"),
        Some(other) => format!("invalid type: {}, expected an integer", other.type_str()),
        None => format!("missing; the file starts with schema = {SCHEMA}"),
    };
    Err(refused(path, Some("schema"), &problem))
}

const KEPT: &str = "podstage does not overwrite it";

/// `Code::ConfigInvalid` for the file at `path`, naming `key` when there
/// is one.
fn refused(path: &Path, key: Option<&str>, message: &str) -> Error {
    let at = key.map(|k| format!("{k}: ")).unwrap_or_default();
    let err = Error::new(
        Code::ConfigInvalid,
        format!("{}: {at}{message}; {KEPT}", path.display()),
    )
    .with("path", path.to_string_lossy().into_owned());
    match key {
        Some(key) => {
            let mut fields = Map::new();
            fields.insert(key.to_owned(), Value::String(message.to_owned()));
            err.with("fields", Value::Object(fields))
        }
        None => err,
    }
}

/// The full path of the key an error is about: the path where it was
/// raised (`.` for the top), plus the field serde names in its fixed
/// message for a missing one, which it raises at the table.
fn full_key(at: &str, message: &str) -> Option<String> {
    let missing = message
        .strip_prefix("missing field `")
        .and_then(|rest| rest.strip_suffix('`'));
    match (at, missing) {
        (".", None) => None,
        (".", Some(field)) => Some(field.to_owned()),
        (at, Some(field)) => Some(format!("{at}.{field}")),
        (at, None) => Some(at.to_owned()),
    }
}

/// Messages of the decoder that hold no value from the file: they name a
/// key or a count.
const VALUE_FREE: &[&str] = &[
    "missing field `",
    "unknown field `",
    "duplicate field `",
    "invalid length ",
    "unknown experimental feature `",
];

/// What the ids of proto refuse, as they say it (`invalid game id: "x"`),
/// and what is expected instead.
const ID_RULES: &[(&str, &str)] = &[
    (
        "invalid sandbox name: ",
        "invalid sandbox name, expected 1 to 64 characters of A-Z, a-z, 0-9, _ and -, \
         starting with a letter or digit",
    ),
    (
        "invalid game id: ",
        "invalid game id, expected 1 to 63 characters of a-z, 0-9 and -, \
         starting with a letter or digit",
    ),
];

/// A decoder message with the value it quotes taken out: `invalid type:
/// string "x", expected a sequence` becomes `invalid type: string,
/// expected a sequence`. A message of another shape becomes `invalid
/// value`: one that is not known to be free of values is not passed on.
fn without_value(message: &str) -> String {
    // The expectation is the last ", expected ..."; the value before it
    // may hold that text too.
    let split = |rest: &str| match rest.rfind(", expected ") {
        Some(at) => (rest[..at].to_owned(), rest[at..].to_owned()),
        None => (rest.to_owned(), String::new()),
    };
    for lead in ["invalid type: ", "invalid value: "] {
        if let Some(rest) = message.strip_prefix(lead) {
            // `string "x"`, `integer `5``: the kind ends where the value
            // starts.
            let (unexpected, expected) = split(rest);
            let kind = unexpected.split(['"', '`']).next().unwrap_or_default();
            return format!("{lead}{}{expected}", kind.trim_end());
        }
    }
    if let Some(rest) = message.strip_prefix("unknown variant ") {
        return format!("unknown value{}", split(rest).1);
    }
    if let Some((_, rule)) = ID_RULES.iter().find(|(lead, _)| message.starts_with(lead)) {
        return (*rule).to_owned();
    }
    if VALUE_FREE.iter().any(|lead| message.starts_with(lead)) {
        return message.to_owned();
    }
    "invalid value".to_owned()
}

/// A TOML syntax error with its line and column.
fn syntax(text: &str, e: &toml::de::Error) -> String {
    match e.span() {
        Some(span) => {
            let before = text.get(..span.start).unwrap_or(text);
            let line = before.matches('\n').count() + 1;
            let column = before.rsplit('\n').next().map_or(0, |l| l.chars().count()) + 1;
            format!("line {line}, column {column}: {}", e.message())
        }
        None => e.message().to_owned(),
    }
}

/// The file form: `schema` first, then the config (see the schema module
/// for what is left out).
fn render(cfg: &Config) -> Result<String> {
    let body = toml::to_string(cfg)
        .map_err(|e| Error::new(Code::Internal, format!("cannot write the config: {e}")))?;
    Ok(if body.is_empty() {
        format!("schema = {SCHEMA}\n")
    } else {
        format!("schema = {SCHEMA}\n\n{body}")
    })
}

/// `podstage.toml.lock` beside the file. Never removed: see `locks`.
fn lock_path(file: &Path) -> PathBuf {
    let mut name = OsString::from(file.as_os_str());
    name.push(".lock");
    PathBuf::from(name)
}

fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, b| {
        (hash ^ u64::from(*b)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}
