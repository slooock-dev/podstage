//! The prune of superseded session images (F-RUN-05): which builds go,
//! which stay, and why. Re-exported as `image::prune`.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use podstage_proto::Code;
use serde::Deserialize;

use super::calls::{self, Container, answer, decode_list, failure};
use super::image::{DEV_VARIANT_LABEL, IMAGE_LABEL, image_lock};
use crate::error::{Error, Result};
use crate::locks::{self, Mode};
use crate::run::{Cmd, Ctx, Outcome};

/// What the image listing waits for podman.
const ASK_TIMEOUT: Duration = Duration::from_secs(15);

/// A removal may wait for podman's storage lock.
const REMOVE_TIMEOUT: Duration = Duration::from_secs(300);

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
    /// of this instance (the user's, another program's, a session of
    /// another instance), or a dead session container of this instance
    /// that `podman rm` did not remove.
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
/// force. A candidate is untagged, carries [`IMAGE_LABEL`] equal to this
/// instance's image name and is no development variant; podman lists
/// candidates with `--filter dangling=true --filter
/// label=io.podstage.image=<image>` (never `-a`: a layer under a tagged
/// image carries the label too), and each row is checked again here, so an
/// image of another instance or of 0.10 stays even when podman ignores a
/// filter. The label is inherited: an untagged image someone built `FROM`
/// this one is a candidate too.
///
/// Per round one `podman ps -a --format json` lists the containers podman
/// knows, with their image ids (matched on the id, not on names). A
/// candidate that one of them uses which is no dead session container of
/// this instance stays; when the listing fails, every candidate stays. The
/// dead session containers on a candidate go first (`podman rm -- <id>`),
/// then the image (`podman image rm -- <id>`), both without `-f`. The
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
    let image = ctx.paths.session_image();
    let mut pruned = Pruned::default();
    let mut kept_ids = HashSet::new();
    for _ in 0..PRUNE_ROUNDS {
        let mut batch = superseded(ctx, &image)?;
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
                Ok(users) => remove(ctx, &row, users),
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
        let sids: Vec<&str> = running.sessions.iter().map(|r| r.sid.as_str()).collect();
        return Err(Error::new(
            Code::SessionRunning,
            format!(
                "a session runs ({}); old images are removed once it has stopped",
                sids.join(", ")
            ),
        )
        .with("sandboxes", sids));
    }
    Ok(())
}

/// The superseded builds of this instance's image, each as its id and its
/// size in bytes: what [`prune`] would consider, from one listing and
/// without a lock or a removal. Read only.
pub fn superseded_builds(ctx: &Ctx) -> Result<Vec<(String, u64)>> {
    let rows = superseded(ctx, &ctx.paths.session_image())?;
    Ok(rows
        .into_iter()
        .map(|row| {
            let bytes = row.bytes();
            (row.id, bytes)
        })
        .collect())
}

/// Removes `row` unless a container in `users` keeps it: first the dead
/// session containers of this instance on it, then the image. None when
/// it went, else why it stays.
fn remove(ctx: &Ctx, row: &ImageRow, users: &[Container]) -> Option<KeptWhy> {
    let on_it: Vec<&Container> = users
        .iter()
        .filter(|c| same_image(&c.image_id, &row.id))
        .collect();
    if let Some(user) = on_it.iter().find(|c| !c.dead_session) {
        return Some(KeptWhy::InUse {
            container: user.name.clone(),
        });
    }
    for user in on_it {
        let rm = Cmd::new("podman")
            .args(["rm", "--", &user.id])
            .timeout(REMOVE_TIMEOUT);
        if let Err(e) = answer(ctx, &rm) {
            log::warn!("image {} stays: {e}", row.id);
            return Some(KeptWhy::InUse {
                container: user.name.clone(),
            });
        }
    }
    let rm = Cmd::new("podman")
        .args(["image", "rm", "--", &row.id])
        .timeout(REMOVE_TIMEOUT);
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

/// The untagged builds of `image` that may go, from one listing.
fn superseded(ctx: &Ctx, image: &str) -> Result<Vec<ImageRow>> {
    let label = format!("label={IMAGE_LABEL}={image}");
    let cmd = Cmd::new("podman")
        .args([
            "images",
            "--filter",
            "dangling=true",
            "--filter",
            &label,
            "--format",
            "json",
        ])
        .timeout(ASK_TIMEOUT);
    let rows: Vec<ImageRow> = decode_list(&cmd, &answer(ctx, &cmd)?)?;
    Ok(rows.into_iter().filter(|r| r.superseded(image)).collect())
}

/// One row of `podman images --format json`, the fields read here.
#[derive(Deserialize)]
struct ImageRow {
    #[serde(rename = "Id")]
    id: String,
    #[serde(rename = "Names")]
    names: Option<Vec<String>>,
    #[serde(rename = "Labels")]
    labels: Option<HashMap<String, String>>,
    #[serde(rename = "Size")]
    size: Option<i64>,
    #[serde(rename = "VirtualSize")]
    virtual_size: Option<i64>,
}

impl ImageRow {
    /// Untagged, built by this program as `image`, no development variant.
    fn superseded(&self, image: &str) -> bool {
        let tagged = self
            .names
            .iter()
            .flatten()
            .any(|n| !n.starts_with("<none>"));
        let labels = self.labels.as_ref();
        let built_as = labels.and_then(|l| l.get(IMAGE_LABEL));
        let variant = labels.is_some_and(|l| l.contains_key(DEV_VARIANT_LABEL));
        !tagged && built_as.is_some_and(|b| b == image) && !variant
    }

    fn bytes(&self) -> u64 {
        let size = self.virtual_size.or(self.size).unwrap_or(0);
        u64::try_from(size).unwrap_or(0)
    }
}
