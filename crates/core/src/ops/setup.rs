//! Setup for the surfaces: doctor, setup plan, fixes, the session image,
//! the uninstall and the update check, all against this machine
//! (`Host::system()`). A root part comes back as a line a device shows to
//! copy and reports to [`applied`]; only [`fix_run`] and [`uninstall_run`]
//! run one, through `pkexec`, and only for a local caller.

use podstage_proto::Code;
use podstage_proto::api::{
    Applied, AppliedRequest, DoctorReport, FixAll, FixPlan, FixQuery, FixRequest, FixResult,
    FixRun, ImageBuilt, Pruned, RootRun, SetupPlan, UninstallHandoff, UninstallInventory,
    UninstallRequest, UpdateHandoff, UpdateInfo, UpdateInstall,
};

use crate::doctor::{self, Host};
use crate::error::{Error, Result};
use crate::podman::prune;
use crate::podman::renew::{self, Done};
use crate::run::{Caller, Ctx, Progress};
use crate::setup::{elevate, fix, selfupdate, uninstall, update};

/// Every check on this machine.
pub fn doctor(ctx: &Ctx, _caller: Caller, progress: &dyn Progress) -> DoctorReport {
    doctor::run_all(ctx, progress).to_api()
}

/// What `podstage setup` does now: a doctor run, the staged files, the
/// commands and the root line of fix all. Stages files; runs no fix.
pub fn plan(ctx: &Ctx, _caller: Caller, progress: &dyn Progress) -> Result<SetupPlan> {
    let host = Host::system();
    let report = doctor::run_all_on(ctx, &host, progress);
    fix::setup_plan(ctx, &host, &report)
}

/// The commands of one fix; runs nothing but listings.
pub fn fix_plan(ctx: &Ctx, _caller: Caller, query: FixQuery) -> Result<FixPlan> {
    fix::plan(ctx, &Host::system(), &query.check)
}

/// What the start of `setup.fix` refuses before a job runs.
pub fn fix_check(ctx: &Ctx, caller: Caller, req: &FixRequest) -> Result<()> {
    fix::check(ctx, &Host::system(), &caller, &req.check)
}

/// Runs one fix. A device never rewrites the unit or the entries
/// (`Code::OwnUnit`), refused before the doctor runs.
pub fn fix(
    ctx: &Ctx,
    caller: Caller,
    req: FixRequest,
    progress: &dyn Progress,
) -> Result<FixResult> {
    fix::run(ctx, &Host::system(), caller, &req.check, progress)
}

/// Fix all over a new doctor run.
pub fn fix_all(ctx: &Ctx, caller: Caller, progress: &dyn Progress) -> Result<FixAll> {
    fix::all(ctx, &Host::system(), caller, progress)
}

/// What the start of `setup.fix_run` refuses before a job runs
/// (`fix::check_staged`). Local only.
pub fn fix_run_check(ctx: &Ctx, caller: Caller, req: &FixRun) -> Result<()> {
    super::local_only(&caller, "a root line run here")?;
    fix::check_staged(ctx, &Host::system(), req.check.as_deref())
}

/// Runs the root line of the fix of `req.check`, or of fix all's root
/// items, through `pkexec` (`fix::staged`, `elevate::run`). Local only.
pub fn fix_run(ctx: &Ctx, caller: Caller, req: FixRun, progress: &dyn Progress) -> Result<RootRun> {
    super::local_only(&caller, "a root line run here")?;
    let host = Host::system();
    let staged = fix::staged(ctx, &host, req.check.as_deref(), progress)?;
    progress.step("authenticate in the system's dialog");
    elevate::run(ctx, &staged)
}

/// What a root line did, or a firewall check run by hand.
pub fn applied(ctx: &Ctx, _caller: Caller, req: AppliedRequest) -> Result<Applied> {
    fix::applied(ctx, &Host::system(), &req)
}

/// Makes the image of this version the session image: builds it, or takes
/// the previous one again when that is of this version. `Code::BuildFailed`
/// when the build or its check failed; a held image lock stays
/// `Code::Busy`.
pub fn build_image(ctx: &Ctx, _caller: Caller, progress: &dyn Progress) -> Result<ImageBuilt> {
    built(ctx, renew::image(ctx, progress))
}

/// [`build_image`] for the build the service starts by itself, at a low
/// weight (`renew::image_low`).
pub fn build_image_low(ctx: &Ctx, steps: bool, progress: &dyn Progress) -> Result<ImageBuilt> {
    built(ctx, renew::image_low(ctx, steps, progress))
}

fn built(ctx: &Ctx, done: Result<Done>) -> Result<ImageBuilt> {
    let message = match done {
        Ok(Done::Built) => crate::tr_key!("Image built."),
        Ok(Done::Swapped) => crate::tr_key!(
            "The image before fits this version and is in use again. Nothing was built."
        ),
        Err(e) if e.code == Code::Busy => return Err(e),
        Err(e) => return Err(Error::new(Code::BuildFailed, e.detail)),
    };
    Ok(ImageBuilt {
        image: ctx.paths.session_image(),
        message: message.to_owned(),
    })
}

/// What the start of `setup.image_prune` refuses before a job runs.
pub fn prune_check(ctx: &Ctx, _caller: Caller) -> Result<()> {
    prune::idle(ctx)
}

/// Removes the superseded builds. A device learns the count and the bytes,
/// never which containers keep the rest.
pub fn prune_images(ctx: &Ctx, _caller: Caller) -> Result<Pruned> {
    let pruned = prune::prune(ctx)?;
    Ok(Pruned {
        count: u32::try_from(pruned.count).unwrap_or(u32::MAX),
        freed: pruned.freed,
    })
}

/// What the uninstall of `req` would do with each part; changes nothing.
pub fn uninstall_inventory(
    ctx: &Ctx,
    _caller: Caller,
    req: UninstallRequest,
) -> Result<UninstallInventory> {
    Ok(uninstall::inventory(ctx, &Host::system(), &req)?.to_api())
}

/// Hands the uninstall to a transient user unit (`uninstall::hand_off`
/// on this machine).
pub fn uninstall(ctx: &Ctx, _caller: Caller, req: UninstallRequest) -> Result<UninstallHandoff> {
    uninstall::hand_off(ctx, &Host::system(), &req)
}

/// What the start of `setup.uninstall_run` refuses before a job runs
/// (`uninstall::check_root`). Local only.
pub fn uninstall_run_check(ctx: &Ctx, caller: Caller, req: &UninstallRequest) -> Result<()> {
    super::local_only(&caller, "a root line run here")?;
    uninstall::check_root(ctx, &Host::system(), req)
}

/// Runs the root part of the uninstall of `req` through `pkexec` once
/// every session stopped (`uninstall::root_run`); the caller hands the
/// uninstall off after it. Local only.
pub fn uninstall_run(
    ctx: &Ctx,
    caller: Caller,
    req: UninstallRequest,
    progress: &dyn Progress,
) -> Result<RootRun> {
    super::local_only(&caller, "a root line run here")?;
    uninstall::root_run(ctx, &Host::system(), &req, progress)
}

/// Whether a newer release exists, and whether this install lets a button
/// install it. `Code::UpdateFailed` when no usable answer came:
/// never "up to date" on a guess.
pub fn update(ctx: &Ctx, _caller: Caller) -> Result<UpdateInfo> {
    update::latest(ctx)
}

/// What the start of `setup.update_install` refuses before a job runs.
pub fn update_install_check(ctx: &Ctx, _caller: Caller) -> Result<()> {
    selfupdate::install_check(ctx)
}

/// Fetches the release the person saw, verifies it and hands over to the
/// watcher, which restarts the service as that version.
pub fn update_install(
    ctx: &Ctx,
    _caller: Caller,
    req: &UpdateInstall,
    progress: &dyn Progress,
) -> Result<UpdateHandoff> {
    selfupdate::install(ctx, &req.version, progress)
}

/// What the start of `setup.update_back` refuses before a job runs.
pub fn update_back_check(ctx: &Ctx, _caller: Caller) -> Result<()> {
    selfupdate::back_check(ctx)
}

/// Hands over to the watcher, which restarts the service as the version
/// before, from its kept file.
pub fn update_back(ctx: &Ctx, _caller: Caller, progress: &dyn Progress) -> Result<UpdateHandoff> {
    selfupdate::back(ctx, progress)
}
