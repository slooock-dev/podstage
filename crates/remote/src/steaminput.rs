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
//! client's entry changes; the rest of the file stays byte-identical. Both
//! files go through `podstage-core`'s `steam::vdf`, which keeps the byte
//! span of every token; a byte order mark at the start stays. A layout the
//! user made in Steam (an entry with more than a `template`) is kept.

use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use podstage_core::run::Runner;
use podstage_core::steam::vdf::{Doc, Pair};

use crate::setup::{install_bytes, steam_running};
use crate::shortcut::BACKUP_SUFFIX;

pub const SOURCE: &str = "controller_neptune_gamepad+mouse.vdf";
pub const TEMPLATE: &str = "controller_neptune_podstage.vdf";
pub const CONFIGSET: &str = "configset_controller_neptune.vdf";

const R3: &str = "\"xinput_button JOYSTICK_RIGHT\"";
const LEFT_CLICK: &str = "\"mouse_button LEFT\"";

/// What [`write`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    Added,
    Updated,
    Unchanged,
    /// A layout of the user's own stays.
    Kept,
}

/// `text` without a leading byte order mark, and the mark ("" without).
fn split_bom(text: &str) -> (&str, &str) {
    match text.strip_prefix('\u{feff}') {
        Some(body) => ("\u{feff}", body),
        None => ("", text),
    }
}

/// `body` as a document of exactly one top block `root_key`, and the
/// offset of that block's closing brace; anything else at the top fails.
/// Spans count from the start of `body`.
fn parse(body: &str, root_key: &str) -> Result<(Doc, usize), String> {
    let doc = Doc::parse(body.as_bytes()).map_err(|e| e.detail)?;
    let close = match doc.pairs(&[]).unwrap_or_default().as_slice() {
        [top] if is(top, root_key) && top.pairs().is_some() => top.span().end - 1,
        _ => return Err(format!("no single \"{root_key}\" block at the top")),
    };
    Ok((doc, close))
}

fn is(pair: &Pair, key: &str) -> bool {
    pair.key().eq_ignore_ascii_case(key)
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
    let (bom, body) = split_bom(text);
    let root = "controller_mappings";
    let (doc, _) = parse(body, root)?;
    let entries = doc.pairs(&[root]).unwrap_or_default();
    let mouse: Vec<&Pair> = entries
        .iter()
        .filter(|e| is(e, "group"))
        .filter(|e| {
            e.pairs().is_some_and(|c| {
                c.iter()
                    .any(|m| is(m, "mode") && m.text() == Some("absolute_mouse"))
            })
        })
        .collect();
    let [group] = mouse.as_slice() else {
        return Err(format!("{} absolute_mouse groups, expected 1", mouse.len()));
    };
    let children = group.pairs().unwrap_or_default();
    let gid = children
        .iter()
        .find(|c| is(c, "id"))
        .and_then(Pair::text)
        .unwrap_or_default();
    let on_right = entries
        .iter()
        .filter(|p| is(p, "preset"))
        .flat_map(|p| p.pairs().unwrap_or_default())
        .filter(|s| is(s, "group_source_bindings"))
        .flat_map(|s| s.pairs().unwrap_or_default())
        .any(|b| b.key() == gid && b.text() == Some("right_trackpad active"));
    if gid.is_empty() || !on_right {
        return Err("the absolute_mouse group is not the right trackpad's".to_owned());
    }
    let span = group.span();
    let found = r3_bindings(body.get(span.clone()).unwrap_or_default());
    let [at] = found.as_slice() else {
        return Err(format!(
            "{} R3 bindings in the trackpad group, expected 1",
            found.len()
        ));
    };
    let from = span.start + at;
    let rest = body.get(from..).unwrap_or_default();
    Ok(format!(
        "{bom}{}{LEFT_CLICK}{}",
        body.get(..from).unwrap_or_default(),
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
fn updated(text: &str, name: &str) -> Result<(Layout, Vec<u8>), String> {
    let (bom, body) = split_bom(text);
    let root = "controller_config";
    let (doc, close) = parse(body, root)?;
    let with_bom = |out: Vec<u8>| [bom.as_bytes(), out.as_slice()].concat();
    let entries = doc.pairs(&[root]).unwrap_or_default();
    let ours: Vec<&Pair> = entries.iter().filter(|e| is(e, name)).collect();
    let entry = match ours.as_slice() {
        [] => {
            // The file's own line ends.
            let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
            let head = body.get(..close).unwrap_or_default();
            let lead = if head.ends_with('\n') { "" } else { nl };
            let line = format!("{lead}\t{}{nl}", entry_text(name, nl));
            let added = doc.insert_before_close(&[root], line.as_bytes());
            let added = added.ok_or_else(|| format!("no \"{root}\" block"))?;
            return Ok((Layout::Added, with_bom(added)));
        }
        [one] => *one,
        more => return Err(format!("{} entries \"{name}\"", more.len())),
    };
    let Some(children) = entry.pairs() else {
        return Err(format!("\"{name}\" is not an object"));
    };
    let [template] = children.as_slice() else {
        return Ok((Layout::Kept, text.into()));
    };
    if !is(template, "template") || template.text().is_none() {
        return Ok((Layout::Kept, text.into()));
    }
    if template.text() == Some(TEMPLATE) {
        return Ok((Layout::Unchanged, text.into()));
    }
    let set = doc.set(&[root, name, "template"], TEMPLATE);
    Ok((Layout::Updated, with_bom(set.map_err(|e| e.detail)?)))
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
            )
            .into_bytes(),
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
    install_bytes(&path, &text, mode).map_err(|e| format!("{shown}: {e}"))?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MOUSE: &str = "\"controller_mappings\"\n{\n\t\"group\"\n\t{\n\t\t\"id\"\t\t\"7\"\n\t\t\"mode\"\t\t\"absolute_mouse\"\n\t\t\"binding\"\t\t\"xinput_button JOYSTICK_RIGHT\"\n\t}\n\t\"preset\"\n\t{\n\t\t\"group_source_bindings\"\n\t\t{\n\t\t\t\"7\"\t\t\"right_trackpad active\"\n\t\t}\n\t}\n}\n";

    #[test]
    fn test_a_byte_order_mark_stays_in_both_files() {
        podstage_testkit::covers!("F-CLT-10");
        let bom = format!("\u{feff}{MOUSE}");
        assert_eq!(derive(&bom), Ok(bom.replace(R3, LEFT_CLICK)));

        let set = "\u{feff}\"controller_config\"\r\n{\r\n\t\"podstage\"\r\n\t{\r\n\t\t\"template\"\t\t\"x.vdf\"\r\n\t}\r\n}\r\n";
        let want = set.replace("x.vdf", TEMPLATE).into_bytes();
        assert_eq!(updated(set, "podstage"), Ok((Layout::Updated, want)));

        let empty = "\u{feff}\"controller_config\"\r\n{\r\n}\r\n";
        let entry = entry_text("podstage", "\r\n");
        let want = format!("\u{feff}\"controller_config\"\r\n{{\r\n\t{entry}\r\n}}\r\n");
        assert_eq!(
            updated(empty, "podstage"),
            Ok((Layout::Added, want.into_bytes()))
        );
    }
}
