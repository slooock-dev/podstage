//! The session image, what it encodes, and the superseded builds of it.

use std::time::Duration;

use super::{Env, Finding, podman_trouble};
use crate::ops;
use crate::podman::{calls, image, prune};
use crate::run::{Cmd, Outcome};
use crate::runner::{self, Status};

/// What the existence question waits for podman, as the image calls do.
const ASK: Duration = Duration::from_secs(15);

/// Built from the sources of this binary, or not: `image::is_stale` reads
/// the source-hash label, and a plain `podman build` has none. Missing and
/// stale are told apart by one `podman image exists`; any answer of podman
/// but "yes" and "no such image" is "could not look", never "missing": a
/// build would be no cure for a podman that does not answer.
pub(super) fn image(env: &Env) -> Finding {
    let name = env.ctx.paths.session_image();
    match image::is_stale(env.ctx) {
        Err(e) => podman_trouble(&e),
        Ok(false) => Finding::ok(format!("{name} is current")),
        Ok(true) => {
            let exists = Cmd::new("podman")
                .args(["image", "exists", &name])
                .timeout(ASK);
            match env.ctx.run.run(&exists) {
                Outcome::Ran { status: 0, .. } => Finding::warn(format!(
                    "{name} is stale, containers/session changed since it was built"
                )),
                Outcome::Ran { status: 1, .. } => Finding::fail(format!("{name} not built yet")),
                Outcome::NoAnswer => Finding::unknown("podman gave no answer"),
                Outcome::NotFound => Finding::unknown("podman is not installed"),
                Outcome::Ran { .. } => Finding::unknown("podman did not answer as expected"),
            }
        }
    }
}

/// The image's `stream encoder` row: what `podstage-host caps` in a
/// container of this image found the GPU to encode (its healthcheck's
/// `encoder` line), as the service stored it for the head. The doctor
/// starts no container, so it reads the stored probe and only that of the
/// current image: a probe of another build may name codecs this one does
/// not encode, which Moonlight then picks and gets a black stream. No
/// image, or no probe of it yet: INFO.
pub(super) fn stream_encoder(env: &Env) -> Finding {
    let name = env.ctx.paths.session_image();
    let id = match image::id(env.ctx, &name) {
        Ok(Some(id)) => id,
        Ok(None) => return Finding::info(format!("not checked, {name} not built yet")),
        Err(e) => return podman_trouble(&e),
    };
    let Some(caps) = ops::host::probed_caps(env.ctx, &id) else {
        return Finding::info(format!(
            "not probed yet for this build of {name}: the service probes it at its next start"
        ));
    };
    let (status, detail) = runner::encoder_row(&caps);
    match status {
        Status::Ok => Finding::ok(detail),
        Status::Info => Finding::info(detail),
        Status::Warn => Finding::warn(detail).without_fix(),
        Status::Fail => Finding::fail(detail).without_fix(),
    }
}

/// `1.5 GB` below ten of them, `600 MB` and up to a thousand; decimal like
/// `podman images`.
pub(crate) fn size_text(bytes: u64) -> String {
    if bytes >= 1_000_000_000 {
        format!("{:.1} GB", bytes as f64 / 1e9)
    } else {
        format!("{:.0} MB", bytes as f64 / 1e6)
    }
}

/// The untagged builds earlier rebuilds left. The size is an upper bound:
/// builds share base layers.
pub(super) fn stale_images(env: &Env) -> Finding {
    let builds = match prune::superseded_builds(env.ctx) {
        Ok(builds) => builds,
        Err(e) => return podman_trouble(&e),
    };
    if builds.is_empty() {
        return Finding::ok("none");
    }
    let total: u64 = builds.iter().map(|(_, bytes)| bytes).sum();
    let mut detail = format!(
        "{} superseded podstage build(s) from earlier rebuilds, up to {} reclaimable",
        builds.len(),
        size_text(total)
    );
    // The removal is refused while a session runs; say so.
    if calls::running(env.ctx).is_ok_and(|r| !r.sessions.is_empty()) {
        detail.push_str(" (a session runs, removal waits for it)");
    }
    Finding::warn(detail)
}
