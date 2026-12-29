//! This instance's session images, found by their label and name, and
//! their removal without force.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use podstage_proto::Code;
use podstage_proto::api::{UninstallItem, UninstallWhy};
use serde::Deserialize;

use super::Removed;
use super::items::{kept_as, unread_as};
use crate::error::{Error, Result};
use crate::podman::image::IMAGE_LABEL;
use crate::run::{Cmd, Ctx, Outcome};

const ASK_TIMEOUT: Duration = Duration::from_secs(15);
const REMOVE_TIMEOUT: Duration = Duration::from_secs(300);

/// This instance's images: by tag, and the untagged builds by id.
#[derive(Debug, Clone, Default)]
pub(super) struct Images {
    pub(super) tags: BTreeSet<String>,
    pub(super) ids: Vec<String>,
}

impl Images {
    pub(super) fn is_empty(&self) -> bool {
        self.tags.is_empty() && self.ids.is_empty()
    }

    /// The tags, then the untagged builds by their short id, as podman
    /// shows them.
    pub(super) fn detail(&self) -> String {
        self.keys()
            .map(|(_, shown)| shown)
            .collect::<Vec<String>>()
            .join(", ")
    }

    /// Each image as podman removes it (a tag, an id) and as a detail
    /// shows it (an id by its short form).
    fn keys(&self) -> impl Iterator<Item = (&str, String)> {
        let tags = self.tags.iter().map(|t| (t.as_str(), t.clone()));
        let ids = self
            .ids
            .iter()
            .map(|id| (id.as_str(), id.chars().take(12).collect()));
        tags.chain(ids)
    }
}

#[derive(Deserialize)]
struct ImageRow {
    #[serde(rename = "Id")]
    id: String,
    #[serde(rename = "Names")]
    names: Option<Vec<String>>,
    #[serde(rename = "Labels")]
    labels: Option<BTreeMap<String, String>>,
}

/// This instance's images: every image podman lists with the image label
/// of this instance's session image (tagged by tag, untagged by id), and
/// an image of the session image's name without the label. Images of
/// another instance or of the older version carry another label or none.
pub(super) fn images(ctx: &Ctx) -> Result<Images> {
    let name = ctx.paths.session_image();
    let label = format!("label={IMAGE_LABEL}={name}");
    let cmd = Cmd::new("podman")
        .args(["images", "--filter", &label, "--format", "json"])
        .timeout(ASK_TIMEOUT);
    let out = answer(ctx, &cmd)?;
    let rows: Vec<ImageRow> = serde_json::from_str::<Option<Vec<ImageRow>>>(&out)
        .map_err(|e| {
            Error::new(
                Code::Internal,
                format!("{} answered no listing: {e}", cmd.display()),
            )
        })?
        .unwrap_or_default();
    let mut images = Images::default();
    for row in rows {
        // The filter is checked again: a podman that ignores it would list
        // every image.
        let ours = row
            .labels
            .as_ref()
            .and_then(|l| l.get(IMAGE_LABEL))
            .is_some_and(|v| *v == name);
        if !ours {
            continue;
        }
        let tags: Vec<String> = row
            .names
            .unwrap_or_default()
            .into_iter()
            .filter(|n| !n.starts_with("<none>"))
            .collect();
        if tags.is_empty() {
            images.ids.push(row.id);
        } else {
            images.tags.extend(tags);
        }
    }
    let exists = Cmd::new("podman")
        .args(["image", "exists", &name])
        .timeout(ASK_TIMEOUT);
    match ctx.run.run(&exists) {
        Outcome::Ran { status: 0, .. } => {
            images.tags.insert(name);
        }
        Outcome::Ran { status: 1, .. } => {}
        other => return Err(podman_failure(&exists, other)),
    }
    Ok(images)
}

fn answer(ctx: &Ctx, cmd: &Cmd) -> Result<String> {
    match ctx.run.run(cmd) {
        Outcome::Ran { status: 0, out, .. } => Ok(out),
        other => Err(podman_failure(cmd, other)),
    }
}

/// `Code::NoAnswer` when podman is silent or missing: an image podman did
/// not answer for is no image gone. `Code::Internal` when it fails.
fn podman_failure(cmd: &Cmd, outcome: Outcome) -> Error {
    let (code, why) = match outcome {
        Outcome::NoAnswer => (Code::NoAnswer, "gave no answer".to_owned()),
        Outcome::NotFound => (Code::NoAnswer, "is not installed".to_owned()),
        Outcome::Ran { status, err, .. } => (
            Code::Internal,
            format!("failed (exit {status}): {}", err.trim()),
        ),
    };
    Error::new(code, format!("{} {why}", cmd.display()))
}

/// Removes the images, tags first, without force: `row` with the images
/// that went. An image podman refuses to remove (a container uses it) is
/// kept for `failed` and the refusal logged, never overridden; one podman
/// gave no answer for is unread. Both name the image as podman was asked
/// to remove it.
pub(super) fn remove_images(ctx: &Ctx, images: &Images, row: &UninstallItem, done: &mut Removed) {
    let mut went = Vec::new();
    for (key, shown) in images.keys() {
        let cmd = Cmd::new("podman")
            .args(["image", "rm", "--", key])
            .timeout(REMOVE_TIMEOUT);
        match ctx.run.run(&cmd) {
            Outcome::Ran { status: 0, .. } => went.push(shown),
            Outcome::NoAnswer => {
                log::warn!("{} gave no answer", cmd.display());
                done.left
                    .push(unread_as(row, UninstallWhy::NoAnswer, key.to_owned()));
            }
            other => {
                log::warn!("image {key} stays: {}", podman_failure(&cmd, other).detail);
                done.left
                    .push(kept_as(row, UninstallWhy::Failed, key.to_owned()));
            }
        }
    }
    if !went.is_empty() {
        done.removed.push(UninstallItem {
            detail: went.join(", "),
            ..row.clone()
        });
    }
}
