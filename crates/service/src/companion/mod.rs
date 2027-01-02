//! The companion, part of `podstage serve` (0.11 design 6.2, 6.8): keeps
//! the head container running ([`supervise`]), answers the head's calls
//! ([`calls`]), tells the head the device and app lists, and once a
//! second stops a device's session whose stream ended for good, reaps
//! sessions that ended on their own and pushes the lists anew when they
//! changed ([`tick`]).
//!
//! While the tray shows it, it also asks the head whether a Moonlight
//! pairing waits for a PIN ([`pairing`]).
//!
//! No start, stop or save of a surface or the CLI waits on it: those go
//! through the core as they would without it, and the companion reads
//! what they wrote. A write of the CLI (a pairing, a rights change, a
//! sandbox) reaches the head with the next tick, which rebuilds the lists
//! and pushes what differs.

pub mod calls;
mod pairing;
pub mod supervise;
pub mod tick;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use podstage_core::error::Result;
use podstage_core::ops::host;
use podstage_core::run::Ctx;
use podstage_core::session::headlink::Head;
use podstage_proto::Sid;
use podstage_proto::api::PendingPairing;
use podstage_proto::host::{HeadApp, HeadDevice, StreamPhase};
use tokio::sync::watch;
use tokio::task::JoinHandle;

use crate::server::Shared;
use crate::tray::events::Streams;

/// What a push waits for the head socket.
const PUSH_CONNECT: Duration = Duration::from_secs(5);

/// How the companion runs.
#[derive(Debug, Clone)]
pub struct CompanionOpts {
    /// The environment's language, for a config that says `auto`: the
    /// sentences Moonlight shows for a refused launch.
    pub lang: String,
    pub timing: Timing,
}

/// The companion's waits. Defaults are the design's; a test shortens them.
#[derive(Debug, Clone)]
pub struct Timing {
    /// One tick ([`tick`]).
    pub tick: Duration,
    /// The first wait before the head starts again after it ended.
    pub first_backoff: Duration,
    /// The longest such wait.
    pub max_backoff: Duration,
    /// A head that ran this long starts again after the first wait.
    pub steady: Duration,
    /// The longest the session image's facts are kept
    /// ([`podstage_core::podman::image::Cache`]): a surface's state reads
    /// them anew at most this often, and the head is compared with them
    /// every tick without a podman call of its own.
    pub image_check: Duration,
    /// How often a head without a session image looks for one, on the
    /// context's clock.
    pub image_poll: Duration,
    /// What a start of the head waits for its socket.
    pub connect: Duration,
    /// What a launch or resume is answered within: the contract's
    /// `launch_answer_s`.
    pub answer: Duration,
}

impl Default for Timing {
    fn default() -> Timing {
        Timing {
            tick: Duration::from_secs(1),
            first_backoff: Duration::from_secs(1),
            max_backoff: Duration::from_secs(30),
            steady: Duration::from_secs(60),
            image_check: podstage_core::podman::image::FACTS_AGE,
            image_poll: Duration::from_secs(30),
            connect: Duration::from_secs(20),
            answer: Duration::from_secs(podstage_proto::host::LAUNCH_ANSWER_S),
        }
    }
}

/// The device and app lists the head was told.
type Payload = (Vec<HeadDevice>, Vec<HeadApp>);

/// What the companion's tasks share.
#[derive(Default)]
pub struct Companion {
    /// A subscribed connection to the head stands.
    up: AtomicBool,
    /// The sandboxes a launch is under way for, with the launching
    /// device's `cert_sha256`: held from the call to its answer, the cold
    /// start included (no prepare marks the stream before it).
    holds: Mutex<BTreeMap<Sid, String>>,
    /// What the head was told last; None makes the next push send it.
    pushed: Mutex<Option<Payload>>,
    /// The detail of the last failed push, logged once.
    push_failed: Mutex<Option<String>>,
    /// The head waits for the session image ([`supervise`]).
    image_missing: AtomicBool,
    /// Somebody shows whether a pairing waits: the head is asked.
    watched: AtomicBool,
    /// The Moonlight pairings that wait for a PIN.
    pairing: Mutex<Vec<PendingPairing>>,
    /// The stream of each running session at the last tick, None before
    /// the first; the tray tells its changes.
    streams: Mutex<Option<Streams>>,
    /// The sessions of `streams` a device receives frames from.
    streaming: watch::Sender<BTreeSet<Sid>>,
    /// Steam loads games that were ordered ([`crate::steam_work`]).
    loading: watch::Sender<bool>,
}

impl Companion {
    /// A subscribed connection to the head stands.
    pub fn up(&self) -> bool {
        self.up.load(Ordering::Acquire)
    }

    /// Marks the head up or down. Down forgets what it was told: a head
    /// that starts again knows nothing.
    pub fn set_up(&self, up: bool) {
        if !up {
            *lock(&self.pushed) = None;
            self.set_pairing(Vec::new());
        }
        self.up.store(up, Ordering::Release);
    }

    /// The head waits for the session image to be built.
    pub fn image_missing(&self) -> bool {
        self.image_missing.load(Ordering::Acquire)
    }

    /// Records whether it waits; true when that changed.
    pub fn set_image_missing(&self, missing: bool) -> bool {
        self.image_missing.swap(missing, Ordering::AcqRel) != missing
    }

    /// From now on the head is asked whether a pairing waits.
    pub fn watch_pairing(&self) {
        self.watched.store(true, Ordering::Release);
    }

    fn watched(&self) -> bool {
        self.watched.load(Ordering::Acquire)
    }

    /// The Moonlight pairings that wait for a PIN.
    pub fn pairing(&self) -> Vec<PendingPairing> {
        lock(&self.pairing).clone()
    }

    /// Records them; true when that changed.
    pub fn set_pairing(&self, waiting: Vec<PendingPairing>) -> bool {
        let mut kept = lock(&self.pairing);
        let changed = *kept != waiting;
        *kept = waiting;
        changed
    }

    /// The streams of the running sessions as the last tick read them.
    pub fn streams(&self) -> Option<Streams> {
        lock(&self.streams).clone()
    }

    /// Records them; true when that changed.
    pub fn set_streams(&self, streams: Streams) -> bool {
        let mut kept = lock(&self.streams);
        let changed = kept.as_ref() != Some(&streams);
        let live: BTreeSet<Sid> = streams
            .iter()
            .filter(|(_, s)| s.state.known() == Some(StreamPhase::Streaming))
            .map(|(sid, _)| sid.clone())
            .collect();
        *kept = Some(streams);
        self.streaming.send_if_modified(|was| {
            let differs = *was != live;
            *was = live;
            differs
        });
        changed
    }

    /// Follows the sessions a device receives frames from now.
    pub fn streaming(&self) -> watch::Receiver<BTreeSet<Sid>> {
        self.streaming.subscribe()
    }

    /// Records whether Steam loads ordered games now.
    pub fn set_loading(&self, loading: bool) {
        self.loading
            .send_if_modified(|was| std::mem::replace(was, loading) != loading);
    }

    /// Follows whether Steam loads ordered games.
    pub fn loading(&self) -> watch::Receiver<bool> {
        self.loading.subscribe()
    }

    /// Holds `sid` for `device` while the guard lives; the holder's
    /// `cert_sha256` when another device holds it.
    pub fn hold(self: &Arc<Self>, sid: &Sid, device: &str) -> std::result::Result<Hold, String> {
        let mut holds = lock(&self.holds);
        match holds.get(sid) {
            Some(holder) if !holder.eq_ignore_ascii_case(device) => Err(holder.clone()),
            Some(_) => Ok(Hold {
                companion: self.clone(),
                sid: None,
            }),
            None => {
                holds.insert(sid.clone(), device.to_owned());
                Ok(Hold {
                    companion: self.clone(),
                    sid: Some(sid.clone()),
                })
            }
        }
    }

    /// Whether a launch holds `sid` now.
    pub fn held(&self, sid: &Sid) -> bool {
        lock(&self.holds).contains_key(sid)
    }

    /// Forgets what the head was told: the next push sends both lists. For
    /// a list sent past this record (a pairing's), which can be older than
    /// a revoke the record already saw; the head would keep it for good.
    pub fn forget_pushed(&self) {
        *lock(&self.pushed) = None;
    }

    /// Tells the head the lists ([`host::payload`]) on a connection of its
    /// own while it is up: each list that differs from the last one sent,
    /// both with `force`. True when it sent one. Blocks.
    pub fn push(&self, ctx: &Ctx, force: bool) -> Result<bool> {
        if !self.up() {
            return Ok(false);
        }
        let (devices, apps) = host::payload(ctx)?;
        let mut pushed = lock(&self.pushed);
        let last = if force { None } else { pushed.as_ref() };
        let send_devices = last.is_none_or(|(d, _)| *d != devices);
        let send_apps = last.is_none_or(|(_, a)| *a != apps);
        if !send_devices && !send_apps {
            return Ok(false);
        }
        let mut head = Head::connect(ctx, PUSH_CONNECT)?;
        if send_devices {
            head.devices_set(devices.clone())?;
        }
        // A failure below leaves `pushed` as it was: the next push sends
        // the devices again, which the head takes as they are.
        if send_apps {
            head.apps_set(apps.clone())?;
        }
        *pushed = Some((devices, apps));
        Ok(true)
    }

    /// [`Companion::push`], a failure logged once until it changes or a
    /// push succeeds: the head keeps the lists it had.
    pub fn push_logged(&self, ctx: &Ctx, force: bool) {
        let result = self.push(ctx, force);
        let mut last = lock(&self.push_failed);
        match result {
            Ok(_) => *last = None,
            Err(e) => {
                if last.as_deref() != Some(e.detail.as_str()) {
                    log::warn!("the head keeps its device and app lists: {e}");
                    *last = Some(e.detail);
                }
            }
        }
    }
}

/// A launch's hold of a sandbox; released on drop.
pub struct Hold {
    companion: Arc<Companion>,
    /// None for a hold the same device had already.
    sid: Option<Sid>,
}

impl Drop for Hold {
    fn drop(&mut self) {
        if let Some(sid) = &self.sid {
            lock(&self.companion.holds).remove(sid);
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The companion's tasks: the head's keeper and the tick.
pub(crate) fn spawn(shared: &Arc<Shared>, opts: CompanionOpts) -> Vec<JoinHandle<()>> {
    let opts = Arc::new(opts);
    vec![
        tokio::spawn(supervise::run(shared.clone(), opts.clone())),
        tokio::spawn(tick::run(shared.clone(), opts.clone())),
        tokio::spawn(pairing::run(shared.clone(), opts)),
    ]
}
