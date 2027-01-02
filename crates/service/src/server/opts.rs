//! How `serve` runs: the options and the transport limits.

use std::net::{SocketAddr, SocketAddrV4};
use std::path::PathBuf;
use std::time::Duration;

use podstage_core::doctor::Host;
use podstage_proto::api::Route;
use podstage_proto::api::limits::{
    BODY_IMAGE_BYTES, BODY_JSON_BYTES, CONNECTIONS_MAX, CONNECTIONS_PER_PEER, DRAIN_BODY_FACTOR,
    DRAIN_S, HANDLER_S, HEADERS_MAX, SOCKET_TIMEOUT_S,
};

use super::{AwakeOpts, DiscoveryOpts};
use crate::companion::CompanionOpts;
use crate::discovery::Responder;
use crate::local::OwnerLookup;
#[cfg(feature = "stand-ins")]
use crate::routes::Handler;
use crate::snapshot;
use crate::tray::TrayOpts;
use crate::wake::WakeLookup;

/// How long a whole request body may take, whatever the gaps between its
/// frames. The service's own bound, not a contract limit: without it a
/// client sending a byte every few seconds holds a slot for as long as
/// the body lasts.
pub const BODY_TOTAL_S: u64 = 60;

/// The TCP slots only loopback peers take: what the host's own web
/// session finds while LAN peers hold every other slot. The service's own
/// bound, not a contract limit.
pub const LOOPBACK_SLOTS: usize = 8;

/// The client package downloads one TCP peer address holds open at once.
/// A download that reads a little every few seconds holds its connection
/// as long as the file lasts. The service's own bound.
pub const DOWNLOADS_PER_PEER: usize = 2;

/// The transport limits. Defaults are the contract's (and
/// [`BODY_TOTAL_S`], [`LOOPBACK_SLOTS`], [`DOWNLOADS_PER_PEER`]); a test
/// shortens the times and the counts.
#[derive(Debug, Clone)]
pub struct Limits {
    pub headers_max: usize,
    pub connections_max: usize,
    /// The TCP connections one peer address holds open at most; one past
    /// it is closed at once, without an answer.
    pub connections_per_peer: usize,
    /// The TCP slots of `connections_max` a peer that is not loopback
    /// never takes; past the rest it is closed at once, without an answer.
    pub loopback_slots: usize,
    /// The client package downloads one TCP peer address holds open;
    /// one past it answers `too_many`.
    pub downloads_per_peer: usize,
    /// The longest a handler may run before the answer is `timeout`
    /// ([`handler_limit`]).
    pub handler: Duration,
    /// The longest gap: a head, a body frame, a write that makes no
    /// progress.
    pub socket_timeout: Duration,
    /// The longest a whole body may take.
    pub body_total: Duration,
    /// How long a refused body is read and dropped before the close.
    pub drain: Duration,
    /// Bytes drained: this times the route's body cap.
    pub drain_factor: u64,
    pub body_json: u64,
    pub body_image: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            headers_max: HEADERS_MAX as usize,
            connections_max: CONNECTIONS_MAX as usize,
            connections_per_peer: CONNECTIONS_PER_PEER as usize,
            loopback_slots: LOOPBACK_SLOTS,
            downloads_per_peer: DOWNLOADS_PER_PEER,
            handler: Duration::from_secs(HANDLER_S),
            socket_timeout: Duration::from_secs(SOCKET_TIMEOUT_S),
            body_total: Duration::from_secs(BODY_TOTAL_S),
            drain: Duration::from_secs(DRAIN_S),
            drain_factor: DRAIN_BODY_FACTOR,
            body_json: BODY_JSON_BYTES,
            body_image: BODY_IMAGE_BYTES,
        }
    }
}

/// The routes the handler limit would cut while they work as meant; a
/// `timeout` answer would report as failed what goes on and succeeds:
///
/// | route | why its time has no bound |
/// |---|---|
/// | `settings.quit` | answers once every session stopped (each stop may take its container's grace and podman's); the service ends after it |
/// | `games.delete` | with `delete_prefix` removes the whole prefix, a game installed inside it included |
/// | `sandboxes.rename` | moves the HOME and the overlay storage; across file systems, or finishing a cut-short root move first, it copies them (`cp -a`) |
/// | `saves.command` | `sync` and `restore` copy the save tree of the game |
///
/// Every other route without a lane is bounded by its own steps: config and
/// state files, external programs with their timeouts, `devices.pair` up
/// to `HEAD_CONNECT` plus `PAIR_WAIT` and `play.stream` up to the player's
/// answer about a second device (`ASK_WAIT`; a test holds both below the
/// limit). A route whose time grows with the data it touches goes here or
/// becomes a job.
pub const HANDLER_UNBOUNDED: &[&str] = &[
    "settings.quit",
    "games.delete",
    "sandboxes.rename",
    "saves.command",
];

/// The time `route`'s handler may take: [`Limits::handler`]. None for a
/// job route, whose handler only checks and starts the job (the job's own
/// steps bound it, a session start up to 110 s), and for
/// [`HANDLER_UNBOUNDED`]. A handler past its limit is not cut, a thread
/// cannot be: its answer is `timeout`, its work runs on, and its blocking
/// thread stays taken until it ends.
pub fn handler_limit(limits: &Limits, route: &Route) -> Option<Duration> {
    if route.lane.is_some() || HANDLER_UNBOUNDED.contains(&route.id) {
        return None;
    }
    Some(limits.handler)
}

/// How `serve` runs.
pub struct ServeOpts {
    /// The LAN bind instead of `0.0.0.0:<web.port>`; its port is also the
    /// loopback bind's (`127.0.0.1`) while LAN access is off. Port 0 takes
    /// a free port once and keeps it across a LAN switch.
    pub tcp: Option<SocketAddr>,
    /// LAN access on or off instead of `web.lan`, for this run.
    pub lan: Option<bool>,
    /// The TCP port instead of `web.port`, for this run.
    pub port: Option<u16>,
    pub limits: Limits,
    /// Builds `State`; [`snapshot::default_builder`] by default.
    pub state: snapshot::Builder,
    /// Handlers that take the place of the areas' for their route ids: a
    /// test replaces a route's handler through one. Only with the test
    /// feature `stand-ins`: the product build has no field to set.
    #[cfg(feature = "stand-ins")]
    pub stand_ins: Vec<(&'static str, Handler)>,
    /// The binary (or AppImage) this service runs from; its build is
    /// recorded at the start ([`unit::record_served`]). None: no record.
    pub launcher: Option<PathBuf>,
    /// Where the process tree is read for that record; `/proc` when None.
    pub proc_root: Option<PathBuf>,
    /// The mDNS record, kept as [`Shared::discovery`] says; None publishes
    /// nothing, whatever the handle says.
    pub discovery: Option<DiscoveryOpts>,
    /// How the service answers mDNS queries for its records while avahi
    /// does not run; None: it never does. Needs `discovery`.
    pub responder: Option<Responder>,
    /// Where the search for other podstages browses by itself when
    /// `avahi-browse` gives no answer ([`crate::handover`]); None: nowhere.
    pub search: Option<SocketAddrV4>,
    /// Who owns the socket at the far end of a TCP connection;
    /// [`local::proc_owner`] over `/proc` when None. A test passes a fake.
    pub owner: Option<OwnerLookup>,
    /// The MAC address that wakes this host, by the address a device reached;
    /// [`crate::wake::armed_card`] over `/sys/class/net` when None. A test
    /// passes a fake.
    pub wake: Option<WakeLookup>,
    /// The tray on the session bus; None shows none.
    pub tray: Option<TrayOpts>,
    /// The head and its calls ([`crate::companion`]); None runs no head.
    pub companion: Option<CompanionOpts>,
    /// Automatic sleep held off while a device streams ([`crate::awake`]);
    /// None leaves it alone. Needs `companion`, which reads the streams.
    pub awake: Option<AwakeOpts>,
    /// The host whose fetched NVIDIA graphics part is kept at the driver's
    /// version (`crate::nvidia_part`); None looks at none.
    pub nvidia_part: Option<Host>,
    /// The host whose session image is kept at this version
    /// ([`crate::image_build`]); None looks at none.
    pub image_build: Option<Host>,
    /// The orders for Steam's games are worked on ([`crate::steam_work`]).
    pub steam_work: bool,
}

impl Default for ServeOpts {
    fn default() -> Self {
        ServeOpts {
            tcp: None,
            lan: None,
            port: None,
            limits: Limits::default(),
            state: snapshot::default_builder(),
            #[cfg(feature = "stand-ins")]
            stand_ins: Vec::new(),
            launcher: None,
            proc_root: None,
            discovery: None,
            responder: None,
            search: None,
            owner: None,
            wake: None,
            tray: None,
            companion: None,
            awake: None,
            nvidia_part: None,
            image_build: None,
            steam_work: false,
        }
    }
}
