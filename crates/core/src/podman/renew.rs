//! The build of the session image (F-RUN-05) and the way back (F-RUN-07).
//! A build takes a tag of its own and becomes the session image once its
//! check passed (`switch`); the output of podman is read in `output`. What
//! goes into it, and what its labels say, is `podman::image`.

use std::time::Duration;

pub use switch::{Done, Due, due, failed, quiet};

mod output;
mod switch;

use super::image::{HostBuild, IMAGE_LABEL, facts, image_lock, source_hash, stage, stage_dir};
use crate::error::Result;
use crate::run::{Cmd, Ctx, Outcome, Progress};

/// What a build's outcome keeps of each stream: the output goes through
/// the line callback, an error takes its tail from there.
const BUILD_KEPT: usize = 64 * 1024;

/// A build downloads and installs the whole userspace.
const BUILD_TIMEOUT: Duration = Duration::from_secs(7200);

/// The weight of a build nobody waits for; everything else has 100.
const LOW_WEIGHT: u32 = 20;

/// The same for the container of a build step, in the shares podman takes:
/// the cgroup weight made of them is 10 to 34, by the runtime's formula.
const LOW_SHARES: &str = "256";

/// What a build may take from the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pace {
    /// Its full share: somebody waits for it.
    Full,
    /// A low weight of CPU and disk. `steps`: also the containers podman
    /// runs the build steps in, which are in cgroups of their own.
    Low { steps: bool },
}

/// Makes the image of the embedded sources the session image. When the
/// active image is not of them and the previous one is, the two swap and
/// nothing is built ([`Done::Swapped`]); otherwise it is built beside the
/// active one and switched to once its check passed (`switch`). A build or
/// a check that fails leaves both as they were and is kept for
/// [`failed`]; the images no longer needed go after a switch.
///
/// The build stages the embedded sources under `data_dir/setup/image/` (a
/// file is written only when it differs, a file that is no source is
/// removed), with the files that came prebuilt if [`HostBuild`] takes
/// them, then runs `podman build -t <next> --build-arg SRC_HASH=<hash>
/// --build-arg HOST_BUILD=<prebuilt|source> --label
/// io.podstage.image=<image> <staged folder>`. `progress` gets the way
/// taken first, then each progress line of the build (`output`) while it
/// runs; on a failure the error carries what the recipe said last and the
/// last 12 lines of podman's output, each cut to 200 characters. Holds the
/// image lock (`data_dir/setup/image.lock`, no wait): instances share the
/// stage, and a stage rewritten during a build gives an image whose hash
/// names other sources, silently. `Code::Busy` while another build or prune
/// holds it. `data_dir/setup` or its `image` folder as a link or a file is
/// refused before anything is written there.
pub fn image(ctx: &Ctx, progress: &dyn Progress) -> Result<Done> {
    make(ctx, Pace::Full, progress)
}

/// [`image`] at a low weight of CPU and disk, for a build nobody waits
/// for. `steps`: podman can give the container of a build step a weight
/// (systemd manages its cgroups and has the cpu controller); without it
/// the flag fails the build.
pub fn image_low(ctx: &Ctx, steps: bool, progress: &dyn Progress) -> Result<Done> {
    make(ctx, Pace::Low { steps }, progress)
}

fn make(ctx: &Ctx, pace: Pace, progress: &dyn Progress) -> Result<Done> {
    let _image = image_lock(ctx)?;
    let active = facts(ctx, &ctx.paths.session_image())?;
    if switch::way_back(ctx, active.as_ref())? {
        return Ok(Done::Swapped);
    }
    let made = build_next(ctx, pace, progress).and_then(|()| switch::to_next(ctx, active.as_ref()));
    switch::settle(ctx, active.as_ref(), made.as_ref().err());
    made.map(|()| Done::Built)
}

/// Builds the image under its own tag.
fn build_next(ctx: &Ctx, pace: Pace, progress: &dyn Progress) -> Result<()> {
    let host = HostBuild::of(&ctx.paths, &source_hash());
    progress.step(&host.line());
    stage(&stage_dir(ctx), &host)?;
    let plain = build_cmd(ctx, &host, pace);
    let mut output = output::Output::default();
    // A unit's stop or limit acts on its whole cgroup, and a weight is one
    // of a cgroup: the build gets its own.
    if matches!(pace, Pace::Low { .. }) && ctx.paths.under_unit {
        let scoped = scoped(&plain);
        match output.run(ctx, &scoped, progress) {
            Outcome::NotFound => {}
            ended => return output.verdict(&scoped, ended),
        }
    }
    let ended = output.run(ctx, &plain, progress);
    output.verdict(&plain, ended)
}

/// The `podman build` of [`image`] over the staged folder.
fn build_cmd(ctx: &Ctx, host: &HostBuild, pace: Pace) -> Cmd {
    let mut cmd = Cmd::new("podman").arg("build");
    if pace == (Pace::Low { steps: true }) {
        cmd = cmd.args(["--cpu-shares", LOW_SHARES]);
    }
    cmd.args(["-t", &ctx.paths.next_image(), "--build-arg"])
        .arg(format!("SRC_HASH={}", source_hash()))
        .arg("--build-arg")
        .arg(format!("HOST_BUILD={}", host.stage()))
        .arg("--label")
        .arg(format!("{IMAGE_LABEL}={}", ctx.paths.session_image()))
        .arg(stage_dir(ctx))
        .timeout(BUILD_TIMEOUT)
        .max_output(BUILD_KEPT)
}

/// `plain` in a scope of its own at [`LOW_WEIGHT`]. The niceness is for
/// what leaves the scope: it goes with a process into every cgroup, and
/// the disk priority follows it.
fn scoped(plain: &Cmd) -> Cmd {
    Cmd::new("systemd-run")
        .args(["--user", "--scope", "--quiet", "--collect", "--nice=19"])
        .arg("-p")
        .arg(format!("CPUWeight={LOW_WEIGHT}"))
        .arg("-p")
        .arg(format!("IOWeight={LOW_WEIGHT}"))
        .args(["--", "podman"])
        .args(&plain.args)
        .timeout(BUILD_TIMEOUT)
        .max_output(BUILD_KEPT)
}

/// The command [`image`] would run now, for a setup plan.
pub(crate) fn planned(ctx: &Ctx) -> String {
    let host = HostBuild::of(&ctx.paths, &source_hash());
    build_cmd(ctx, &host, Pace::Full).display()
}

#[cfg(test)]
mod tests;
