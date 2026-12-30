//! A save vault on disk, in the layout 0.10 wrote: `pairs.json`,
//! `state.json`, `log.txt`, `lock` and `snapshots/<name>/<pair>/...` with
//! `<pair>.json`. Every file is opened beneath the vault folder with no
//! link followed; the vault folder itself is opened beneath its parent,
//! the root a session cannot replace (contract note Roots).
//!
//! `state.json` that does not parse or passes its bounds is never
//! rewritten: the run refuses and names the file. A rewrite over it would
//! drop every agreed state, and the next sync would read both sides as new.

use std::ffi::{OsStr, OsString};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use podstage_proto::Code;
use podstage_proto::session_files::paths::{
    VAULT_LOCK, VAULT_LOG, VAULT_PAIRS, VAULT_SNAPSHOTS, VAULT_STATE,
};
use podstage_proto::session_files::{
    SnapshotIdentityFile, VaultPair, VaultPairsFile, VaultStateFile, limits,
};

use crate::error::{Error, Result};
use crate::fsx::{Folder, Kind, Opened, failpoint};
use crate::locks::{self, FileGuard};
use crate::pyjson;
use crate::run::Ctx;

use super::text;

/// Mode of the files the engine writes into the vault (0.10: 0666 minus
/// the usual umask).
const FILE_MODE: u32 = 0o644;

/// An open save vault.
#[derive(Debug)]
pub struct Vault {
    path: PathBuf,
    folder: Folder,
}

/// The vault lock, held until drop. Every write to the vault goes through
/// a guard, so nothing writes `state.json` without the lock.
#[derive(Debug)]
pub struct VaultGuard<'a> {
    vault: &'a Vault,
    _lock: FileGuard,
}

impl Vault {
    /// The vault folder `dir`: its parent opened following links (the
    /// root as the caller names it), the folder itself without.
    /// `Code::NotFound` when it does not exist.
    pub fn open(dir: &Path) -> Result<Vault> {
        let name = dir.file_name().ok_or_else(|| {
            Error::new(
                Code::Invalid,
                format!("{} names no vault folder", dir.display()),
            )
        })?;
        let parent = match dir.parent() {
            Some(p) if !p.as_os_str().is_empty() => p,
            _ => Path::new("."),
        };
        let folder = Folder::open_beneath(parent, &[], false)
            .and_then(|base| base.open_dir(name))
            .map_err(|e| match e.kind() {
                io::ErrorKind::NotFound => Error::new(
                    Code::NotFound,
                    format!("no save vault at {}", dir.display()),
                )
                .with("path", dir.to_string_lossy().into_owned()),
                _ => Error::io("open", dir, &e),
            })?;
        Ok(Vault {
            path: dir.to_path_buf(),
            folder,
        })
    }

    /// The vault folder `folder`, opened by the caller beneath a root a
    /// session cannot replace, named `path` in messages.
    pub(crate) fn at(path: PathBuf, folder: Folder) -> Vault {
        Vault { path, folder }
    }

    /// The vault as the caller named it.
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn folder(&self) -> &Folder {
        &self.folder
    }

    /// The vault lock (R-SAV-10), for a taker in a session: the file must
    /// exist (the service creates it before the start and binds it
    /// read-only over itself), a missing one refuses the run. Waits at
    /// most `VaultLockFile.wait`, then `Code::LockBusy`.
    pub fn lock(&self, ctx: &Ctx) -> Result<VaultGuard<'_>> {
        self.take(ctx, false)
    }

    /// [`Vault::lock`] for a taker on the host, which creates a missing
    /// lock file (contract: "on the host its first holder creates it").
    pub fn lock_creating(&self, ctx: &Ctx) -> Result<VaultGuard<'_>> {
        self.take(ctx, true)
    }

    fn take(&self, ctx: &Ctx, create: bool) -> Result<VaultGuard<'_>> {
        let name = OsStr::new(VAULT_LOCK);
        let path = self.path.join(VAULT_LOCK);
        if create {
            match self.folder.create_new(name, FILE_MODE) {
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(Error::io("create", &path, &e)),
            }
        }
        let file = match self.folder.open_regular(name) {
            Ok(Opened::Regular(file, _)) => file,
            Ok(Opened::Missing) => {
                return Err(refused(format!(
                    "the save vault {} has no lock file; the service creates it before a start",
                    self.path.display()
                )));
            }
            Ok(Opened::NotRegular) => {
                return Err(refused(format!("{} is not a regular file", path.display())));
            }
            Err(e) => return Err(Error::io("open", &path, &e)),
        };
        let wait = Duration::from_millis(limits::VAULT_LOCK_FILE_WAIT);
        let lock = locks::vault(ctx, file, &path, wait)?;
        Ok(VaultGuard {
            vault: self,
            _lock: lock,
        })
    }

    /// `pairs.json`. Missing, unreadable, unparsable or past its bounds:
    /// no pairs, nothing syncs (contract: VaultPairsFile).
    pub fn pairs(&self) -> Vec<VaultPair> {
        let read = self
            .folder
            .read_regular(OsStr::new(VAULT_PAIRS), limits::VAULT_PAIRS_FILE_BYTES);
        let bytes = match read {
            Ok(Some(bytes)) => bytes,
            Ok(None) => return Vec::new(),
            Err(e) => {
                log::warn!("{}: {e}; no pairs", self.path.join(VAULT_PAIRS).display());
                return Vec::new();
            }
        };
        match serde_json::from_slice::<VaultPairsFile>(&bytes) {
            Ok(pairs) if pairs.len() as u64 <= limits::VAULT_PAIRS_FILE_ITEMS => pairs,
            Ok(_) => {
                log::warn!(
                    "{}: too many pairs; no pairs",
                    self.path.join(VAULT_PAIRS).display()
                );
                Vec::new()
            }
            Err(e) => {
                log::warn!("{}: {e}; no pairs", self.path.join(VAULT_PAIRS).display());
                Vec::new()
            }
        }
    }

    /// `state.json`; missing: no agreed state. A file that is no regular
    /// file, passes a bound or does not parse is `Code::StoreInvalid`
    /// naming it: the caller refuses and leaves it as it is. A running
    /// marker's tree past `RunningMarker.tree.items` reads as null, a tree
    /// that cannot be read: it holds the post, and the watcher looks at no
    /// entry of it (a session writes this file).
    pub fn state(&self) -> Result<VaultStateFile> {
        Ok(self.state_file()?.unwrap_or_else(empty_state))
    }

    /// [`Vault::state`] with a missing file kept apart: None.
    pub(crate) fn state_file(&self) -> Result<Option<VaultStateFile>> {
        let path = self.path.join(VAULT_STATE);
        let read = self
            .folder
            .read_regular(OsStr::new(VAULT_STATE), limits::VAULT_STATE_FILE_BYTES);
        let bytes = match read {
            Ok(Some(bytes)) => bytes,
            Ok(None) => return Ok(None),
            Err(e) if e.kind() == io::ErrorKind::InvalidData => {
                return Err(invalid(&path, &e.to_string()));
            }
            Err(e) => return Err(Error::io("read", &path, &e)),
        };
        let mut state: VaultStateFile =
            serde_json::from_slice(&bytes).map_err(|e| invalid(&path, &e.to_string()))?;
        if let Some(m) = state.running.as_mut()
            && m.tree
                .as_ref()
                .and_then(Option::as_ref)
                .is_some_and(|t| t.len() as u64 > limits::RUNNING_MARKER_TREE_ITEMS)
        {
            m.tree = Some(None);
        }
        match past_bounds(&state) {
            Some(why) => Err(invalid(&path, why)),
            None => Ok(Some(state)),
        }
    }

    /// The `snapshots` folder; None when it does not exist.
    pub(crate) fn snapshots(&self) -> io::Result<Option<Folder>> {
        match self.folder.open_dir(OsStr::new(VAULT_SNAPSHOTS)) {
            Ok(f) => Ok(Some(f)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// The snapshot folders: folders under `snapshots/` whose name is
    /// `<stamp>-<host|sandbox>-<reason>`; any other entry is neither
    /// listed, pruned nor used for naming. Unreadable: none.
    pub fn snapshot_names(&self) -> Vec<String> {
        let Ok(Some(snaps)) = self.snapshots() else {
            return Vec::new();
        };
        let Ok(names) = snaps.names() else {
            return Vec::new();
        };
        let mut out: Vec<String> = names
            .into_iter()
            .filter_map(|n| n.into_string().ok())
            .filter(|n| snapshot_seconds(n).is_some())
            .filter(|n| matches!(snaps.lstat(OsStr::new(n)), Ok(Some(m)) if m.kind == Kind::Dir))
            .collect();
        out.sort();
        out
    }

    /// The recorded identity of `<snapshot>/<idx>.json` as 0.10 read it:
    /// a list (any list) or nothing. Missing, unreadable, unparsable or past
    /// its bound: nothing.
    pub(crate) fn snapshot_identity(&self, snap: &Folder, idx: usize) -> Option<serde_json::Value> {
        let name = OsString::from(format!("{idx}.json"));
        let bytes = snap
            .read_regular(&name, limits::SNAPSHOT_IDENTITY_FILE_BYTES)
            .ok()??;
        let file: SnapshotIdentityFile = serde_json::from_slice(&bytes).ok()?;
        let value = serde_json::to_value(file.identity?).ok()?;
        value.is_array().then_some(value)
    }

    /// Appends `lines` to `log.txt`, each ended by LF. A failure is logged
    /// and ignored: a log that cannot be written must not fail a sync.
    pub fn append_log(&self, lines: &[String]) {
        if lines.is_empty() {
            return;
        }
        let mut text = lines.join("\n");
        text.push('\n');
        let appended = failpoint::step("log")
            .and_then(|()| self.folder.open_append(OsStr::new(VAULT_LOG), FILE_MODE))
            .and_then(|mut f| f.write_all(text.as_bytes()));
        if let Err(e) = appended {
            log::warn!(
                "cannot append to {}: {e}",
                self.path.join(VAULT_LOG).display()
            );
        }
    }
}

impl VaultGuard<'_> {
    pub fn vault(&self) -> &Vault {
        self.vault
    }

    /// Writes `state` as 0.10 did (`json.dumps` indent 1, sorted keys, no
    /// LF), through the temp sibling `state.json.tmp` renamed over it. A
    /// state past the bounds its reader checks is refused and nothing is
    /// written: written, it would refuse every later run as invalid.
    pub fn write_state(&self, state: &VaultStateFile) -> Result<()> {
        let path = self.vault.path.join(VAULT_STATE);
        let bytes = pyjson::json_indent1(state).map_err(|e| {
            Error::new(
                Code::Internal,
                format!("cannot encode {}: {e}", path.display()),
            )
        })?;
        let why = past_bounds(state).or_else(|| {
            (bytes.len() as u64 > limits::VAULT_STATE_FILE_BYTES).then_some("it is too large")
        });
        if let Some(why) = why {
            return Err(refused(format!("{} not written: {why}", path.display())));
        }
        self.vault
            .folder
            .write_atomic_sibling(OsStr::new(VAULT_STATE), FILE_MODE, |f| f.write_all(&bytes))
            .map_err(|e| Error::io("write", &path, &e))
    }

    /// Writes identity file `name` into snapshot folder `snap`, which lies
    /// at `at` (one line, no LF), through the temp sibling `<name>.tmp`.
    pub(crate) fn write_identity(
        &self,
        snap: &Folder,
        at: &Path,
        name: &OsStr,
        file: &SnapshotIdentityFile,
    ) -> Result<()> {
        let path = at.join(name);
        let bytes = pyjson::json_compact(file).map_err(|e| {
            Error::new(
                Code::Internal,
                format!("cannot encode {}: {e}", path.display()),
            )
        })?;
        snap.write_atomic_sibling(name, FILE_MODE, |f| f.write_all(&bytes))
            .map_err(|e| Error::io("write", &path, &e))
    }
}

/// The seconds of snapshot name `<stamp>-<host|sandbox>-<reason>`, None
/// for any other name.
pub fn snapshot_seconds(name: &str) -> Option<i64> {
    let mut parts = name.splitn(3, '-');
    let (stamp, side, _reason) = (parts.next()?, parts.next()?, parts.next()?);
    if side != "host" && side != "sandbox" {
        return None;
    }
    text::parse_snapshot_stamp(stamp)
}

/// A state with no agreed state, as a missing file reads.
pub(crate) fn empty_state() -> VaultStateFile {
    VaultStateFile {
        last_sync: None,
        pairs: Default::default(),
        pending_resolution: None,
        running: None,
        extra: Default::default(),
    }
}

/// Which bound of `state.json` `state` passes, if any: more pairs than
/// `VaultStateFile.pairs.items`, or a manifest of more entries than
/// `PairState.manifest.items`.
fn past_bounds(state: &VaultStateFile) -> Option<&'static str> {
    if state.pairs.len() as u64 > limits::VAULT_STATE_FILE_PAIRS_ITEMS {
        return Some("too many pairs");
    }
    state
        .pairs
        .values()
        .any(|p| {
            p.manifest
                .as_ref()
                .is_some_and(|m| m.len() as u64 > limits::PAIR_STATE_MANIFEST_ITEMS)
        })
        .then_some("a manifest has too many entries")
}

fn invalid(path: &Path, why: &str) -> Error {
    Error::new(
        Code::StoreInvalid,
        format!("{} is invalid, left as it is: {why}", path.display()),
    )
    .with("path", path.to_string_lossy().into_owned())
}

/// An engine refusal.
pub(crate) fn refused(detail: String) -> Error {
    Error::new(Code::SaveRefused, detail)
}
