//! The start file choice of a scan row in Add games, over canned answers.

use podstage_testkit::browser::open;
use podstage_testkit::covers;
use serde_json::{Value, json};

use crate::manage::*;
use crate::web_games::{add_site, note, source_row};

/// One scan row with an exe, a script that misses a link and a start file
/// that is listed already.
fn scan_row() -> Value {
    let link = note(
        "The start needs the link {link} to {target}, which is missing in the session. Replace \
         the link with a copy.",
        json!({"link": "build", "target": "~/demo"}),
        json!({}),
    );
    let choice = |file: &str, kind: &str, game: &str, prefix: Value, duplicate: &str| {
        json!({"target": format!("~/Games/Demo Racer/{file}"), "start_file": file,
            "start_kind": kind, "kind": game,
            "runs_with": if game == "native" { "Linux" } else { "GE-Proton9-20" },
            "prefix": prefix, "notes": [], "duplicate": duplicate})
    };
    let mut script = choice("start.sh", "script", "native", json!(null), "");
    script["warnings"] = json!([link]);
    let mut row = source_row();
    row["name"] = json!("Demo Racer");
    row["source"] = json!("scan");
    row["ref"] = json!({"folder": "~/Games/Demo Racer", "target": "~/Games/Demo Racer/Racer.exe"});
    row["notes"] = json!([]);
    row["start_file"] = json!("Racer.exe");
    row["start_kind"] = json!("windows-exe");
    row["start_choices"] = json!([
        choice("Racer.exe", "windows-exe", "proton", json!("shared"), ""),
        script,
        choice(
            "tools/Editor.exe",
            "windows-exe",
            "proton",
            json!("shared"),
            "Demo Racer"
        ),
    ]);
    row
}

#[test]
fn a_scan_row_offers_its_start_files_and_the_batch_names_the_chosen_one() {
    let Some(browser) = open() else {
        return;
    };
    covers!("F-UI-07", "F-SRC-05", "F-GAC-15");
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
        job(json!({"source": "scan", "rows": [scan_row()]})),
    );
    let page = browser.page();
    page.goto(&s.url("/#games"));
    page.click("games.add_batch");
    page.click_on("[data-key=\"source:scan\"]");
    let select = "[data-key=\"start:Demo Racer\"]";
    page.wait_for(select);
    let of = |rest: &str| format!("[data-key=\"row:Demo Racer\"] {rest}");
    let choose = |file: &str| {
        page.eval(&format!(
            "(() => {{ const n = document.querySelector({select:?});
               n.value = '~/Games/Demo Racer/{file}';
               n.dispatchEvent(new Event('change')); }})()"
        ))
    };
    let options = format!(
        "[...document.querySelector({select:?}).options].map((o) => o.textContent).join('|')"
    );
    assert_eq!(
        page.eval(&options),
        json!(
            "Racer.exe · Windows-Programm|start.sh · Shell-Skript|\
             tools/Editor.exe · Windows-Programm"
        )
    );
    let boxed = format!(
        "(() => {{ const b = document.querySelector({:?}); return [b.checked, b.disabled]; }})()",
        of("input[type=\"checkbox\"]")
    );

    // A start file that is listed already cannot be added, another can again.
    choose("tools/Editor.exe");
    assert_eq!(page.eval(&boxed), json!([false, true]));
    assert_eq!(page.text(&of(".m-add-note")), "Bereits hinzugefügt");

    // The script: Linux, no prefix, its own warning; the focus stays.
    choose("start.sh");
    assert_eq!(page.eval(&boxed), json!([false, false]));
    assert_eq!(page.text(&of("> :nth-child(3)")), "Linux");
    assert_eq!(page.text(&of("> :nth-child(4)")), "");
    assert!(page.text(&of(".m-add-warn")).contains("build"));
    assert_eq!(
        page.eval("document.activeElement.dataset.key"),
        json!("start:Demo Racer")
    );
    page.click_on(&of(".m-add-check input"));

    page.resize(390, 800);
    page.wait_until("getComputedStyle(document.querySelector('.m-add-head')).display === 'none'");
    assert_eq!(
        page.eval(&format!(
            "document.querySelector({select:?}).getBoundingClientRect().right <= innerWidth"
        )),
        json!(true)
    );

    page.click_on("[data-key=\"add-batch\"]");
    page.wait_until(
        "document.querySelector('.m-add-warned .m-add-note')?.textContent === 'hinzugefügt'",
    );
    let sent = s.sent("POST", "/api/v1/games/batch");
    assert_eq!(
        sent[0]["items"],
        json!([{"source": "scan", "save": false,
            "ref": {"folder": "~/Games/Demo Racer", "target": "~/Games/Demo Racer/start.sh"}}])
    );
}
