//! *Update this PC* (F-CLT-15): who sees it, that nothing is asked before a
//! press, and each way it ends. The PC is a fake whose service goes away
//! and comes back as another version, or as the same.

mod support;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use podstage_remote::screens::{App, HostUpdatePhase as Phase, Overlay, Pick, Shell};
use podstage_sdlui::{Action, Dir, Router};
use podstage_testkit::covers;
use serde_json::{Value, json};
use support::client::*;
use support::*;

/// The PC's versions, above every version of this client.
const OWN: &str = "99.0.0";
const NEW: &str = "99.1.0";
const LOOK: &str = "/api/v1/update";
const INSTALL: &str = "/api/v1/update/install";
const WHY: &str =
    "It did not answer. The version before runs again, with its settings and devices.";

/// What the PC does and says.
#[derive(Clone)]
struct Pc {
    right: &'static str,
    /// What `setup.update` adds to its answer.
    found: Value,
    /// Questions after the hand-over that nobody answers.
    away: u32,
    /// The version that answers then, and what it says of the update.
    after: &'static str,
    update: Value,
    /// It answers as [`NEW`] this many times before, on trial.
    trial: u32,
    /// The job's end.
    job: Value,
    /// The hand-over happened.
    handed: bool,
    /// It has a package of its version for a client of another.
    package: bool,
}

fn pc() -> Pc {
    Pc {
        right: "manage",
        found: json!({"install": true}),
        away: 3,
        after: NEW,
        update: Value::Null,
        trial: 0,
        job: json!({"state": "done", "result": {"version": NEW}}),
        handed: false,
        package: false,
    }
}

fn host(pc: Pc) -> FakeHost {
    let pc = Arc::new(Mutex::new(pc));
    FakeHost::start(move |r: &Req| {
        let mut pc = pc.lock().expect("pc");
        if pc.handed && r.path != "/api/v1/jobs/j1" && pc.away > 0 {
            pc.away -= 1;
            return Answer {
                status: 0,
                headers: String::new(),
                body: Vec::new(),
            };
        }
        let on_trial = pc.handed && pc.trial > 0;
        let version = match pc.handed {
            true if on_trial => NEW,
            true => pc.after,
            false => OWN,
        };
        match r.path.as_str() {
            "/api/v1/hello" => {
                let mut h = hello();
                (h["version"], h["host"]) = (json!(version), json!("pc-a"));
                if pc.package {
                    h["client"] = json!({"version": version, "sha256": "0".repeat(64), "size": 7});
                }
                ok(h)
            }
            "/api/v1/state" => {
                let mut s = state(vec![], vec![sandbox("stream-a", true, json!([]))]);
                s["right"] = json!(pc.right);
                ok(s)
            }
            LOOK => {
                let mut info = json!({"current": OWN, "latest": NEW, "newer": true,
                    "url": "https://example.org/releases/99.1.0", "image_rebuild": false});
                for (key, value) in pc.found.as_object().expect("an object") {
                    info[key] = value.clone();
                }
                ok(info)
            }
            INSTALL => reply(202, json!({"job": "j1"})),
            "/api/v1/jobs/j1" => {
                let mut job = done_job();
                (job["lane"], job["kind"]) = (json!("maintenance"), json!("setup.update_install"));
                job["sandbox"] = Value::Null;
                job["progress"] = json!({"text": "Downloading the new version …", "index": null,
                    "total": null, "fraction": null});
                for (key, value) in pc.job.as_object().expect("an object") {
                    job[key] = value.clone();
                }
                pc.handed = job["state"] == "done";
                ok(job)
            }
            "/api/v1/service" => {
                let mut s = json!({"version": version, "unit_installed": true,
                    "unit_enabled": true, "unit_active": true, "lan": true, "port": 47800,
                    "addresses": [], "discovery": false});
                if on_trial {
                    pc.trial -= 1;
                    s["update"] = json!({"running": NEW});
                } else if !pc.update.is_null() {
                    s["update"] = pc.update.clone();
                }
                ok(s)
            }
            _ => plain(false)(r),
        }
    })
}

fn open_menu(c: &mut Client) -> Vec<Pick> {
    c.until("the state", |a| a.host().state.is_some());
    c.app.act(Action::Menu);
    match &c.app.overlay {
        Some(Overlay::Menu(menu)) => menu.picks.clone(),
        _ => panic!("the menu"),
    }
}

fn pick(c: &mut Client, pick: Pick) {
    let at = open_menu(c).iter().position(|p| *p == pick).expect("pick");
    for _ in 0..at {
        c.app.act(Action::Move(Dir::Down));
    }
    c.app.act(Action::Confirm);
}

fn phase(app: &App) -> Option<&Phase> {
    match &app.overlay {
        Some(Overlay::HostUpdate(page)) => Some(&page.phase),
        _ => None,
    }
}

fn texts(c: Client) -> (Client, String) {
    let (now, app) = (c.now, Rc::new(RefCell::new(c.app)));
    let mut router = Router::new(Box::new(Shell::new(app.clone())));
    let texts = router.frame(1280.0, 0).texts().join("\n");
    drop(router);
    let app = Rc::try_unwrap(app).ok().expect("one owner").into_inner();
    (Client { app, now }, texts)
}

/// The look, up to what it found.
fn looked(c: &mut Client) {
    pick(c, Pick::UpdatePc);
    c.until("what the PC found", |a| {
        matches!(phase(a), Some(Phase::Found(_)))
    });
}

#[test]
fn test_a_device_that_only_plays_has_no_such_entry() {
    covers!("F-CLT-15", "F-DEV-14");
    let host = host(Pc {
        right: "play",
        ..pc()
    });
    let home = Home::new("");
    let mut c = Client::new(&host, &home);
    assert!(!open_menu(&mut c).contains(&Pick::UpdatePc));
}

/// The menu has room for one of the two.
#[test]
fn test_the_clients_own_update_comes_first() {
    covers!("F-CLT-15");
    let host = host(Pc {
        package: true,
        ..pc()
    });
    let home = Home::new("");
    let mut c = Client::new(&host, &home);
    c.until("the offer", |a| {
        matches!(a.overlay, Some(Overlay::Update(_)))
    });
    c.app.act(Action::Back);
    let picks = open_menu(&mut c);
    assert!(picks.contains(&Pick::Update) && !picks.contains(&Pick::UpdatePc));
}

#[test]
fn test_nothing_is_asked_before_a_press_and_cancel_installs_nothing() {
    covers!("F-CLT-15");
    let (host, home) = (host(pc()), Home::new(""));
    let mut c = Client::new(&host, &home);
    assert!(open_menu(&mut c).contains(&Pick::UpdatePc));
    assert_eq!(host.count(LOOK), 0, "a lookup nobody asked for");
    c.app.act(Action::Back);
    looked(&mut c);
    assert_eq!(host.count(LOOK), 1);
    let (mut c, page) = texts(c);
    assert!(
        page.contains("Version 99.1.0 is available (installed: 99.0.0)."),
        "{page}"
    );
    press(&mut c.app, 1);
    assert!(c.app.overlay.is_none());
    assert_eq!(host.count(INSTALL), 0);
}

#[test]
fn test_the_pc_comes_back_as_the_new_version() {
    covers!("F-CLT-15", "F-UPD-05");
    let (host, home) = (host(pc()), Home::new(""));
    let mut c = Client::new(&host, &home);
    looked(&mut c);
    c.app.act(Action::Confirm);
    assert!(matches!(phase(&c.app), Some(Phase::Working(_))));
    c.until("the end", |a| matches!(phase(a), Some(Phase::Done(_))));
    assert_eq!(host.last(INSTALL).body, json!({"version": NEW}));
    let (mut c, page) = texts(c);
    assert!(page.contains("pc-a runs podstage 99.1.0 now."), "{page}");
    // The silence meanwhile put no other page over it.
    c.app.act(Action::Confirm);
    c.until("its new version", |a| {
        a.host().hello.as_ref().is_some_and(|h| h.version == NEW)
    });
    assert_eq!(c.app.state.token, "test-token", "still signed in");
}

#[test]
fn test_a_pc_that_went_back_says_why() {
    covers!("F-CLT-15", "F-UPD-06");
    let host = host(Pc {
        after: OWN,
        update: json!({"failed": {"version": NEW, "why": WHY}}),
        ..pc()
    });
    let home = Home::new("");
    let mut c = Client::new(&host, &home);
    looked(&mut c);
    c.app.act(Action::Confirm);
    c.until("the end", |a| matches!(phase(a), Some(Phase::Failed(_))));
    let Some(Phase::Failed(text)) = phase(&c.app) else {
        unreachable!("checked above");
    };
    assert_eq!(
        *text,
        format!("podstage did not change to version {NEW}. {WHY}")
    );
}

/// The new version answered and the PC went back all the same: it is no
/// success before the PC says that the change is over.
#[test]
fn test_a_version_on_trial_is_no_success_yet() {
    covers!("F-CLT-15", "F-UPD-06");
    let host = host(Pc {
        trial: 4,
        after: OWN,
        update: json!({"failed": {"version": NEW, "why": WHY}}),
        ..pc()
    });
    let home = Home::new("");
    let mut c = Client::new(&host, &home);
    looked(&mut c);
    c.app.act(Action::Confirm);
    c.until("the end", |a| {
        matches!(phase(a), Some(Phase::Failed(_) | Phase::Done(_)))
    });
    let end = phase(&c.app);
    assert!(
        matches!(end, Some(Phase::Failed(text)) if text.contains(WHY)),
        "{end:?}"
    );
}

#[test]
fn test_a_refusal_and_a_reason_are_shown() {
    covers!("F-CLT-15", "F-UPD-05");
    let bad = host(Pc {
        job: json!({"state": "failed", "result": null, "code": "update_failed",
            "error": "the file of version 99.1.0 says something else of itself (exit 0)"}),
        ..pc()
    });
    let home = Home::new("");
    let mut c = Client::new(&bad, &home);
    looked(&mut c);
    c.app.act(Action::Confirm);
    c.until("the end", |a| matches!(phase(a), Some(Phase::Failed(_))));
    let (_, page) = texts(c);
    assert!(
        page.contains("the file of version 99.1.0 says something else of itself"),
        "{page}"
    );

    let early = host(Pc {
        found: json!({"why": "This release is not complete yet."}),
        ..pc()
    });
    let mut c = Client::new(&early, &home);
    looked(&mut c);
    let (mut c, page) = texts(c);
    assert!(
        page.contains("This release is not complete yet.")
            && page.contains("Install the update by hand."),
        "{page}"
    );
    c.app.act(Action::Confirm);
    assert_eq!(early.count(INSTALL), 0);
}
