//! Every destructive flow of the Manage pages over one table: nothing is
//! sent before the confirmation, one request after it also when the control
//! is used again while it runs, and the host's refusal is shown.

mod web_support;

#[path = "web_support/manage.rs"]
mod manage;

use manage::*;
use podstage_testkit::browser::present;
use podstage_testkit::covers;
use serde_json::{Value, json};
use web_support::{Site, fixture};

const GAME: &str = "[data-key=\"example-game\"]";
const TOP: &str = "body > .m-dialog:last-child button.primary";
const REFUSED: &str = "Refused: demo reason";

struct Flow {
    name: &'static str,
    page: &'static str,
    site: fn() -> Site,
    /// Clicks that lead to the control.
    open: &'static [&'static str],
    trigger: &'static str,
    confirm: &'static str,
    method: &'static str,
    path: &'static str,
    body: Value,
    /// The route answers a job, which stays running.
    job: bool,
}

fn games_with(change: impl FnOnce(&mut Value)) -> Site {
    let mut games = fixture(THREE, "games");
    change(&mut games["games"][0]);
    let s = site();
    s.answer("GET", "/api/v1/games", 200, games);
    s.answer(
        "GET",
        "/api/v1/games/example-game/status",
        200,
        json!({"game": "example-game", "lock": null, "proton_change": null, "backups": 1,
            "saves_status": []}),
    );
    s.answer(
        "GET",
        "/api/v1/games/example-game/backups",
        200,
        json!({"backups": [{"index": 0, "game": "example-game", "path": "/backups/one",
            "shown": "one", "sandbox": "stream-a", "why": "switch", "size": null,
            "measured": false}]}),
    );
    s
}

fn games() -> Site {
    games_with(|_| {})
}

fn one_appearance() -> Site {
    games_with(|g| {
        g["prefix_mode"] = json!("shared");
        g["appears_in"] = json!([g["appears_in"][0].clone()]);
    })
}

fn desktop() -> Site {
    games_with(|g| g["prefix_mode"] = json!("desktop"))
}

fn saves() -> Site {
    let s = games_with(|g| {
        g["saves"] = json!([{"host": "/saves/host", "sandbox": "/saves/inside"}]);
        g["save_sync"] = json!(true);
    });
    s.answer(
        "GET",
        "/api/v1/sandboxes/stream-a/games/example-game/saves",
        200,
        json!({"status": "conflict", "last_sync": null, "pending_resolution": null,
            "running": null, "conflicts": [{"pair": 0, "host_snapshot": null,
                "sandbox_snapshot": null, "host_mtime": 1, "sandbox_mtime": 2}],
            "snapshots": [{"name": "snap-1", "when": 1, "side": "host", "reason": "conflict",
                "held": false}],
            "problems": [], "pairs": [], "scope": "sandbox", "sandbox": "stream-a",
            "save_sync": true, "save_lock": null}),
    );
    s
}

fn plain() -> Site {
    site()
}

fn device() -> Site {
    let s = site();
    s.answer("GET", "/api/v1/state", 200, device_state());
    s.answer("GET", "/api/v1/uninstall", 200, inventory());
    s
}

fn flows() -> Vec<Flow> {
    let flow = |name, page, site: fn() -> Site, open, trigger, confirm| Flow {
        name,
        page,
        site,
        open,
        trigger,
        confirm,
        method: "POST",
        path: "",
        body: json!({}),
        job: true,
    };
    vec![
        Flow {
            path: "/api/v1/sandboxes/stream-a/clear-overlay",
            ..flow(
                "clear overlay",
                "sandboxes",
                plain,
                &[],
                "[data-key=\"stream-a:overlay\"]",
                ".m-dialog [data-key=\"clear-yes\"]",
            )
        },
        Flow {
            method: "DELETE",
            path: "/api/v1/games/example-game",
            body: json!({"delete_prefix": false}),
            job: false,
            ..flow(
                "game remove",
                "games",
                games,
                &[GAME],
                ".m-dialog [data-key=\"remove\"]",
                ".m-dialog [data-key=\"remove-yes\"]",
            )
        },
        Flow {
            path: "/api/v1/games/example-game/prefix",
            body: json!({"mode": "shared"}),
            ..flow(
                "switch to shared",
                "games",
                games,
                &[GAME],
                ".m-dialog input[data-action=\"games.prefix_switch\"][value=\"shared\"]",
                TOP,
            )
        },
        Flow {
            path: "/api/v1/games/example-game/prefix",
            body: json!({"mode": "parallel", "keep_sync": true}),
            ..flow(
                "switch to parallel",
                "games",
                one_appearance,
                &[GAME],
                ".m-dialog input[data-action=\"games.prefix_switch\"][value=\"parallel\"]",
                TOP,
            )
        },
        Flow {
            path: "/api/v1/games/example-game/detach",
            ..flow(
                "detach",
                "games",
                desktop,
                &[GAME],
                ".m-dialog [data-key=\"detach\"]",
                TOP,
            )
        },
        Flow {
            method: "DELETE",
            path: "/api/v1/games/example-game/backups/0",
            body: json!({"path": "/backups/one"}),
            ..flow(
                "backup delete",
                "games",
                games,
                &[GAME],
                ".m-dialog [data-key=\"delete-backup\"]",
                TOP,
            )
        },
        Flow {
            path: "/api/v1/sandboxes/stream-a/games/example-game/saves",
            body: json!({"action": "resolve", "arg": "host"}),
            job: false,
            ..flow(
                "save resolve",
                "games",
                saves,
                &[GAME],
                ".m-dialog [data-action=\"games.saves_keep_host\"]",
                TOP,
            )
        },
        Flow {
            path: "/api/v1/sandboxes/stream-a/games/example-game/saves",
            body: json!({"action": "restore", "arg": "snap-1"}),
            job: false,
            ..flow(
                "save restore",
                "games",
                saves,
                &[GAME],
                ".m-dialog [data-action=\"games.saves_restore\"]",
                TOP,
            )
        },
        Flow {
            path: "/api/v1/image/prune",
            ..flow(
                "image prune",
                "setup",
                plain,
                &[],
                "[data-action=\"setup.image_prune\"]",
                TOP,
            )
        },
        Flow {
            path: "/api/v1/settings/home-root",
            body: json!({"path": "/home/player/podstage/homes"}),
            ..flow(
                "sandbox folder move",
                "setup",
                plain,
                &[],
                "[data-action=\"setup.move_root\"]",
                ".m-dialog [data-action=\"setup.move_root\"]",
            )
        },
        Flow {
            path: "/api/v1/uninstall",
            body: json!({"sandboxes": false, "shared": false}),
            job: false,
            ..flow(
                "device uninstall",
                "setup",
                device,
                &[],
                "[data-action=\"setup.uninstall\"]",
                ".m-dialog [data-key=\"uninstall-yes\"]",
            )
        },
    ]
}

/// A click the user could make: nothing on a missing or covered control.
const TAP: &str = "const tap = (s) => { const n = document.querySelector(s);
    if (n && !n.closest('[inert]')) n.click(); };";

fn lead(flow: &Flow) -> (String, u32) {
    let mut steps = String::from(TAP);
    let mut at = 1000;
    for sel in flow.open.iter().chain([&flow.trigger]) {
        steps.push_str(&format!("after({at}, '{sel}');"));
        at += 900;
    }
    (steps, at)
}

fn drive(flow: &Flow, answer: Option<(u16, Value)>, steps: &str, budget: u32) -> (Site, String) {
    let s = (flow.site)();
    let answer = answer.unwrap_or(if flow.job {
        (202, started())
    } else if flow.path == "/api/v1/uninstall" {
        (
            200,
            json!({"commands": [], "root_shell": null, "unit": "u.service", "delay_s": 3}),
        )
    } else if flow.path.ends_with("/saves") {
        (200, json!({"message": ""}))
    } else {
        (
            200,
            json!({"id": "example-game", "sandbox_count": 3, "own_errors": [],
            "prefix_deleted": false, "prefix_error": ""}),
        )
    });
    s.answer(flow.method, flow.path, answer.0, answer.1);
    let mut running = job(json!(null));
    running["state"] = json!("running");
    s.answer("GET", "/api/v1/jobs/j1", 200, running);
    script(&s, steps);
    let dom = page(&s, flow.page, budget);
    (s, dom)
}

#[test]
fn nothing_is_sent_before_the_confirmation() {
    if !present() {
        return;
    }
    covers!("R-UI-09");
    for flow in flows() {
        let (steps, at) = lead(&flow);
        let (s, dom) = drive(&flow, None, &steps, at + 1200);
        assert!(
            s.sent(flow.method, flow.path).is_empty(),
            "{}: {dom}",
            flow.name
        );
    }
}

#[test]
fn a_confirmed_action_is_sent_once_also_when_used_again_while_it_runs() {
    if !present() {
        return;
    }
    covers!("R-UI-09", "R-UI-06");
    for flow in flows() {
        let (mut steps, at) = lead(&flow);
        let (trigger, confirm) = (flow.trigger, flow.confirm);
        steps.push_str(&format!(
            "setTimeout(() => {{ const c = document.querySelector('{confirm}');
               if (!c) {{ note('no confirm'); return; }}
               c.click(); c.click(); }}, {at});
             setTimeout(() => tap('{trigger}'), {}); setTimeout(() => tap('{confirm}'), {});",
            at + 100,
            at + 200
        ));
        if flow.job {
            steps.push_str(&format!(
                "setTimeout(() => tap('{trigger}'), {});setTimeout(() => tap('{confirm}'), {});",
                at + 900,
                at + 1600
            ));
        }
        let (s, dom) = drive(&flow, None, &steps, at + 2600);
        assert_eq!(
            s.sent(flow.method, flow.path),
            std::slice::from_ref(&flow.body),
            "{}: {dom}",
            flow.name
        );
        if flow.name == "device uninstall" {
            assert!(s.sent("POST", "/api/v1/uninstall/run").is_empty(), "{dom}");
        }
    }
}

#[test]
fn a_refusal_of_the_host_is_shown() {
    if !present() {
        return;
    }
    covers!("R-UI-09");
    for flow in flows() {
        let (mut steps, at) = lead(&flow);
        steps.push_str(&format!("after({at}, '{}');", flow.confirm));
        let refusal = json!({"error": {"code": "totally_new", "detail": REFUSED}});
        let (_, dom) = drive(&flow, Some((409, refusal)), &steps, at + 1500);
        assert!(dom.contains(REFUSED), "{}: {dom}", flow.name);
    }
}

#[test]
fn cancel_sends_nothing_and_closes() {
    if !present() {
        return;
    }
    covers!("R-UI-09");
    for flow in flows() {
        let (mut steps, at) = lead(&flow);
        let trigger_at = at - 900;
        steps.push_str(&format!(
            "const open = () => document.querySelectorAll('.m-dialog').length;
             setTimeout(() => {{ document.body.dataset.before = open(); }}, {});
             setTimeout(() => {{ document.body.dataset.asked = open(); }}, {at});
             after({}, 'body > .m-dialog:last-child [data-back]');
             setTimeout(() => {{ document.body.dataset.after = open(); }}, {});",
            trigger_at - 100,
            at + 100,
            at + 600
        ));
        let (s, dom) = drive(&flow, None, &steps, at + 900);
        let said = |key: &str| {
            let tail = dom
                .split(&format!("data-{key}=\""))
                .nth(1)
                .unwrap_or_default();
            tail.split('"').next().unwrap_or_default().to_owned()
        };
        assert!(said("asked") > said("before"), "{}: {dom}", flow.name);
        assert_eq!(said("after"), said("before"), "{}: {dom}", flow.name);
        assert!(
            s.sent(flow.method, flow.path).is_empty(),
            "{}: {dom}",
            flow.name
        );
    }
}
