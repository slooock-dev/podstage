//! CPU weight of the stream path. The user manager delegates the cgroup
//! cpu controller, so cores are shared between cgroups by `cpu.weight`,
//! and niceness only counts inside one. With every core loaded, pasta
//! waits for its turn and audio packets sit in it; the client hears gaps
//! that nothing logs. The load measured against it was a focused
//! application, whose cgroup a desktop may raise far above pasta's beside
//! it in `app.slice`.
//!
//! Two slices of the stream path are children of the user manager, beside
//! `app.slice`, where no weight given inside `app.slice` reaches:
//!
//! - [`FORWARDER_SLICE`]: under the unit, the scope of each session's
//!   conmon and pasta, at a high weight. Only where the container gets a
//!   cgroup of its own: otherwise it runs in that scope.
//! - [`CONTAINER_SLICE`]: the session and head containers
//!   (`--cgroup-parent`), at the default weight, as `app.slice` and
//!   `user.slice`.

use std::time::Duration;

use crate::run::{Cmd, Ctx, Outcome};

/// The containers' slice. podman takes it only under the systemd cgroup
/// manager ([`SYSTEMD`]) and refuses the run under cgroupfs. A dash in a
/// slice name would nest it below another slice.
pub const CONTAINER_SLICE: &str = "podstage.slice";

/// The forwarders' slice.
pub const FORWARDER_SLICE: &str = "podstageforwarder.slice";

/// The cgroup manager under which podman takes a slice as parent.
pub const SYSTEMD: &str = "systemd";

/// The maximum. conmon and pasta use CPU bounded by the stream's traffic,
/// so it costs the desktop little, and pasta runs when it wakes whatever
/// the other slices weigh.
const FORWARDER_WEIGHT: u32 = 10_000;

/// What the best-effort `systemctl` may take: a start waits for it under
/// the sandbox lock.
const WEIGH_TIMEOUT: Duration = Duration::from_secs(5);

/// What the question for the cgroup manager waits for podman.
const INFO_TIMEOUT: Duration = Duration::from_secs(15);

/// Sets the forwarder slice's weight in the runtime folder, before a
/// session starts in it; nothing for a session without a cgroup parent
/// (`parent`), whose scope stays out of the slice. A failure is logged and
/// the start goes on: the stream then runs at the default weight.
pub fn weigh(ctx: &Ctx, parent: bool) {
    if !parent {
        return;
    }
    let cmd = Cmd::new("systemctl")
        .args([
            "--user",
            "set-property",
            "--runtime",
            FORWARDER_SLICE,
            &format!("CPUWeight={FORWARDER_WEIGHT}"),
        ])
        .timeout(WEIGH_TIMEOUT);
    let why = match ctx.run.run(&cmd) {
        Outcome::Ran { status: 0, .. } => return,
        Outcome::Ran { err, .. } => err.trim().to_owned(),
        Outcome::NoAnswer => "systemctl gave no answer".to_owned(),
        Outcome::NotFound => "systemctl is not installed".to_owned(),
    };
    log::warn!("{FORWARDER_SLICE} keeps its CPU weight: {why}");
}

/// The question for podman's cgroup manager, the one `podman info` field
/// [`manager`] reads.
pub const MANAGER_ARGS: [&str; 3] = ["info", "--format", "{{.Host.CgroupManager}}"];

/// podman's cgroup manager; None when podman names none or does not answer.
pub fn manager(ctx: &Ctx) -> Option<String> {
    let cmd = Cmd::new("podman").args(MANAGER_ARGS).timeout(INFO_TIMEOUT);
    match ctx.run.run(&cmd) {
        Outcome::Ran { status: 0, out, .. } => {
            Some(out.trim().to_owned()).filter(|m| !m.is_empty())
        }
        other => {
            log::warn!("{} names no cgroup manager: {other:?}", cmd.display());
            None
        }
    }
}
