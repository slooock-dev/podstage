//! The record that saves of a sandbox did not reach the host:
//! `state/saves-pending/<sandbox>.json` ([`Paths::saves_pending`]), the
//! games whose final save reconcile at a session's stop failed or could not
//! run, or that a session which ended without its stop left running, and
//! why. Written before the session's state goes; a later stop whose final
//! reconcile covers a game takes that game out, and the record goes with
//! the last one.
//!
//! While it exists the sandbox's HOME is never deleted (`sandbox::delete`
//! with data, the uninstall's sandboxes) and the sandbox is not renamed:
//! `Code::SavePending` naming the sandbox. So does a sandbox vault
//! (`saves/<sandbox>/<game>`) that keeps its running marker while no
//! session of the sandbox runs: its game ended without its post (the
//! container died, the post failed or was skipped), whether or not a record
//! was written. Without either the HOME that holds the unsynced saves is
//! deleted silently: nothing else remembers that its saves stayed in the
//! sandbox.
//!
//! [`Paths::saves_pending`]: crate::paths::Paths::saves_pending

use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use podstage_proto::session_files::paths::VAULT_STATE;
use podstage_proto::{Code, Sid};

use crate::error::{Error, Result};
use crate::fsx::{self, Folder, Kind};
use crate::run::Ctx;

use super::vault::Vault;

/// The record of one sandbox.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pending {
    /// The ids of the games whose saves did not reach the host.
    pub games: Vec<String>,
    /// Why the last final reconcile that left them failed.
    pub why: String,
}

/// The record of `sid`; None when there is none. A record that cannot be
/// read or parsed is an error: never "no saves pending".
pub fn read(ctx: &Ctx, sid: &Sid) -> Result<Option<Pending>> {
    fsx::read_json_strict(&ctx.paths.saves_pending(sid))
}

/// Records `games` of `sid` as pending with `why`, added to the games a
/// record holds already. A record that cannot be read is not replaced: it
/// refuses as it is ([`refuse`]), and a rewrite would drop its games.
pub fn mark(ctx: &Ctx, sid: &Sid, games: &[String], why: &str) -> Result<()> {
    let mut record = read(ctx, sid)?.unwrap_or_default();
    record.games.extend(games.iter().cloned());
    record.games.sort();
    record.games.dedup();
    record.why = why.to_owned();
    let bytes = serde_json::to_vec_pretty(&record)
        .map_err(|e| Error::new(Code::Internal, format!("the saves record: {e}")))?;
    fsx::write_atomic(&ctx.paths.saves_pending(sid), &bytes)
}

/// Takes the games `done` says reached the host out of `sid`'s record, and
/// removes the record with its last game. A record that cannot be read
/// stays as it is.
pub fn settle(ctx: &Ctx, sid: &Sid, done: impl Fn(&str) -> bool) -> Result<()> {
    let Some(mut record) = read(ctx, sid)? else {
        return Ok(());
    };
    let before = record.games.len();
    record.games.retain(|g| !done(g));
    if record.games.len() == before {
        return Ok(());
    }
    let path = ctx.paths.saves_pending(sid);
    if record.games.is_empty() {
        return match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(Error::io("remove", &path, &e)),
        };
    }
    let bytes = serde_json::to_vec_pretty(&record)
        .map_err(|e| Error::new(Code::Internal, format!("the saves record: {e}")))?;
    fsx::write_atomic(&path, &bytes)
}

/// `Code::SavePending` naming `sid` while saves of it are pending, while
/// its record cannot be read, and while a sandbox vault of it keeps a
/// running marker or cannot be read ([`left_running`]): what would delete
/// its HOME or move it away from the record refuses. For a sandbox whose
/// session is stopped: a running session's markers are its live games.
pub fn refuse(ctx: &Ctx, sid: &Sid) -> Result<()> {
    refuse_recorded(ctx, sid)?;
    let detail = match left_running(ctx, sid) {
        Ok(left) if left.is_empty() => return Ok(()),
        // No removal is named: a vault's state.json holds its agreed state
        // and a pending resolution too, and a sandbox that lives on (a
        // rename) would sync as new.
        Ok(left) => {
            let games: Vec<&str> = left.iter().map(|l| l.game.as_str()).collect();
            format!(
                "the saves of {} in sandbox {sid} did not reach the host: the game ended without \
                 its sync ({}); start {sid} with them once so they sync",
                games.join(", "),
                left[0].why
            )
        }
        Err(e) => format!(
            "whether saves of sandbox {sid} are pending cannot be told ({}); {} must read first",
            e.detail,
            e.extra
                .get("path")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
        ),
    };
    Err(Error::new(Code::SavePending, detail).with("sandboxes", vec![sid.as_str()]))
}

/// [`refuse`] on the record alone: for a check while a session of `sid`
/// may still run (the uninstall's before it stops them), whose vault
/// markers are its live games. The check after the stop is [`refuse`].
pub fn refuse_recorded(ctx: &Ctx, sid: &Sid) -> Result<()> {
    let path = ctx.paths.saves_pending(sid);
    let detail = match read(ctx, sid) {
        Ok(None) => return Ok(()),
        Ok(Some(record)) => format!(
            "the saves of {} in sandbox {sid} did not reach the host at its last stop ({}); start \
             {sid} with them once so they sync, or remove {} to give them up",
            record.games.join(", "),
            record.why,
            path.display()
        ),
        Err(e) => format!(
            "whether saves of sandbox {sid} are pending cannot be told ({}); remove {} only to \
             give them up",
            e.detail,
            path.display()
        ),
    };
    Err(Error::new(Code::SavePending, detail).with("sandboxes", vec![sid.as_str()]))
}

/// A vault whose game ended without its sync.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Left {
    /// The vault's folder name: the game id.
    pub game: String,
    pub vault: PathBuf,
    /// The failed post's error, or that the post did not run.
    pub why: String,
}

/// The sandbox vaults of `sid` (each folder below `saves/<sid>`, name
/// order, no link followed) that keep a running marker. Read from the
/// host while no session of `sid` binds them, a marker means the game's
/// post is owed. A vault folder or a state that cannot be read is the
/// error, `path` naming its `state.json`: never "nothing pending". No
/// `saves/<sid>` folder: none.
pub fn left_running(ctx: &Ctx, sid: &Sid) -> Result<Vec<Left>> {
    let root = ctx.paths.saves_dir().join(sid.as_str());
    let unread = |path: &Path, e: &io::Error| Error::io("read", path, e);
    let folder =
        match Folder::open_beneath(&ctx.paths.saves_dir(), &[OsStr::new(sid.as_str())], false) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(unread(&root, &e)),
        };
    let mut names = folder.names().map_err(|e| unread(&root, &e))?;
    names.sort();
    let mut out = Vec::new();
    for name in names {
        let dir = root.join(&name);
        match folder.lstat(&name) {
            Ok(Some(meta)) if meta.kind == Kind::Dir => {}
            Ok(_) => continue,
            Err(e) => return Err(unread(&dir, &e)),
        }
        let vault = folder.open_dir(&name).map_err(|e| unread(&dir, &e))?;
        let state = Vault::at(dir.clone(), vault)
            .state()
            .map_err(|e| e.with("path", dir.join(VAULT_STATE).to_string_lossy().into_owned()))?;
        if let Some(marker) = state.running {
            out.push(Left {
                game: name.to_string_lossy().into_owned(),
                vault: dir,
                why: marker
                    .error
                    .unwrap_or_else(|| "its post did not run".to_owned()),
            });
        }
    }
    Ok(out)
}
