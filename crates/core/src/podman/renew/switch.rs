//! The tags of the session image (F-RUN-07): which image is active, which
//! one is the way back, and how a build takes its place.
//!
//! Three tags of one name: `:latest` is the session image, everything
//! starts from it; `:previous` the one that was active before, one
//! at most; `:next` a build until its check passed. podman moves a tag in
//! one step, so the order of the moves makes every state between two of
//! them one a session can start from: the active image gets its second tag
//! before `:latest` leaves it, and `:latest` never names an unchecked
//! build. A running container keeps its image whatever the tags say.
//!
//! The check runs the image's own probe report without a GPU, a network or
//! a folder of the host: it says whether the image is whole, not whether
//! this host can stream. A finding about the host in it would keep every
//! later version out.

use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use podstage_proto::Code;

use crate::config;
use crate::error::{Error, Result};
use crate::fsx;
use crate::locks::{self, Mode};
use crate::podman::argv;
use crate::podman::calls::{self, ASK_TIMEOUT, answer, failure};
use crate::podman::image::{DEV_VARIANT_LABEL, Facts, facts, image_lock, is_current, source_hash};
use crate::podman::prune;
use crate::run::{Cmd, Ctx, Outcome};
use crate::runner;

/// The longest the check's container runs, as the healthcheck's.
const CHECK_LIMIT: Duration = argv::HEALTHCHECK_LIMIT;

/// What its `podman run` is waited for: the limit and podman's own start
/// and end.
const CHECK_WAIT: Duration = Duration::from_secs(CHECK_LIMIT.as_secs() + 30);

/// What [`super::image`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Done {
    /// A new image is the session image.
    Built,
    /// The previous image is the session image again.
    Swapped,
}

/// What the service has to do about the session image ([`due`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Due {
    Nothing,
    /// Nothing any more: the previous image fitted and is active again.
    Swapped,
    /// The image is of another version, and a build may start by itself.
    Build,
}

/// The look of the service at its start: swaps the previous image in when
/// it fits this program and the active one does not, else says whether a
/// build is due. None is without an active image (a first install: the
/// person starts that build), on a development variant, with
/// `app.build_image` off, and after a failed build of these sources.
/// `Code::Busy` while a build or a prune runs.
pub fn due(ctx: &Ctx) -> Result<Due> {
    let active = facts(ctx, &ctx.paths.session_image())?;
    if let Some(active) = &active
        && (is_current(&active.labels) || active.labels.contains_key(DEV_VARIANT_LABEL))
    {
        return Ok(Due::Nothing);
    }
    let _image = image_lock(ctx)?;
    if way_back(ctx, active.as_ref())? {
        return Ok(Due::Swapped);
    }
    let build = active.is_some() && config::load(ctx)?.app.build_image && failed(ctx).is_none();
    Ok(if build { Due::Build } else { Due::Nothing })
}

/// Ok while no session of this instance runs or starts:
/// `Code::SessionRunning`, or `Code::Busy` for a start, a stop or
/// maintenance under way.
pub fn quiet(ctx: &Ctx) -> Result<()> {
    // Let go before podman is asked: a start waits for this lock, and only
    // for a moment.
    drop(locks::global(ctx, Mode::Exclusive, Duration::ZERO)?);
    prune::idle(ctx)
}

/// Swaps the active image (`active`, None without one) and the previous
/// one when only the previous one is of the embedded sources; true when it
/// did. The caller holds the image lock.
pub(super) fn way_back(ctx: &Ctx, active: Option<&Facts>) -> Result<bool> {
    if active.is_some_and(|a| is_current(&a.labels)) {
        return Ok(false);
    }
    let previous = ctx.paths.previous_image();
    if !facts(ctx, &previous)?.is_some_and(|p| is_current(&p.labels)) {
        return Ok(false);
    }
    tag(ctx, &previous, &ctx.paths.session_image())?;
    if let Some(active) = active
        && let Err(e) = tag(ctx, &active.id, &previous)
    {
        // The session image fits; only the way forward is gone.
        log::warn!("the image before is not kept: {e}");
    }
    note_failure(ctx, None);
    Ok(true)
}

/// Checks the build under the `:next` tag and makes it the session image.
/// The image that was active (`active`) becomes the previous one, unless
/// it is of the same sources: that is no way back, and it would take the
/// place of one. The caller holds the image lock.
pub(super) fn to_next(ctx: &Ctx, active: Option<&Facts>) -> Result<()> {
    check(ctx)?;
    if active.is_some_and(|a| !is_current(&a.labels)) {
        let image = ctx.paths.session_image();
        tag(ctx, &image, &ctx.paths.previous_image())?;
    }
    tag(ctx, &ctx.paths.next_image(), &ctx.paths.session_image())
}

/// After a build: takes the `:next` tag away, and with it the image of a
/// build that failed (`why`); keeps the reason, or removes what the switch
/// left without a tag. With an image of the same sources active (`active`)
/// no reason is kept: nothing is missing. Nothing here fails the build:
/// what stays is what the next prune removes. The caller holds the image
/// lock.
pub(super) fn settle(ctx: &Ctx, active: Option<&Facts>, why: Option<&Error>) {
    let missing = !active.is_some_and(|a| is_current(&a.labels));
    let kept = why.filter(|_| missing).map(|e| e.detail.as_str());
    note_failure(ctx, kept);
    let rm = calls::image_rm_cmd(&ctx.paths.next_image());
    match ctx.run.run(&rm) {
        // Exit 1: a build that failed left no image.
        Outcome::Ran { status: 0 | 1, .. } => {}
        other => log::warn!("{}", failure(&rm, other)),
    }
    if why.is_none()
        && let Err(e) = prune::sweep(ctx)
    {
        log::warn!("images no longer needed stay: {e}");
    }
}

fn tag(ctx: &Ctx, image: &str, name: &str) -> Result<()> {
    let cmd = Cmd::new("podman")
        .args(["tag", image, name])
        .timeout(ASK_TIMEOUT);
    answer(ctx, &cmd).map(drop)
}

/// Runs the probe report of the build and judges it.
fn check(ctx: &Ctx) -> Result<()> {
    let cmd = Cmd::new("podman")
        .args(argv::check(ctx, CHECK_LIMIT.as_secs()))
        .timeout(CHECK_WAIT);
    let why = match ctx.run.run(&cmd) {
        Outcome::Ran {
            status, out, err, ..
        } => match runner::offline(status, &out) {
            Ok(()) => return Ok(()),
            // podman's own failure is in its stderr.
            Err(why) => match err.lines().rfind(|l| !l.trim().is_empty()) {
                Some(last) if out.trim().is_empty() => format!("{why}: {}", last.trim()),
                _ => why,
            },
        },
        other => failure(&cmd, other).detail,
    };
    Err(Error::new(
        Code::Internal,
        format!("the new image failed its check, the one before stays: {why}"),
    ))
}

/// The note on the last build that failed: the source hash it was for,
/// then why.
fn note(ctx: &Ctx) -> PathBuf {
    ctx.paths.data_dir.join("setup").join("image.failed")
}

/// Why the last build of the embedded sources failed, in one line; None
/// when none did, or an image was built or swapped in since.
pub fn failed(ctx: &Ctx) -> Option<String> {
    let text = fs::read_to_string(note(ctx)).ok()?;
    let (hash, why) = text.split_once('\n')?;
    (hash == source_hash()).then(|| why.trim().to_owned())
}

/// Keeps why a build failed (`detail`, the text of its error), or removes
/// the note.
fn note_failure(ctx: &Ctx, detail: Option<&str>) {
    let file = note(ctx);
    let done = match detail {
        Some(detail) => {
            let text = format!("{}\n{}\n", source_hash(), one_line(detail));
            fsx::write_atomic(&file, text.as_bytes())
        }
        None => match fs::remove_file(&file) {
            Err(e) if !fsx::absent(&e) => Err(Error::io("remove", &file, &e)),
            _ => Ok(()),
        },
    };
    if let Err(e) = done {
        log::warn!("the note on the failed image build is not up to date: {e}");
    }
}

/// The line of a build's error that names the cause: the first, or the
/// last when the first only announces podman's output.
fn one_line(detail: &str) -> &str {
    let mut lines = detail.lines().filter(|l| !l.trim().is_empty());
    let first = lines.next().unwrap_or("no reason");
    if first.ends_with(':') {
        lines.next_back().unwrap_or(first).trim()
    } else {
        first.trim()
    }
}
