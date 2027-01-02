//! The per-pair tables of pre (R-SAV-02) and post (R-SAV-03), and the
//! three things a decision does: agree, conflict, push.

use std::path::{Path, PathBuf};

use podstage_proto::api::Side;
use podstage_proto::session_files::{PairConflict, limits};

use crate::error::{Error, Result};
use crate::fsx::Folder;
use podstage_proto::Code;

use super::mirror::{self, Mirrored};
use super::run::{INTERIM, Run};
use super::tree::{self, Manifest, newest_mtime, same};
use super::vault::refused;

/// Records `manifest` as the pair's agreed state.
pub(crate) fn agree(run: &mut Run<'_>, idx: usize, manifest: Manifest) {
    let now = run.now_f64();
    let e = run.entry(idx);
    e.manifest = Some(manifest);
    e.status = Some("synced".to_owned());
    e.synced_at = Some(now);
    e.conflict = None;
}

/// Freezes the pair (R-SAV-04): both sides snapshotted as `conflict`, the
/// names and newest mtimes recorded, nothing written to either side.
fn conflict(run: &mut Run<'_>, idx: usize, hn: &Manifest, sn: &Manifest) -> Result<()> {
    let (host, sandbox) = owned(run, idx);
    let host_snapshot = snapshot_side(run, idx, Side::Host, &host)?;
    let sandbox_snapshot = snapshot_side(run, idx, Side::Sandbox, &sandbox)?;
    let e = run.entry(idx);
    e.status = Some("conflict".to_owned());
    e.conflict = Some(PairConflict {
        host_mtime: Some(newest_mtime(Some(hn))),
        host_snapshot: Some(host_snapshot),
        sandbox_mtime: Some(newest_mtime(Some(sn))),
        sandbox_snapshot: Some(sandbox_snapshot),
        extra: Default::default(),
    });
    run.log(format!("pair {idx}: conflict, both sides changed"));
    Ok(())
}

/// A `conflict` snapshot of side folder `path`; None when it is missing.
fn snapshot_side(run: &mut Run<'_>, idx: usize, side: Side, path: &Path) -> Result<Option<String>> {
    match tree::open_side(path).map_err(|e| Error::io("open", path, &e))? {
        Some(folder) => run.snapshot(idx, side, "conflict", &folder, path),
        None => Ok(None),
    }
}

/// Snapshots side `to` (`sync`), mirrors the other side onto it leaving
/// `outside` alone, and returns the manifest of the source as it is now,
/// without the entries at or below a name outside the sync, a file the
/// mirror did not write and a file that differs from `seen`, the source
/// as the decision read it: the agreed state never records such an
/// entry. A file a sync client rewrote while the mirror ran would read as
/// agreed with content the target never got, and the next run would push
/// the older target file over it, silently; left out, the next run finds
/// both sides changed. The target is opened once: the snapshot and the
/// mirror see the same folder.
pub(crate) fn push(
    run: &mut Run<'_>,
    idx: usize,
    to: Side,
    outside: &[String],
    seen: &Manifest,
) -> Result<Manifest> {
    let (host, sandbox) = owned(run, idx);
    let src_path = if to == Side::Host { sandbox } else { host };
    let src = tree::open_side(&src_path)
        .and_then(|f| f.ok_or_else(|| std::io::Error::from(std::io::ErrorKind::NotFound)))
        .map_err(|e| Error::io("open", &src_path, &e))?;
    push_from(run, idx, to, (&src, &src_path), outside, seen)
}

/// [`push`] of folder `src`, its path for messages beside it: the other
/// side, or the copy an interim sync made of it. The snapshot of a host
/// side this run of the game wrote before is an [`INTERIM`] one.
pub(crate) fn push_from(
    run: &mut Run<'_>,
    idx: usize,
    to: Side,
    (src, src_path): (&Folder, &Path),
    outside: &[String],
    seen: &Manifest,
) -> Result<Manifest> {
    let (host, sandbox) = owned(run, idx);
    let dst_path = match to {
        Side::Sandbox => sandbox,
        Side::Host => host,
        Side::Other(_) => return Err(Error::new(Code::Internal, "an unknown side")),
    };
    let reason = match to == Side::Host && run.synced_since_start(idx) {
        true => INTERIM,
        false => "sync",
    };
    let dst = mirror::open_target(&dst_path)?;
    run.snapshot(idx, to, reason, &dst, &dst_path)?;
    let mirrored = mirror::mirror_into(src, &dst, &dst_path, outside)?;
    log_mirrored(run, idx, &mirrored);
    crate::fsx::failpoint::reached("save push", src_path);
    let now = scan_folder(src, src_path, None).map_err(|u| u.error)?;
    let mut left: Vec<String> = outside.iter().chain(&now.names.outside).cloned().collect();
    left.extend(mirrored.not_written.into_iter().map(|(rel, _)| rel));
    left.extend(
        now.manifest
            .iter()
            .filter(|(rel, e)| seen.get(*rel).is_none_or(|was| !tree::same_entry(was, e)))
            .map(|(rel, _)| rel.clone()),
    );
    Ok(within(&now.manifest, &left))
}

/// Logs the files a mirror did not write.
pub(crate) fn log_mirrored(run: &mut Run<'_>, idx: usize, m: &Mirrored) {
    for (rel, held) in &m.not_written {
        run.log(format!("pair {idx}: not written, {}: {rel}", held.reason()));
    }
}

fn owned(run: &Run<'_>, idx: usize) -> (PathBuf, PathBuf) {
    let (h, s) = run.paths(idx);
    (h.to_path_buf(), s.to_path_buf())
}

/// The names a walk of one side saw: all of them for a side that was
/// read, those up to the failure for one that was not.
#[derive(Default)]
struct Names {
    files: Vec<String>,
    outside: Vec<String>,
    odd: Vec<String>,
}

/// One side as scanned: its regular files and the names its walk saw.
pub(crate) struct Scan {
    manifest: Manifest,
    names: Names,
}

/// A side that could not be read: the names its walk saw before the
/// failure (none when its root could not be opened), and the failure.
struct Unread {
    names: Names,
    error: Error,
}

/// One side as a run reads it; None when it is unavailable (R-SAV-01).
type Read = std::result::Result<Option<Scan>, Box<Unread>>;

/// Both sides of a pair as one run sees them.
pub(crate) struct Sides {
    h: Option<Scan>,
    s: Option<Scan>,
    /// The names outside the sync in this run, sorted: every name that is
    /// not a regular file or a folder on either side, and every file whose
    /// name is a folder holding such a name on the other side.
    pub outside: Vec<String>,
}

/// `m` without its entries at or below a name of `outside`.
fn within(m: &Manifest, outside: &[String]) -> Manifest {
    m.iter()
        .filter(|(rel, _)| !tree::under_any(rel, outside))
        .map(|(rel, e)| (rel.clone(), e.clone()))
        .collect()
}

/// The scan of side folder `root` (at `path`, named in errors).
fn scan_folder(
    root: &Folder,
    path: &Path,
    agreed: Option<&Manifest>,
) -> std::result::Result<Scan, Box<Unread>> {
    let (walked, done) = tree::walk_as_far(root);
    let names = Names {
        files: walked.files.iter().map(|f| f.rel.clone()).collect(),
        outside: walked.outside,
        odd: walked.odd,
    };
    match done.and_then(|()| tree::scan(root, &walked.files, agreed)) {
        Ok(manifest) => Ok(Scan { manifest, names }),
        Err(e) => Err(Box::new(Unread {
            names,
            error: Error::io("read", path, &e),
        })),
    }
}

/// The scan of side `path`.
fn scan_side(path: &Path, agreed: Option<&Manifest>) -> Read {
    match tree::open_side(path) {
        Ok(Some(root)) => scan_folder(&root, path, agreed).map(Some),
        Ok(None) => Ok(None),
        Err(e) => Err(Box::new(Unread {
            names: Names::default(),
            error: Error::io("open", path, &e),
        })),
    }
}

/// Both sides of pair `idx`, each read whatever the other gave.
fn scan_both(run: &Run<'_>, idx: usize, agreed: Option<&Manifest>) -> (Read, Read) {
    let (host, sandbox) = owned(run, idx);
    (scan_side(&host, agreed), scan_side(&sandbox, agreed))
}

/// Both sides of pair `idx` for pre and post. None when a side cannot be
/// read: the pair is left out of the run (R-SAV-01), the others go on.
/// Before that, its agreed entries at or below a name the walks showed
/// outside the sync are dropped, and the run stores that: kept, they
/// read as deleted once the name goes, and the run after deletes the
/// other side's copy.
fn sides(run: &mut Run<'_>, idx: usize, agreed: Option<&Manifest>) -> Result<Option<Sides>> {
    match scan_both(run, idx, agreed) {
        (Ok(h), Ok(s)) => view(run, idx, h, s).map(Some),
        (h, s) => {
            let known = excluded(names_of(&h), names_of(&s)).names();
            forget(run, idx, &known);
            if let Err(u) = h.and(s) {
                run.leave_out(idx, &u.error);
            }
            Ok(None)
        }
    }
}

/// The names a side's walk saw, whole or partial; None when unavailable.
fn names_of(read: &Read) -> Option<&Names> {
    match read {
        Ok(scan) => scan.as_ref().map(|x| &x.names),
        Err(u) => Some(&u.names),
    }
}

/// Both sides of pair `idx` for resolve and restore, which write a side
/// they were asked to: a side that cannot be read fails the run.
pub(crate) fn read_sides(run: &mut Run<'_>, idx: usize) -> Result<Sides> {
    let agreed = run.entry(idx).manifest.clone();
    let (h, s) = scan_both(run, idx, agreed.as_ref());
    let (h, s) = (h.map_err(|u| u.error)?, s.map_err(|u| u.error)?);
    view(run, idx, h, s)
}

/// The names outside the sync in a run, from what the walks saw.
struct Excluded {
    /// Names that are no regular file or folder on either side, sorted.
    outside: Vec<String>,
    /// Names that are not UTF-8 on either side, sorted.
    odd: Vec<String>,
    /// Files of one side whose name is a folder holding a name of
    /// `outside` or `odd` on the other side, sorted.
    kept: Vec<String>,
}

impl Excluded {
    /// The names whose entries a run leaves alone and forgets, sorted.
    fn names(self) -> Vec<String> {
        let mut all = self.outside;
        all.extend(self.kept);
        all.sort();
        all.dedup();
        all
    }
}

fn excluded(h: Option<&Names>, s: Option<&Names>) -> Excluded {
    let mut outside: Vec<String> = Vec::new();
    let mut odd: Vec<String> = Vec::new();
    for names in [h, s].into_iter().flatten() {
        outside.extend(names.outside.iter().cloned());
        odd.extend(names.odd.iter().cloned());
    }
    let mut kept: Vec<String> = match (h, s) {
        (Some(h), Some(s)) => kept_folders(h, s)
            .chain(kept_folders(s, h))
            .cloned()
            .collect(),
        _ => Vec::new(),
    };
    for list in [&mut outside, &mut odd, &mut kept] {
        list.sort();
        list.dedup();
    }
    Excluded { outside, odd, kept }
}

/// The names outside the sync in this run, each logged once. A side past
/// the bound of an agreed manifest refuses the run before this pair is
/// written; pairs before it may have been, and the state is not written,
/// so their next run compares them again.
fn view(run: &mut Run<'_>, idx: usize, h: Option<Scan>, s: Option<Scan>) -> Result<Sides> {
    let ex = excluded(h.as_ref().map(|x| &x.names), s.as_ref().map(|x| &x.names));
    let lines: Vec<String> = ex
        .outside
        .iter()
        .map(|rel| format!("pair {idx}: skipped symlink or special file {rel}"))
        .chain(
            ex.odd
                .iter()
                .map(|rel| format!("pair {idx}: skipped a name that is not UTF-8: {rel}")),
        )
        .chain(ex.kept.iter().map(|rel| {
            format!(
                "pair {idx}: skipped {rel}: a file on one side, a folder holding a symlink or special file on the other"
            )
        }))
        .collect();
    for line in lines {
        run.log(line);
    }
    if let Some(e) = past_bound(idx, h.as_ref(), s.as_ref()) {
        return Err(e);
    }
    Ok(Sides {
        h,
        s,
        outside: ex.names(),
    })
}

/// The files of `x` whose name is a folder on the other side holding a
/// name outside the sync or one that is not UTF-8: replacing that folder
/// by the file would delete them.
fn kept_folders<'a>(x: &'a Names, y: &'a Names) -> impl Iterator<Item = &'a String> {
    x.files.iter().filter(move |file| {
        y.outside
            .iter()
            .chain(&y.odd)
            .any(|name| name != *file && tree::under_any(name, std::slice::from_ref(*file)))
    })
}

/// Drops the agreed entries of pair `idx` at or below a name of `outside`
/// and returns the agreed state that is left; None when there is none (a
/// first sync). Kept, such an entry would read as deleted once the name
/// goes, and the next push would delete the other side's real file.
pub(crate) fn forget(run: &mut Run<'_>, idx: usize, outside: &[String]) -> Option<Manifest> {
    let agreed = run.entry(idx).manifest.as_mut()?;
    let gone: Vec<String> = agreed
        .keys()
        .filter(|rel| tree::under_any(rel, outside))
        .cloned()
        .collect();
    for rel in &gone {
        agreed.remove(rel);
    }
    let left = agreed.clone();
    let mut named: Vec<String> = Vec::new();
    for name in outside {
        let has = gone
            .iter()
            .any(|rel| tree::under_any(rel, std::slice::from_ref(name)));
        if has && !tree::under_any(name, &named) {
            named.push(name.clone());
        }
    }
    for name in named {
        run.log(format!(
            "pair {idx}: forgot the agreed files at or below {name}"
        ));
    }
    Some(left)
}

/// The refusal for a side whose files an agreed manifest could not name
/// (`PairState.manifest.items`). The state that would record it is refused
/// at its write anyway.
fn past_bound(idx: usize, h: Option<&Scan>, s: Option<&Scan>) -> Option<Error> {
    [("host", h), ("sandbox", s)]
        .into_iter()
        .find(|(_, scan)| {
            scan.is_some_and(|scan| scan.manifest.len() as u64 > limits::PAIR_STATE_MANIFEST_ITEMS)
        })
        .map(|(side, _)| {
            refused(format!(
                "pair {idx}: the {side} side holds more than {} files, more than the state records",
                limits::PAIR_STATE_MANIFEST_ITEMS
            ))
        })
}

/// The first-sync rule: both empty agree, one side with content is copied
/// to the empty one, equal sides agree, differing sides conflict. Names
/// outside the sync are left out of both: no conflict comes from them.
fn first_sync(
    run: &mut Run<'_>,
    idx: usize,
    hn: Manifest,
    sn: Option<Manifest>,
    outside: &[String],
) -> Result<()> {
    let h_empty = hn.is_empty();
    let s_empty = sn.as_ref().is_none_or(|m| m.is_empty());
    if h_empty && s_empty {
        agree(run, idx, Manifest::new());
        run.log(format!("pair {idx}: first sync, both sides empty"));
    } else if s_empty {
        let m = push(run, idx, Side::Sandbox, outside, &hn)?;
        agree(run, idx, m);
        run.log(format!("pair {idx}: first sync, host -> sandbox"));
    } else if h_empty {
        let m = push(run, idx, Side::Host, outside, &sn.unwrap_or_default())?;
        agree(run, idx, m);
        run.log(format!("pair {idx}: first sync, sandbox -> host"));
    } else if same(Some(&hn), sn.as_ref()) {
        agree(run, idx, hn);
        run.log(format!("pair {idx}: first sync, sides equal"));
    } else {
        conflict(run, idx, &hn, &sn.unwrap_or_default())?;
    }
    Ok(())
}

fn conflict_open(run: &mut Run<'_>, idx: usize) -> bool {
    if run.entry(idx).status.as_deref() == Some("conflict") {
        run.log(format!("pair {idx}: conflict open, nothing changed"));
        return true;
    }
    false
}

/// A pair as pre and post compare it: the manifests without the names
/// outside the sync, the agreed state with them dropped and stored so.
pub(crate) struct Seen {
    pub h: Option<Manifest>,
    pub s: Option<Manifest>,
    pub agreed: Option<Manifest>,
    pub outside: Vec<String>,
}

/// None when the pair is in conflict or left out.
pub(crate) fn seen(run: &mut Run<'_>, idx: usize) -> Result<Option<Seen>> {
    if conflict_open(run, idx) {
        return Ok(None);
    }
    let agreed = run.entry(idx).manifest.clone();
    let Some(Sides { h, s, outside }) = sides(run, idx, agreed.as_ref())? else {
        return Ok(None);
    };
    let agreed = forget(run, idx, &outside);
    Ok(Some(Seen {
        h: h.map(|h| within(&h.manifest, &outside)),
        s: s.map(|s| within(&s.manifest, &outside)),
        agreed,
        outside,
    }))
}

/// R-SAV-02 for pair `idx`.
pub(crate) fn pair_pre(run: &mut Run<'_>, idx: usize) -> Result<()> {
    let Some(Seen {
        h,
        s,
        agreed,
        outside,
    }) = seen(run, idx)?
    else {
        return Ok(());
    };
    let Some(hn) = h else {
        run.log(format!("pair {idx}: host unavailable, nothing changed"));
        return Ok(());
    };
    run.compared = true;
    let Some(agreed) = agreed else {
        return first_sync(run, idx, hn, s, &outside);
    };
    let Some(sn) = s else {
        let m = push(run, idx, Side::Sandbox, &outside, &hn)?;
        agree(run, idx, m);
        run.log(format!("pair {idx}: sandbox missing, host -> sandbox"));
        return Ok(());
    };
    let hc = !same(Some(&hn), Some(&agreed));
    let sc = !same(Some(&sn), Some(&agreed));
    match (hc, sc) {
        (false, false) => run.log(format!("pair {idx}: unchanged")),
        (true, false) => {
            let m = push(run, idx, Side::Sandbox, &outside, &hn)?;
            agree(run, idx, m);
            run.log(format!("pair {idx}: host changed, host -> sandbox"));
        }
        (false, true) => {
            let m = push(run, idx, Side::Host, &outside, &sn)?;
            agree(run, idx, m);
            run.log(format!("pair {idx}: sandbox changed, sandbox -> host"));
        }
        (true, true) if same(Some(&hn), Some(&sn)) => {
            agree(run, idx, hn);
            run.log(format!("pair {idx}: both changed identically"));
        }
        (true, true) => conflict(run, idx, &hn, &sn)?,
    }
    Ok(())
}

/// R-SAV-03 for pair `idx`: writes into the sandbox only by the first-sync
/// rule (no agreed state yet, the sandbox empty).
pub(crate) fn pair_post(run: &mut Run<'_>, idx: usize) -> Result<()> {
    let Some(Seen {
        h,
        s,
        agreed,
        outside,
    }) = seen(run, idx)?
    else {
        return Ok(());
    };
    let Some(hn) = h else {
        run.log(format!("pair {idx}: host unavailable, nothing changed"));
        return Ok(());
    };
    let Some(sn) = s else {
        run.log(format!("pair {idx}: sandbox unavailable, nothing changed"));
        return Ok(());
    };
    run.compared = true;
    let Some(agreed) = agreed else {
        return first_sync(run, idx, hn, Some(sn), &outside);
    };
    let hc = !same(Some(&hn), Some(&agreed));
    let sc = !same(Some(&sn), Some(&agreed));
    if !sc {
        let tail = if hc { ", host changed" } else { "" };
        run.log(format!("pair {idx}: sandbox unchanged{tail}"));
    } else if !hc {
        let m = push(run, idx, Side::Host, &outside, &sn)?;
        agree(run, idx, m);
        run.log(format!("pair {idx}: sandbox -> host"));
    } else if same(Some(&hn), Some(&sn)) {
        agree(run, idx, hn);
        run.log(format!("pair {idx}: both changed identically"));
    } else {
        conflict(run, idx, &hn, &sn)?;
        run.log(format!("pair {idx}: parallel play"));
    }
    Ok(())
}

/// Settles pair `idx`'s conflict: side `to` is replaced by the other one,
/// the names outside the sync left alone, and the result agreed.
pub(crate) fn settle(run: &mut Run<'_>, idx: usize, to: Side) -> Result<()> {
    let Sides { h, s, outside } = read_sides(run, idx)?;
    let source = match to {
        Side::Sandbox => h,
        Side::Host => s,
        Side::Other(_) => return Err(Error::new(Code::Internal, "an unknown side")),
    };
    let seen = source.map(|scan| scan.manifest).unwrap_or_default();
    forget(run, idx, &outside);
    let m = push(run, idx, to, &outside, &seen)?;
    agree(run, idx, m);
    run.compared = true;
    Ok(())
}

#[cfg(test)]
mod tests {
    use podstage_proto::Code;
    use podstage_proto::session_files::limits;

    use super::{Manifest, Names, Scan, past_bound};

    fn scan(files: u64) -> Scan {
        Scan {
            manifest: (0..files)
                .map(|i| (format!("f{i}"), (0, 0, String::new())))
                .collect::<Manifest>(),
            names: Names::default(),
        }
    }

    #[test]
    fn test_a_side_past_the_manifest_bound_is_refused() {
        let most = scan(limits::PAIR_STATE_MANIFEST_ITEMS);
        let past = scan(limits::PAIR_STATE_MANIFEST_ITEMS + 1);
        assert!(past_bound(0, Some(&most), Some(&most)).is_none());
        assert!(past_bound(0, None, None).is_none());
        let e = past_bound(3, Some(&most), Some(&past)).unwrap();
        assert_eq!(e.code, Code::SaveRefused);
        assert_eq!(
            e.detail,
            "pair 3: the sandbox side holds more than 200000 files, more than the state records"
        );
    }
}
