//! What needs a sandbox off goes before the run as a start does.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use podstage_core::locks::{self, FileGuard};
use podstage_core::ops::sandboxes;
use podstage_core::run::{Caller, Ctx};
use podstage_core::session::lifecycle;
use podstage_core::steam::orders;
use podstage_core::sys::Clock;
use podstage_proto::Code;
use podstage_proto::api::{SandboxDelete, SandboxRename, SteamAction, SteamOrderState};
use podstage_testkit::session_scene::Lines;
use podstage_testkit::{covers, sid};

use super::yard::*;

/// Steam runs for an order, and the process that did the work is gone.
fn left_alone(base: u16) -> Arc<Yard> {
    let y = Arc::new(shared(base));
    y.order(SteamAction::Install, RACER);
    y.steam(1, 10, || panic!("the service is killed"));
    assert!(catch_unwind(AssertUnwindSafe(|| y.work())).is_err());
    assert!(y.is_run());
    y
}

#[test]
fn test_a_delete_ends_the_run() {
    covers!("F-STM-04");
    let y = left_alone(33900);
    let (ctx, name) = (y.ctx(), sid("stream-a"));
    let all = sandboxes::list(ctx, Caller::Local).unwrap();
    assert!(all.sandboxes.iter().all(|s| !s.running), "nobody plays");
    let req = SandboxDelete { delete_data: true };
    sandboxes::check_delete(ctx, Caller::Local, &name, &req).unwrap();
    assert!(y.is_run(), "a check changes nothing");
    sandboxes::delete(ctx, Caller::Local, &name, req, &Lines::default()).unwrap();
    y.assert_ended();
    assert!(!y.home().exists());
}

/// The orders go along with the new name.
#[test]
fn test_a_rename_ends_the_run_and_keeps_the_orders() {
    covers!("F-STM-04");
    let y = left_alone(35600);
    let req = SandboxRename {
        name: "stream-c".to_owned(),
    };
    sandboxes::rename(y.ctx(), Caller::Local, &sid("stream-a"), req).unwrap();
    y.assert_ended();
    let orders = y.orders();
    assert_eq!(orders[0].sandbox, sid("stream-c"));
    assert!(orders[0].open() && orders[0].state != SteamOrderState::Failed);
}

/// A session of a person refuses as before.
#[test]
fn test_a_session_is_not_ended() {
    covers!("F-STM-04");
    let y = shared(35700);
    let started = y.s.start("stream-a").unwrap();
    let (ctx, name) = (y.ctx(), sid("stream-a"));
    let req = SandboxDelete { delete_data: false };
    let refused = sandboxes::check_delete(ctx, Caller::Local, &name, &req).unwrap_err();
    assert_eq!(refused.code, Code::SessionRunning);
    let refused = sandboxes::delete(ctx, Caller::Local, &name, req, &Lines::default());
    assert_eq!(refused.unwrap_err().code, Code::SessionRunning);
    lifecycle::stop(ctx, &name, Some(started.since)).unwrap();
}

/// The clock of a rename that waits for the work: at its first wait the
/// orders are looked at, then the work ends. Without a second thread and
/// without real time, so the speed of the machine does not matter.
struct Ends {
    ctx: Ctx,
    looks: Mutex<Option<FileGuard>>,
}

impl Clock for Ends {
    fn now(&self) -> SystemTime {
        self.ctx.clock.now()
    }

    fn monotonic(&self) -> Instant {
        self.ctx.clock.monotonic()
    }

    fn sleep(&self, d: Duration) {
        if let Some(looks) = self.looks.lock().unwrap().take() {
            assert!(locks::steam_way_asked(&self.ctx));
            let orders = orders::load(&self.ctx).unwrap();
            assert_eq!(orders[0].sandbox, sid("stream-a"));
            drop(looks);
        }
        self.ctx.clock.sleep(d);
    }
}

/// The orders follow the name before anybody works on them: under the old
/// one their sandbox is gone, and they would fail as signed out.
#[test]
fn test_a_rename_keeps_the_work_away_until_the_orders_follow() {
    covers!("F-STM-04");
    let y = shared(61800);
    y.order(SteamAction::Install, RACER);
    let clock = Arc::new(Ends {
        ctx: y.ctx().clone(),
        looks: Mutex::new(locks::steam_run(y.ctx()).unwrap()),
    });
    let ctx = Ctx {
        clock: clock.clone(),
        ..y.ctx().clone()
    };
    let req = SandboxRename {
        name: "stream-c".to_owned(),
    };
    sandboxes::rename(&ctx, Caller::Local, &sid("stream-a"), req).unwrap();
    assert!(clock.looks.lock().unwrap().is_none(), "it did not wait");
    assert_eq!(y.orders()[0].sandbox, sid("stream-c"));
}
