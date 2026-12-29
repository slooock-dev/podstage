//! Every host path an entry names, with what the host does with it
//! (R-GAM-19). The device check (`ops::games::write`) walks exactly this
//! list, the session's mount rows (`games::mounts::rows`) bind the bound
//! ones, and every start walks each bind source again (`podman::argv`'s
//! link check): a source that resolves through a link planted in a place
//! a session writes is left out or refuses the start. A field left out here
//! is a path a device could set outside its browse roots (`~/.ssh` as a
//! writable prefix), silently: the list destructures the entry, its art
//! and its save pairs without `..`, so a new field does not compile until
//! it is classified here.
//!
//! A path carries its origin: one the host built from its own
//! source (a desktop shortcut, a scanned folder's files) passes the device
//! bound; one a device named is judged against its
//! browse roots. The start's link check walks both alike.

use crate::config::{Art, GameKind, RawGame, SavePair, is_path_form, trim_space};

/// What the host does with a path an entry names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathUse {
    /// Bound into the session read-only (an overlay where the session
    /// writes over it).
    BoundRo,
    /// Bound into the session writable: Wine, the game or the save
    /// engine write the host folder.
    BoundRw,
    /// Read by the host and copied into the session (an own file).
    Copied,
    /// Read by the host and stored in the artwork folder (a picture).
    Read,
}

/// One host path of an entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostPath<'a> {
    /// The field: `target`, `mounts`, `saves.host`, `art.grid`.
    pub field: &'static str,
    /// The field key of a problem: `mounts[0]`, `saves[1].host`.
    pub key: String,
    /// As written, the `:rw` of a mount cut off; never blank.
    pub text: &'a str,
    pub uses: PathUse,
    /// The host built the value from its own source; false for a
    /// value a caller named.
    pub host_made: bool,
}

impl RawGame {
    /// The host paths of the entry, blank values left out, in field
    /// order: the target (its folder is bound), the working folder, a
    /// compat tool given as a folder on a kind that runs one (a tool
    /// parked on a native game is bound once the kind changes), the
    /// desktop prefix, the mounts, the save pairs' host folders, the own
    /// files, the art slots. Whether a target is a host path at all (an
    /// absolute path outside the session's system) and whether a picture
    /// already lies in the artwork folder are the caller's to judge: both
    /// need the resolved roots. Every path as named by a caller.
    pub fn host_paths(&self) -> Vec<HostPath<'_>> {
        self.host_paths_of(false)
    }

    /// [`RawGame::host_paths`], each path marked `host_made`.
    pub fn host_paths_of(&self, host_made: bool) -> Vec<HostPath<'_>> {
        let RawGame {
            id: _,
            name: _,
            kind,
            target,
            // Passed to the game inside the session.
            args: _,
            workdir,
            // Values inside the session; the prefix key names a folder
            // below `/home/player` (R-GAM-12).
            env: _,
            compat_tool,
            prefix_mode: _,
            prefix_path,
            prefix_base: _,
            mounts,
            art,
            // A pattern of host command lines.
            host_lock: _,
            saves,
            own_files,
            desktop_appid: _,
            // A launcher's key; no path the host opens.
            source: _,
            source_ref: _,
            proton_drift_ok: _,
            save_sync: _,
        } = self;
        let mut out = Vec::new();
        let mut push = |field: &'static str, key: String, text, uses| {
            add(&mut out, field, key, text, uses, host_made)
        };
        push("target", "target".into(), target, PathUse::BoundRo);
        push("workdir", "workdir".into(), workdir, PathUse::BoundRo);
        if *kind != GameKind::Native && is_path_form(trim_space(compat_tool)) {
            push(
                "compat_tool",
                "compat_tool".into(),
                compat_tool,
                PathUse::BoundRo,
            );
        }
        push(
            "prefix_path",
            "prefix_path".into(),
            prefix_path,
            PathUse::BoundRw,
        );
        for (i, m) in mounts.iter().enumerate() {
            let (text, uses) = match m.strip_suffix(":rw") {
                Some(path) => (path, PathUse::BoundRw),
                None => (m.as_str(), PathUse::BoundRo),
            };
            push("mounts", format!("mounts[{i}]"), text, uses);
        }
        for (i, pair) in saves.iter().enumerate() {
            // The session path lies in the sandbox.
            let SavePair { host, sandbox: _ } = pair;
            push(
                "saves.host",
                format!("saves[{i}].host"),
                host,
                PathUse::BoundRw,
            );
        }
        for (i, f) in own_files.iter().enumerate() {
            push("own_files", format!("own_files[{i}]"), f, PathUse::Copied);
        }
        let Art {
            grid,
            wide,
            hero,
            logo,
            icon,
        } = art;
        for (field, value) in [
            ("art.grid", grid),
            ("art.wide", wide),
            ("art.hero", hero),
            ("art.logo", logo),
            ("art.icon", icon),
        ] {
            push(field, field.to_owned(), value, PathUse::Read);
        }
        out
    }
}

/// Appends the path unless `text` is blank.
fn add<'a>(
    out: &mut Vec<HostPath<'a>>,
    field: &'static str,
    key: String,
    text: &'a str,
    uses: PathUse,
    host_made: bool,
) {
    if !trim_space(text).is_empty() {
        out.push(HostPath {
            field,
            key,
            text,
            uses,
            host_made,
        });
    }
}
