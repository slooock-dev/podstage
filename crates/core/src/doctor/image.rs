//! The session image, what it encodes, and the superseded builds of it.

use super::{Env, Finding, podman_trouble};
use crate::ops;
use crate::podman::{calls, image, prune, renew};
use crate::runner::{self, Status};

/// Built from the sources of this binary, or not: [`image::is_current`]
/// reads the source-hash label, and a plain `podman build` has none. A
/// current image says whether its stream host was compiled here. An image
/// this build cannot talk to fails as a missing one does: no session starts
/// on it. A podman that fails or is silent is "could not look", never
/// "missing": a build would be no cure for it. Without a current image the
/// row also says why the last build of this version failed: the service
/// does not repeat it by itself.
pub(super) fn image(env: &Env) -> Finding {
    let mut finding = active_image(env);
    if finding.fix
        && let Some(why) = renew::failed(env.ctx)
    {
        let why = env.said(&why);
        finding.detail = format!("{}; its last build failed: {why}", finding.detail);
    }
    finding
}

fn active_image(env: &Env) -> Finding {
    let name = env.ctx.paths.session_image();
    let facts = match image::facts(env.ctx, &name) {
        Err(e) => return podman_trouble(&e),
        Ok(None) => return Finding::fail(format!("{name} not built yet")),
        Ok(Some(facts)) => facts,
    };
    if image::is_current(&facts.labels) {
        let how = match facts
            .labels
            .get(image::HOST_BUILD_LABEL)
            .map(String::as_str)
        {
            Some(image::PREBUILT) => ", stream host prebuilt",
            Some(image::SOURCE) => ", stream host compiled here",
            _ => "",
        };
        return Finding::ok(format!("{name} is current{how}"));
    }
    match facts.unfit() {
        Some(why) => Finding::fail(format!("{name} is of another podstage version: {why}")),
        None => Finding::warn(format!(
            "{name} is stale, containers/session changed since it was built"
        )),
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

/// The builds earlier rebuilds left, and what the one kept as the way back
/// takes. A size is an upper bound: builds share base layers.
pub(super) fn stale_images(env: &Env) -> Finding {
    let beside = match prune::beside(env.ctx) {
        Ok(beside) => beside,
        Err(e) => return podman_trouble(&e),
    };
    let previous = beside.previous.map_or_else(String::new, |bytes| {
        format!(
            "; {} stays as the way back, up to {}",
            env.ctx.paths.previous_image(),
            size_text(bytes)
        )
    });
    let builds = beside.superseded;
    if builds.is_empty() {
        return Finding::ok(format!("none{previous}"));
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
    detail.push_str(&previous);
    Finding::warn(detail)
}
