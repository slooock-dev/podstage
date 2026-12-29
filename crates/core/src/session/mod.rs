//! Sessions, one per sandbox and keyed by its id: what runs
//! ([`SessionInfo`]), what a start depends on ([`Facts`]), the pure rules
//! that decide whether it may start (`admission`), the reads that fill
//! the facts (`gates`), the state file of a session (`state`), its start
//! and stop (`lifecycle`), the link to its streamer (`hostlink`), the
//! requests code inside it sends as files (`requests`), the link to the
//! head (`headlink`), the app list Moonlight sees (`apps`) and the keys of
//! a stream ticket (`keys`).
//!
//! A start passes when nothing is in the way. Every fact that cannot be
//! read counts as in the way: a wrong "nothing in the way" lets two Steam
//! clients share one HOME or one writable folder, which corrupts logins
//! and game files silently; a wrong "blocked" only asks the person again.
//! One exception guards no data: the desktop Steam's account
//! ([`Facts::desktop_account`]), where not known is not the same account.

pub mod admission;
pub mod apps;
pub mod files;
pub mod gates;
pub mod headlink;
pub mod hostlink;
pub mod keys;
pub mod lifecycle;
pub mod requests;
pub mod state;

use std::collections::BTreeMap;
use std::path::PathBuf;

use podstage_proto::Sid;
use podstage_proto::api::{Origin, StartAnswer};
use serde::{Deserialize, Serialize};

use crate::config::Surface;
use crate::podman::calls::Inspect;
use crate::steam::Fact;

/// The label of a session image that carries the podstage launcher; the
/// podstage surface needs it (`launcher_image`).
pub const LAUNCHER_LABEL: &str = "io.podstage.launcher";

/// The label of a session image whose streamer speaks the host contract;
/// its value is the contract's major (`host::CONTRACT`). A sandbox start
/// refuses an image without it or with another value (`image_missing`)
/// before any container runs; the runtime session runs no streamer and
/// skips the check.
pub const CONTRACT_LABEL: &str = "io.podstage.host-contract";

/// What a session runs: a stream of the sandbox, or Steam's sign-in over
/// the stream (a streamed login: no provisioning, no app).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Play,
    Login,
}

/// What a running session started with, from its state file: the
/// rules between sessions judge it by this, never by the config, which a
/// patch may have changed since. A patch applies at the next start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartedWith {
    /// It writes the host libraries directly (`library_rw`).
    pub library_rw: bool,
    /// Every folder it writes by a plain mount (its HOME, its writable
    /// extra mounts, its games' own `:rw` mounts), each as configured and
    /// as resolved; None when they could not be read at its start.
    pub writes: Option<Vec<PathBuf>>,
    /// The prefix folders its games write under their prefix lock
    /// ([`GameFolders::prefixes`]).
    pub prefixes: Vec<PathBuf>,
}

/// One session of this instance, as a listing joins its container and its
/// state file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionInfo {
    pub sid: Sid,
    /// The id of its container, from this instance's own row. A stop or an
    /// exec names this id, never a bare name. None for a reservation whose
    /// container does not exist yet.
    pub container: Option<String>,
    /// Its container: `Running` while live, `Dead` or `Absent` once gone,
    /// `NoAnswer` when podman did not answer about it.
    pub running: Inspect,
    /// The start that wrote its state file (R-RUN-04); None without one.
    pub owner: Option<String>,
    /// The start stamp, Unix seconds (R-RUN-03).
    pub started: Option<u64>,
    pub origin: Option<Origin>,
    pub kind: Option<Kind>,
    /// The surface it shows; None when not known.
    pub surface: Option<Surface>,
    /// Its state file is a reservation whose session lock is held: a start
    /// was admitted and is under way.
    pub reserved: bool,
    /// From its state file; None without one, which the rules between
    /// sessions read as "not known".
    pub started_with: Option<StartedWith>,
}

impl SessionInfo {
    /// Whether it counts as a session: reserved, live, or podman did not
    /// answer about it. Read as gone, a container podman is silent about
    /// lets a second session start beside it. A dead or absent container
    /// without a held reservation is a stale state.
    pub fn counts(&self) -> bool {
        self.reserved || matches!(self.running, Inspect::Running | Inspect::NoAnswer)
    }
}

/// What a start of one sandbox depends on besides the sessions that run:
/// the request's answers and what the machine says. `gates::facts` reads
/// them, except three parts it leaves "not read", each of which refuses
/// with `no_answer` until the caller sets it: [`Facts::listing`],
/// [`Facts::host_lock`] and [`Seat::games`]. A caller that forgets one is
/// refused, never let through.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Facts {
    /// A device asks (TCP). Only a device is asked about the desktop Steam:
    /// at the host the setting is the standing answer.
    pub device: bool,
    /// The answers the request sends: its flags, and
    /// [`StartAnswer::Resolution`] when it names a resolution.
    pub answers: Vec<StartAnswer>,
    /// The surface a play start shows: the request's, else the sandbox's;
    /// `Podstage` for a sandbox without Steam.
    pub surface: Surface,
    /// Steam ran in the sandbox HOME once.
    pub bootstrapped: Fact,
    /// The sandbox HOME holds a Steam login.
    pub logged_in: Fact,
    /// A Steam of the sandbox HOME runs on the host.
    pub sandbox_steam: Fact,
    /// A host login lease of the sandbox waits for its Steam (`lease`).
    pub lease_waiting: Fact,
    /// The desktop's own Steam runs.
    pub desktop_steam: Fact,
    /// The desktop Steam runs logged into an account the sandbox's Steam
    /// logs into (`steam::procs::desktop_account`, the strict pick). Only
    /// `Yes` is in the way: not known reads as not the same account. The
    /// gate guards no data, and refusing on "not known" would keep a
    /// sandbox from Steam for good.
    pub desktop_account: Fact,
    /// The sandbox shows a game that runs in the desktop Steam's prefix.
    pub taken_over: bool,
    /// The games a desktop process holds (R-PLK-06). `gates::facts` leaves
    /// it [`HostLock::NotRead`]; the lifecycle task sets it from the game
    /// model before a play start is judged.
    pub host_lock: HostLock,
    pub image: Image,
    /// A GPU of a known vendor is there, or the override names one.
    pub gpu_known: bool,
    /// Another thread or process holds the session lock of the sandbox.
    pub busy: bool,
    /// Whether podman answered the listing the running sessions come from.
    pub listing: Listing,
    /// Every configured sandbox, for the rules between sessions.
    pub seats: BTreeMap<Sid, Seat>,
}

/// The session image of this instance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Image {
    /// `launcher`: it carries the launcher label. `contract`: the value of
    /// its contract label, empty without one.
    Present {
        launcher: bool,
        contract: String,
    },
    Missing,
    /// podman did not answer.
    NoAnswer(String),
    /// podman failed or is missing; the detail says how.
    Unreadable(String),
}

/// The listing the running sessions come from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Listing {
    /// podman answered; `foreign`: a session of an older version runs.
    Answered { foreign: bool },
    /// podman, or the folder of the session states, did not answer or
    /// failed: what runs is not known. The text names which.
    NoAnswer(String),
    /// Nobody listed. Refuses like silence, so a caller that forgets the
    /// listing never reads "nothing runs".
    NotListed,
}

/// The games a desktop process holds, by name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostLock {
    /// Read from the game model; empty when none is held.
    Read(Vec<String>),
    /// Nobody read it. A play start refuses with `no_answer`: read as
    /// "none held", a start would move a prefix a desktop game runs in.
    NotRead,
}

/// The folders the games of one sandbox's session write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GameWrites {
    /// Read from the game model; empty when no game mounts a folder
    /// writable (a login session mounts none).
    Read(GameFolders),
    /// Nobody read them. Refuses with `no_answer` for the sandbox that
    /// starts and for every running one it is compared with: read as
    /// "none", two sessions would write one folder, silently.
    NotRead,
}

/// The folders the games of one sandbox write, as plain host paths, each
/// as configured and as resolved. The lock folder is no such folder: the
/// session binds it read-only.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GameFolders {
    /// The game entries' own `:rw` mounts: written without any lock.
    pub mounts: Vec<PathBuf>,
    /// The shared and desktop prefix folders: a game runs in one only
    /// while it holds that folder's prefix lock (exit 75 otherwise).
    pub prefixes: Vec<PathBuf>,
}

/// What the rules between sessions compare of one sandbox. None where a
/// part cannot be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Seat {
    /// The SteamID64s its Steam may log into: the active account of
    /// `loginusers.vdf`, else every named one. Empty without a login.
    pub accounts: Option<Vec<u64>>,
    /// The folders its session writes besides the games' that another
    /// session could reach: the HOME and the writable extra mounts, each as
    /// configured and as resolved. The rules compare those of the sandbox
    /// that starts; a running session is judged by what it started with
    /// ([`SessionInfo::started_with`]).
    pub writes: Option<Vec<PathBuf>>,
    /// The folders its games write. `gates::facts` leaves them
    /// [`GameWrites::NotRead`] in every seat; the lifecycle sets them from
    /// the game model in every configured seat before the rules run. A
    /// seat left unset refuses with `no_answer` for the sandbox that
    /// starts.
    pub games: GameWrites,
}

/// The resolution presets: a start of a sandbox that asks offers their
/// names (`Blocker.choices`); name, width, height, refresh (F-CFG-11).
pub use crate::sandbox::PRESETS as RESOLUTION_PRESETS;
