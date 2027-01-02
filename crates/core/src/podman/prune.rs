//! The prune of superseded session images (F-RUN-05): which builds go,
//! which stay, and why. Re-exported as `image::prune`.

use std::collections::HashSet;

use super::calls::{self, ASK_TIMEOUT, Container, REMOVE_TIMEOUT, answer, failure};
use super::image::{DEV_VARIANT_LABEL, IMAGE_LABEL, ImageRow, image_lock, images};
use crate::error::Result;
use crate::locks::{self, Mode};
use crate::run::{Cmd, Ctx, Outcome};

/// Removing one generation exposes the labelled layer below it, so prune
/// repeats; the bound stops a podman that keeps listing a removed image.
const PRUNE_ROUNDS: usize = 8;

/// What [`prune`] removed: images, and their size in bytes as podman
/// listed it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Pruned {
    pub count: usize,
    pub freed: u64,
    /// The superseded builds left in place, each with the reason. A
    /// container name in [`KeptWhy::InUse`] is a name of this host's
    /// podman and is meant for the local caller; what a device sees of it
    /// is not decided here.
    pub kept: Vec<KeptImage>,
}

/// A superseded build [`prune`] did not remove.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeptImage {
    pub id: String,
    pub why: KeptWhy,
}

/// Why [`prune`] left a superseded build in place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeptWhy {
    /// `container` uses it: a container that is no dead session container
    /// and not the LAN switch of this instance (the user's, another
    /// program's, a session of another instance), or one of those that
    /// `podman rm` did not remove.
    InUse { container: String },
    /// The container listing did not answer or did not decode: who uses
    /// the image is unknown.
    UsersUnknown,
    /// `podman image rm` refused it or did not answer: something the
    /// container listing does not show still uses it, for example the
    /// working container of a build, or a container made in between.
    Refused,
}

/// Removes the superseded builds of this instance's image, never by
/// force. A candidate has no tag but that of a build which never became
/// the session image (`Paths::next_image`), carries [`IMAGE_LABEL`] equal
/// to this instance's image name and is no development variant; the
/// session image and the previous one are none. podman lists this
/// instance's images with `--filter label=io.podstage.image=<image>`
/// (never `-a`: a layer under a tagged image carries the label too), and
/// each row is checked again here, so an image of another instance or of
/// 0.10 stays even when podman ignores the filter. The label is inherited:
/// an untagged image someone built `FROM` this one is a candidate too.
///
/// Per round one `podman ps -a --format json` lists the containers podman
/// knows, with their image ids (matched on the id, not on names). A
/// candidate that one of them uses which is no dead session container of
/// this instance stays; when the listing fails, every candidate stays. The
/// dead session containers on a candidate go first (`podman rm -- <id>`),
/// then the image (`podman image rm -- <id>`, or its tag), both without
/// `-f`. The LAN
/// switch goes too, by force: with no session running nothing is on it, and
/// it would end by itself seconds later. The
/// listing does not show containers of other tools on the same storage (a
/// `buildah from` working container, the working container of a running
/// or killed build); podman's refusal to remove an image in use is the
/// guard for those, and such an image stays as [`KeptWhy::Refused`]. So
/// the intermediate of a killed build of this image stays while its
/// hidden working container exists, and prune reports it as refused. A
/// kept image is not tried again in a later round; a round that removes
/// nothing is the last, and there are at most 8.
///
/// Takes the global lock exclusive (unless this thread holds it so), then
/// the image lock, and refuses with `Code::SessionRunning` while a session
/// of this instance runs; podman not answering refuses as
/// `Code::NoAnswer`. A start holds the global lock shared through its
/// session lock, so no session container of this instance is created or
/// started while dead ones are removed. Sessions of another instance or of
/// 0.10 do not refuse the prune: their images stay through the checks
/// above.
pub fn prune(ctx: &Ctx) -> Result<Pruned> {
    let _global = match locks::global_held_here() {
        Some(Mode::Exclusive) => None,
        _ => Some(locks::global(ctx, Mode::Exclusive, locks::SESSION_WAIT)?),
    };
    let _image = image_lock(ctx)?;
    idle(ctx)?;
    rounds(ctx, true)
}

/// [`prune`] right after a switch to another image, also while sessions
/// run: no container is removed, so an image one of them uses stays, a
/// dead one's too. The caller holds the image lock.
pub(super) fn sweep(ctx: &Ctx) -> Result<Pruned> {
    rounds(ctx, false)
}

/// The rounds of [`prune`]. `dead`: the dead session containers and the
/// LAN switch on a candidate go with it.
fn rounds(ctx: &Ctx, dead: bool) -> Result<Pruned> {
    let mut pruned = Pruned::default();
    let mut kept_ids = HashSet::new();
    for _ in 0..PRUNE_ROUNDS {
        let mut batch = superseded(ctx)?;
        batch.retain(|row| !kept_ids.contains(&row.id));
        if batch.is_empty() {
            break;
        }
        let users = calls::containers(ctx).inspect_err(|e| {
            log::warn!("superseded images stay, their users are unknown: {e}");
        });
        let before = pruned.count;
        for row in batch {
            let why = match &users {
                Err(_) => Some(KeptWhy::UsersUnknown),
                Ok(users) => remove(ctx, &row, users, dead),
            };
            match why {
                Some(why) => {
                    kept_ids.insert(row.id.clone());
                    pruned.kept.push(KeptImage { id: row.id, why });
                }
                None => {
                    pruned.count += 1;
                    pruned.freed += row.bytes();
                }
            }
        }
        // Nothing removed exposes no new layer: another round finds the
        // same candidates, all kept.
        if pruned.count == before {
            break;
        }
    }
    Ok(pruned)
}

/// Refuses while a session of this instance runs (`Code::SessionRunning`,
/// its sandboxes in `sandboxes`) or podman does not answer
/// (`Code::NoAnswer`). Takes no lock: [`prune`] asks again under its own.
pub fn idle(ctx: &Ctx) -> Result<()> {
    let running = calls::running(ctx)?;
    if !running.sessions.is_empty() {
        let sids = running.sessions.iter().map(|r| &r.sid);
        return Err(calls::session_running(
            sids,
            "old images are removed once it has stopped",
        ));
    }
    Ok(())
}

/// The images of this instance beside the active one, from one listing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Beside {
    /// What [`prune`] would consider, each as its id and its size in
    /// bytes.
    pub superseded: Vec<(String, u64)>,
    /// The size in bytes of the previous image, the way back.
    pub previous: Option<u64>,
}

/// Reads [`Beside`] without a lock or a removal.
pub fn beside(ctx: &Ctx) -> Result<Beside> {
    let (image, previous) = (ctx.paths.session_image(), ctx.paths.previous_image());
    let mut beside = Beside::default();
    for row in builds(ctx)? {
        let bytes = row.bytes();
        let named = |tag: &str| row.tags().any(|t| t == tag);
        if named(&previous) && !named(&image) {
            beside.previous = Some(bytes);
        } else if row.superseded(ctx) {
            beside.superseded.push((row.id, bytes));
        }
    }
    Ok(beside)
}

/// Removes `row` unless a container in `users` keeps it: first, with
/// `dead`, the dead session containers and the LAN switch of this instance
/// on it, then the image. None when
/// it went, else why it stays.
fn remove(ctx: &Ctx, row: &ImageRow, users: &[Container], dead: bool) -> Option<KeptWhy> {
    let on_it: Vec<&Container> = users
        .iter()
        .filter(|c| same_image(&c.image_id, &row.id))
        .collect();
    let stays = |c: &&&Container| !dead || (!c.dead_session && !c.lan);
    if let Some(user) = on_it.iter().find(stays) {
        return Some(KeptWhy::InUse {
            container: user.name.clone(),
        });
    }
    for user in on_it {
        let gone = if user.lan {
            calls::remove_switch(ctx, &user.id)
        } else {
            let rm = Cmd::new("podman")
                .args(["rm", "--", &user.id])
                .timeout(REMOVE_TIMEOUT);
            answer(ctx, &rm).map(drop)
        };
        if let Err(e) = gone {
            log::warn!("image {} stays: {e}", row.id);
            return Some(KeptWhy::InUse {
                container: user.name.clone(),
            });
        }
    }
    // A tag left here is that of a build broken off; it goes with its image.
    let rm = calls::image_rm_cmd(row.tags().next().unwrap_or(&row.id));
    match ctx.run.run(&rm) {
        Outcome::Ran { status: 0, .. } => None,
        other => {
            log::warn!("image {} stays: {}", row.id, failure(&rm, other));
            Some(KeptWhy::Refused)
        }
    }
}

/// Whether two image ids name one image: `sha256:` dropped, equal, or one
/// a prefix (12 or more characters) of the other. Loose on purpose: a
/// match keeps an image, a miss removes one in use.
fn same_image(a: &str, b: &str) -> bool {
    let a = a.trim_start_matches("sha256:").to_ascii_lowercase();
    let b = b.trim_start_matches("sha256:").to_ascii_lowercase();
    let prefix = |short: &str, of: &str| short.len() >= 12 && of.starts_with(short);
    a == b || prefix(&a, &b) || prefix(&b, &a)
}

/// The images podman lists with this instance's label, no layer of one.
fn builds(ctx: &Ctx) -> Result<Vec<ImageRow>> {
    let label = format!("label={IMAGE_LABEL}={}", ctx.paths.session_image());
    images(ctx, &[&label], ASK_TIMEOUT)
}

/// The builds that may go, from one listing.
fn superseded(ctx: &Ctx) -> Result<Vec<ImageRow>> {
    let mut rows = builds(ctx)?;
    rows.retain(|r| r.superseded(ctx));
    Ok(rows)
}

impl ImageRow {
    /// Built by this program for this instance, no development variant,
    /// and without a tag but that of a build under way: the image lock
    /// keeps a prune and a build apart, so under it the build was broken
    /// off.
    fn superseded(&self, ctx: &Ctx) -> bool {
        let next = ctx.paths.next_image();
        let image = ctx.paths.session_image();
        let labels = self.labels.as_ref();
        let built_as = labels.and_then(|l| l.get(IMAGE_LABEL));
        let variant = labels.is_some_and(|l| l.contains_key(DEV_VARIANT_LABEL));
        self.tags().all(|t| t == next) && built_as.is_some_and(|b| *b == image) && !variant
    }
}
