//! The session image's facts: one look (`podman image exists`, then one
//! `podman image inspect`), and the cache a long-running reader keeps
//! them in between looks. Kept until a job starts or ends (a build
//! or a prune may have changed the image, [`Cache::note`]), until a reader
//! forgets them after its own start of the image, or until they are
//! `max_age` old. A host at rest asks podman nothing for them; a page that
//! polls every 2 s asks at most once per `max_age`.
//!
//! No lock is held across a podman call: the service runs on one runtime
//! thread, and a [`Cache::peek`] behind a look that waits up to twice
//! [`ASK_TIMEOUT`] on podman would stop every request, the tick and the
//! head's calls with it.
//!
//! A rebuild outside the service (the CLI) shows only once the facts are
//! looked at again: at the next job, start or surface read past the age.
//!
//! Beside them the image listing by filter ([`images`]), one row per image.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use podstage_proto::Code;
use podstage_proto::host::CONTRACT;
use serde::Deserialize;

use crate::error::{Error, Result};
use crate::podman::calls::{ASK_TIMEOUT, answer, decode, decode_list, failure};
use crate::run::{Cmd, Ctx, Outcome};

/// The label of a session image whose streamer speaks the host contract;
/// its value is the contract's major (`host::CONTRACT`). A sandbox start
/// refuses an image without it or with another value (`image_missing`)
/// before any container runs, and so does the head; the runtime session
/// runs no streamer and skips the check ([`other_contract`]).
pub const CONTRACT_LABEL: &str = "io.podstage.host-contract";

/// How long facts are kept while nothing changes them.
pub const FACTS_AGE: Duration = Duration::from_secs(60);

/// What one look found of an image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Facts {
    /// Without `sha256:`, lowercased.
    pub id: String,
    /// Empty for an image without labels.
    pub labels: HashMap<String, String>,
}

impl Facts {
    /// Why this build cannot run a stream or the head from this image;
    /// None when it can ([`other_contract`]).
    pub fn unfit(&self) -> Option<String> {
        other_contract(self.labels.get(CONTRACT_LABEL).map_or("", String::as_str))
    }
}

/// Why this build cannot talk to the streamer and the head of a session
/// image whose [`CONTRACT_LABEL`] is `theirs` (empty without one); None
/// when it can. Such an image is as good as none: a session on it would run
/// by the rules of another version, silently.
pub fn other_contract(theirs: &str) -> Option<String> {
    if theirs == CONTRACT.to_string() {
        None
    } else if theirs.is_empty() {
        Some(format!(
            "the session image carries no streamer (no label {CONTRACT_LABEL})"
        ))
    } else {
        Some(format!(
            "the session image's streamer speaks host contract {theirs}, this build {CONTRACT} (label {CONTRACT_LABEL})"
        ))
    }
}

/// The labels of the local image `image`, None when it is missing: `podman
/// image exists`, then one `podman image inspect`. An image without labels
/// has an empty map. `Code::NoAnswer` when podman is silent; a failing
/// podman is an error, never "missing".
pub fn labels(ctx: &Ctx, image: &str) -> Result<Option<HashMap<String, String>>> {
    Ok(facts(ctx, image)?.map(|f| f.labels))
}

/// The id of the local image `image` without `sha256:`, lowercased; None
/// when it is missing, as for [`labels`].
pub fn id(ctx: &Ctx, image: &str) -> Result<Option<String>> {
    Ok(facts(ctx, image)?.map(|f| f.id))
}

/// The id and the labels of the local image `image` from one look, None
/// when it is missing, as for [`labels`].
pub fn facts(ctx: &Ctx, image: &str) -> Result<Option<Facts>> {
    Ok(inspected(ctx, image)?.map(|first| {
        let labels = first.config.and_then(|c| c.labels).or(first.labels);
        Facts {
            id: first.id.trim_start_matches("sha256:").to_ascii_lowercase(),
            labels: labels.unwrap_or_default(),
        }
    }))
}

fn inspected(ctx: &Ctx, image: &str) -> Result<Option<InspectJson>> {
    let exists = Cmd::new("podman")
        .args(["image", "exists", image])
        .timeout(ASK_TIMEOUT);
    match ctx.run.run(&exists) {
        Outcome::Ran { status: 0, .. } => {}
        Outcome::Ran { status: 1, .. } => return Ok(None),
        // Exit 125 and the rest: podman failed, the image may exist.
        other => return Err(failure(&exists, other)),
    }
    let cmd = Cmd::new("podman")
        .args(["image", "inspect", "--format", "json", image])
        .timeout(ASK_TIMEOUT);
    let found: Vec<InspectJson> = decode(&cmd, &answer(ctx, &cmd)?)?;
    match found.into_iter().next() {
        Some(first) => Ok(Some(first)),
        None => Err(Error::new(
            Code::Internal,
            format!("{} listed no image", cmd.display()),
        )),
    }
}

/// One row of `podman images --format json`, the fields read here.
#[derive(Debug, Deserialize)]
pub(crate) struct ImageRow {
    #[serde(rename = "Id")]
    pub id: String,
    #[serde(rename = "Names")]
    pub names: Option<Vec<String>>,
    #[serde(rename = "Labels")]
    pub labels: Option<HashMap<String, String>>,
    #[serde(rename = "Size")]
    pub size: Option<i64>,
    #[serde(rename = "VirtualSize")]
    pub virtual_size: Option<i64>,
}

impl ImageRow {
    /// The tags; podman names an image without one `<none>:<none>` or not
    /// at all.
    pub fn tags(&self) -> impl Iterator<Item = &str> {
        let names = self.names.iter().flatten().map(String::as_str);
        names.filter(|n| !n.starts_with("<none>"))
    }

    /// The size podman lists: the virtual size, else the size, else 0.
    pub fn bytes(&self) -> u64 {
        u64::try_from(self.virtual_size.or(self.size).unwrap_or(0)).unwrap_or(0)
    }
}

/// `podman images --format json` with one `--filter` per entry of
/// `filters`, waiting at most `timeout`.
pub(crate) fn images_cmd(filters: &[&str], timeout: Duration) -> Cmd {
    let mut cmd = Cmd::new("podman").arg("images");
    for filter in filters {
        cmd = cmd.args(["--filter", filter]);
    }
    cmd.args(["--format", "json"]).timeout(timeout)
}

/// The rows [`images_cmd`] lists; podman's `null` is none. A podman that
/// fails is the error of [`answer`], a document that is no listing
/// `Code::Internal`.
pub(crate) fn images(ctx: &Ctx, filters: &[&str], timeout: Duration) -> Result<Vec<ImageRow>> {
    let cmd = images_cmd(filters, timeout);
    decode_list(&cmd, &answer(ctx, &cmd)?)
}

/// The part of `podman image inspect --format json` read here.
#[derive(Deserialize)]
struct InspectJson {
    #[serde(rename = "Id", default)]
    id: String,
    #[serde(rename = "Config")]
    config: Option<ConfigJson>,
    #[serde(rename = "Labels")]
    labels: Option<HashMap<String, String>>,
}

#[derive(Deserialize)]
struct ConfigJson {
    #[serde(rename = "Labels")]
    labels: Option<HashMap<String, String>>,
}

/// The facts of the session image of the context it is asked with. A look
/// that fails is not kept: the next one asks again, and the facts held
/// before stay for [`Cache::peek`].
#[derive(Debug)]
pub struct Cache {
    max_age: Duration,
    /// Taken only to read or store, never across a podman call.
    held: Mutex<Held>,
    /// One look at a time; taken before `held`, never inside it.
    look: Mutex<()>,
}

#[derive(Debug, Default)]
struct Held {
    /// The facts and when their look began; None: no image.
    facts: Option<(Instant, Option<Facts>)>,
    /// The epoch the facts were looked up in.
    stored: u64,
    /// Raised by [`Cache::forget`] and by a new mark: facts of an older
    /// epoch are no longer current, also those of a look under way.
    epoch: u64,
    /// The number of looks that finished.
    looks: u64,
    /// The failure of the last look, by its number: a caller that waited
    /// for that look answers with it instead of asking podman again.
    failed: Option<(u64, Error)>,
    /// The last mark [`Cache::note`] was given.
    mark: Option<u64>,
}

impl Held {
    fn current(&self, now: Instant, max_age: Duration) -> Option<Option<Facts>> {
        let (at, facts) = self.facts.as_ref()?;
        (self.stored == self.epoch && now.saturating_duration_since(*at) < max_age)
            .then(|| facts.clone())
    }
}

impl Cache {
    pub fn new(max_age: Duration) -> Cache {
        Cache {
            max_age,
            held: Mutex::new(Held::default()),
            look: Mutex::new(()),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The facts of the session image (None: no such image), looked up
    /// anew when none are held, when they were forgotten, or when they are
    /// `max_age` old. Callers at the same time share one look, and its
    /// failure. Blocks on podman: never on an async runtime thread.
    pub fn get(&self, ctx: &Ctx) -> Result<Option<Facts>> {
        let seen = {
            let held = self.lock();
            if let Some(facts) = held.current(ctx.clock.monotonic(), self.max_age) {
                return Ok(facts);
            }
            held.looks
        };
        let _one = self.look.lock().unwrap_or_else(PoisonError::into_inner);
        let (at, epoch) = {
            let held = self.lock();
            let now = ctx.clock.monotonic();
            if let Some(facts) = held.current(now, self.max_age) {
                return Ok(facts);
            }
            if held.looks != seen
                && let Some((n, e)) = &held.failed
                && *n == held.looks
            {
                return Err(e.clone());
            }
            (now, held.epoch)
        };
        let looked = facts(ctx, &ctx.paths.session_image());
        let mut held = self.lock();
        held.looks += 1;
        match looked {
            Ok(facts) => {
                held.facts = Some((at, facts.clone()));
                held.stored = epoch;
                held.failed = None;
                Ok(facts)
            }
            Err(e) => {
                held.failed = Some((held.looks, e.clone()));
                Err(e)
            }
        }
    }

    /// The facts held, whatever their age; None while none were looked up.
    /// Asks nothing and waits for no look.
    pub fn peek(&self) -> Option<Option<Facts>> {
        self.lock().facts.as_ref().map(|(_, facts)| facts.clone())
    }

    /// The next [`Cache::get`] looks anew, also past a look under way.
    pub fn forget(&self) {
        self.lock().epoch += 1;
    }

    /// `mark` is the jobs' generation: when it is not the one noted last,
    /// a job started or ended since, and the next [`Cache::get`] looks
    /// anew. Every reader notes before it gets, and one look serves them
    /// all.
    pub fn note(&self, mark: u64) {
        let mut held = self.lock();
        if held.mark.is_some_and(|m| m != mark) {
            held.epoch += 1;
        }
        held.mark = Some(mark);
    }
}
