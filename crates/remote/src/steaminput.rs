//! The Steam Input layout of the client's shortcut on the Deck: the right
//! trackpad as a mouse whose click is a left click.
//!
//! Steam takes a game's layout from `configset_controller_neptune.vdf` in
//! `steamapps/common/Steam Controller Configs/<account>/config/`: under
//! `controller_config` one entry per game, a non-Steam shortcut keyed by its
//! name in lower case, `"template"` naming a file in
//! `controller_base/templates/`. Valve's "Gamepad with Mouse Trackpad"
//! ([`SOURCE`]) moves the pointer with the right trackpad but binds its
//! click to R3; [`TEMPLATE`] is that file with this one binding turned into
//! a left click, derived from the installed copy at each write. No Valve
//! file is shipped.
//!
//! Steam keeps the layouts in memory and may write them back on exit, so
//! [`write`] refuses while Steam runs, as the shortcut write does. Only the
//! client's entry changes; the rest of the file stays byte-identical. A
//! layout the user made in Steam (an entry with more than a `template`) is
//! kept.

use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use podstage_core::run::Runner;

use crate::setup::{install_bytes, steam_running};
use crate::shortcut::BACKUP_SUFFIX;

pub const SOURCE: &str = "controller_neptune_gamepad+mouse.vdf";
pub const TEMPLATE: &str = "controller_neptune_podstage.vdf";
pub const CONFIGSET: &str = "configset_controller_neptune.vdf";

const R3: &str = "\"xinput_button JOYSTICK_RIGHT\"";
const LEFT_CLICK: &str = "\"mouse_button LEFT\"";
/// Deepest object nesting read: a hostile file stays off the end of the
/// stack.
const MAX_DEPTH: usize = 32;

/// What [`write`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    Added,
    Updated,
    Unchanged,
    /// A layout of the user's own stays.
    Kept,
}

struct Token {
    /// Without the quotes, escapes as written.
    text: String,
    start: usize,
    end: usize,
    quoted: bool,
}

/// One key of an object; `start..end` spans its value: the quoted string,
/// or the object from `{` to `}` inclusive.
struct Entry {
    key: String,
    start: usize,
    end: usize,
    children: Option<Vec<Entry>>,
    value: String,
}

/// KeyValues text: quoted strings, braces, `//` comments and whitespace; a
/// byte order mark only at the start. Any other byte (unquoted tokens,
/// conditionals) fails.
fn tokens(text: &str) -> Result<Vec<Token>, String> {
    let bytes = text.as_bytes();
    let mut pos = if text.starts_with('\u{feff}') { 3 } else { 0 };
    let mut out = Vec::new();
    while let Some(&b) = bytes.get(pos) {
        match b {
            b' ' | b'\t' | b'\r' | b'\n' => pos += 1,
            b'/' if bytes.get(pos + 1) == Some(&b'/') => {
                while bytes.get(pos).is_some_and(|&c| c != b'\n') {
                    pos += 1;
                }
            }
            b'{' | b'}' => {
                out.push(Token {
                    text: (b as char).to_string(),
                    start: pos,
                    end: pos + 1,
                    quoted: false,
                });
                pos += 1;
            }
            b'"' => {
                let start = pos;
                pos += 1;
                loop {
                    match bytes.get(pos) {
                        None => return Err(format!("unterminated string at offset {start}")),
                        Some(b'\\') => pos += 2,
                        Some(b'"') => break,
                        Some(_) => pos += 1,
                    }
                }
                let inner = text.get(start + 1..pos).unwrap_or_default();
                out.push(Token {
                    text: inner.to_owned(),
                    start,
                    end: pos + 1,
                    quoted: true,
                });
                pos += 1;
            }
            _ => return Err(format!("unexpected text at offset {pos}")),
        }
    }
    Ok(out)
}

/// The entries of the top object `root_key` and the offset of its closing
/// brace.
fn parse(text: &str, root_key: &str) -> Result<(Vec<Entry>, usize), String> {
    let toks = tokens(text)?;
    match toks.first() {
        Some(t) if t.quoted && t.text.eq_ignore_ascii_case(root_key) => {}
        _ => return Err(format!("no \"{root_key}\" at the top")),
    }
    let (entries, next, closing) = object(&toks, 1, 0)?;
    if next != toks.len() {
        return Err("data after the top object".to_owned());
    }
    Ok((entries, closing))
}

/// `(entries, next token, offset of the closing brace)` of the object that
/// opens at `toks[pos]`.
fn object(
    toks: &[Token],
    mut pos: usize,
    depth: usize,
) -> Result<(Vec<Entry>, usize, usize), String> {
    let opens = toks.get(pos).is_some_and(|t| !t.quoted && t.text == "{");
    if depth > MAX_DEPTH || !opens {
        return Err("object expected".to_owned());
    }
    pos += 1;
    let mut entries = Vec::new();
    loop {
        let Some(key) = toks.get(pos) else {
            return Err("truncated".to_owned());
        };
        if !key.quoted && key.text == "}" {
            return Ok((entries, pos + 1, key.start));
        }
        let Some(value) = toks.get(pos + 1).filter(|_| key.quoted) else {
            return Err("key expected".to_owned());
        };
        if value.quoted {
            entries.push(Entry {
                key: key.text.clone(),
                start: value.start,
                end: value.end,
                children: None,
                value: value.text.clone(),
            });
            pos += 2;
        } else if value.text == "{" {
            let (children, next, closing) = object(toks, pos + 1, depth + 1)?;
            entries.push(Entry {
                key: key.text.clone(),
                start: value.start,
                end: closing + 1,
                children: Some(children),
                value: String::new(),
            });
            pos = next;
        } else {
            return Err("value expected".to_owned());
        }
    }
}

fn is(entry: &Entry, key: &str) -> bool {
    entry.key.eq_ignore_ascii_case(key)
}

/// The layout file of `account` (the `userdata` folder name) in the Steam
/// install `root`.
pub fn configset(root: &Path, account: &str) -> PathBuf {
    root.join("steamapps/common/Steam Controller Configs")
        .join(account)
        .join("config")
        .join(CONFIGSET)
}

/// Valve's [`SOURCE`] with the right trackpad's click as a left click.
/// Refused unless there is exactly one `absolute_mouse` group, a preset
/// binds it to the right trackpad, and its one click binding is R3: a
/// changed template is not guessed at.
pub fn derive(text: &str) -> Result<String, String> {
    let (entries, _) = parse(text, "controller_mappings")?;
    let mouse: Vec<&Entry> = entries
        .iter()
        .filter(|e| is(e, "group"))
        .filter(|e| {
            e.children.as_ref().is_some_and(|c| {
                c.iter()
                    .any(|m| is(m, "mode") && m.value == "absolute_mouse")
            })
        })
        .collect();
    let [group] = mouse.as_slice() else {
        return Err(format!("{} absolute_mouse groups, expected 1", mouse.len()));
    };
    let children = group.children.as_deref().unwrap_or_default();
    let gid = children
        .iter()
        .find(|c| is(c, "id"))
        .map(|c| c.value.as_str())
        .unwrap_or_default();
    let on_right = entries
        .iter()
        .filter(|p| is(p, "preset"))
        .flat_map(|p| p.children.iter().flatten())
        .filter(|s| is(s, "group_source_bindings"))
        .flat_map(|s| s.children.iter().flatten())
        .any(|b| b.key == gid && b.value == "right_trackpad active");
    if gid.is_empty() || !on_right {
        return Err("the absolute_mouse group is not the right trackpad's".to_owned());
    }
    let span = text.get(group.start..group.end).unwrap_or_default();
    let found = r3_bindings(span);
    let [at] = found.as_slice() else {
        return Err(format!(
            "{} R3 bindings in the trackpad group, expected 1",
            found.len()
        ));
    };
    let from = group.start + at;
    let rest = text.get(from..).unwrap_or_default();
    Ok(format!(
        "{}{LEFT_CLICK}{}",
        text.get(..from).unwrap_or_default(),
        rest.get(R3.len()..).unwrap_or_default()
    ))
}

/// Offsets in `span` of every R3 value that follows a `"binding"` key.
fn r3_bindings(span: &str) -> Vec<usize> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(i) = span.get(from..).and_then(|s| s.find("\"binding\"")) {
        let after = from + i + "\"binding\"".len();
        let rest = span.get(after..).unwrap_or_default();
        let value = after + (rest.len() - rest.trim_start().len());
        let gap = value > after;
        if gap && span.get(value..).is_some_and(|s| s.starts_with(R3)) {
            out.push(value);
        }
        from = after;
    }
    out
}

/// Writes [`TEMPLATE`] beside Valve's templates when it differs.
fn template(root: &Path) -> Result<(), String> {
    let templates = root.join("controller_base/templates");
    let src = templates.join(SOURCE);
    let text = match fs::read(&src) {
        Ok(bytes) => {
            String::from_utf8(bytes).map_err(|_| format!("{}: not text", src.display()))?
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Err(format!("{}: not found", src.display()));
        }
        Err(e) => return Err(format!("{}: {e}", src.display())),
    };
    let made = derive(&text).map_err(|e| format!("{}: unexpected layout ({e})", src.display()))?;
    let dst = templates.join(TEMPLATE);
    if fs::symlink_metadata(&dst).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(format!("{}: is a link, left untouched", dst.display()));
    }
    install_bytes(&dst, made.as_bytes(), 0o644)
        .map(drop)
        .map_err(|e| format!("{}: {e}", dst.display()))
}

fn entry_text(name: &str, nl: &str) -> String {
    format!("\"{name}\"{nl}\t{{{nl}\t\t\"template\"\t\t\"{TEMPLATE}\"{nl}\t}}")
}

/// `(result, new text)`: the entry `name` in `text` set to [`TEMPLATE`].
fn updated(text: &str, name: &str) -> Result<(Layout, String), String> {
    let (entries, closing) = parse(text, "controller_config")?;
    let ours: Vec<&Entry> = entries.iter().filter(|e| is(e, name)).collect();
    let head = text.get(..closing).unwrap_or_default();
    let tail = text.get(closing..).unwrap_or_default();
    let entry = match ours.as_slice() {
        [] => {
            // The file's own line ends.
            let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
            let lead = if head.ends_with('\n') { "" } else { nl };
            let added = format!("{head}{lead}\t{}{nl}{tail}", entry_text(name, nl));
            return Ok((Layout::Added, added));
        }
        [one] => *one,
        more => return Err(format!("{} entries \"{name}\"", more.len())),
    };
    let Some(children) = &entry.children else {
        return Err(format!("\"{name}\" is not an object"));
    };
    let [template] = children.as_slice() else {
        return Ok((Layout::Kept, text.to_owned()));
    };
    if !is(template, "template") || template.children.is_some() {
        return Ok((Layout::Kept, text.to_owned()));
    }
    if template.value == TEMPLATE {
        return Ok((Layout::Unchanged, text.to_owned()));
    }
    let new = format!(
        "{}\"{TEMPLATE}\"{}",
        text.get(..template.start).unwrap_or_default(),
        text.get(template.end..).unwrap_or_default()
    );
    Ok((Layout::Updated, new))
}

/// Points the layout of the shortcut `name` of `account` in the Steam
/// install `root` at [`TEMPLATE`].
///
/// Refuses, the layout file as it was, while Steam runs (or cannot be told
/// closed), when Valve's template is missing or changed shape, when the
/// file is a link, is not UTF-8 or does not parse, or holds the entry twice
/// or as a string. The first change backs the file up once. An entry
/// already ours derives the template again, so a template a Steam update
/// removed comes back.
pub fn write(
    runner: &dyn Runner,
    root: &Path,
    account: &str,
    name: &str,
) -> Result<Layout, String> {
    let name = name.to_lowercase();
    if steam_running(runner) {
        return Err("Steam is running; it would overwrite the layout on exit".to_owned());
    }
    let path = configset(root, account);
    let shown = path.display();
    if fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(format!("{shown}: is a link, left untouched"));
    }
    let raw = match fs::read(&path) {
        Ok(bytes) => Some(bytes),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(format!("{shown}: {e}")),
    };
    let (result, text) = match raw.as_deref() {
        Some(bytes) if !bytes.is_empty() => {
            let text = std::str::from_utf8(bytes)
                .map_err(|_| format!("{shown}: not a layout file (not UTF-8), left untouched"))?;
            updated(text, &name)
                .map_err(|e| format!("{shown}: not a layout file ({e}), left untouched"))?
        }
        _ => (
            Layout::Added,
            format!(
                "\"controller_config\"\n{{\n\t{}\n}}\n",
                entry_text(&name, "\n")
            ),
        ),
    };
    match result {
        Layout::Kept => return Ok(result),
        Layout::Unchanged => return template(root).map(|()| result),
        Layout::Added | Layout::Updated => template(root)?,
    }
    let dir = path.parent().unwrap_or(root);
    fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mode = fs::metadata(&path)
        .map(|m| m.permissions().mode() & 0o7777)
        .unwrap_or(0o644);
    let backup = path.with_file_name(format!("{CONFIGSET}{BACKUP_SUFFIX}"));
    if let Some(raw) = raw.as_deref().filter(|r| !r.is_empty())
        && !backup.exists()
    {
        install_bytes(&backup, raw, mode).map_err(|e| format!("{}: {e}", backup.display()))?;
    }
    install_bytes(&path, text.as_bytes(), mode).map_err(|e| format!("{shown}: {e}"))?;
    Ok(result)
}
