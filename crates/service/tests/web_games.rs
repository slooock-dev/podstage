//! The Games page and the game editor, loaded in headless Chromium over
//! canned answers (`web_support`).

mod web_support;

#[path = "web_support/manage.rs"]
mod manage;

use manage::*;
use podstage_testkit::browser::present;
use podstage_testkit::covers;
use serde_json::{Value, json};
use web_support::{Site, fixture};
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
fn add_site(row: Value, result: Value) -> Site {
    let s = games_site(|_| {});
    german(&s);
    s.answer("GET", "/api/v1/games/leftover", 200, json!({"games": []}));
    s.answer("POST", "/api/v1/game-sources/desktop-steam", 202, started());
    s.answer("POST", "/api/v1/games/batch", 202, json!({"job": "j2"}));
    job_of(&s, json!({"source": "desktop-steam", "rows": [row]}));
    s.answer("GET", "/api/v1/jobs/j2", 200, job(result));
    s
}

fn note(key: &str, params: Value, nested: Value) -> Value {
    json!({"key": key, "params": params, "nested": nested})
}

fn source_row() -> Value {
    let tool = note(
        "compat tool {tool} is not installed on the host",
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
            "Desktop-Verknüpfung nicht genutzt: Compat-Tool GE-Proton9-20 ist auf dem Host \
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
