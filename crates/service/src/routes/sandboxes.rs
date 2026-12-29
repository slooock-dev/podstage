//! The sandbox routes: list, add and adopt, edit, rename, delete, clear
//! overlay, sizes, the root move, the host login and the desktop's Steam
//! library. Each decodes, calls `ops::sandboxes` and encodes; a job route
//! asks the operation's refusals that change nothing before it starts.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use hyper::StatusCode;
use podstage_core::ops::sandboxes as ops;
use podstage_proto::api::{
    AdoptCheck, Empty, HomeRootMove, HostLoginFinish, HostLoginPrepare, SandboxDelete,
    SandboxPatch, SandboxRename, Sizes,
};
use podstage_proto::{Code, Sid};

use super::{Answer, Handler, Refusal, Reply, Req};
use crate::jobs::Spec;
use crate::server::Shared;

pub static HANDLERS: &[(&str, Handler)] = &[
    ("sandboxes.list", list),
    ("sandboxes.add", add),
    ("sandboxes.adoptable", adoptable),
    ("sandboxes.adopt_check", adopt_check),
    ("sandboxes.patch", patch),
    ("sandboxes.rename", rename),
    ("sandboxes.delete", delete),
    ("sandboxes.clear_overlay", clear_overlay),
    ("sandboxes.sizes_run", sizes_run),
    ("sandboxes.sizes", sizes),
    ("sandboxes.host_login_prepare", host_login_prepare),
    ("sandboxes.host_login_finish", host_login_finish),
    ("sandboxes.host_login_run", host_login_run),
    ("sandboxes.move_root", move_root),
    ("sandboxes.steam_library", steam_library),
];

/// The last finished measurement per sandbox since the service started:
/// what `sandboxes.sizes` answers. Clones share it. A delete and a rename
/// forget the sandbox's entry, else a new sandbox of that name would show
/// the old one's size.
#[derive(Clone, Default)]
pub struct SizeStore(Arc<Mutex<BTreeMap<Sid, Sizes>>>);

impl SizeStore {
    fn get(&self, sid: &Sid) -> Option<Sizes> {
        self.map().get(sid).cloned()
    }

    fn put(&self, sizes: Sizes) {
        self.map().insert(sizes.sandbox.clone(), sizes);
    }

    fn forget(&self, sid: &Sid) {
        self.map().remove(sid);
    }

    fn map(&self) -> MutexGuard<'_, BTreeMap<Sid, Sizes>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn list(shared: &Shared, req: Req) -> Answer {
    Reply::ok(&ops::list(&shared.ctx, req.caller()?)?)
}

fn add(shared: &Shared, req: Req) -> Answer {
    let row = ops::add(&shared.ctx, req.caller()?, req.json()?)?;
    Reply::json(StatusCode::CREATED, &row)
}

fn adoptable(shared: &Shared, req: Req) -> Answer {
    Reply::ok(&ops::adoptable(&shared.ctx, req.caller()?)?)
}

fn adopt_check(shared: &Shared, req: Req) -> Answer {
    let ask: AdoptCheck = req.json()?;
    Reply::ok(&ops::adopt_check(&shared.ctx, req.caller()?, ask)?)
}

fn patch(shared: &Shared, req: Req) -> Answer {
    let sid = req.sid("sid")?;
    let change: SandboxPatch = req.json()?;
    Reply::ok(&ops::patch(&shared.ctx, req.caller()?, &sid, change)?)
}

fn rename(shared: &Shared, req: Req) -> Answer {
    let sid = req.sid("sid")?;
    let ask: SandboxRename = req.json()?;
    let row = ops::rename(&shared.ctx, req.caller()?, &sid, ask)?;
    shared.sizes.forget(&sid);
    Reply::ok(&row)
}

fn delete(shared: &Shared, req: Req) -> Answer {
    let sid = req.sid("sid")?;
    let ask: SandboxDelete = req.json()?;
    let caller = req.caller()?;
    let spec = Spec::for_route(&req.route, Some(sid.clone()))?;
    let (ctx, sizes) = (shared.ctx.clone(), shared.sizes.clone());
    let id = shared.jobs.start(
        spec,
        || ops::check_delete(&shared.ctx, caller.clone(), &sid, &ask),
        {
            let (caller, sid, ask) = (caller.clone(), sid.clone(), ask.clone());
            move |job| {
                let done = ops::delete(&ctx, caller, &sid, ask, job)?;
                sizes.forget(&sid);
                Ok(done)
            }
        },
    )?;
    Reply::started(id)
}

fn clear_overlay(shared: &Shared, req: Req) -> Answer {
    let sid = req.sid("sid")?;
    let _: Empty = req.json()?;
    let caller = req.caller()?;
    let spec = Spec::for_route(&req.route, Some(sid.clone()))?;
    let ctx = shared.ctx.clone();
    let id = shared.jobs.start(
        spec,
        || ops::check_clear_overlay(&shared.ctx, caller.clone(), &sid),
        {
            let (caller, sid) = (caller.clone(), sid.clone());
            move |job| ops::clear_overlay(&ctx, caller, &sid, job)
        },
    )?;
    Reply::started(id)
}

fn sizes_run(shared: &Shared, req: Req) -> Answer {
    let sid = req.sid("sid")?;
    let _: Empty = req.json()?;
    let caller = req.caller()?;
    let spec = Spec::for_route(&req.route, Some(sid.clone()))?;
    let (ctx, store) = (shared.ctx.clone(), shared.sizes.clone());
    let id = shared.jobs.start(
        spec,
        || ops::check_exists(&shared.ctx, caller.clone(), &sid),
        {
            let (caller, sid) = (caller.clone(), sid.clone());
            move |job| {
                let measured = ops::measure(&ctx, caller, &sid, job)?;
                store.put(measured.clone());
                Ok(measured)
            }
        },
    )?;
    Reply::started(id)
}

fn sizes(shared: &Shared, req: Req) -> Answer {
    let sid = req.sid("sid")?;
    ops::check_exists(&shared.ctx, req.caller()?, &sid)?;
    let measured = shared.sizes.get(&sid).ok_or_else(|| {
        Refusal::new(
            Code::NotFound,
            format!("sandbox {sid} has not been measured since the service started"),
        )
    })?;
    Reply::ok(&measured)
}

fn host_login_prepare(shared: &Shared, req: Req) -> Answer {
    let sid = req.sid("sid")?;
    let ask: HostLoginPrepare = req.json()?;
    let caller = req.caller()?;
    let spec = Spec::for_route(&req.route, Some(sid.clone()))?;
    let ctx = shared.ctx.clone();
    let id = shared.jobs.start(
        spec,
        || ops::host_login_gate(&shared.ctx, caller.clone(), &sid, &ask),
        {
            let (caller, sid, ask) = (caller.clone(), sid.clone(), ask.clone());
            move |job| ops::host_login_prepare(&ctx, caller, &sid, ask, job)
        },
    )?;
    Reply::started(id)
}

fn host_login_finish(shared: &Shared, req: Req) -> Answer {
    let sid = req.sid("sid")?;
    let ask: HostLoginFinish = req.json()?;
    let caller = req.caller()?;
    let spec = Spec::for_route(&req.route, Some(sid.clone()))?;
    let ctx = shared.ctx.clone();
    let id = shared.jobs.start(
        spec,
        || ops::host_login_finish_check(&shared.ctx, caller.clone(), &sid, &ask),
        {
            let (caller, sid, ask) = (caller.clone(), sid.clone(), ask.clone());
            move |job| ops::host_login_finish(&ctx, caller, &sid, ask, job)
        },
    )?;
    Reply::started(id)
}

fn host_login_run(shared: &Shared, req: Req) -> Answer {
    let sid = req.sid("sid")?;
    let _: Empty = req.json()?;
    let caller = req.caller()?;
    let spec = Spec::for_route(&req.route, Some(sid.clone()))?;
    let ctx = shared.ctx.clone();
    let id = shared.jobs.start(
        spec,
        || ops::host_login_run_gate(&shared.ctx, caller.clone(), &sid),
        {
            let (caller, sid) = (caller.clone(), sid.clone());
            move |job| ops::host_login_run(&ctx, caller, &sid, job)
        },
    )?;
    Reply::started(id)
}

fn move_root(shared: &Shared, req: Req) -> Answer {
    let ask: HomeRootMove = req.json()?;
    let caller = req.caller()?;
    let spec = Spec::for_route(&req.route, None)?;
    let ctx = shared.ctx.clone();
    let id = shared.jobs.start(
        spec,
        || ops::check_move_root(&shared.ctx, caller.clone(), &ask),
        {
            let (caller, ask) = (caller.clone(), ask.clone());
            move |job| ops::move_root(&ctx, caller, ask, job)
        },
    )?;
    Reply::started(id)
}

fn steam_library(shared: &Shared, req: Req) -> Answer {
    Reply::ok(&ops::steam_library(&shared.ctx, req.caller()?)?)
}
