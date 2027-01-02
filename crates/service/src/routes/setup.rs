//! The setup routes: doctor and setup plan (jobs whose last answer is
//! read back), fixes, the image, updates and the uninstall. A
//! root part comes back as `root_shell`; only `setup.fix_run` and
//! `setup.uninstall_run`, local routes, run one through `pkexec`.

use std::sync::{Mutex, PoisonError};

use podstage_core::ops::setup as ops;
use podstage_proto::Code;
use podstage_proto::api::{
    AppliedRequest, DoctorReport, Empty, FixQuery, FixRequest, FixRun, SetupPlan, UninstallRequest,
    UpdateInstall,
};

use super::{Answer, Handler, Refusal, Reply, Req};
use crate::jobs::Spec;
use crate::server::Shared;

pub static HANDLERS: &[(&str, Handler)] = &[
    ("setup.doctor_run", doctor_run),
    ("setup.doctor", doctor),
    ("setup.plan_run", plan_run),
    ("setup.plan", plan),
    ("setup.fix_plan", fix_plan),
    ("setup.fix", fix),
    ("setup.fix_all", fix_all),
    ("setup.fix_run", fix_run),
    ("setup.applied", applied),
    ("setup.image_build", image_build),
    ("setup.image_prune", image_prune),
    ("setup.update", update),
    ("setup.update_install", update_install),
    ("setup.update_back", update_back),
    ("setup.uninstall_inventory", uninstall_inventory),
    ("setup.uninstall", uninstall),
    ("setup.uninstall_run", uninstall_run),
];

/// The last finished doctor run and setup plan since the service started;
/// the jobs board forgets old jobs, so they are kept here.
#[derive(Default)]
pub struct LastChecks {
    doctor: Mutex<Option<DoctorReport>>,
    plan: Mutex<Option<SetupPlan>>,
}

fn keep<T: Clone>(slot: &Mutex<Option<T>>, value: &T) {
    *slot.lock().unwrap_or_else(PoisonError::into_inner) = Some(value.clone());
}

fn last<T: Clone + serde::Serialize>(slot: &Mutex<Option<T>>, what: &str) -> Answer {
    match slot.lock().unwrap_or_else(PoisonError::into_inner).as_ref() {
        Some(value) => Reply::ok(value),
        None => Err(Refusal::new(Code::NotFound, format!("no {what} yet"))),
    }
}

fn doctor_run(shared: &Shared, req: Req) -> Answer {
    let _: Empty = req.json()?;
    let (ctx, caller) = (shared.ctx.clone(), req.caller()?);
    let checks = shared.checks.clone();
    let spec = Spec::for_route(&req.route, None)?;
    let id = shared.jobs.start(
        spec,
        || Ok(()),
        move |job| {
            let report = ops::doctor(&ctx, caller, job);
            keep(&checks.doctor, &report);
            Ok(report)
        },
    )?;
    Reply::started(id)
}

fn doctor(shared: &Shared, _req: Req) -> Answer {
    last(&shared.checks.doctor, "doctor run")
}

fn plan_run(shared: &Shared, req: Req) -> Answer {
    let _: Empty = req.json()?;
    let (ctx, caller) = (shared.ctx.clone(), req.caller()?);
    let checks = shared.checks.clone();
    let spec = Spec::for_route(&req.route, None)?;
    let id = shared.jobs.start(
        spec,
        || Ok(()),
        move |job| {
            let plan = ops::plan(&ctx, caller, job)?;
            keep(&checks.plan, &plan);
            Ok(plan)
        },
    )?;
    Reply::started(id)
}

fn plan(shared: &Shared, _req: Req) -> Answer {
    last(&shared.checks.plan, "setup plan")
}

fn fix_plan(shared: &Shared, req: Req) -> Answer {
    let query: FixQuery = req.query_as(&["check"], &[], &[])?;
    Reply::ok(&ops::fix_plan(&shared.ctx, req.caller()?, query)?)
}

fn fix(shared: &Shared, req: Req) -> Answer {
    let ask: FixRequest = req.json()?;
    let (ctx, caller) = (shared.ctx.clone(), req.caller()?);
    let spec = Spec::for_route(&req.route, None)?;
    let (check_ctx, check_caller, check) = (ctx.clone(), caller.clone(), ask.clone());
    let id = shared.jobs.start(
        spec,
        move || ops::fix_check(&check_ctx, check_caller, &check),
        move |job| ops::fix(&ctx, caller, ask, job),
    )?;
    Reply::started(id)
}

fn fix_all(shared: &Shared, req: Req) -> Answer {
    let _: Empty = req.json()?;
    let (ctx, caller) = (shared.ctx.clone(), req.caller()?);
    let spec = Spec::for_route(&req.route, None)?;
    let id = shared
        .jobs
        .start(spec, || Ok(()), move |job| ops::fix_all(&ctx, caller, job))?;
    Reply::started(id)
}

fn fix_run(shared: &Shared, req: Req) -> Answer {
    let ask: FixRun = req.json()?;
    let (ctx, caller) = (shared.ctx.clone(), req.caller()?);
    let spec = Spec::for_route(&req.route, None)?;
    let (check_ctx, check_caller, check) = (ctx.clone(), caller.clone(), ask.clone());
    let id = shared.jobs.start(
        spec,
        move || ops::fix_run_check(&check_ctx, check_caller, &check),
        move |job| ops::fix_run(&ctx, caller, ask, job),
    )?;
    Reply::started(id)
}

fn applied(shared: &Shared, req: Req) -> Answer {
    let ask: AppliedRequest = req.json()?;
    Reply::ok(&ops::applied(&shared.ctx, req.caller()?, ask)?)
}

fn image_build(shared: &Shared, req: Req) -> Answer {
    let _: Empty = req.json()?;
    let (ctx, caller) = (shared.ctx.clone(), req.caller()?);
    let spec = Spec::for_route(&req.route, None)?;
    let id = shared.jobs.start(
        spec,
        || Ok(()),
        move |job| ops::build_image(&ctx, caller, job),
    )?;
    Reply::started(id)
}

fn image_prune(shared: &Shared, req: Req) -> Answer {
    let _: Empty = req.json()?;
    let (ctx, caller) = (shared.ctx.clone(), req.caller()?);
    let spec = Spec::for_route(&req.route, None)?;
    let (check_ctx, check_caller) = (ctx.clone(), caller.clone());
    let id = shared.jobs.start(
        spec,
        move || ops::prune_check(&check_ctx, check_caller),
        move |_| ops::prune_images(&ctx, caller),
    )?;
    Reply::started(id)
}

fn update(shared: &Shared, req: Req) -> Answer {
    let _: Empty = req.json()?;
    Reply::ok(&ops::update(&shared.ctx, req.caller()?)?)
}

fn update_install(shared: &Shared, req: Req) -> Answer {
    let ask: UpdateInstall = req.json()?;
    let (ctx, caller) = (shared.ctx.clone(), req.caller()?);
    let spec = Spec::for_route(&req.route, None)?;
    let (check_ctx, check_caller) = (ctx.clone(), caller.clone());
    let id = shared.jobs.start(
        spec,
        move || ops::update_install_check(&check_ctx, check_caller),
        move |job| ops::update_install(&ctx, caller, &ask, job),
    )?;
    Reply::started(id)
}

fn update_back(shared: &Shared, req: Req) -> Answer {
    let _: Empty = req.json()?;
    let (ctx, caller) = (shared.ctx.clone(), req.caller()?);
    let spec = Spec::for_route(&req.route, None)?;
    let (check_ctx, check_caller) = (ctx.clone(), caller.clone());
    let id = shared.jobs.start(
        spec,
        move || ops::update_back_check(&check_ctx, check_caller),
        move |job| ops::update_back(&ctx, caller, job),
    )?;
    Reply::started(id)
}

fn uninstall_inventory(shared: &Shared, req: Req) -> Answer {
    let ask: UninstallRequest = req.query_as(
        &["sandboxes", "shared", "sandbox_ids"],
        &[],
        &["sandboxes", "shared"],
    )?;
    Reply::ok(&ops::uninstall_inventory(&shared.ctx, req.caller()?, ask)?)
}

fn uninstall(shared: &Shared, req: Req) -> Answer {
    let ask: UninstallRequest = req.json()?;
    Reply::ok(&ops::uninstall(&shared.ctx, req.caller()?, ask)?)
}

fn uninstall_run(shared: &Shared, req: Req) -> Answer {
    let ask: UninstallRequest = req.json()?;
    let (ctx, caller) = (shared.ctx.clone(), req.caller()?);
    let spec = Spec::for_route(&req.route, None)?;
    let (check_ctx, check_caller, check) = (ctx.clone(), caller.clone(), ask.clone());
    let id = shared.jobs.start(
        spec,
        move || ops::uninstall_run_check(&check_ctx, check_caller, &check),
        move |job| ops::uninstall_run(&ctx, caller, ask, job),
    )?;
    Reply::started(id)
}
