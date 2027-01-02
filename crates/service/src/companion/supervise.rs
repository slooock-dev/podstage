//! The head's keeper: starts the head container ([`host::start_head`],
//! the identity and the caps first), proves and subscribes to it, tells
//! it the lists and answers its calls. A head that ends or is refused
//! starts again after a wait that doubles from the first to the longest
//! ([`Backoff`]); a head of an image the session image no longer is
//! starts again at once, or it keeps offering the old image's codecs, and
//! so does one whose GPU probe was dropped ([`host::probe_due`]). At
//! the service's stop the head stops with it.
//!
//! The head's ports are open on the LAN only with a reason ([`host::listen`]):
//! access from the network, or a paired Moonlight. Each tick compares the
//! two, and a change starts the head again with the other network; it is
//! announced over mDNS only while its ports are open.
//!
//! No podman call watches the head: its end closes the subscribed
//! connection, and its image is compared every tick with the facts the
//! snapshot holds, which a job's start or end and a surface's read past
//! their age look up anew. A rebuild by the CLI while nothing reads
//! restarts the head only at the next such look.
//!
//! Without a session image of this version nothing starts and nothing backs
//! off: the keeper waits until a look finds one ([`wait_for_image`]).
//!
//! A failure is one log line per new reason: the service serves on
//! without the head, Moonlight sees no host until it runs.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use podstage_core::config;
use podstage_core::error::{Error, Result};
use podstage_core::ops::host;
use podstage_core::podman::argv::Listen;
use podstage_core::podman::image::Facts;
use podstage_core::session::apps;
use podstage_core::session::headlink::Head;
use podstage_proto::Code;
use tokio::sync::{mpsc, watch};

use super::calls::{self, DeviceCalls, Handler};
use super::{CompanionOpts, Timing};
use crate::discovery;
use crate::server::Shared;

/// What one try to reach the head's socket waits; tries repeat until
/// [`Timing::connect`] while the service runs.
const CONNECT_SLICE: Duration = Duration::from_millis(500);

/// Calls read ahead of their answers.
const CALLS_QUEUED: usize = 16;

/// The waits between starts of the head: [`Timing::first_backoff`],
/// doubled per start up to [`Timing::max_backoff`]; a head that ran
/// [`Timing::steady`] counts as a new outage.
#[derive(Debug, Clone)]
pub struct Backoff {
    first: Duration,
    max: Duration,
    steady: Duration,
    next: Duration,
}

impl Backoff {
    pub fn new(timing: &Timing) -> Backoff {
        Backoff {
            first: timing.first_backoff,
            max: timing.max_backoff,
            steady: timing.steady,
            next: timing.first_backoff,
        }
    }

    /// The wait before the next start, after a head that ran `ran`.
    pub fn after(&mut self, ran: Duration) -> Duration {
        if ran >= self.steady {
            self.next = self.first;
        }
        let wait = self.next;
        self.next = self.next.saturating_mul(2).min(self.max);
        wait
    }

    /// The next wait is the first.
    pub fn reset(&mut self) {
        self.next = self.first;
    }
}

/// How a run of the head ended.
enum End {
    /// The service stops.
    Stop,
    /// The head ended, or never served: the reason.
    Lost(String),
    /// The session image changed under it.
    Outdated,
    /// The GPU is to be probed again.
    Probe,
    /// Its ports belong elsewhere now.
    Moved(Listen),
    /// No session image of this version is built: the reason.
    NoImage(String),
}

pub(super) async fn run(shared: Arc<Shared>, opts: Arc<CompanionOpts>) {
    let mut stop = shared.stop_signal();
    let mut backoff = Backoff::new(&opts.timing);
    let mut last: Option<String> = None;
    let mut jobs = shared.jobs.changes();
    loop {
        if *stop.borrow() {
            break;
        }
        let began = Instant::now();
        // Before the start's look at the image: a job that ends during or
        // after it is a change to the waits below, and their look is a new
        // one. Taken later, a build that ends in between is missed without
        // a sign until the next look.
        shared.snapshot.image().note(*jobs.borrow_and_update());
        let end = keep(&shared, &opts, &mut stop, &mut jobs).await;
        if shared.companion.up() {
            last = None;
        }
        down(&shared);
        let wait = match end {
            End::Stop => break,
            End::NoImage(why) => {
                if last.as_deref() != Some(why.as_str()) {
                    log::info!("the head waits: {why}");
                    last = Some(why);
                }
                set_image_missing(&shared, true);
                if !wait_for_image(&shared, &opts, &mut stop, &mut jobs).await {
                    break;
                }
                // Built: the start below runs the identity and the caps
                // first, which takes seconds.
                set_image_missing(&shared, false);
                backoff.reset();
                continue;
            }
            End::Outdated => {
                log::info!("the session image changed: the head starts again");
                backoff.reset();
                continue;
            }
            End::Probe => {
                log::info!("the head starts again: the GPU is probed anew");
                backoff.reset();
                continue;
            }
            End::Moved(to) => {
                log::info!(
                    "the head starts again: its ports {}",
                    match to {
                        Listen::Lan => "open on the LAN",
                        Listen::Closed => "close, no Moonlight needs them",
                    }
                );
                backoff.reset();
                continue;
            }
            End::Lost(why) => {
                if last.as_deref() != Some(why.as_str()) {
                    log::warn!("the head does not serve, it starts again: {why}");
                    last = Some(why);
                }
                backoff.after(began.elapsed())
            }
        };
        tokio::select! {
            _ = tokio::time::sleep(wait) => {}
            _ = discovery::stopped(&mut stop) => break,
        }
    }
    down(&shared);
    let ctx = shared.ctx.clone();
    match blocking(move || host::stop_head(&ctx)).await {
        Ok(_) => {}
        // Silent otherwise: the head would serve on without the service.
        // The next service start stops it before its own head.
        Err(e) => log::warn!("the head was not stopped: {e}"),
    }
}

/// One run of the head, from its start to its end. `jobs` has seen the
/// changes before the start.
async fn keep(
    shared: &Arc<Shared>,
    opts: &CompanionOpts,
    stop: &mut watch::Receiver<bool>,
    jobs: &mut watch::Receiver<u64>,
) -> End {
    let (ctx, image) = (shared.ctx.clone(), shared.snapshot.image().clone());
    // A register that does not read names no Moonlight the head could serve.
    let listen = listen(shared).await.unwrap_or(Listen::Closed);
    // Awaited to its end: a start cut off by the stop would leave a head
    // the stop below does not see.
    let started = blocking(move || host::start_head(&ctx, &image, listen)).await;
    if !matches!(&started, Err(e) if e.code == Code::ImageMissing) {
        set_image_missing(shared, false);
    }
    let ran = match started {
        Ok(started) => started.image,
        Err(e) if e.code == Code::ImageMissing => return End::NoImage(e.detail),
        Err(e) => return End::Lost(e.to_string()),
    };
    let until = Instant::now() + opts.timing.connect;
    let head = loop {
        if *stop.borrow() {
            return End::Stop;
        }
        let ctx = shared.ctx.clone();
        match blocking(move || Head::connect(&ctx, CONNECT_SLICE)).await {
            Ok(head) => break head,
            Err(e) if e.code == Code::NoAnswer && Instant::now() < until => {}
            Err(e) => return End::Lost(e.to_string()),
        }
    };
    let calls = match blocking(move || head.subscribe()).await {
        Ok(calls) => calls,
        Err(e) => return End::Lost(e.to_string()),
    };
    let replier = calls.replier();
    shared.companion.set_up(true);
    log::info!("the head serves");
    if listen == Listen::Lan {
        announce(shared).await;
    }
    let (ctx, companion) = (shared.ctx.clone(), shared.companion.clone());
    let _ = blocking(move || {
        companion.push_logged(&ctx, true);
        Ok(())
    })
    .await;
    shared.touch();

    let (tx, mut rx) = mpsc::channel(CALLS_QUEUED);
    let flag = Arc::new(AtomicBool::new(false));
    let _raised = Raise(flag.clone());
    let mut reader = {
        let flag = flag.clone();
        tokio::task::spawn_blocking(move || calls::read(calls, &tx, &flag))
    };
    let handler: Arc<dyn Handler> = Arc::new(DeviceCalls {
        ctx: shared.ctx.clone(),
        companion: shared.companion.clone(),
        lang: opts.lang.clone(),
    });
    let mut check = tokio::time::interval(opts.timing.tick);
    check.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    check.tick().await;
    loop {
        tokio::select! {
            call = rx.recv() => match call {
                Some(call) => {
                    let wait = opts.timing.answer;
                    tokio::spawn(calls::answer(handler.clone(), replier.clone(), call, wait));
                }
                None => {
                    let why = match (&mut reader).await {
                        Ok(Some(e)) => e.to_string(),
                        _ => "the head closed its connection".to_owned(),
                    };
                    return End::Lost(why);
                }
            },
            _ = check.tick() => {
                let now = shared.snapshot.image().peek().flatten();
                if host::head_outdated(&ran, now.as_ref()) {
                    return End::Outdated;
                }
                if host::probe_due(&shared.ctx) {
                    return End::Probe;
                }
                // A register that does not read leaves the head where it is.
                match self::listen(shared).await {
                    Ok(now) if now != listen => return End::Moved(now),
                    _ => {}
                }
            }
            // A job started or ended: a build or a prune may have made
            // another image. One look, shared with the next state build.
            Ok(()) = jobs.changed() => {
                let generation = *jobs.borrow_and_update();
                let (ctx, image) = (shared.ctx.clone(), shared.snapshot.image().clone());
                let looked = blocking(move || {
                    image.note(generation);
                    image.get(&ctx)
                })
                .await;
                match looked {
                    Ok(now) if host::head_outdated(&ran, now.as_ref()) => return End::Outdated,
                    Ok(_) => {}
                    // No answer is not "another image": the head stays.
                    Err(e) => log::debug!("the head's image is not compared: {e}"),
                }
            }
            _ = discovery::stopped(stop) => return End::Stop,
        }
    }
}

/// [`host::listen`] for the LAN access this service runs with
/// (`serve --bind` included).
async fn listen(shared: &Arc<Shared>) -> Result<Listen> {
    let (ctx, lan) = (shared.ctx.clone(), shared.lan_bound());
    blocking(move || host::listen(&ctx, lan)).await
}

/// Asks for the Moonlight record of the head that serves now.
async fn announce(shared: &Arc<Shared>) {
    let ctx = shared.ctx.clone();
    shared.discovery.set_head_addresses(discovery::host_ipv4());
    let named = blocking(move || {
        config::load(&ctx).map(|cfg| (cfg.host.name_in_use(&ctx), cfg.host.port_base))
    });
    match named.await {
        Ok((name, port)) => shared
            .discovery
            .set_head(Some((apps::safe_name(&name), port))),
        Err(e) => log::warn!("the head is not announced: {e}"),
    }
}

/// Records whether the head waits for the image; the tray reads a change.
fn set_image_missing(shared: &Shared, missing: bool) {
    if shared.companion.set_image_missing(missing) {
        shared.touch();
    }
}

/// Returns true once a session image exists that this build can talk to
/// ([`Facts::unfit`]), false at the service's stop. It looks after a job
/// started or ended (a build through podstage) and every
/// [`Timing::image_poll`] (a build by the CLI); a look of any other reader
/// counts too. `jobs` has seen the changes before the look that found no
/// image.
async fn wait_for_image(
    shared: &Arc<Shared>,
    opts: &CompanionOpts,
    stop: &mut watch::Receiver<bool>,
    jobs: &mut watch::Receiver<u64>,
) -> bool {
    let mut check = tokio::time::interval(opts.timing.tick);
    check.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut looked = shared.ctx.clock.monotonic();
    loop {
        let generation = tokio::select! {
            _ = check.tick() => {
                if fits(shared.snapshot.image().peek().flatten()) {
                    return true;
                }
                let waited = shared.ctx.clock.monotonic().saturating_duration_since(looked);
                if waited < opts.timing.image_poll {
                    continue;
                }
                None
            }
            Ok(()) = jobs.changed() => Some(*jobs.borrow_and_update()),
            _ = discovery::stopped(stop) => return false,
        };
        looked = shared.ctx.clock.monotonic();
        let (ctx, image) = (shared.ctx.clone(), shared.snapshot.image().clone());
        let found = blocking(move || {
            match generation {
                Some(generation) => image.note(generation),
                None => image.forget(),
            }
            image.get(&ctx)
        })
        .await;
        match found {
            Ok(facts) if fits(facts.clone()) => return true,
            Ok(_) => {}
            Err(e) => log::debug!("the session image is not looked up: {e}"),
        }
    }
}

fn fits(image: Option<Facts>) -> bool {
    image.is_some_and(|facts| facts.unfit().is_none())
}

/// The head is down: not up, not announced.
fn down(shared: &Shared) {
    let was = shared.companion.up();
    shared.companion.set_up(false);
    shared.discovery.set_head(None);
    if was {
        shared.touch();
    }
}

/// Raises the reader's stop flag when a run of the head ends, however.
struct Raise(Arc<AtomicBool>);

impl Drop for Raise {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

/// `f` on the blocking pool; a panic in it is `Code::Internal`.
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(f).await.unwrap_or_else(|e| {
        Err(Error::new(
            Code::Internal,
            format!("the companion's job failed: {e}"),
        ))
    })
}
