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
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use podstage_proto::api::Origin;
use podstage_proto::session_files::{StreamFile, limits, paths as share};
use podstage_proto::{Code, Sid};
use serde::{Deserialize, Serialize};

use crate::config::Surface;
use crate::error::{Error, Result};
use crate::fsx::{Folder, Kind as FileKind, beneath};
use crate::paths::Paths;
use crate::podman::calls::{self, Inspect};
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
    /// launch starts once Steam is up: `session start --app`, the game a
    /// start named, or the one the sandbox starts with. Left out when None:
    /// a build without the field refuses unknown keys, and still reads a
    /// state without a queued app.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<u64>,
    /// A device started the session for `app` alone: the session ends with
    /// that game. Left out when false: a build without the field refuses
    /// unknown keys.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ends_with_app: bool,
    /// `host.mouse_keyboard` as the start read it: the streamer got it as
    /// `PS_MOUSE_KEYBOARD` and keeps it for the session, whatever the
    /// setting says later. Left out when on: a build without the field
    /// refuses unknown keys, and a state without it reads as on, which a
    /// streamer of such a build did.
    #[serde(default = "on", skip_serializing_if = "is_on")]
    pub mouse_keyboard: bool,
    /// The session is on the LAN between the sessions, or could not join it
    /// (false). None for one that was not to join, and until `podman run`
    /// returned. Left out when None: a build without the field refuses
    /// unknown keys.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lan: Option<bool>,
}

/// Keys only the state of a session started before the update holds. One
/// refused as unknown would leave that session unseen and without a stop.
const RETIRED: &[&str] = &["direct_start"];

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

    /// The container id `podman run` printed, else the session's container
    /// name (`Paths::container_name`). The name can be another instance's:
    /// a stop or an exec takes [`own_container`].
    pub(crate) fn container_or_name(&self, paths: &Paths, sid: &Sid) -> String {
        self.container
            .clone()
            .unwrap_or_else(|| paths.container_name(sid))
    }
}

/// The container of the session of `sid`: the id its state names, else
/// this instance's own live row (never a bare name, which can be another
/// instance's); None when neither exists.
pub(crate) fn own_container(
    ctx: &Ctx,
    sid: &Sid,
    record: Option<&Record>,
) -> Result<Option<String>> {
    if let Some(id) = record.and_then(|r| r.container.clone()) {
        return Ok(Some(id));
    }
    Ok(calls::ps_sessions(ctx)?
        .into_iter()
        .find(|row| &row.sid == sid && row.live())
        .map(|row| row.id))
}

/// [`Record::container_or_name`], or the session's container name without
/// a record (a state that does not read).
pub(crate) fn container_of(paths: &Paths, sid: &Sid, record: Option<&Record>) -> String {
    match record {
        Some(record) => record.container_or_name(paths, sid),
        None => paths.container_name(sid),
    }
}

/// Whether the container of `record` ([`container_of`]) lives, or podman
/// does not say within `wait`.
pub(crate) fn container_lives(
    ctx: &Ctx,
    sid: &Sid,
    record: Option<&Record>,
    wait: Duration,
) -> bool {
    let container = container_of(&ctx.paths, sid, record);
    matches!(
        calls::inspect(ctx, &container, wait),
        Inspect::Running | Inspect::NoAnswer
    )
}

/// The state folder of `sid`, None when it does not exist.
fn folder(ctx: &Ctx, sid: &Sid) -> Result<Option<Folder>> {
    let dir = ctx.paths.session_dir(sid);
    match Folder::open_beneath(&dir, &[], false) {
        Ok(folder) => Ok(Some(folder)),
        Err(e) if crate::fsx::absent(&e) => Ok(None),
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
    record(&bytes).map(Some).map_err(|e| {
        Error::new(
            Code::StoreInvalid,
            format!("{} is no session state: {e}", path.display()),
        )
    })
}

/// [`load`] for a caller that joins or shows the session: none while Steam
/// works alone on the orders for its games ([`Kind::Orders`]).
pub fn load_session(ctx: &Ctx, sid: &Sid) -> Result<Option<Record>> {
    Ok(load(ctx, sid)?.filter(|r| r.kind != Kind::Orders))
}

/// A state as this build or one before it wrote it, without the keys no
/// build writes any more ([`RETIRED`]).
fn record(bytes: &[u8]) -> serde_json::Result<Record> {
    let mut state: serde_json::Value = serde_json::from_slice(bytes)?;
    if let Some(state) = state.as_object_mut() {
        state.retain(|key, _| !RETIRED.contains(&key.as_str()));
    }
    serde_json::from_value(state)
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
        Err(e) if crate::fsx::absent(&e) => {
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

/// `stream.json` of `sid`'s session; None when it is missing, too long or
/// does not read.
pub fn stream(ctx: &Ctx, sid: &Sid) -> Option<StreamFile> {
    // The session writes the share dir: a link planted at the name would
    // read another session's stream, a fifo would block the state for good.
    let bytes = beneath::read(
        &ctx.paths.share_dir(sid),
        Path::new(share::STREAM),
        limits::STREAM_FILE_BYTES,
    )
    .ok()??;
    serde_json::from_slice(&bytes).ok()
}
