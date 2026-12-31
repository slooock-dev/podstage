//! Batch add from a source (F-GAC-16, R-GAM-24): duplicates, a row
//! skipped never stops the rest, a refused copy adds nothing, a device
//! stays inside its roots.

use std::cell::RefCell;
use std::fs;
use std::rc::Rc;

use podstage_core::fsx;
use podstage_core::ops::games;
use podstage_core::prefix::lock;
use podstage_proto::Code;
use podstage_proto::api::SourceScan;
use podstage_testkit::covers;

use super::common::*;
use super::desk::*;

#[test]
fn test_duplicate_rules() {
    covers!("R-GAM-24", "F-GAC-15", "F-GAC-16", "T-GAM-35");
    let f = fix("");
    let mut d = Desk::new(&f);
    // Same start file as Example Game with other arguments: another game
    // (MO2 lists share their start file).
    let mut safe = example();
    safe.appid = 3_000_000_011;
    safe.name = "Example Game (safe mode)".into();
    safe.options = "-safe".into();
    // Same start file and arguments under another shortcut.
    let mut twice = example();
    twice.appid = 3_000_000_012;
    twice.name = "Example Game (second shortcut)".into();
    d.set(&[example(), safe, twice, racer(), quest()]);
    std::os::unix::fs::symlink(d.path("games"), d.path("link")).unwrap();
    f.write_config(&format!(
        r#"
[[game]]
id = "listed-example"
name = "Listed Example"
kind = "proton"
target = "{}"
compat_tool = "GE-Proton9-20"
prefix_mode = "shared"

[[game]]
id = "listed-racer"
name = "Listed Racer"
kind = "proton"
target = "/srv/games/racer-old/Racer.exe"
compat_tool = "GE-Proton9-20"
prefix_mode = "shared"
source = "desktop-steam"
source_ref = "{RACER_ID}"

[[game]]
id = "listed-quest"
name = "Listed Quest"
kind = "proton"
target = "/srv/games/quest-old/Quest.exe"
compat_tool = "GE-Proton9-20"
prefix_mode = "shared"
desktop_appid = {QUEST_ID}
"#,
        d.path("link/example/Example.exe").display()
    ));
    let rows = games::source_rows(&f.ctx(), local(), "desktop-steam", SourceScan::default())
        .unwrap()
        .rows;
    let table = [
        // The resolved start file and the stripped arguments.
        ("Example Game", "Listed Example"),
        ("Example Game (safe mode)", ""),
        // An earlier row of the same list counts too.
        ("Example Game (second shortcut)", "Listed Example"),
        // The source record.
        ("Demo Racer", "Listed Racer"),
        // The desktop shortcut.
        ("Sample Quest", "Listed Quest"),
    ];
    for (name, duplicate) in table {
        let r = row(&rows, name);
        assert_eq!(r.duplicate, duplicate, "{name}");
        assert_eq!(r.default_pick, duplicate.is_empty(), "{name}");
    }

    // A batch: a duplicate is skipped, the rows after it go on.
    let res = games::batch_add(
        &f.ctx(),
        local(),
        batch(&[(RACER_ID, ""), (3_000_000_011, "")], &[]),
        &Quiet,
    )
    .unwrap();
    assert_eq!(res.skipped.len(), 1, "{res:?}");
    assert_eq!(res.skipped[0].code, Code::Duplicate);
    assert_eq!(res.skipped[0].index, 0);
    assert_eq!(res.skipped[0].r#ref, key(RACER_ID));
    assert_eq!(res.added_items.len(), 1);
    assert_eq!(res.added_items[0].index, 1);

    // A key is seen only once its row is added: a row skipped for another
    // reason leaves the next row with the same key free.
    let f = fix("");
    let mut d = Desk::new(&f);
    d.set(&[example(), quest()]);
    d.started(EXAMPLE_ID);
    let res = games::batch_add(
        &f.ctx(),
        local(),
        batch(
            &[
                (QUEST_ID, "desktop"),
                (QUEST_ID, ""),
                (QUEST_ID, ""),
                (EXAMPLE_ID, ""),
            ],
            &[],
        ),
        &Quiet,
    )
    .unwrap();
    let skipped: Vec<(u32, Code)> = res.skipped.iter().map(|s| (s.index, s.code)).collect();
    assert_eq!(
        skipped,
        [(0, Code::Invalid), (2, Code::Duplicate)],
        "{res:?}"
    );
    let added: Vec<u32> = res.added_items.iter().map(|a| a.index).collect();
    assert_eq!(added, [1, 3]);
    let quest = raw(&f, res.added_items[0].id.as_str());
    assert_eq!(quest.prefix_mode, podstage_core::config::PrefixMode::Shared);
    assert_eq!(quest.prefix_path, "");
    assert_eq!(quest.compat_tool, "GE-Proton9-20");
    assert_eq!(
        res.pinned.get(quest.id.as_str()).map(String::as_str),
        Some("GE-Proton9-20")
    );
    let example = raw(&f, res.added_items[1].id.as_str());
    assert_eq!(
        example.prefix_mode,
        podstage_core::config::PrefixMode::Desktop
    );

    // Listed now: the next batch skips both.
    let res = games::batch_add(
        &f.ctx(),
        local(),
        batch(&[(QUEST_ID, ""), (EXAMPLE_ID, "")], &[]),
        &Quiet,
    )
    .unwrap();
    assert!(res.added_items.is_empty());
    assert!(
        res.skipped.iter().all(|s| s.code == Code::Duplicate),
        "{res:?}"
    );

    // A record the source no longer holds is gone, the shape of a request
    // is refused before anything is read.
    let res = games::batch_add(&f.ctx(), local(), batch(&[(42, "")], &[]), &Quiet).unwrap();
    assert_eq!(res.skipped[0].code, Code::SourceGone, "{res:?}");
    let empty = batch(&[], &[]);
    assert!(
        fields(&games::batch_add(&f.ctx(), local(), empty, &Quiet).unwrap_err())
            .get("items")
            .is_some()
    );
    let manual: podstage_proto::api::BatchAdd = serde_json::from_value(serde_json::json!({
        "items": [{"source": "manual", "ref": {"key": "1"}}]
    }))
    .unwrap();
    assert!(
        fields(&games::check_batch(&f.ctx(), local(), &manual).unwrap_err())
            .get("items[0].source")
            .is_some()
    );
    let parallel = batch(&[(QUEST_ID, "parallel")], &[]);
    assert!(
        fields(&games::check_batch(&f.ctx(), local(), &parallel).unwrap_err())
            .get("items[0].prefix")
            .is_some()
    );
}

#[test]
fn test_batch_copy_refused_after_the_write_adds_nothing() {
    covers!("T-GAM-35", "R-GAM-24");
    let f = fix("");
    let mut d = Desk::new(&f);
    d.set(&[example()]);
    d.started(EXAMPLE_ID);
    let before = cfg(&f);
    // A game starts on the desktop's prefix after the dry run passed and
    // the entry was written: the copy's guard finds the lock held.
    let held: Rc<RefCell<Option<fs::File>>> = Rc::default();
    let at = lock::path(&f.ctx(), &d.compatdata(EXAMPLE_ID));
    fsx::failpoint::set_hook({
        let held = held.clone();
        move |name, _| {
            if name == "prefix global" && held.borrow().is_none() {
                fs::create_dir_all(at.parent().unwrap()).unwrap();
                let file = fs::File::create(&at).unwrap();
                file.try_lock().unwrap();
                *held.borrow_mut() = Some(file);
            }
        }
    });
    let res = games::batch_add(
        &f.ctx(),
        local(),
        batch(&[(EXAMPLE_ID, "shared")], &[]),
        &Quiet,
    )
    .unwrap();
    fsx::failpoint::disarm();
    assert!(held.borrow().is_some(), "the copy never took its guard");
    assert!(res.added_items.is_empty(), "{res:?}");
    assert_eq!(res.skipped.len(), 1);
    assert_eq!(res.skipped[0].code, Code::LockBusy, "{res:?}");
    assert_eq!(cfg(&f), before, "the entry was withdrawn");
}

#[test]
fn test_batch_from_a_device_stays_inside_its_roots() {
    covers!("R-GAM-24", "F-GAC-16");
    let f = fix("");
    let mut d = Desk::new(&f);
    // Paths the host builds from its own shortcut: an icon in a dot
    // folder, a start file outside the browse roots.
    let mut s = quest();
    s.icon = ".local/share/icons/quest.png".into();
    s.exe = "../outside/quest/Quest.exe".into();
    d.set(&[s]);
    let before = config_text(&f);
    // A path the device names itself, outside its browse roots.
    let outside = f.root().join("outside/racer");
    put(outside.join("Racer.exe"), "MZ");
    let scan = serde_json::json!({"source": "scan", "ref": {
        "folder": outside.display().to_string(),
        "target": outside.join("Racer.exe").display().to_string()
    }});
    let req = |items: Vec<serde_json::Value>| -> podstage_proto::api::BatchAdd {
        serde_json::from_value(serde_json::json!({ "items": items })).unwrap()
    };
    let take = serde_json::json!({"source": "desktop-steam", "ref": {"key": QUEST_ID.to_string()}});

    // One batch: the device's take-over is added, its own path refused.
    let res = games::batch_add(&f.ctx(), device(), req(vec![scan.clone(), take]), &Quiet).unwrap();
    assert_eq!(res.skipped.len(), 1, "{res:?}");
    assert_eq!(res.skipped[0].index, 0);
    assert_eq!(res.skipped[0].code, Code::Forbidden);
    assert_eq!(res.added_items.len(), 1, "{res:?}");
    assert_eq!(res.added_items[0].index, 1);
    let g = raw(&f, res.added_items[0].id.as_str());
    assert!(!g.art.icon.is_empty(), "{g:?}");
    assert_ne!(config_text(&f), before);

    // The local caller is not bounded: the same scan reference is read.
    let res = games::batch_add(&f.ctx(), local(), req(vec![scan]), &Quiet).unwrap();
    assert_eq!(res.added_items.len(), 1, "{res:?}");
}

/// A scan reference is read as the device bound resolved it: a `..` after
/// a link folds by text there, so the scan never walks where the link
/// leads.
#[test]
fn test_a_device_scan_reference_walks_nothing_outside_the_game_folders() {
    covers!("R-GAM-24", "F-GAC-16", "F-DEV-07");
    let f = fix(GAME_DIRS);
    let home = f.ctx().paths.home.clone().unwrap();
    fs::create_dir_all(home.join("Games/x")).unwrap();
    fs::create_dir_all(home.join("elsewhere/deep")).unwrap();
    put(home.join("elsewhere/Racer.exe"), "MZ");
    std::os::unix::fs::symlink(home.join("elsewhere/deep"), home.join("Games/x/link")).unwrap();
    let before = config_text(&f);
    let req: podstage_proto::api::BatchAdd = serde_json::from_value(serde_json::json!({
        "items": [{"source": "scan", "ref": {
            "folder": "~/Games/x/link/..",
            "target": "~/Games/x/link/../Racer.exe"
        }}]
    }))
    .unwrap();
    let res = games::batch_add(&f.ctx(), device(), req, &Quiet).unwrap();
    assert!(res.added_items.is_empty(), "{res:?}");
    assert_eq!(res.skipped[0].code, Code::SourceGone, "{res:?}");
    assert_eq!(config_text(&f), before);
}

/// A picture of Heroic's cache has no picture's file name, which every
/// reader of an art value asks for: the add copies it into the artwork
/// folder. One that is gone by then costs the picture, not the game.
#[test]
fn test_a_cover_without_a_file_extension_is_copied_at_the_add() {
    covers!("F-GAC-16", "F-SRC-02", "R-GAM-18");
    const PNG: &[u8] = b"\x89PNG\r\n\x1a\nfixture";
    let f = fix("");
    let home = f.ctx().paths.home.clone().unwrap();
    let root = home.join(".config/heroic");
    let run = home.join("games/run.sh");
    podstage_testkit::script(&run, "#!/bin/sh\n");
    let url = |name: &str| format!("https://images.example.com/{name}.png");
    put(
        root.join("sideload_apps/library.json"),
        serde_json::json!({"games": [
            {"app_name": "side1", "title": "Sample Quest", "art_square": url("square"),
             "art_cover": url("cover"), "install": {"executable": run, "platform": "linux"}}]})
        .to_string(),
    );
    let cache = |name: &str| {
        let digest = fsx::sha256(&mut url(name).as_bytes()).unwrap();
        root.join("images-cache").join(fsx::hex(&digest))
    };
    put(cache("square"), PNG);
    // A link of the cache into a sandbox HOME is not read through.
    let inside = f.home("stream-a").join("picture");
    put(&inside, PNG);
    std::os::unix::fs::symlink(&inside, cache("cover")).unwrap();
    let req = serde_json::from_value(serde_json::json!({"items": [
        {"source": "heroic", "ref": {"key": "heroic:sideload:side1"}}]}))
    .unwrap();
    let res = games::batch_add(&f.ctx(), device(), req, &Quiet).unwrap();
    assert!(res.skipped.is_empty(), "{res:?}");
    let g = raw(&f, res.added_items[0].id.as_str());
    let stored = std::path::Path::new(&g.art.grid);
    assert!(
        stored.starts_with(f.ctx().paths.art_dir().join("_shared")),
        "{g:?}"
    );
    assert_eq!(
        stored.extension().and_then(|e| e.to_str()),
        Some("png"),
        "{g:?}"
    );
    assert_eq!(fs::read(stored).unwrap(), PNG);
    assert_eq!(g.art.wide, "", "{g:?}");
    assert!(cache("square").is_file(), "the cache is only read");
    // The front ends are served it.
    let game = games::get(&f.ctx(), local(), &g.id).unwrap();
    assert_eq!(game.art_slots.len(), 1, "{game:?}");
}
