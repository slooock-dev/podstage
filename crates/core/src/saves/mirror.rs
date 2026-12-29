//! The mirror (R-SAV-07): makes the regular files below a target folder
//! equal to those below a source folder. Files that differ in size, mtime
//! or bytes are copied through `<name>.podstage-tmp` and a rename, extra
//! regular files are deleted and emptied folders removed. The folders it
//! changed are synced before it returns, so a state written afterwards
//! never records a mirror that a power loss undoes.
//!
//! No link is followed below either root. A name that is outside the sync
//! ([`tree::outside`]) on either side, or that the caller names, is left
//! alone with everything at or below it: an outside entry of the source is
//! not copied, the target's entries at or below its name are neither
//! replaced nor deleted, and an outside entry of the target is never
//! written through, replaced or deleted. A source file is not written
//! where the target has a folder holding such a name, or where its temp
//! name is a folder or such a name; the target's entries at its name then
//! stay, extras included. Each source file not written is reported. Read
//! as missing, such a name would be deleted on the other side, whose copy
//! may be the only one. Nothing outside the target root is changed. The
//! caller snapshots the target first: the mirror deletes.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, Seek};
use std::path::Path;

use crate::error::{Error, Result};
use crate::fsx::{self, Folder, Kind, Opened, failpoint};

use super::tree::{self, Found, TMP_SUFFIX};

/// Why the mirror did not write a source file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Held {
    /// A name on its way in the target is outside the sync.
    Behind,
    /// The target's entry at its name is outside the sync.
    At,
    /// Its temp name in the target is a folder, or a name outside the sync
    /// on either side: a folder is never a temp file the mirror left, and
    /// clearing it would delete what it holds.
    Temp,
    /// The target has a folder at its name holding a name outside the sync
    /// on either side, or one that is not UTF-8: replacing it would delete
    /// them.
    Kept,
}

impl Held {
    /// The reason as a log line says it.
    pub fn reason(self) -> &'static str {
        match self {
            Held::Behind => "a symlink or special file is on its way in the target",
            Held::At => "the target is a symlink or special file",
            Held::Temp => "its temp name is a folder, or a symlink or special file on either side",
            Held::Kept => {
                "the target is a folder holding a name that is a symlink or special file on either side"
            }
        }
    }
}

/// What a mirror left out.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Mirrored {
    /// Source files not written, in walk order, with why.
    pub not_written: Vec<(String, Held)>,
}

/// Mirrors folder `from` onto folder `to`; `to` is made, with its parents,
/// when missing. Both roots are opened following links in the paths as
/// given, nothing below them is.
pub fn mirror(from: &Path, to: &Path) -> Result<Mirrored> {
    let src = Folder::open_beneath(from, &[], false).map_err(|e| Error::io("open", from, &e))?;
    let dst = open_target(to)?;
    mirror_into(&src, &dst, to, &[])
}

/// The target folder `to`, made with its parents when missing, opened
/// following links in the path as given: the caller snapshots and mirrors
/// into this one folder, whatever the path names later.
pub(crate) fn open_target(to: &Path) -> Result<Folder> {
    let made = if to.is_dir() {
        Ok(())
    } else {
        failpoint::step("mkdir").and_then(|()| fs::create_dir_all(to))
    };
    made.and_then(|()| Folder::open_beneath(to, &[], false))
        .map_err(|e| Error::io("open", to, &e))
}

/// [`mirror`] between folders the caller opened; `to` names the target in
/// an error. `outside` holds the names the caller found outside the sync
/// on either side: left alone like the mirror's own.
pub(crate) fn mirror_into(
    src: &Folder,
    dst: &Folder,
    to: &Path,
    outside: &[String],
) -> Result<Mirrored> {
    run(src, dst, outside).map_err(|e| Error::io("mirror into", to, &e))
}

/// Folders whose entries changed, by their path below the target root,
/// each synced once at the end.
type Dirty = BTreeMap<Vec<OsString>, Folder>;

fn run(src: &Folder, dst: &Folder, outside: &[String]) -> io::Result<Mirrored> {
    let walked = tree::walk(src)?;
    let wanted: BTreeSet<&str> = walked.files.iter().map(|f| f.rel.as_str()).collect();
    let mut left: Vec<String> = outside.iter().chain(&walked.outside).cloned().collect();
    let mut out = Mirrored::default();
    let mut dirty = Dirty::new();
    for f in &walked.files {
        if tree::under_any(&f.rel, &left) {
            continue;
        }
        let held = match place(dst, &f.parts, &mut dirty)? {
            Some(dir) => match copy_one(src, f, &dir, &left)? {
                Copy::Done => {
                    let parts = f.parts[..f.parts.len() - 1].to_vec();
                    dirty.entry(parts).or_insert(dir);
                    continue;
                }
                Copy::Same => continue,
                Copy::Held(held) => held,
            },
            None => Held::Behind,
        };
        if matches!(held, Held::Kept | Held::Temp) {
            // The target's entries at the name stay, extras included: the
            // file that would replace them is not written.
            left.push(f.rel.clone());
        }
        out.not_written.push((f.rel.clone(), held));
    }
    let keep = Keep {
        wanted: &wanted,
        left: &left,
    };
    remove_extra(dst, &mut Vec::new(), &keep, &mut dirty)?;
    for dir in dirty.values() {
        dir.sync()?;
    }
    Ok(out)
}

/// The target folder of `parts`' last component, made where missing; a
/// regular file in the place of a folder is replaced. None when a name on
/// the way is outside the sync.
fn place(dst: &Folder, parts: &[OsString], dirty: &mut Dirty) -> io::Result<Option<Folder>> {
    let Some((_, dirs)) = parts.split_last() else {
        return Ok(None);
    };
    let mut at = dst.open_below(&[], false)?;
    for (i, part) in dirs.iter().enumerate() {
        let changed = match at.lstat(part)?.map(|m| m.kind) {
            Some(kind) if tree::outside(kind) => return Ok(None),
            Some(Kind::Dir) => false,
            Some(_) => {
                failpoint::step("replace")?;
                at.remove(part)?;
                failpoint::step("mkdir")?;
                true
            }
            None => {
                failpoint::step("mkdir")?;
                true
            }
        };
        let next = at.open_below(&[part.as_os_str()], true)?;
        if changed {
            dirty.entry(dirs[..i].to_vec()).or_insert(at);
        }
        at = next;
    }
    Ok(Some(at))
}

/// What [`copy_one`] did.
enum Copy {
    Done,
    /// The target already held the file.
    Same,
    Held(Held),
}

/// Copies one source file into `dir` unless the target is a regular file
/// of the same size, mtime and bytes. Size and mtime alone are not
/// enough: a target that differs behind an equal stamp would keep its
/// bytes while the agreed state records the source's, and the hash reuse
/// of the next scan would never see the difference. `left` holds the
/// names outside the sync on either side. Nothing in the target changes
/// before every reason to hold the file is ruled out.
fn copy_one(src: &Folder, f: &Found, dir: &Folder, left: &[String]) -> io::Result<Copy> {
    let Some((from_dir, name)) = tree::parent_of(src, &f.parts)? else {
        return Ok(Copy::Same); // gone since the walk
    };
    let Opened::Regular(mut from, meta) = from_dir.open_regular(name)? else {
        return Ok(Copy::Same);
    };
    let have = dir.lstat(name)?.map(|m| m.kind);
    match have {
        Some(kind) if tree::outside(kind) => return Ok(Copy::Held(Held::At)),
        Some(Kind::Dir) if holds_excluded(dir, name, &f.rel, left)? => {
            return Ok(Copy::Held(Held::Kept));
        }
        Some(Kind::Dir) | None => {}
        Some(_) => {
            if let Opened::Regular(mut have, have_meta) = dir.open_regular(name)?
                && have_meta.len() == meta.len()
                && tree::mtime_ns(&have_meta) == tree::mtime_ns(&meta)
                && fsx::same_bytes(&mut from, &mut have)?
            {
                return Ok(Copy::Same);
            }
            from.rewind()?;
        }
    }
    let mut tmp = name.to_os_string();
    tmp.push(TMP_SUFFIX);
    let tmp_rel = format!("{}{TMP_SUFFIX}", f.rel);
    match dir.lstat(&tmp)?.map(|m| m.kind) {
        None => {}
        Some(kind)
            if kind == Kind::Dir || tree::outside(kind) || tree::under_any(&tmp_rel, left) =>
        {
            return Ok(Copy::Held(Held::Temp));
        }
        Some(_) => {
            failpoint::step("clear")?;
            dir.remove(&tmp)?;
        }
    }
    if have == Some(Kind::Dir) {
        failpoint::step("replace")?;
        dir.remove_all(name)?;
    }
    failpoint::step("copy")?;
    // `replace` is the failpoint step "rename".
    let copied =
        tree::copy_file(&mut from, &meta, dir, &tmp).and_then(|()| dir.replace(&tmp, name));
    if copied.is_err() {
        let _ = dir.remove(&tmp);
    }
    copied.map(|()| Copy::Done)
}

/// Whether folder `name` in `dir`, at `rel` below the target root, holds
/// at any depth a name outside the sync or one that is not UTF-8: entries
/// the mirror never deletes. The target's own come from a walk; those of
/// the source and the other side are the names in `left` below `rel`.
fn holds_excluded(dir: &Folder, name: &OsStr, rel: &str, left: &[String]) -> io::Result<bool> {
    let at = [rel.to_owned()];
    if left.iter().any(|n| n != rel && tree::under_any(n, &at)) {
        return Ok(true);
    }
    let walked = tree::walk(&dir.open_dir(name)?)?;
    Ok(!walked.outside.is_empty() || !walked.odd.is_empty())
}

/// What the extras pass leaves: the source's files and every entry at or
/// below a name in `left`.
struct Keep<'a> {
    wanted: &'a BTreeSet<&'a str>,
    left: &'a [String],
}

/// Deletes regular files below `dir` that the source does not have,
/// bottom-up, and removes the folders that end up empty. Entries outside
/// the sync, entries whose name is not UTF-8 and entries at or below a
/// name in `keep.left` are left alone.
fn remove_extra(
    dir: &Folder,
    parts: &mut Vec<String>,
    keep: &Keep<'_>,
    dirty: &mut Dirty,
) -> io::Result<()> {
    let mut names = dir.names()?;
    names.sort();
    let mut changed = false;
    for name in names {
        let (Some(text), Some(meta)) = (name.to_str(), dir.lstat(&name)?) else {
            continue;
        };
        parts.push(text.to_owned());
        let rel = parts.join("/");
        match meta.kind {
            _ if tree::under_any(&rel, keep.left) => {}
            kind if tree::outside(kind) => {}
            Kind::Dir => {
                remove_extra(&dir.open_dir(&name)?, parts, keep, dirty)?;
                failpoint::step("rmdir")?;
                changed |= dir.remove_empty_dir(&name)?;
            }
            _ => {
                if !keep.wanted.contains(rel.as_str()) {
                    failpoint::step("delete")?;
                    changed |= dir.remove(&name)?;
                }
            }
        }
        parts.pop();
    }
    if changed {
        let key: Vec<OsString> = parts.iter().map(OsString::from).collect();
        if let std::collections::btree_map::Entry::Vacant(slot) = dirty.entry(key) {
            slot.insert(dir.open_below(&[], false)?);
        }
    }
    Ok(())
}
