//! The state file of a session, `state/sessions/<sid>/state.json`: the
//! start that wrote it (R-RUN-04), its one stamp (R-RUN-03) and what the
//! session started with. The start writes it as its reservation,
//! before anything of the session exists, and once more when `podman run`
//! returned: that write's time is what the reap measures (R-RUN-06). The
//! stop and the reap remove it.
//!
//! A state is never removed for another start: [`clear`] with an owner
//! removes only that owner's file. A failed start that removed the file of
//! the session it met would leave that session running unlisted, and the
//! next start would put a second one beside it, silently.

use std::ffi::OsStr;
use std::io::{ErrorKind, Write};
use std::path::PathBuf;
use std::time::Duration;

use podstage_proto::api::Origin;
use podstage_proto::{Code, Sid};
use serde::{Deserialize, Serialize};

use crate::config::Surface;
use crate::error::{Error, Result};
use crate::fsx::{Folder, Kind as FileKind};
use crate::run::Ctx;

use super::{Kind, StartedWith};

/// The file in `Paths::session_dir`.
pub const FILE: &str = "state.json";

/// More than any state this program writes.
const FILE_BYTES: u64 = 1 << 20;

/// One session's state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Record {
    /// The start that wrote it, random per start.
    pub owner: String,
    /// The start stamp, Unix seconds: the games list, `session.json` and
    /// `PS_STARTED` carry the same value.
    pub started: u64,
    pub origin: Origin,
    pub kind: Kind,
    pub surface: Surface,
    /// `WxH@R` of the start.
    pub resolution: String,
    /// The container id `podman run` printed; None before it returned.
    pub container: Option<String>,
    /// The sandbox HOME as a host path, as the start mounted it.
    pub home: PathBuf,
    /// The session writes the host libraries directly.
    pub library_rw: bool,
    /// Every folder it writes by a plain mount, as configured and as
    /// resolved; None when they could not be read at the start.
    pub writes: Option<Vec<PathBuf>>,
    /// The prefix folders its games write under their prefix lock. Absent
    /// in a state of a build before this field: none.
    #[serde(default)]
    pub prefixes: Vec<PathBuf>,
    /// The games it kept: the final reconcile at the stop syncs their
    /// vaults.
    pub kept: Vec<String>,
    /// The Steam app (a 64-bit id for a shortcut) the session's first
    /// launch starts once Steam is up (`session start --app`). Left out
    /// when None: a build without the field refuses unknown keys, and
    /// still reads a state without a queued app.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<u64>,
    /// `host.mouse_keyboard` as the start read it: the streamer got it as
    /// `PS_MOUSE_KEYBOARD` and keeps it for the session, whatever the
    /// setting says later. Left out when on: a build without the field
    /// refuses unknown keys, and a state without it reads as on, which a
    /// streamer of such a build did.
    #[serde(default = "on", skip_serializing_if = "is_on")]
    pub mouse_keyboard: bool,
}

fn on() -> bool {
    true
}

fn is_on(value: &bool) -> bool {
    *value
}

impl Record {
    /// What the rules between sessions judge a running session by.
    pub fn started_with(&self) -> StartedWith {
        StartedWith {
            library_rw: self.library_rw,
            writes: self.writes.clone(),
            prefixes: self.prefixes.clone(),
        }
    }
}

/// The state folder of `sid`, None when it does not exist.
fn folder(ctx: &Ctx, sid: &Sid) -> Result<Option<Folder>> {
    let dir = ctx.paths.session_dir(sid);
    match Folder::open_beneath(&dir, &[], false) {
        Ok(folder) => Ok(Some(folder)),
        Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => Ok(None),
        Err(e) => Err(Error::io("open", &dir, &e)),
    }
}

/// The state of `sid`; None when there is none. A file that cannot be read
/// is `Code::Internal`, one that is no state `Code::StoreInvalid`: neither
/// is "no session".
pub fn load(ctx: &Ctx, sid: &Sid) -> Result<Option<Record>> {
    let path = ctx.paths.session_dir(sid).join(FILE);
    let Some(folder) = folder(ctx, sid)? else {
        return Ok(None);
    };
    let bytes = match folder.read_regular(OsStr::new(FILE), FILE_BYTES) {
        Ok(Some(bytes)) => bytes,
        Ok(None) => return Ok(None),
        Err(e) => return Err(Error::io("read", &path, &e)),
    };
    serde_json::from_slice(&bytes).map(Some).map_err(|e| {
        Error::new(
            Code::StoreInvalid,
            format!("{} is no session state: {e}", path.display()),
        )
    })
}

/// Writes `record` as the state of `sid` (temp file, fsync, rename: a kill
/// keeps the old content or the new one, never half of either).
pub fn save(ctx: &Ctx, sid: &Sid, record: &Record) -> Result<()> {
    let dir = ctx.paths.session_dir(sid);
    let mut bytes = serde_json::to_vec_pretty(record)
        .map_err(|e| Error::new(Code::Internal, format!("cannot encode {FILE}: {e}")))?;
    bytes.push(b'\n');
    let folder = Folder::own(&dir).map_err(|e| Error::io("create", &dir, &e))?;
    folder
        .write_atomic(OsStr::new(FILE), 0o600, |f| f.write_all(&bytes))
        .map_err(|e| Error::io("write", &dir.join(FILE), &e))
}

/// Removes the state of `sid` when `owner` wrote it, or whoever did with
/// None. A state that does not read is no owner's: only None removes it.
/// True when it removed one.
pub fn clear(ctx: &Ctx, sid: &Sid, owner: Option<&str>) -> Result<bool> {
    let Some(folder) = folder(ctx, sid)? else {
        return Ok(false);
    };
    if let Some(owner) = owner {
        match load(ctx, sid) {
            Ok(Some(record)) if record.owner == owner => {}
            _ => return Ok(false),
        }
    }
    let path = ctx.paths.session_dir(sid).join(FILE);
    let removed = folder
        .remove(OsStr::new(FILE))
        .map_err(|e| Error::io("remove", &path, &e))?;
    // The start's launch marker names an owner no later start has: a
    // marker left behind is litter, never a wrong answer.
    let _ = folder.remove(OsStr::new(LAUNCHED));
    Ok(removed)
}

/// How long ago the state of `sid` was written, by its file's time and the
/// context's clock; zero for a time ahead of the clock. None without a
/// state, or when its time cannot be read.
pub fn age(ctx: &Ctx, sid: &Sid) -> Option<Duration> {
    let folder = folder(ctx, sid).ok().flatten()?;
    let meta = folder.lstat(OsStr::new(FILE)).ok().flatten()?;
    if meta.kind != FileKind::Regular {
        return None;
    }
    Some(
        ctx.clock
            .now()
            .duration_since(meta.mtime)
            .unwrap_or(Duration::ZERO),
    )
}

/// The file in `Paths::session_dir` that marks the queued app of a start
/// as launched; it holds that start's owner.
const LAUNCHED: &str = "app-launched";

/// Whether the queued app of `owner`'s start of `sid` went out with a
/// launch ([`set_launched`]). A marker of another start, or none, is "not
/// yet": a start has a random owner of its own, so no marker of an earlier
/// start is ever taken for its.
pub fn launched(ctx: &Ctx, sid: &Sid, owner: &str) -> bool {
    let Ok(Some(folder)) = folder(ctx, sid) else {
        return false;
    };
    let read = folder.read_regular(OsStr::new(LAUNCHED), FILE_BYTES);
    matches!(read, Ok(Some(bytes)) if bytes == owner.as_bytes())
}

/// Marks the queued app of `owner`'s start of `sid` as launched: no later
/// launch of that start carries it again. Written beside the state (temp
/// file, rename) and removed with it ([`clear`]). A session folder that is
/// gone is `Code::Internal`.
pub fn set_launched(ctx: &Ctx, sid: &Sid, owner: &str) -> Result<()> {
    let dir = ctx.paths.session_dir(sid);
    let folder = Folder::open_beneath(&dir, &[], false).map_err(|e| Error::io("open", &dir, &e))?;
    folder
        .write_atomic(OsStr::new(LAUNCHED), 0o600, |f| {
            f.write_all(owner.as_bytes())
        })
        .map_err(|e| Error::io("write", &dir.join(LAUNCHED), &e))
}

/// The sessions with a state folder (the runtime session's among them),
/// sorted. A folder whose name is no session id is skipped: this program
/// never writes one.
pub fn sids(ctx: &Ctx) -> Result<Vec<Sid>> {
    let dir = ctx.paths.state_dir().join("sessions");
    let folder = match Folder::open_beneath(&dir, &[], false) {
        Ok(folder) => folder,
        Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            return Ok(Vec::new());
        }
        Err(e) => return Err(Error::io("open", &dir, &e)),
    };
    let names = folder.names().map_err(|e| Error::io("list", &dir, &e))?;
    let mut sids: Vec<Sid> = names
        .iter()
        .filter_map(|n| n.to_str())
        .filter_map(|n| match n {
            _ if n == Sid::RUNTIME.as_str() => Some(Sid::RUNTIME),
            _ => Sid::parse(n).ok(),
        })
        .collect();
    sids.sort();
    Ok(sids)
}
