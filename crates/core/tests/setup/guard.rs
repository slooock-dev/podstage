//! The session guards the uninstall's run shares with the hand-off, and
//! what a refusal from a sandbox's check names.

use std::fs;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use podstage_core::ops;
use podstage_core::podman::calls::OLD_CONTAINER;
use podstage_core::run::{Caller, Ctx, Outcome};
use podstage_core::setup::{desktop, udev, uninstall, unit};
use podstage_core::{lease, locks};
use podstage_proto::api::{ROUTES, UninstallRequest};
use podstage_proto::{ApiError, Code, Sid};
use podstage_testkit::{PodmanFake, World, covers};

use super::{Quiet, confirmed, ctx, host, lines, system_file};

pub(crate) const CONFIG: &str = "schema = 1\n\n[[sandbox]]\nname = \"stream-a\"\nport_base = 47989\n\n\
                      [[sandbox]]\nname = \"stream-b\"\nport_base = 48289\n";

pub(crate) const IMAGE_ID: &str = "aaaaaaaaaaaa0001";

pub(crate) fn keep() -> UninstallRequest {
    UninstallRequest::default()
}

pub(crate) fn with_sandboxes() -> UninstallRequest {
    UninstallRequest {
        sandboxes: true,
        shared: false,
        sandbox_ids: confirmed(),
    }
}

/// A default instance with unit, entries, two sandboxes and the session
/// image, no firewall.
pub(crate) fn installed(w: &World) -> (Ctx, PodmanFake) {
    w.config(CONFIG);
    w.sandbox("stream-a");
    w.sandbox("stream-b");
    w.run().on("firewall-cmd", [""; 0]).not_found();
    w.run().on("systemctl", ["--user"]).ok("");
    w.run().on("update-desktop-database", [""; 0]).ok("");
    let p = w.run().podman();
    let ctx = ctx(w);
    let image = ctx.paths.session_image();
    p.image(IMAGE_ID).name(&image).add();
    podstage_core::setup::install_unit(&ctx).unwrap();
    super::old_window_entry(&ctx);
    desktop::menu_entry(&ctx, true).unwrap();
    (ctx, p)
}

/// Nothing of the user part went, and no removal ran.
pub(crate) fn in_place(w: &World, ctx: &Ctx, p: &PodmanFake) {
    assert!(unit::path(&ctx.paths).unwrap().exists());
    for path in [
        desktop::autostart_path(&ctx.paths).unwrap(),
        desktop::menu_path(&ctx.paths).unwrap(),
        desktop::icon_path(&ctx.paths).unwrap(),
    ] {
        assert!(path.exists(), "{} is gone", path.display());
    }
    for sid in ["stream-a", "stream-b"] {
        assert!(ctx.paths.data_dir.join("homes").join(sid).is_dir(), "{sid}");
    }
    assert_eq!(podstage_core::config::load(ctx).unwrap().sandboxes.len(), 2);
    assert!(p.has_image(IMAGE_ID));
    let calls = lines(w);
    assert!(
        !calls
            .iter()
            .any(|l| l.contains("disable --now") || l.starts_with("podman image rm")),
        "{calls:?}"
    );
}

pub(crate) fn run(w: &World, ctx: &Ctx, req: &UninstallRequest) -> podstage_core::error::Error {
    uninstall::run(ctx, &host(w), req, &Quiet).unwrap_err()
}

/// The hand-off's refusal; nothing was scheduled.
pub(crate) fn hand_off(
    w: &World,
    ctx: &Ctx,
    req: &UninstallRequest,
) -> podstage_core::error::Error {
    let err = ops::setup::uninstall(ctx, Caller::Local, req.clone()).unwrap_err();
    assert!(!lines(w).iter().any(|l| l.starts_with("systemd-run")));
    err
}

#[test]
fn test_the_run_refuses_while_a_session_of_the_version_before_may_need_it() {
    covers!("F-SET-07", "R-SET-07");
    let w = World::new();
    let (ctx, p) = installed(&w);
    p.image("aaaaaaaaaaaa0009")
        .name("localhost/podstage-runtime:latest")
        .add();
    p.container(OLD_CONTAINER)
        .id("01dc00000001")
        .state("running")
        .image("aaaaaaaaaaaa0009")
        .add();
    // An option set: refused.
    for req in [
        with_sandboxes(),
        UninstallRequest {
            sandboxes: false,
            shared: true,
            sandbox_ids: confirmed(),
        },
    ] {
        let err = run(&w, &ctx, &req);
        assert_eq!(err.code, Code::OtherSession, "{err}");
        assert_eq!(err.extra["container"], OLD_CONTAINER);
        in_place(&w, &ctx, &p);
    }
    // No option, but the root part removes the owner rule: refused too.
    system_file(&w, udev::SESSION_RULE, "rule");
    let err = run(&w, &ctx, &keep());
    assert_eq!(err.code, Code::OtherSession, "{err}");
    assert!(err.detail.contains("version"), "{err}");
    in_place(&w, &ctx, &p);
}

#[test]
fn test_the_run_refuses_when_podman_gives_no_answer() {
    covers!("F-SET-07", "R-SET-07");
    // About the sessions of this instance.
    let w = World::new();
    let (ctx, p) = installed(&w);
    w.run().on("podman", ["ps", "-a"]).no_answer();
    let err = run(&w, &ctx, &keep());
    assert_eq!(err.code, Code::NoAnswer, "{err}");
    in_place(&w, &ctx, &p);

    // About the session of the version before, with the owner rule.
    let w = World::new();
    let (ctx, p) = installed(&w);
    w.run().on("podman", ["container", "inspect"]).no_answer();
    system_file(&w, udev::SESSION_RULE, "rule");
    let err = run(&w, &ctx, &keep());
    assert_eq!(err.code, Code::NoAnswer, "{err}");
    assert_eq!(err.extra["container"], OLD_CONTAINER);
    in_place(&w, &ctx, &p);
}

#[test]
fn test_a_sandbox_refusal_names_the_sandbox() {
    covers!("F-SET-07");
    let w = World::new();
    let (ctx, p) = installed(&w);
    // The login lease of stream-b cannot be read: its Steam may start.
    let lease = lease::path(&ctx, &Sid::parse("stream-b").unwrap());
    fs::create_dir_all(lease.parent().unwrap()).unwrap();
    fs::write(&lease, "{").unwrap();
    let err = run(&w, &ctx, &with_sandboxes());
    assert_eq!(err.code, Code::SandboxSteamOpen, "{err}");
    in_place(&w, &ctx, &p);
    // The route's answer carries the sandbox under the contract's key.
    w.run()
        .on("systemctl", ["--user", "is-active"])
        .ran(3, "inactive\ninactive\n", "");
    let err = ops::setup::uninstall(&ctx, Caller::Local, with_sandboxes()).unwrap_err();
    let api = ApiError::from(err);
    assert_eq!(api.code, Code::SandboxSteamOpen, "{api:?}");
    assert_eq!(
        api.extra.sandboxes,
        Some(vec![Sid::parse("stream-b").unwrap()])
    );
}

#[test]
fn test_a_home_the_removal_refuses_names_the_request_option() {
    covers!("F-SET-07");
    let w = World::new();
    let outside = w.root().join("srv/stream-a");
    fs::create_dir_all(&outside).unwrap();
    w.config(&format!(
        "schema = 1\n\n[[sandbox]]\nname = \"stream-a\"\nport_base = 47989\nhome = \"{}\"\n",
        outside.display()
    ));
    w.run().on("firewall-cmd", [""; 0]).not_found();
    w.run().podman();
    w.run()
        .on("systemctl", ["--user", "is-active"])
        .ran(3, "inactive\ninactive\n", "");
    let ctx = ctx(&w);
    // A HOME outside the sandbox root is never removed: the request
    // holds no `delete_data`, its option is `sandboxes`.
    let err = ops::setup::uninstall(&ctx, Caller::Local, with_sandboxes()).unwrap_err();
    assert_eq!(err.code, Code::Invalid, "{err}");
    let api = ApiError::from(err);
    let fields = api.extra.fields.unwrap();
    assert_eq!(fields.keys().collect::<Vec<_>>(), ["sandboxes"]);
    assert!(fields["sandboxes"].contains("stream-a"), "{fields:?}");
    assert!(outside.is_dir());
    assert!(!lines(&w).iter().any(|l| l.starts_with("systemd-run")));
}

#[test]
fn test_a_start_under_way_is_refused() {
    covers!("F-SET-07", "R-SET-07");
    // A start of stream-b holds its session lock and has no container yet:
    // the unit the run disables would stop the service in its middle.
    let w = World::new();
    let (ctx, p) = installed(&w);
    let sid = Sid::parse("stream-b").unwrap();
    let held = locks::sandbox(&ctx, &sid, Duration::ZERO).unwrap();
    for req in [keep(), with_sandboxes()] {
        let err = run(&w, &ctx, &req);
        assert_eq!(err.code, Code::SessionRunning, "{err}");
        assert_eq!(err.extra["sandboxes"], serde_json::json!(["stream-b"]));
        in_place(&w, &ctx, &p);
        let err = hand_off(&w, &ctx, &req);
        assert_eq!(err.code, Code::SessionRunning, "{err}");
    }
    drop(held);
    // A start of the runtime session, which may mount any HOME.
    let held = locks::sandbox(&ctx, &Sid::RUNTIME, Duration::ZERO).unwrap();
    let err = run(&w, &ctx, &keep());
    assert_eq!(err.code, Code::OtherSession, "{err}");
    let runtime = ctx.paths.container_name(&Sid::RUNTIME);
    assert_eq!(err.extra["container"], runtime.as_str());
    in_place(&w, &ctx, &p);
    assert_eq!(hand_off(&w, &ctx, &keep()).code, Code::OtherSession);
    drop(held);

    // A sandbox no config names: every lock file of the folder counts.
    let gone = Sid::parse("stream-c").unwrap();
    let held = locks::sandbox(&ctx, &gone, Duration::ZERO).unwrap();
    let err = run(&w, &ctx, &keep());
    assert_eq!(err.code, Code::SessionRunning, "{err}");
    assert_eq!(err.extra["sandboxes"], serde_json::json!(["stream-c"]));
    in_place(&w, &ctx, &p);
    drop(held);
}

#[test]
fn test_a_job_of_the_service_is_refused() {
    covers!("F-SET-07");
    // The run's first step stops the service, and the job with it.
    let w = World::new();
    let (ctx, p) = installed(&w);
    let job = locks::jobs_shared(&ctx);
    let err = run(&w, &ctx, &keep());
    assert_eq!(err.code, Code::Busy, "{err}");
    in_place(&w, &ctx, &p);
    assert_eq!(hand_off(&w, &ctx, &keep()).code, Code::Busy);
    drop(job);
}

#[test]
fn test_a_missing_podman_is_no_answer() {
    covers!("F-SET-07", "R-SET-07");
    // Without podman whether a session runs cannot be told: never "none".
    let w = World::new();
    let (ctx, p) = installed(&w);
    w.run().on("podman", ["ps", "-a"]).not_found();
    let err = run(&w, &ctx, &keep());
    assert_eq!(err.code, Code::NoAnswer, "{err}");
    in_place(&w, &ctx, &p);
    let err = hand_off(&w, &ctx, &keep());
    assert_eq!(err.code, Code::NoAnswer, "{err}");
    assert!(ApiError::from(err).code == Code::NoAnswer);
    // The inventory asks podman for the images.
    w.run().on("podman", ["images", "--filter"]).not_found();
    let err = ops::setup::uninstall_inventory(&ctx, Caller::Local, keep()).unwrap_err();
    assert_eq!(err.code, Code::NoAnswer, "{err}");
    // Both routes list the code they answer.
    for id in ["setup.uninstall_inventory", "setup.uninstall"] {
        let route = ROUTES.iter().find(|r| r.id == id).unwrap();
        assert!(route.codes.contains(&Code::NoAnswer), "{id}");
    }
}

#[test]
fn test_the_hand_off_asks_the_sessions_before_the_firewall() {
    covers!("F-SET-07");
    let w = World::new();
    let (ctx, _p) = installed(&w);
    // A start under way refuses before the firewall is asked.
    let held = locks::sandbox(&ctx, &Sid::parse("stream-a").unwrap(), Duration::ZERO).unwrap();
    let err = hand_off(&w, &ctx, &keep());
    assert_eq!(err.code, Code::SessionRunning, "{err}");
    let calls = lines(&w);
    assert!(
        !calls.iter().any(|l| l.starts_with("firewall-cmd")),
        "{calls:?}"
    );
    drop(held);
}

/// The three shapes `config::load` refuses.
const BROKEN: [(&str, &str); 3] = [
    ("no toml", "schema = 1\n[[sandbox]\n"),
    ("a newer schema", "schema = 2\n"),
    (
        "an unknown key",
        "schema = 1\n\n[[sandbox]]\nname = \"stream-a\"\nport_bse = 47989\n",
    ),
];

#[test]
fn test_uninstall_without_sandboxes_runs_on_a_broken_config() {
    covers!("F-SET-07", "R-SET-07");
    for (shape, text) in BROKEN {
        let w = World::new();
        let (ctx, p) = installed(&w);
        w.config(text);
        assert!(podstage_core::config::load(&ctx).is_err(), "{shape}");
        w.run()
            .on("systemctl", ["--user", "is-active"])
            .ran(3, "inactive\ninactive\n", "");
        w.run().on("systemd-run", [""; 0]).ok("");
        ops::setup::uninstall(&ctx, Caller::Local, keep()).unwrap();
        let unit = unit::path(&ctx.paths).unwrap();
        uninstall::run(&ctx, &host(&w), &keep(), &Quiet).unwrap();
        assert!(!unit.exists(), "{shape}");
        assert!(!p.has_image(IMAGE_ID), "{shape}");
        assert!(!desktop::menu_path(&ctx.paths).unwrap().exists(), "{shape}");
        for sid in ["stream-a", "stream-b"] {
            assert!(
                ctx.paths.data_dir.join("homes").join(sid).is_dir(),
                "{shape}"
            );
        }
    }
}

#[test]
fn test_sandboxes_option_on_a_broken_config_refuses() {
    covers!("F-SET-07", "R-SET-07");
    for (shape, text) in BROKEN {
        let w = World::new();
        let (ctx, p) = installed(&w);
        w.config(text);
        for err in [
            run(&w, &ctx, &with_sandboxes()),
            hand_off(&w, &ctx, &with_sandboxes()),
        ] {
            assert_eq!(err.code, Code::ConfigInvalid, "{shape}: {err}");
        }
        assert!(unit::path(&ctx.paths).unwrap().exists(), "{shape}");
        assert!(p.has_image(IMAGE_ID), "{shape}");
        assert!(!lines(&w).iter().any(|l| l.contains("disable --now")));
    }
}

#[test]
fn test_sandboxes_without_the_confirmed_ids_are_refused() {
    covers!("F-SET-07");
    let w = World::new();
    let (ctx, p) = installed(&w);
    let req = UninstallRequest {
        sandboxes: true,
        shared: false,
        sandbox_ids: None,
    };
    for err in [run(&w, &ctx, &req), hand_off(&w, &ctx, &req)] {
        assert_eq!(err.code, Code::Invalid, "{err}");
        let fields = ApiError::from(err).extra.fields.unwrap();
        assert_eq!(fields.keys().collect::<Vec<_>>(), ["sandbox_ids"]);
    }
    in_place(&w, &ctx, &p);
}

#[test]
fn test_no_job_begins_between_the_guard_and_the_stop() {
    covers!("F-SET-07", "R-SVC-02");
    let ok = || Outcome::Ran {
        status: 0,
        out: String::new(),
        err: String::new(),
        truncated: false,
    };
    // A job that asks for the lock while the unit stops waits.
    let w = World::new();
    let (ctx, _p) = installed(&w);
    let began = Arc::new(AtomicBool::new(false));
    let during = Arc::new(AtomicBool::new(true));
    let job: Arc<Mutex<Option<JoinHandle<()>>>> = Arc::default();
    {
        let (began, during, job) = (began.clone(), during.clone(), job.clone());
        // Not the world's context: the runner would hold itself.
        let locks_of = Ctx::system(ctx.paths.clone());
        w.run()
            .on("systemctl", ["--user", "disable"])
            .answer_with(move |_| {
                let (ctx, began_now) = (locks_of.clone(), began.clone());
                *job.lock().unwrap() = Some(thread::spawn(move || {
                    let _held = locks::jobs_shared(&ctx);
                    began_now.store(true, Ordering::SeqCst);
                }));
                thread::sleep(Duration::from_millis(300));
                during.store(began.load(Ordering::SeqCst), Ordering::SeqCst);
                ok()
            });
    }
    uninstall::run(&ctx, &host(&w), &keep(), &Quiet).unwrap();
    assert!(
        !during.load(Ordering::SeqCst),
        "a job began while the unit stopped"
    );
    job.lock().unwrap().take().unwrap().join().unwrap();
    assert!(began.load(Ordering::SeqCst));

    // A start that came after the first guard, while the inventory was
    // read: the probes under the hold see it, and nothing goes.
    let w = World::new();
    let (ctx, p) = installed(&w);
    let lock = ctx.paths.data_dir.join("runtime/locks/stream-c.lock");
    let held = Arc::new(Mutex::new(None));
    {
        let held = held.clone();
        w.run()
            .on("podman", ["images", "--filter"])
            .answer_with(move |_| {
                *held.lock().unwrap() = Some(locks::file_lock(&lock, Duration::ZERO).unwrap());
                Outcome::Ran {
                    status: 0,
                    out: "[]".to_owned(),
                    err: String::new(),
                    truncated: false,
                }
            });
    }
    let err = run(&w, &ctx, &keep());
    assert!(held.lock().unwrap().is_some());
    assert_eq!(err.code, Code::SessionRunning, "{err}");
    assert!(unit::path(&ctx.paths).unwrap().exists());
    assert!(desktop::menu_path(&ctx.paths).unwrap().exists());
    assert!(p.has_image(IMAGE_ID));
    assert!(!lines(&w).iter().any(|l| l.contains("disable --now")));
}
