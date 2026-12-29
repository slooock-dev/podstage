//! What the Manage pages send where the host is strict, and what they show
//! when it cannot answer.

mod web_support;

#[path = "web_support/manage.rs"]
mod manage;

use manage::*;
use podstage_testkit::browser::present;
use podstage_testkit::covers;
use serde_json::json;
use web_support::{Site, fixture};

/// Fills a field of a dialog as typing does.
const TYPE: &str = "const type = (s, v) => { const n = document.querySelector(s);
    if (!n) { note('no ' + s); return; } n.value = v;
    n.dispatchEvent(new Event('input')); n.dispatchEvent(new Event('change')); };
    const press = (label) => { const n = [...document.querySelectorAll('.m-dialog button')]
    .find((b) => b.textContent === label); if (n) n.click(); else note('no ' + label); };";

#[test]
fn the_automatic_language_is_the_hosts_auto() {
    if !present() {
        return;
    }
    covers!("F-UI-09", "R-UI-10");
    let s = site();
    s.answer("PATCH", "/api/v1/settings", 200, settings());
    script(
        &s,
        "setTimeout(() => { const n = document.querySelector('[data-action=\"setup.language\"]');
           document.body.dataset.shown = n.value;
           n.value = 'en'; n.dispatchEvent(new Event('change'));
           n.value = 'auto'; document.body.dataset.picked = n.value;
           n.dispatchEvent(new Event('change')); }, 1500);",
    );
    let dom = page(&s, "setup", 4000);
    assert!(dom.contains("data-shown=\"auto\""), "{dom}");
    assert!(dom.contains("data-picked=\"auto\""), "{dom}");
    let sent = s.sent("PATCH", "/api/v1/settings");
    assert!(
        sent.contains(&json!({"app": {"language": "auto"}})),
        "{sent:?}"
    );
}

fn games_site() -> Site {
    let s = site();
    s.answer(
        "GET",
        "/api/v1/games/example-game/status",
        200,
        json!({"game": "example-game", "lock": null, "proton_change": null, "backups": 0,
            "saves_status": []}),
    );
    s
}

#[test]
fn a_save_pair_without_a_session_path_sends_an_empty_one() {
    if !present() {
        return;
    }
    covers!("F-UI-06", "F-UI-08");
    let s = games_site();
    let game = fixture(THREE, "games")["games"][0].clone();
    s.answer(
        "PATCH",
        "/api/v1/games/example-game",
        200,
        json!({"game": game, "library_rw": [], "pinned": "", "unpinned": "",
            "new_shortcut_id": false, "dropped_own": [], "own_errors": []}),
    );
    script(
        &s,
        &format!(
            "{TYPE} after(1500, '[data-key=\"example-game\"]');
             setTimeout(() => {{ press('Add folder pair');
               type('.m-pair-row input', '/saves/host');
               document.querySelector('.m-dialog form button[type=submit]').click(); }}, 2600);"
        ),
    );
    let dom = page(&s, "games", 5000);
    let sent = s.sent("PATCH", "/api/v1/games/example-game");
    assert_eq!(sent.len(), 1, "{dom}");
    assert_eq!(
        sent[0]["saves"],
        json!([{"host": "/saves/host", "sandbox": ""}])
    );
}

#[test]
fn a_new_mo2_game_sets_its_start_after_the_add() {
    if !present() {
        return;
    }
    covers!("F-UI-06", "F-UI-07");
    let s = games_site();
    s.answer(
        "GET",
        "/api/v1/sandboxes/stream-a/mo2",
        200,
        json!({"mo2": {"titles": ["Demo Racer", "Sample Quest"], "start": "Demo Racer"}}),
    );
    let mut game = fixture(THREE, "games")["games"][0].clone();
    game["id"] = json!("mo2-game");
    let saved = json!({"game": game, "library_rw": [], "pinned": "", "unpinned": "",
        "new_shortcut_id": false, "dropped_own": [], "own_errors": []});
    s.answer("POST", "/api/v1/games", 201, saved.clone());
    s.answer("PATCH", "/api/v1/games/mo2-game", 200, saved);
    script(
        &s,
        &format!(
            "{TYPE} after(1500, '[data-action=\"games.add_batch\"]');
             after(2300, '.m-dialog [data-action=\"games.add_manual\"]');
             setTimeout(() => {{ type('.m-dialog form input[required]', 'Mod Game');
               type('.m-dialog input[aria-label=\"Start file\"]', '/games/mo2/ModOrganizer.exe'); }}, 3100);
             setTimeout(() => {{ type('.m-dialog select[aria-label=\"Starts\"]', 'Sample Quest');
               press('Add folder pair'); type('.m-pair-row input', '/saves/host');
               document.querySelector('.m-dialog form button[type=submit]').click(); }}, 5000);"
        ),
    );
    let dom = page(&s, "games", 8000);
    let added = s.sent("POST", "/api/v1/games");
    assert_eq!(added.len(), 1, "{dom}");
    assert!(added[0].get("mo2_start").is_none(), "{added:?}");
    assert_eq!(
        added[0]["saves"],
        json!([{"host": "/saves/host", "sandbox": ""}])
    );
    assert_eq!(
        s.sent("PATCH", "/api/v1/games/mo2-game"),
        [json!({"mo2_start": "Sample Quest", "confirm": []})]
    );
}

#[test]
fn a_running_uninstall_cannot_be_dismissed() {
    if !present() {
        return;
    }
    covers!("F-UI-09");
    let s = site();
    s.answer("GET", "/api/v1/uninstall", 200, inventory());
    s.answer("POST", "/api/v1/uninstall/run", 202, started());
    let mut running = job(json!(null));
    running["state"] = json!("running");
    running["progress"] = json!({"text": "removing udev rules", "index": 0, "total": 2,
        "fraction": null});
    s.answer("GET", "/api/v1/jobs/j1", 200, running);
    script(
        &s,
        &format!(
            "{} after(2400, '.m-dialog [data-key=\"uninstall-yes\"]');
             setTimeout(() => {{
               document.body.dispatchEvent(new KeyboardEvent('keydown', {{ key: 'Escape', bubbles: true }}));
               const c = document.querySelector('.m-dialog [data-back]');
               if (c) c.click(); document.body.dataset.locked = String(Boolean(c && c.disabled));
               document.body.dataset.open = String(Boolean(document.querySelector('.m-dialog'))); }}, 4000);",
            click(1500, "setup.uninstall")
        ),
    );
    let dom = page(&s, "setup", 5500);
    assert!(dom.contains("data-locked=\"true\""), "{dom}");
    assert!(dom.contains("data-open=\"true\""), "{dom}");
    assert!(dom.contains("removing udev rules"), "{dom}");
}

#[test]
fn a_device_finds_the_root_line_again_after_closing() {
    if !present() {
        return;
    }
    covers!("F-UI-09");
    let s = site();
    s.answer("GET", "/api/v1/state", 200, device_state());
    s.answer("GET", "/api/v1/uninstall", 200, inventory());
    s.answer(
        "POST",
        "/api/v1/uninstall",
        200,
        json!({"commands": [], "root_shell": "sudo rm demo-rules", "unit": "u.service",
            "delay_s": 3}),
    );
    script(
        &s,
        &format!(
            "{} after(2400, '.m-dialog [data-key=\"uninstall-yes\"]');
             after(3400, '.m-dialog [data-back]');
             setTimeout(() => {{ document.body.dataset.closed =
               String(!document.querySelector('.m-dialog')); }}, 3600);
             {}",
            click(1500, "setup.uninstall"),
            click(4000, "setup.uninstall")
        ),
    );
    let dom = page(&s, "setup", 6000);
    assert!(dom.contains("data-closed=\"true\""), "{dom}");
    let dialog = &dom[dom.find("class=\"m-dialog\"").expect("dialog")..];
    assert!(dialog.contains("sudo rm demo-rules"), "{dom}");
    assert_eq!(s.sent("POST", "/api/v1/uninstall").len(), 1);
}

#[test]
fn without_a_clipboard_the_root_line_is_selected() {
    if !present() {
        return;
    }
    covers!("F-UI-09");
    let s = site();
    s.answer("GET", "/api/v1/state", 200, device_state());
    s.answer(
        "GET",
        "/api/v1/doctor/fix",
        200,
        json!({"check": "udev", "commands": [], "root": true, "root_shell": "sudo cp a b"}),
    );
    script(
        &s,
        &format!(
            "Object.defineProperty(navigator, 'clipboard', {{ value: undefined }}); {}
             setTimeout(() => {{ const n = document.querySelector('textarea.m-command');
               document.body.dataset.picked = n.value.slice(n.selectionStart, n.selectionEnd);
               document.body.dataset.ro = String(n.readOnly); }}, 2500);",
            click(1000, "setup.fix_show")
        ),
    );
    let dom = page(&s, "setup", 4000);
    assert!(dom.contains("data-picked=\"sudo cp a b\""), "{dom}");
    assert!(dom.contains("data-ro=\"true\""), "{dom}");
    assert!(!has_action(&dom, "setup.copy_root_line"), "{dom}");
}

fn adopt_site() -> Site {
    let s = site();
    s.answer("GET", "/api/v1/steam/library", 200, json!({"apps": []}));
    s.answer(
        "GET",
        "/api/v1/sandboxes/adoptable",
        200,
        json!({"root": "/homes", "folders": [{"name": "old-a", "path": "/homes/old-a"}]}),
    );
    s.answer(
        "POST",
        "/api/v1/sandboxes/adopt-check",
        200,
        json!({"path": "/homes/old-a", "login": "logged_in", "library": true, "prefixes": 1,
            "leftover_names": []}),
    );
    s.answer(
        "GET",
        "/api/v1/fs",
        200,
        json!({"path": "/homes/old-b", "parent": "/homes", "truncated": false, "entries": []}),
    );
    s
}

fn submit_adopt(change: &str) -> (Site, String) {
    let s = adopt_site();
    script(
        &s,
        &format!(
            "{TYPE} after(1200, '[data-action=\"sandboxes.add\"]');
             after(2000, '.m-dialog [data-action=\"sandboxes.adopt\"]');
             after(2800, '.m-dialog [data-action=\"sandboxes.adopt_check\"]');
             setTimeout(() => {{ {change} }}, 3600);
             setTimeout(() => {{ type('.m-dialog input[name=name]', 'stream-z');
               document.querySelector('.m-dialog form button[type=submit]').click(); }}, 5400);"
        ),
    );
    let dom = page(&s, "sandboxes", 7000);
    (s, dom)
}

#[test]
fn a_folder_browsed_to_after_the_check_is_not_adopted_unchecked() {
    if !present() {
        return;
    }
    covers!("F-UI-04");
    let (s, dom) =
        submit_adopt("press('Browse …'); setTimeout(() => press('Use this folder'), 800);");
    assert!(s.sent("POST", "/api/v1/sandboxes").is_empty(), "{dom}");
    assert!(
        dom.contains("/homes/old-b") || dom.contains("Check the folder first."),
        "{dom}"
    );
}

#[test]
fn ticking_adopt_again_asks_for_a_new_check() {
    if !present() {
        return;
    }
    covers!("F-UI-04");
    let (s, dom) = submit_adopt(
        "const u = document.querySelector('.m-dialog [data-action=\"sandboxes.adopt\"]');
         u.click(); u.click();",
    );
    assert!(s.sent("POST", "/api/v1/sandboxes").is_empty(), "{dom}");
    assert!(dom.contains("Check the folder first."), "{dom}");
}

#[test]
fn a_game_whose_status_fails_says_so_on_its_tile() {
    if !present() {
        return;
    }
    covers!("F-UI-05");
    let s = games_site();
    s.answer(
        "GET",
        "/api/v1/games/example-game/status",
        500,
        json!({"error": {"code": "config_invalid", "detail": "vault unreadable"}}),
    );
    let dom = page(&s, "games", 4000);
    let tile = element(&dom, "data-key=\"example-game\"", "</button>");
    assert!(tile.contains("vault unreadable"), "{dom}");
}

#[test]
fn a_declined_autostart_question_is_said() {
    if !present() {
        return;
    }
    covers!("F-UI-06");
    let s = games_site();
    s.answer(
        "PATCH",
        "/api/v1/sandboxes/stream-a/games/example-game",
        409,
        json!({"error": {"code": "confirm_needed", "detail": "",
            "confirm": ["autostart_moves"], "other": "Demo Racer"}}),
    );
    script(
        &s,
        "after(1500, '[data-key=\"example-game\"]');
         setTimeout(() => { const n = [...document.querySelectorAll('[data-action=\"games.autostart\"]')]
             .find((b) => !b.disabled); n.checked = !n.checked;
             document.querySelector('[data-action=\"games.save\"]').click(); }, 2400);
         after(3400, 'body > .m-dialog:last-child [data-back]');",
    );
    let dom = page(&s, "games", 6000);
    assert_eq!(
        s.sent("PATCH", "/api/v1/sandboxes/stream-a/games/example-game")
            .len(),
        1,
        "{dom}"
    );
    assert!(dom.contains("stream-a: autostart not changed."), "{dom}");
}
