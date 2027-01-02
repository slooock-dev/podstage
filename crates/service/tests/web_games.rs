//! The Games page and the game editor, loaded in headless Chromium over
//! canned answers (`web_support`).

use podstage_testkit::browser::{open, present};
use podstage_testkit::covers;
use serde_json::{Value, json};

use crate::manage::*;
use crate::web_support::{Site, fixture};

// -- games ----------------------------------------------------------------

fn game_status() -> Value {
    json!({"game": "example-game", "lock": {"sandbox": "stream-b", "since": "2027-01-15T10:00:00+00:00"},
        "proton_change": null, "backups": 0, "saves_status": [{"sandbox": "stream-a", "status": "conflict"}]})
}

fn games_site(change: impl FnOnce(&mut Value)) -> Site {
    let mut games = fixture(THREE, "games");
    change(&mut games["games"][0]);
    let s = site();
    s.answer("GET", "/api/v1/games", 200, games);
    s.answer(
        "GET",
        "/api/v1/games/example-game/status",
        200,
        game_status(),
    );
    s
}

/// The look at locks, prefixes and saves of every game can take a while.
#[test]
fn the_games_show_while_their_status_is_still_asked_for() {
    let Some(browser) = open() else {
        return;
    };
    covers!("F-WEB-09");
    let s = games_site(|_| {});
    s.script(
        "const plain = window.fetch;
         window.fetch = (url, options) => String(url).endsWith('/status')
           ? new Promise(() => {}) : plain(url, options);",
    );
    let page = browser.page();
    page.goto(&s.url("/#games"));
    page.wait_until("document.querySelector('[data-key=\"example-game\"]')?.checkVisibility()");
}

#[test]
fn the_game_tiles_show_the_lock_and_the_conflict() {
    if !present() {
        return;
    }
    covers!("F-WEB-09", "F-UI-05");
    let s = games_site(|_| {});
    let dom = page(&s, "games", 4000);
    let tile = element(&dom, "data-key=\"example-game\"", "</button>");
    assert!(
        tile.contains("Running in stream-b") || tile.contains("stream-b: running"),
        "{tile}"
    );
    assert!(tile.contains("Conflict"), "{tile}");
    assert!(has_action(&dom, "games.filter"), "{dom}");
}

/// A tile says where its game comes from: one by hand, from a folder or from
/// a shortcut of the desktop's Steam is an own one.
#[test]
fn a_tile_says_where_its_game_comes_from() {
    let Some(browser) = open() else {
        return;
    };
    covers!("F-WEB-09");
    for (source, want) in [
        (json!("heroic"), "Heroic | "),
        (json!("lutris"), "Lutris | "),
        (json!("scan"), "Own | "),
        (json!("desktop-steam"), "Own | "),
        (json!(null), "Own | "),
    ] {
        let s = games_site(|g| g["source"] = source.clone());
        let page = browser.page();
        page.goto(&s.url("/#games"));
        page.wait_for("[data-key=\"example-game\"] .m-tile-sub");
        let said = page.text("[data-key=\"example-game\"] .m-tile-sub");
        assert!(said.starts_with(want), "{source}: {said}");
    }
}

#[test]
fn a_desktop_game_leaves_to_its_prefix_base() {
    if !present() {
        return;
    }
    covers!("F-UI-06", "F-UI-08");
    let s = games_site(|g| {
        g["prefix_mode"] = json!("desktop");
        g["prefix_base"] = json!("parallel");
        g["kind"] = json!("proton");
    });
    s.answer(
        "PATCH",
        "/api/v1/games/example-game",
        200,
        json!({"game": fixture(THREE, "games")["games"][0], "library_rw": [], "pinned": "",
            "unpinned": "", "new_shortcut_id": false, "dropped_own": [], "own_errors": []}),
    );
    script(
        &s,
        "after(1500, '[data-key=\"example-game\"]');
         after(2500, '[data-key=\"leave-desktop\"]');",
    );
    let dom = page(&s, "games", 6000);
    assert_eq!(
        s.sent("PATCH", "/api/v1/games/example-game"),
        [json!({"prefix_mode": "parallel", "confirm": []})],
        "{dom}"
    );
}

#[test]
fn an_own_file_refusal_names_the_field_and_confirm_codes_are_strings() {
    if !present() {
        return;
    }
    covers!("F-UI-06", "F-UI-07");
    let s = games_site(|g| g["mounts"] = json!(["/games/Example Game:rw"]));
    s.answer(
        "POST",
        "/api/v1/sandboxes/stream-a/games/own-add",
        400,
        json!({"error": {"code": "invalid", "detail": "no", "fields": {"game.target": "is missing"}}}),
    );
    s.answer(
        "GET",
        "/api/v1/fs",
        200,
        json!({"path": "/games", "parent": "", "truncated": false,
            "entries": [{"name": "settings.ini", "dir": false}]}),
    );
    s.answer_queue(
        "PATCH",
        "/api/v1/games/example-game",
        vec![
            (
                409,
                json!({"error": {"code": "confirm_needed", "detail": "",
                "confirm": ["new_shortcut_id"]}}),
            ),
            (
                200,
                json!({"game": fixture(THREE, "games")["games"][0], "library_rw": [],
                "pinned": "", "unpinned": "", "new_shortcut_id": true, "dropped_own": [],
                "own_errors": []}),
            ),
        ],
    );
    script(
        &s,
        "after(1500, '[data-key=\"example-game\"]');
         after(2500, '[data-action=\"games.own_add\"]');
         after(3300, '.m-pick-item');
         setTimeout(() => { document.body.dataset.said = document.querySelector('.m-dialog')
             .textContent.includes('Start file: is missing');
           const n = document.querySelector('.m-dialog input[type=text]');
           n.value = 'Demo Racer'; document.querySelector('.m-dialog form button[type=submit]').click(); }, 4200);
         after(5000, '.m-dialog [data-key=\"confirm-yes\"]');",
    );
    let dom = page(&s, "games", 7000);
    assert!(dom.contains("data-said=\"true\""), "{dom}");
    let sent = s.sent("PATCH", "/api/v1/games/example-game");
    assert_eq!(sent.len(), 2, "{dom}");
    assert_eq!(sent[1]["confirm"], json!(["new_shortcut_id"]));
}

#[test]
fn the_add_dialog_lists_leftover_data() {
    if !present() {
        return;
    }
    covers!("F-UI-07");
    let s = games_site(|_| {});
    s.answer(
        "GET",
        "/api/v1/games/leftover",
        200,
        json!({"games": [{"id": "old-quest", "prefix_bytes": 1048576, "snapshots": 2,
            "vaults": 1, "own_files": 0, "backups": 0}]}),
    );
    script(&s, &format!("{} {}", click(1500, "games.add_batch"), ""));
    let dom = page(&s, "games", 4000);
    assert!(
        has_action(&dom, "games.add_batch") || has_action(&dom, "games.add_manual"),
        "{dom}"
    );
    assert!(has_action(&dom, "games.attach_leftover"), "{dom}");
    assert!(dom.contains("old-quest"), "{dom}");
}

/// Add games over one desktop row, one added batch.
pub(crate) fn add_site(row: Value, result: Value) -> Site {
    let s = games_site(|_| {});
    german(&s);
    s.answer("GET", "/api/v1/games/leftover", 200, json!({"games": []}));
    s.answer("POST", "/api/v1/game-sources/desktop-steam", 202, started());
    s.answer("POST", "/api/v1/games/batch", 202, json!({"job": "j2"}));
    job_of(&s, json!({"source": "desktop-steam", "rows": [row]}));
    s.answer("GET", "/api/v1/jobs/j2", 200, job(result));
    s
}

pub(crate) fn note(key: &str, params: Value, nested: Value) -> Value {
    json!({"key": key, "params": params, "nested": nested})
}

pub(crate) fn source_row() -> Value {
    let tool = note(
        "Proton version {tool} is not installed on the host",
        json!({"tool": "GE-Proton9-20"}),
        json!({}),
    );
    json!({"ref": {"key": "1"}, "source": "desktop-steam", "name": "Example Game",
        "kind": "proton", "runs_with": "GE-Proton9-20", "prefix_choices": ["shared"],
        "prefix": "shared", "note": "english", "sandboxes_note": [], "duplicate": "",
        "blocked": "", "blocked_note": null, "save_hint": null, "save_candidates": [], "default_pick": true,
        "entry": {"name": "Example Game", "target": "~/a.exe"},
        "notes": [note("desktop shortcut not used: {reason}", json!({}),
            json!({"reason": tool})), note("copied", json!({}), json!({}))]})
}

#[test]
fn a_note_with_a_value_reads_german() {
    if !present() {
        return;
    }
    covers!("F-UI-07", "F-WEB-14");
    let s = add_site(source_row(), json!(null));
    script(&s, &click(1500, "games.add_batch"));
    let dom = page(&s, "games", 5000);
    assert!(
        dom.contains(
            "Desktop-Verknüpfung nicht genutzt: Proton-Version GE-Proton9-20 ist auf dem Host \
             nicht installiert; kopiert"
        ),
        "{dom}"
    );
}

#[test]
fn a_batch_note_with_semicolons_is_one_sentence() {
    if !present() {
        return;
    }
    covers!("F-UI-07");
    let worded = note(
        "added in place as '{id}'; prefix not copied: {why}; run Detach again",
        json!({"id": "example-game", "why": "disk full"}),
        json!({}),
    );
    let result = json!({"added_items": [{"index": 0, "id": "example-game"}], "skipped": [],
        "library_rw": [], "pinned": {}, "notes": [{"ref": {"key": "1"}, "index": 0,
        "id": "example-game", "code": "prefix_not_copied", "detail": "english",
        "note": worded}]});
    let s = add_site(source_row(), result);
    script(
        &s,
        &format!(
            "{} {}",
            click(1500, "games.add_batch"),
            "after(2800, '.m-dialog .m-actions button');"
        ),
    );
    let dom = page(&s, "games", 6000);
    assert!(
        dom.contains("direkt als »example-game« hinzugefügt; Präfix nicht kopiert: disk full"),
        "{dom}"
    );
}

/// The scan's answer: a Linux game whose start needs a dead link, a desktop
/// shortcut's row, and a row of a host that names no start file.
fn scan_site() -> Site {
    let link = note(
        "The start needs the link {link} to {target}, which is missing in the session. After \
         adding, enter {folder} under 'Folders in the session' in the editor, or replace the \
         link with a copy.",
        json!({"link": "bin/build", "target": "~/Projects/demo/release/game",
            "folder": "~/Projects/demo/release"}),
        json!({}),
    );
    let mut script = source_row();
    script["name"] = json!("Demo Racer");
    script["source"] = json!("scan");
    script["prefix_choices"] = json!([]);
    script["prefix"] = json!(null);
    script["runs_with"] = json!("Linux");
    script["notes"] = json!([]);
    script["start_file"] = json!("bin/start.sh");
    script["start_kind"] = json!("script");
    script["warnings"] = json!([link]);
    let mut desktop = source_row();
    desktop["start_file"] = json!("game/Example.exe");
    desktop["start_kind"] = json!("windows-exe");
    let mut plain = source_row();
    plain["name"] = json!("Sample Quest");
    plain["source"] = json!("scan");
    let result = json!({"added_items": [{"index": 0, "id": "demo-racer"}], "skipped": [],
        "library_rw": [], "pinned": {}, "notes": []});
    let s = add_site(source_row(), result);
    s.answer(
        "POST",
        "/api/v1/game-sources/scan",
        202,
        json!({"job": "j3"}),
    );
    s.answer(
        "GET",
        "/api/v1/jobs/j3",
        200,
        job(json!({"source": "scan", "rows": [script, desktop, plain]})),
    );
    s
}

/// A scan row names its start file and kind, a desktop shortcut's row says
/// where it is from, and a link the start would miss is said across the
/// row, read out with its box; on a phone too.
#[test]
fn a_scan_row_names_its_start_file_and_a_dead_link() {
    let Some(browser) = open() else {
        return;
    };
    covers!("F-UI-07", "F-SRC-05", "F-WEB-14");
    let s = scan_site();
    let page = browser.page();
    page.goto(&s.url("/#games"));
    page.click("games.add_batch");
    page.click_on("[data-key=\"source:scan\"]");
    page.wait_for("[data-key=\"row:Demo Racer\"]");
    let of = |row: &str, rest: &str| format!("[data-key=\"row:{row}\"] {rest}");
    let count =
        |selector: String| page.eval(&format!("document.querySelectorAll({selector:?}).length"));
    assert_eq!(
        page.text(&of("Demo Racer", ".m-add-start")),
        "bin/start.sh · Shell-Skript"
    );
    assert_eq!(
        page.text(&of("Example Game", ".m-add-start")),
        "game/Example.exe · Windows-Programm · aus Desktop-Steam"
    );
    assert_eq!(count(of("Sample Quest", ".m-add-start")), 0);
    assert_eq!(count(".m-add-warn".into()), 1);
    // No prefix to name, no dash either.
    assert_eq!(page.text(&of("Demo Racer", "> :nth-child(4)")), "");
    let warning = "Der Start braucht den Link bin/build auf ~/Projects/demo/release/game, das in \
                   der Session fehlt. Nach dem Hinzufügen ~/Projects/demo/release im Editor unter \
                   »Ordner in der Session« eintragen oder den Link durch eine Kopie ersetzen.";
    let described = "document.getElementById(document.querySelector(
        '[data-key=\"row:Demo Racer\"] input').getAttribute('aria-describedby')).textContent";
    assert_eq!(page.eval(described), json!(warning));

    page.resize(400, 700);
    page.wait_until("getComputedStyle(document.querySelector('.m-add-head')).display === 'none'");
    let fits = page.eval(
        "(() => { const row = document.querySelector('[data-key=\"row:Demo Racer\"]');
           const box = (q) => row.querySelector(q).getBoundingClientRect();
           const [name, warn, own] = [box('.m-add-name'), box('.m-add-warn'), row.getBoundingClientRect()];
           row.querySelector('input').scrollIntoView({ block: 'nearest' });
           const at = box('.m-add-warn');
           return { across: Math.abs(warn.left - name.left) < 1 && Math.abs(warn.right - own.right) < 1,
             below: warn.top >= name.bottom, inside: own.right <= innerWidth,
             seen: at.top >= 0 && at.bottom <= innerHeight }; })()",
    );
    assert_eq!(
        fits,
        json!({"across": true, "below": true, "inside": true, "seen": true})
    );
}

/// The warning says what to do after the add: the dialog stays open with it.
#[test]
fn a_row_added_with_a_warning_keeps_the_dialog_open() {
    let Some(browser) = open() else {
        return;
    };
    covers!("F-UI-07");
    let s = scan_site();
    let page = browser.page();
    page.goto(&s.url("/#games"));
    page.click("games.add_batch");
    page.click_on("[data-key=\"source:scan\"]");
    page.wait_for("[data-key=\"row:Demo Racer\"]");
    // Only the row with the warning.
    page.eval(
        "document.querySelectorAll('.m-add-list .m-add-check input:checked').forEach((n) => {
           if (!n.closest('.m-add-warned')) n.click(); })",
    );
    page.click_on("[data-key=\"add-batch\"]");
    page.wait_until(
        "document.querySelector('.m-add-warned .m-add-note')?.textContent === 'hinzugefügt'",
    );
    assert_eq!(s.sent("POST", "/api/v1/games/batch").len(), 1);
}

/// The add dialog offers every save folder of a Wine-runner row; the batch
/// names the ticked ones and nothing else of them.
#[test]
fn the_add_dialog_sends_the_ticked_save_folders() {
    if !present() {
        return;
    }
    covers!("F-UI-07", "F-SAV-08");
    let candidate = |rel: &str| {
        json!({"rel": rel, "files": 2, "size": 2048, "newest": 1800000000, "side": "host",
            "shown": "~/prefixes/quest", "sandbox": format!("${{PREFIX}}/drive_c/users/steamuser/{rel}"),
            "host": format!("~/prefixes/quest/drive_c/users/player/{rel}")})
    };
    let mut row = source_row();
    row["save_hint"] = json!("Saved Games/Sample Quest");
    row["save_candidates"] = json!([
        candidate("Saved Games/Sample Quest"),
        candidate("Documents/Sample Quest")
    ]);
    let result = json!({"added_items": [{"index": 0, "id": "example-game"}], "skipped": [],
        "library_rw": [], "pinned": {}, "notes": []});
    let s = add_site(row, result);
    script(
        &s,
        &format!(
            "{} setTimeout(() => document.querySelectorAll('.m-add-save input')[1].click(), 2800); \
             after(3300, '.m-dialog .m-actions button');",
            click(1500, "games.add_batch")
        ),
    );
    let dom = page(&s, "games", 6000);
    let sent = s.sent("POST", "/api/v1/games/batch");
    assert_eq!(sent.len(), 1, "{sent:?} {dom}");
    assert_eq!(
        sent[0]["items"],
        json!([{"source": "desktop-steam", "ref": {"key": "1"}, "prefix": "shared",
            "save": false,
            "save_pairs": ["~/prefixes/quest/drive_c/users/player/Documents/Sample Quest"]}]),
        "{dom}"
    );
}

#[test]
fn the_editor_saves_hides_and_takes_art() {
    if !present() {
        return;
    }
    covers!("F-UI-06", "F-GAC-03", "F-GAC-07");
    let answer = json!({"game": fixture(THREE, "games")["games"][0], "library_rw": [],
        "pinned": "", "unpinned": "", "new_shortcut_id": false, "dropped_own": [],
        "own_errors": []});
    let s = games_site(|_| {});
    s.answer("PATCH", "/api/v1/games/example-game", 200, answer);
    script(
        &s,
        "after(1500, '[data-key=\"example-game\"]');
         setTimeout(() => { const d = document.querySelector('.m-dialog');
           d.querySelector('input[type=text]').value = 'Demo Quest';
           d.querySelector('[data-action=\"games.save\"]').click(); }, 2400);",
    );
    let dom = page(&s, "games", 5000);
    let sent = s.sent("PATCH", "/api/v1/games/example-game");
    assert_eq!(sent.len(), 1, "{dom}");
    assert_eq!(sent[0]["name"], "Demo Quest", "{dom}");

    let s = games_site(|_| {});
    s.answer(
        "PATCH",
        "/api/v1/sandboxes/stream-b/games/example-game",
        200,
        json!({"game": fixture(THREE, "games")["games"][0], "autostart_from": ""}),
    );
    script(
        &s,
        "after(1500, '[data-key=\"example-game\"]');
         after(2400, '[data-key=\"hide\"]');
         setTimeout(() => { [...document.querySelectorAll('body > .m-dialog:last-child button')]
           .find((b) => b.textContent === 'stream-b').click(); }, 3400);",
    );
    let dom = page(&s, "games", 5000);
    assert_eq!(
        s.sent("PATCH", "/api/v1/sandboxes/stream-b/games/example-game"),
        [json!({"shown": false})],
        "{dom}"
    );

    let s = games_site(|_| {});
    s.answer(
        "POST",
        "/api/v1/games/example-game/art/grid",
        200,
        json!({"path": "/staged/grid.png"}),
    );
    script(
        &s,
        "after(1500, '[data-key=\"example-game\"]');
         after(2400, '[data-action=\"games.art_upload\"]');
         setTimeout(() => { const n = document.querySelector('.m-dialog input[type=file]');
           const files = new DataTransfer();
           files.items.add(new File([new Uint8Array([137, 80, 78, 71, 13, 10, 26, 10])], 'a.png'));
           n.files = files.files; n.dispatchEvent(new Event('change')); }, 3000);",
    );
    let dom = page(&s, "games", 5000);
    assert!(
        s.requests()
            .iter()
            .any(|(m, p, _)| m == "POST" && p == "/api/v1/games/example-game/art/grid"),
        "{dom}"
    );
}

// The web compares the host's reason by its text: a reworded one would
// show in English with no failure anywhere.
#[test]
fn the_shared_blocked_reason_is_the_hosts() {
    let core = include_str!("../../core/src/ops/games/view.rs");
    let web = include_str!("../../../web/js/manage/games_model.mjs");
    let text = web
        .split("const SHARED_BLOCKED = \"")
        .nth(1)
        .and_then(|t| t.split('"').next())
        .expect("SHARED_BLOCKED");
    assert!(core.contains(&format!("\"{text}\"")), "{text}");
}

/// A device's refused write that would switch sandboxes to library_rw
/// names them, in the game editor and in Add games; Add games offers the
/// in-place choice to a device only when it switches none.
#[test]
fn a_device_is_told_which_sandboxes_must_switch_at_the_host() {
    if !present() {
        return;
    }
    covers!("F-DEV-07", "F-UI-06", "F-UI-07");
    let said = "stream-a, stream-b must switch to library_rw on the host first.";
    let s = games_site(|_| {});
    s.answer("GET", "/api/v1/state", 200, device_state());
    s.answer(
        "PATCH",
        "/api/v1/games/example-game",
        403,
        json!({"error": {"code": "local_only", "sandboxes": ["stream-a", "stream-b"],
            "detail": "a switch of sandboxes to library_rw answers only a caller at the host"}}),
    );
    script(
        &s,
        "after(1500, '[data-key=\"example-game\"]');
         setTimeout(() => { const d = document.querySelector('.m-dialog');
           d.querySelector('input[type=text]').value = 'Demo Quest';
           d.querySelector('[data-action=\"games.save\"]').click(); }, 2400);",
    );
    let dom = page(&s, "games", 5000);
    assert_eq!(
        s.sent("PATCH", "/api/v1/games/example-game").len(),
        1,
        "{dom}"
    );
    assert!(dom.contains(said), "{dom}");

    let mut row = source_row();
    row["prefix_choices"] = json!(["shared", "desktop"]);
    row["sandboxes_note"] = json!(["stream-a", "stream-b"]);
    row["notes"] = json!([]);
    let s = games_site(|_| {});
    s.answer("GET", "/api/v1/state", 200, device_state());
    s.answer("GET", "/api/v1/games/leftover", 200, json!({"games": []}));
    s.answer("POST", "/api/v1/game-sources/desktop-steam", 202, started());
    job_of(&s, json!({"source": "desktop-steam", "rows": [row]}));
    script(&s, &click(1500, "games.add_batch"));
    let dom = page(&s, "games", 5000);
    let desktop = element(&dom, "<option value=\"desktop\"", "</option>");
    assert!(desktop.contains("disabled"), "{desktop}");
    assert!(dom.contains(said), "{dom}");
    assert!(!dom.contains("From the desktop switches"), "{dom}");
}
