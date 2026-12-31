//! The podman calls sessions stand on: what runs, inspect, stop, exec.
//!
//! Every call carries a timeout. A call that times out or cannot start is
//! no answer, never "absent", "dead" or "nothing runs": read that way, a
//! second session starts beside a running one, or the state of a live
//! session is cleared and its helpers killed, silently (R-RUN-05). JSON
//! from podman is decoded leniently (unknown fields are ignored, podman
//! versions differ in them), but a document that does not decode is an
//! error, never an empty list.
//!
//! Session containers of this program carry [`SESSION_LABEL`] (the session
//! id) and [`INSTANCE_LABEL`] (the instance, empty for the default one).
//! A container of another instance is not listed here, so it is neither
//! stopped nor counted by this one.
//!
//! One listing ([`ps_sessions`], [`running`]) answers both "which sessions"
//! and "does the session of 0.10 run": `podman ps -a` with two `name`
//! filters, [`SESSION_NAMES`] and [`OLD_NAME`]. podman reads a `name`
//! filter as a regular expression and ORs the values of one key; a label
//! filter beside it would AND, so the labels are checked here.

use std::collections::HashMap;
use std::ffi::OsString;
use std::time::Duration;

use podstage_proto::{Code, Sid};
use rustix::process::{getgid, getuid};
use serde::Deserialize;
use serde::de::DeserializeOwned;

use crate::error::{Error, Result};
use crate::run::{Cmd, Ctx, Outcome};

mod head;
mod lan;
pub use head::{HeadRow, head};
pub(super) use lan::remove_switch;
pub(crate) use lan::{Switch, remove_lan, switch};

/// The session id of a session container of this program.
pub const SESSION_LABEL: &str = "io.podstage.session";

/// The instance that started a session container, empty for the default
/// instance. A container without it counts as the default instance's.
pub const INSTANCE_LABEL: &str = "io.podstage.instance";

/// The label of the head container (0.11 design 6.2). With
/// [`INSTANCE_LABEL`] and the head's name it tells this instance's head
/// from every other container.
pub const HEAD_LABEL: &str = "io.podstage.head";

/// The label of the switch of the LAN between the sessions
/// (`Paths::lan_container`). It carries no [`SESSION_LABEL`]: it is no
/// session, in no listing of them.
pub const LAN_LABEL: &str = "io.podstage.lan";

/// The container 0.10 runs its one session in. It carries no session
/// label, and no container of this program has this name.
pub const OLD_CONTAINER: &str = "podstage-runtime";

/// The `name` filter of every session container: `Paths::container_name`
/// starts with `podstage-session-` for every sandbox and instance. A
/// session container under another name is not listed, so it reads as
/// "nothing runs" and a second session starts beside it, silently; a test
/// holds `container_name` to this prefix.
pub const SESSION_NAMES: &str = "name=^podstage-session-";

/// The `name` filter of [`OLD_CONTAINER`], exact.
pub const OLD_NAME: &str = "name=^podstage-runtime$";

/// What a listing or a state question waits for podman.
pub(crate) const ASK_TIMEOUT: Duration = Duration::from_secs(15);

/// What a removal of an image or a container waits for podman, which may
/// wait for its storage lock.
pub(crate) const REMOVE_TIMEOUT: Duration = Duration::from_secs(300);

/// What a stop waits beyond the stop timeout it hands to podman, which
/// kills the container only once that timeout has passed.
const STOP_GRACE_S: u64 = 40;

/// Container states after which nothing runs any more.
const DEAD: [&str; 3] = ["exited", "stopped", "dead"];

/// podman's states before a start. A container whose start failed stays in
/// one of them and never runs.
const NOT_STARTED: [&str; 3] = ["created", "configured", "initialized"];

/// One session container of this instance, from `podman ps -a`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PsRow {
    pub id: String,
    /// The first of its names.
    pub name: String,
    pub sid: Sid,
    /// podman's state, lowercased: `running`, `exited`, `created`, ...
    pub state: String,
    /// The host pid of its init as the listing names it; None when it
    /// names none ([`init_pid`] then asks).
    pub pid: Option<u32>,
}

impl PsRow {
    /// Neither dead nor before its start: `running`, `paused`, `stopping`,
    /// `removing`, or a state this code does not know (an unknown state
    /// must not read as gone). `created`, `configured` and `initialized`
    /// are not live: a container whose start failed stays there for good.
    ///
    /// A container that starts passes through `created` for a moment. A
    /// caller that acts on "not live" (reap, prune) holds the global lock
    /// exclusive (`locks::global`), which a start holds shared through its
    /// session lock.
    pub fn live(&self) -> bool {
        is_live(&self.state)
    }
}

/// What runs on this host, as far as this instance is concerned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Running {
    /// The live session containers of this instance.
    pub sessions: Vec<PsRow>,
    /// A session of unknown owner runs: the container of 0.10
    /// ([`OLD_CONTAINER`]) is live (see [`PsRow::live`]). Nothing starts
    /// beside it and no guard that needs a stopped sandbox passes: a
    /// prefix moved under a game it runs breaks that game, silently.
    pub foreign: bool,
    /// The session containers of this instance that do not live: exited,
    /// dead, or never started. Each still holds its name; a `podman run`
    /// of that name fails (exit 125) until it is removed.
    pub dead: Vec<PsRow>,
}

impl Running {
    /// The sandboxes of the live session containers.
    pub(crate) fn sids(&self) -> Vec<Sid> {
        self.sessions.iter().map(|r| r.sid.clone()).collect()
    }
}

/// The refusal while the sessions of `sids` run: `Code::SessionRunning`,
/// "a session runs (a, b); `then`", the sandboxes in `sandboxes`.
pub(crate) fn session_running<'a>(sids: impl IntoIterator<Item = &'a Sid>, then: &str) -> Error {
    let sids: Vec<&str> = sids.into_iter().map(Sid::as_str).collect();
    Error::new(
        Code::SessionRunning,
        format!("a session runs ({}); {then}", sids.join(", ")),
    )
    .with("sandboxes", sids)
}

/// One container's state, as one `podman container inspect` tells it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Inspect {
    /// podman knows the container and it is live (see [`PsRow::live`]).
    Running,
    /// `exited`, `stopped`, `dead`, or never started (`created`,
    /// `configured`, `initialized`).
    Dead,
    /// podman says there is no such container.
    Absent,
    /// No answer in time, podman missing or failing, or an answer without a
    /// state. Says nothing about the container.
    NoAnswer,
}

/// What one `podman stop` answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stopped {
    /// Exit 0: the container no longer runs.
    Done,
    /// podman says there is no such container.
    Absent,
    /// No answer in time: the container may still run.
    NoAnswer,
    /// podman refused, failed or is missing; the outcome as it came.
    Failed(Outcome),
}

/// podman's answer for a container it does not know. Narrow on purpose: a
/// broken podman reports "no such file or directory", and read as absent
/// that is a gone session.
fn names_absent(out: &str, err: &str) -> bool {
    out.contains("no such container") || err.contains("no such container")
}

/// The live sessions of this instance and whether a session of 0.10 runs:
/// one listing (see the module doc). `Code::NoAnswer` when podman does not
/// answer it.
pub fn running(ctx: &Ctx) -> Result<Running> {
    let listing = listing(ctx)?;
    let (sessions, dead) = listing.sessions.into_iter().partition(PsRow::live);
    Ok(Running {
        sessions,
        foreign: listing.old_live,
        dead,
    })
}

/// `podman image rm -- <id>`, without force, waiting [`REMOVE_TIMEOUT`]:
/// podman refuses an image a container uses. Each caller maps the outcome.
pub(crate) fn image_rm_cmd(id: &str) -> Cmd {
    Cmd::new("podman")
        .args(["image", "rm", "--", id])
        .timeout(REMOVE_TIMEOUT)
}

/// [`running`] with a missing podman read as no answer (`Code::NoAnswer`):
/// whether a session runs cannot be told then.
pub(crate) fn running_or_no_answer(ctx: &Ctx) -> Result<Running> {
    running(ctx).map_err(|e| match e.code {
        Code::NotFound => Error::new(
            Code::NoAnswer,
            "podman is not installed; whether a session runs cannot be told",
        ),
        _ => e,
    })
}

/// Every session container of this instance, dead ones included: the one
/// listing, `podman ps -a --filter name=^podstage-session- --filter
/// name=^podstage-runtime$ --format json`. `Code::NoAnswer` when podman is
/// silent, `Code::NotFound` without podman; a failing podman, a listing
/// that does not decode, and a row of this instance whose session label is
/// no sandbox id are errors.
pub fn ps_sessions(ctx: &Ctx) -> Result<Vec<PsRow>> {
    Ok(listing(ctx)?.sessions)
}

/// What the one listing tells.
struct Listing {
    /// The session containers of this instance, of any state.
    sessions: Vec<PsRow>,
    /// [`OLD_CONTAINER`] is listed and live ([`PsRow::live`]; a state this
    /// code does not know counts as live).
    old_live: bool,
}

fn listing(ctx: &Ctx) -> Result<Listing> {
    let cmd = Cmd::new("podman")
        .args([
            "ps",
            "-a",
            "--filter",
            SESSION_NAMES,
            "--filter",
            OLD_NAME,
            "--format",
            "json",
        ])
        .timeout(ASK_TIMEOUT);
    let rows: Vec<PsJson> = decode_list(&cmd, &answer(ctx, &cmd)?)?;
    let mut sessions = Vec::new();
    let mut old_live = false;
    for row in rows {
        let names = row.names.unwrap_or_default();
        let state = row.state.trim().to_ascii_lowercase();
        if names.iter().any(|n| n == OLD_CONTAINER) {
            old_live |= is_live(&state);
            continue;
        }
        let labels = row.labels.unwrap_or_default();
        // The filters match names; a row without the label is not ours.
        let Some(sid) = labels.get(SESSION_LABEL) else {
            continue;
        };
        let instance = labels.get(INSTANCE_LABEL).map_or("", String::as_str);
        if instance != ctx.paths.instance {
            continue;
        }
        let name = names.into_iter().next().unwrap_or_default();
        let sid = session_id(sid).ok_or_else(|| {
            Error::new(
                Code::Internal,
                format!(
                    "container {name} carries the session label {sid:?}, which is no sandbox name"
                ),
            )
            .with("container", name.clone())
        })?;
        sessions.push(PsRow {
            id: row.id,
            name,
            sid,
            state,
            pid: row.pid.filter(|p| *p > 0),
        });
    }
    Ok(Listing { sessions, old_live })
}

/// The state of `container` from one `podman container inspect`, waiting
/// at most `timeout`. Only podman's "no such container" is
/// [`Inspect::Absent`]; every other failure is [`Inspect::NoAnswer`].
pub fn inspect(ctx: &Ctx, container: &str, timeout: Duration) -> Inspect {
    let cmd = Cmd::new("podman")
        .args([
            "container",
            "inspect",
            "--format",
            "{{.State.Status}}",
            container,
        ])
        .timeout(timeout);
    match ctx.run.run(&cmd) {
        Outcome::Ran { status: 0, out, .. } => {
            let state = out.trim().to_ascii_lowercase();
            if state.is_empty() {
                Inspect::NoAnswer
            } else if is_live(&state) {
                Inspect::Running
            } else {
                Inspect::Dead
            }
        }
        Outcome::Ran { out, err, .. } if names_absent(&out, &err) => Inspect::Absent,
        Outcome::Ran { .. } | Outcome::NoAnswer | Outcome::NotFound => Inspect::NoAnswer,
    }
}

/// The host pid of the init process of `container` (one `podman container
/// inspect --format {{.State.Pid}}`), None when podman does not answer,
/// does not know the container or names no pid (`0`: not running). A
/// caller that leaves the container's processes out of a scan counts
/// them as the desktop's on None: unknown is never "a session's".
pub fn init_pid(ctx: &Ctx, container: &str) -> Option<u32> {
    let cmd = Cmd::new("podman")
        .args([
            "container",
            "inspect",
            "--format",
            "{{.State.Pid}}",
            container,
        ])
        .timeout(ASK_TIMEOUT);
    match ctx.run.run(&cmd) {
        Outcome::Ran { status: 0, out, .. } => out.trim().parse().ok().filter(|p| *p > 0),
        _ => None,
    }
}

/// `podman stop -t <t> -- <container>`: podman kills the container after
/// `t` seconds; this waits `t + 40` seconds for podman. `--` keeps a name
/// that starts with `-` from reading as an option.
pub fn stop(ctx: &Ctx, container: &str, t: u32) -> Stopped {
    let cmd = stop_cmd(container, t);
    match ctx.run.run(&cmd) {
        Outcome::Ran { status: 0, .. } => Stopped::Done,
        Outcome::Ran { out, err, .. } if names_absent(&out, &err) => Stopped::Absent,
        Outcome::NoAnswer => Stopped::NoAnswer,
        other => Stopped::Failed(other),
    }
}

fn stop_cmd(container: &str, t: u32) -> Cmd {
    Cmd::new("podman")
        .args(["stop", "-t", &t.to_string(), "--", container])
        .timeout(Duration::from_secs(u64::from(t) + STOP_GRACE_S))
}

/// The error of a [`Stopped::Failed`] outcome of [`stop`], as [`failure`]
/// names it.
pub fn stop_failure(container: &str, t: u32, outcome: Outcome) -> Error {
    failure(&stop_cmd(container, t), outcome)
}

/// `podman rm -- <id>` of a container that does not live (see
/// [`Running::dead`]). True when it removed it, false when podman names no
/// such container (it is gone); podman's refusal, silence and absence
/// are errors ([`failure`]).
pub fn remove(ctx: &Ctx, id: &str) -> Result<bool> {
    let cmd = Cmd::new("podman")
        .args(["rm", "--", id])
        .timeout(ASK_TIMEOUT);
    match ctx.run.run(&cmd) {
        Outcome::Ran { status: 0, .. } => Ok(true),
        Outcome::Ran { out, err, .. } if names_absent(&out, &err) => Ok(false),
        other => Err(failure(&cmd, other)),
    }
}

/// `argv` in `container` as the host user (`podman exec -u <uid>:<gid> --
/// <container> argv...`): under `--userns=keep-id` the uid Steam runs as,
/// so what the command writes in the sandbox and the vaults keeps its
/// owner. The outcome as it is.
pub fn exec<I, S>(ctx: &Ctx, container: &str, argv: I, timeout: Duration) -> Outcome
where
    I: IntoIterator<Item = S>,
    S: Into<OsString>,
{
    let user = format!("{}:{}", getuid().as_raw(), getgid().as_raw());
    let cmd = Cmd::new("podman")
        .args(["exec", "-u", &user, "--", container])
        .args(argv)
        .timeout(timeout);
    ctx.run.run(&cmd)
}

/// The stdout of `cmd` when it exited 0, else [`failure`].
pub(crate) fn answer(ctx: &Ctx, cmd: &Cmd) -> Result<String> {
    match ctx.run.run(cmd) {
        Outcome::Ran { status: 0, out, .. } => Ok(out),
        other => Err(failure(cmd, other)),
    }
}

/// The error for an outcome of `cmd` that is no success:
/// `Code::NoAnswer` for a timeout or a failed start, `Code::NotFound` for
/// a missing program, `Code::Internal` with the program's last lines for
/// an exit status.
pub(super) fn failure(cmd: &Cmd, outcome: Outcome) -> Error {
    match outcome {
        Outcome::Ran {
            status, out, err, ..
        } => Error::new(
            Code::Internal,
            format!(
                "{} failed (exit {status}):\n{}",
                cmd.display(),
                tail(&out, &err)
            ),
        ),
        Outcome::NoAnswer => Error::new(
            Code::NoAnswer,
            format!("{} gave no answer within {:?}", cmd.display(), cmd.timeout),
        ),
        Outcome::NotFound => {
            let program = cmd.program.to_string_lossy().into_owned();
            Error::new(Code::NotFound, format!("{program} is not installed"))
                .with("program", program)
        }
    }
}

/// `out` as JSON of `T`; `Code::Internal` naming `cmd` when it is none.
pub(super) fn decode<T: DeserializeOwned>(cmd: &Cmd, out: &str) -> Result<T> {
    serde_json::from_str(out).map_err(|e| {
        Error::new(
            Code::Internal,
            format!("{} answered what does not decode: {e}", cmd.display()),
        )
    })
}

/// A podman listing: a JSON array of `T`, the literal `null` read as the
/// empty list like `[]`. Anything else that is no array of `T`, an empty
/// output too, is `Code::Internal`.
pub(crate) fn decode_list<T: DeserializeOwned>(cmd: &Cmd, out: &str) -> Result<Vec<T>> {
    decode::<Option<Vec<T>>>(cmd, out).map(Option::unwrap_or_default)
}

/// The last 12 non-empty lines of stdout and stderr, for an error detail.
fn tail(out: &str, err: &str) -> String {
    let lines: Vec<&str> = out
        .lines()
        .chain(err.lines())
        .filter(|l| !l.trim().is_empty())
        .collect();
    lines[lines.len().saturating_sub(12)..].join("\n")
}

/// At least 12 hex digits: a whole image id or a short one.
fn is_image_id(id: &str) -> bool {
    id.len() >= 12 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

fn is_live(state: &str) -> bool {
    !DEAD.contains(&state) && !NOT_STARTED.contains(&state)
}

/// A container of any owner, from [`containers`].
pub(super) struct Container {
    pub(super) id: String,
    pub(super) name: String,
    /// The image it was made from, without a `sha256:` prefix.
    pub(super) image_id: String,
    /// A session container of this instance that is not live.
    pub(super) dead_session: bool,
    /// The LAN switch of this instance, live or not.
    pub(super) lan: bool,
}

/// Every container podman lists, of any owner and state: one `podman ps
/// -a --format json`. Containers of other tools on the same storage (a
/// `buildah from` working container, the working container of a build)
/// are not in it. A row whose `ImageID` is missing, or is neither empty
/// nor at least 12 hex digits, fails the listing: read as "made from no
/// image" it would let prune remove an image in use.
pub(super) fn containers(ctx: &Ctx) -> Result<Vec<Container>> {
    let cmd = Cmd::new("podman")
        .args(["ps", "-a", "--format", "json"])
        .timeout(ASK_TIMEOUT);
    let rows: Vec<PsJson> = decode_list(&cmd, &answer(ctx, &cmd)?)?;
    rows.into_iter()
        .map(|row| {
            let image_id = row
                .image_id
                .as_deref()
                .map(|i| i.trim_start_matches("sha256:"));
            let Some(image_id) = image_id.filter(|i| i.is_empty() || is_image_id(i)) else {
                return Err(Error::new(
                    Code::Internal,
                    format!(
                        "{} listed container {} without an image id: {:?}",
                        cmd.display(),
                        row.id,
                        row.image_id
                    ),
                ));
            };
            let image_id = image_id.to_ascii_lowercase();
            let labels = row.labels.unwrap_or_default();
            let instance = labels.get(INSTANCE_LABEL).map_or("", String::as_str);
            let own = |label| labels.contains_key(label) && instance == ctx.paths.instance;
            let state = row.state.trim().to_ascii_lowercase();
            let name = row.names.and_then(|n| n.into_iter().next());
            Ok(Container {
                name: name.unwrap_or_else(|| row.id.clone()),
                id: row.id,
                image_id,
                dead_session: own(SESSION_LABEL) && !is_live(&state),
                lan: own(LAN_LABEL),
            })
        })
        .collect()
}

/// A session label as an id: a sandbox name or the runtime session's.
fn session_id(label: &str) -> Option<Sid> {
    if label == Sid::RUNTIME.as_str() {
        Some(Sid::RUNTIME)
    } else {
        Sid::parse(label).ok()
    }
}

/// One row of `podman ps --format json`, the fields read here.
#[derive(Deserialize)]
struct PsJson {
    #[serde(rename = "Id")]
    id: String,
    #[serde(rename = "Names")]
    names: Option<Vec<String>>,
    #[serde(rename = "State")]
    state: String,
    #[serde(rename = "Pid", default)]
    pid: Option<u32>,
    #[serde(rename = "Labels")]
    labels: Option<HashMap<String, String>>,
    #[serde(rename = "ImageID")]
    image_id: Option<String>,
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use podstage_proto::Sid;

    use super::{OLD_CONTAINER, SESSION_NAMES};
    use crate::paths::Paths;

    /// The listing asks podman by name: a container name outside
    /// [`SESSION_NAMES`] would read as "nothing runs".
    #[test]
    fn test_every_container_name_matches_the_session_listing() {
        podstage_testkit::covers!("R-RUN-05");
        let prefix = SESSION_NAMES.strip_prefix("name=^").unwrap();
        let mut paths = Paths::under(Path::new("/scratch"));
        for instance in ["", "dev"] {
            paths.instance = instance.into();
            for sid in [Sid::RUNTIME, Sid::parse("stream-a").unwrap()] {
                let name = paths.container_name(&sid);
                assert!(name.starts_with(prefix), "{name}");
                assert_ne!(name, OLD_CONTAINER);
            }
        }
    }
}
