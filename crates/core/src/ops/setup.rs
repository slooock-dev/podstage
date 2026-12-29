//! Setup for the surfaces: doctor, setup plan, fixes, the session image,
//! the uninstall and the update check, all against this machine
//! (`Host::system()`). A root part comes back as a line a device shows to
//! copy and reports to [`applied`]; only [`fix_run`] and [`uninstall_run`]
//! run one, through `pkexec`, and only for a local caller.

use podstage_proto::Code;
use podstage_proto::api::{
    Applied, AppliedRequest, DoctorReport, FixAll, FixPlan, FixQuery, FixRequest, FixResult,
    FixRun, ImageBuilt, Pruned, RootRun, SetupPlan, UninstallHandoff, UninstallInventory,
    UninstallRequest, UpdateInfo,
};

use crate::doctor::{self, Host};
use crate::error::{Error, Result};
use crate::podman::{image, prune};
use crate::run::{Caller, Ctx, Progress};
use crate::setup::update::{self, Checked};
use crate::setup::{elevate, fix, uninstall};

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

/// Builds the session image. `Code::BuildFailed` when the build failed;
/// a held image lock stays `Code::Busy`.
pub fn build_image(ctx: &Ctx, _caller: Caller, progress: &dyn Progress) -> Result<ImageBuilt> {
    match image::build(ctx, progress) {
        Ok(()) => Ok(ImageBuilt {
            image: ctx.paths.session_image(),
            message: crate::tr_key!("Image built.").to_owned(),
        }),
        Err(e) if e.code == Code::Busy => Err(e),
        Err(e) => Err(Error::new(Code::BuildFailed, e.detail)),
    }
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

/// Whether a newer release exists. `Code::UpdateFailed` when no usable
/// answer came: never "up to date" on a guess.
pub fn update(ctx: &Ctx, _caller: Caller) -> Result<UpdateInfo> {
    match update::check(ctx) {
        Checked::Info(info) => Ok(info),
        Checked::NotChecked(why) => Err(Error::new(
            Code::UpdateFailed,
            format!("the update check found no answer: {why}"),
        )),
    }
}
