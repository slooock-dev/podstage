//! `State`, the answer of `play.state`: built on request and cached for
//! `STATE_CACHE_MS`, so many clients polling at once cost one build per
//! second. Nothing runs while nobody asks.
//!
//! A config write and a job that starts or ends show at once: the cache
//! is keyed by the config revision and the jobs' generation besides its
//! age. A failed build is not cached; the next request tries again.
//!
//! Every new build is also handed to [`Snapshot::subscribe`]rs: the one
//! read the pages make feeds the tray too (R-UI-03), so the tray needs no
//! reading of its own while a page polls. A failed build hands out
//! nothing: a reader keeps the last good state, and nothing reads a
//! failure as "the session ended".
//!
//! The session image's facts come from one [`image::Cache`] the snapshot
//! keeps: a build reads them when a job started or ended since (its
//! generation is noted), otherwise at most once per the cache's age. The
//! companion compares the head with the same facts.
//!
//! The builder is a parameter; the service's is [`default_builder`], the
//! core's state from the session monitor. Whatever the builder, a reader
//! gets the state through [`Snapshot::for_reader`], which reduces the jobs
//! of local-only routes for a non-local reader.
//!
//! One build serves every reader. It judges the start gates as a device;
//! whoever is at the host (`get`, `rebuild`, `subscribe`, the local reader
//! of `for_reader`) gets it through [`play::at_host`]. The build marks
//! every sandbox allowed; `for_reader` marks a device's own rights
//! (`auth::rights`), one register read per hand-out.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use podstage_core::auth::rights::{self, Sandboxes};
use podstage_core::config;
use podstage_core::error::Result;
use podstage_core::monitor::Monitor;
use podstage_core::ops::play;
use podstage_core::podman::image;
use podstage_core::run::{Caller, Ctx};
use podstage_proto::api::limits::{POLL_MISSED_MAX, POLL_STATE_MS, STATE_CACHE_MS};
use podstage_proto::api::{CallerKind, JobSummary, State};

use tokio::sync::watch;

use crate::jobs::Jobs;

/// Builds a `State` from the running jobs and the image facts held.
pub type Builder = Arc<dyn Fn(&Ctx, Vec<JobSummary>, &image::Cache) -> Result<State> + Send + Sync>;

const MAX_AGE: Duration = Duration::from_millis(STATE_CACHE_MS);

pub struct Snapshot {
    builder: Builder,
    cache: Mutex<Option<Cached>>,
    /// When the last build started; apart from `cache`, whose lock a
    /// build holds.
    built_at: Mutex<Option<Instant>>,
    image: Arc<image::Cache>,
    built: watch::Sender<Option<Arc<State>>>,
    /// When a local reader last read the state ([`Snapshot::page_open`]).
    local_read: Mutex<Option<Instant>>,
}

/// How long after its last read a local page counts as open: the polls it
/// may miss before the web UI itself calls the host lost.
const PAGE_OPEN: Duration = Duration::from_millis(POLL_STATE_MS * POLL_MISSED_MAX);

struct Cached {
    at: Instant,
    revision: u64,
    generation: u64,
    built: Built,
}

/// One build, as a device reads it and as the host does.
#[derive(Clone)]
struct Built {
    device: Arc<State>,
    host: Arc<State>,
}

impl Snapshot {
    pub fn new(builder: Builder, image: Arc<image::Cache>) -> Snapshot {
        Snapshot {
            builder,
            cache: Mutex::new(None),
            built_at: Mutex::new(None),
            image,
            built: watch::channel(None).0,
            local_read: Mutex::new(None),
        }
    }

    /// Each state as it is built, as the host reads it, the newest first on subscribing (None
    /// before the first build). A state served from the cache is not sent
    /// again.
    pub fn subscribe(&self) -> watch::Receiver<Option<Arc<State>>> {
        self.built.subscribe()
    }

    /// A local reader (the local web session's page, the CLI) read the
    /// state within [`PAGE_OPEN`]: the web UI counts as open, for the
    /// tray's "while the window is open".
    pub fn page_open(&self, ctx: &Ctx) -> bool {
        let read = *self
            .local_read
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        read.is_some_and(|at| ctx.clock.monotonic().saturating_duration_since(at) < PAGE_OPEN)
    }

    /// The session image's facts the builds read.
    pub fn image(&self) -> &Arc<image::Cache> {
        &self.image
    }

    /// When the last build started: its listing reaped the states of
    /// ended sessions on the way (`lifecycle::listing`). Never waits for a
    /// build.
    pub fn built_at(&self) -> Option<Instant> {
        *self.built_at.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Drops the cached state: the next read builds anew. For a change no
    /// route or job made, which a state cached before it would hide for as
    /// long as nothing else ages it. Waits for a build that runs, which may
    /// have read from before the change.
    pub(crate) fn invalidate(&self) {
        *self.cache.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }

    /// The current state as the host reads it. Blocks: reads the config file and may build.
    /// Callers at the same time wait for one build and share it. Crate only:
    /// a reader outside goes through [`Snapshot::for_reader`].
    pub(crate) fn get(&self, ctx: &Ctx, jobs: &Jobs) -> Result<Arc<State>> {
        Ok(self.read(ctx, jobs, false)?.host)
    }

    /// [`Snapshot::get`], built anew whatever the cache holds. For a read
    /// that must see the present: the tray's one read after a held end,
    /// which a state cached inside the hold would answer with the hold.
    /// Crate only, as [`Snapshot::get`].
    pub(crate) fn rebuild(&self, ctx: &Ctx, jobs: &Jobs) -> Result<Arc<State>> {
        Ok(self.read(ctx, jobs, true)?.host)
    }

    fn read(&self, ctx: &Ctx, jobs: &Jobs, anew: bool) -> Result<Built> {
        let mut cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
        let now = ctx.clock.monotonic();
        let revision = config::revision(ctx);
        let generation = jobs.generation();
        if !anew
            && let Some(c) = cache.as_ref()
            && now.saturating_duration_since(c.at) < MAX_AGE
            && c.revision == revision
            && c.generation == generation
        {
            return Ok(c.built.clone());
        }
        self.image.note(generation);
        let device = (self.builder)(ctx, jobs.running(), &self.image)?;
        *self.built_at.lock().unwrap_or_else(PoisonError::into_inner) = Some(now);
        let built = Built {
            host: Arc::new(play::at_host(&device)),
            device: Arc::new(device),
        };
        *cache = Some(Cached {
            at: now,
            revision,
            generation,
            built: built.clone(),
        });
        self.built.send_replace(Some(built.host.clone()));
        Ok(built)
    }

    /// The state as `caller` reads it: the local caller's as the host
    /// reads it, anyone else's as a device does, its `jobs` passed through
    /// [`Jobs::summaries_for`], `caller` naming the reader and each
    /// sandbox's `allowed` by the reader's rights (none without a caller).
    /// The snapshot is built once for every reader, from the unreduced
    /// `Jobs::running`; the reduction happens here, at the hand-out. The
    /// `state` route answers with this, never with `get`, whichever
    /// builder makes the snapshot.
    pub fn for_reader(
        &self,
        ctx: &Ctx,
        jobs: &Jobs,
        caller: Option<&Caller>,
    ) -> Result<Arc<State>> {
        let local = matches!(caller, Some(Caller::Local));
        if local {
            *self
                .local_read
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = Some(ctx.clock.monotonic());
        }
        let built = self.read(ctx, jobs, false)?;
        let (state, kind) = if local {
            (built.host, CallerKind::Local)
        } else {
            (built.device, CallerKind::Device)
        };
        let listed = jobs.summaries_for(&state.jobs, caller);
        let open = match caller {
            Some(Caller::Local) => Sandboxes::All,
            Some(device) => rights::of(ctx, device)?,
            None => Sandboxes::Only(Vec::new()),
        };
        let marked = state
            .sandboxes
            .iter()
            .all(|s| s.allowed == open.allows(&s.name));
        if listed == state.jobs && kind == state.caller && marked {
            return Ok(state);
        }
        let mut reduced = (*state).clone();
        reduced.jobs = listed;
        reduced.caller = kind;
        for sandbox in &mut reduced.sandboxes {
            sandbox.allowed = open.allows(&sandbox.name);
        }
        Ok(Arc::new(reduced))
    }
}

/// The core's state (`ops::play::state_cached`) with one monitor, which
/// keeps what it knows of the runners between builds; its start gates are
/// a device's.
pub fn default_builder() -> Builder {
    let monitor = Mutex::new(Monitor::new());
    Arc::new(move |ctx, jobs, image| {
        let mut monitor = monitor.lock().unwrap_or_else(PoisonError::into_inner);
        play::state_cached(ctx, play::any_device(), jobs, &mut monitor, image)
    })
}
