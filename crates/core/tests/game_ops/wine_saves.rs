//! Save pairs for the Wine-runner rows of Heroic and Lutris: the listing
//! finds the save folders of the source prefix, read only, and a batch add
//! stores the ones picked.

use std::collections::BTreeSet;
use std::fs::{self, File};
use std::mem::MaybeUninit;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use podstage_core::config::{PrefixMode, SavePair};
use podstage_core::ops::games;
use podstage_proto::Code;
use podstage_proto::api::{BatchAdd, PrefixMode as ApiMode, SourceRow, SourceScan};
use podstage_testkit::covers;
use rustix::fs::inotify;
use serde_json::json;

use crate::common::*;
use crate::desk::*;

const DOCS: &str = "Documents/My Games/Sample Quest";
const ROAMING: &str = "AppData/Roaming/Sample Quest";

/// A Wine prefix of the Wine user `player`, the roaming folder newer than
/// the documents one.
fn wine_prefix(prefix: &Path) {
    for (rel, age) in [(DOCS, 2000), (ROAMING, 1000)] {
        let file = prefix.join("drive_c/users/player").join(rel).join("s.sav");
        put(&file, "save");
        File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(age))
            .unwrap();
    }
    put(&prefix.join("user.reg"), "WINE REGISTRY");
}

/// Heroic with a sideloaded game on a Wine build (`side1`) and a GOG-free
/// Proton one (`side2`); Lutris with a Wine-build game (1) and a
/// GE-Proton one (2), each on a prefix of its own.
fn launchers(d: &Desk) {
    let tool = d.path(".local/share/Steam/compatibilitytools.d/GE-Proton9-20");
    put(&tool.join("proton"), "#!/bin/sh\n");
    for name in [
        "heroic-wine",
        "heroic-proton",
        "lutris-wine",
        "lutris-proton",
    ] {
        wine_prefix(&d.path(&format!("prefixes/{name}")));
        put(&d.path(&format!("games/{name}/Quest.exe")), "MZ");
    }
    let root = d.path(".config/heroic");
    let exe = |name: &str| d.path(&format!("games/{name}/Quest.exe"));
    put(
        &root.join("sideload_apps/library.json"),
        &json!({"games": [
            {"app_name": "side1", "title": "Sample Quest",
             "install": {"executable": exe("heroic-wine"), "platform": "Windows"}},
            {"app_name": "side2", "title": "Demo Racer",
             "install": {"executable": exe("heroic-proton"), "platform": "Windows"}},
        ]})
        .to_string(),
    );
    put(
        &root.join("GamesConfig/side1.json"),
        &json!({"side1": {"winePrefix": d.path("prefixes/heroic-wine"),
                          "wineVersion": {"bin": "/opt/wine/bin/wine", "type": "wine"}}})
        .to_string(),
    );
    put(
        &root.join("GamesConfig/side2.json"),
        &json!({"side2": {"winePrefix": d.path("prefixes/heroic-proton"),
                          "wineVersion": {"bin": tool.join("proton"), "type": "proton"}}})
        .to_string(),
    );
    let data = d.path(".local/share/lutris");
    fs::create_dir_all(&data).unwrap();
    let con = rusqlite::Connection::open(data.join("pga.db")).unwrap();
    con.execute_batch(
        "CREATE TABLE games (id INTEGER PRIMARY KEY, name TEXT, slug TEXT, runner TEXT, \
         directory TEXT, installed INTEGER, configpath TEXT);",
    )
    .unwrap();
    for (nr, name, dir, version) in [
        (1, "Example Game", "lutris-wine", "lutris-9.0"),
        (2, "Demo Racer", "lutris-proton", "GE-Proton9-20"),
    ] {
        con.execute(
            "INSERT INTO games VALUES (?1, ?2, ?3, 'wine', ?4, 1, ?3)",
            rusqlite::params![nr, name, dir, d.path(&format!("games/{dir}")).to_str()],
        )
        .unwrap();
        put(
            &d.path(&format!(".config/lutris/games/{dir}.yml")),
            &format!(
                "game:\n  exe: Quest.exe\n  prefix: {}\nwine:\n  version: {version}\n",
                d.path(&format!("prefixes/{dir}")).display()
            ),
        );
    }
    drop(con);
}

fn rows(f: &Fix, source: &str) -> Vec<SourceRow> {
    games::source_rows(&f.ctx(), local(), source, SourceScan::default())
        .unwrap()
        .rows
}

/// `(source, key, row name, prefix folder)` of the two Wine-runner rows.
const WINE: [(&str, &str, &str, &str); 2] = [
    (
        "heroic",
        "heroic:sideload:side1",
        "Sample Quest",
        "heroic-wine",
    ),
    ("lutris", "lutris:1", "Example Game", "lutris-wine"),
];

fn host_of(prefix: &str, rel: &str) -> String {
    format!("~/prefixes/{prefix}/drive_c/users/player/{rel}")
}

fn pick(source: &str, key: &str, pairs: &[&str]) -> BatchAdd {
    serde_json::from_value(json!({"items": [
        {"source": source, "ref": {"key": key}, "save_pairs": pairs}
    ]}))
    .unwrap()
}

#[test]
fn test_wine_runner_row_carries_save_candidates() {
    covers!("F-SRC-02", "F-SRC-03", "F-SAV-08");
    let f = fix("");
    let d = Desk::new(&f);
    launchers(&d);
    for (source, _, name, prefix) in WINE {
        let rows = rows(&f, source);
        let r = row(&rows, name);
        assert_eq!(r.blocked, "", "{r:?}");
        assert_eq!(r.prefix_choices, [ApiMode::Shared], "{source}");
        let got: Vec<(&str, &str, Option<&str>)> = r
            .save_candidates
            .iter()
            .map(|c| (c.rel.as_str(), c.sandbox.as_str(), c.host.as_deref()))
            .collect();
        let (newer, older) = (host_of(prefix, ROAMING), host_of(prefix, DOCS));
        assert_eq!(
            got,
            [
                (
                    ROAMING,
                    "${PREFIX}/drive_c/users/steamuser/AppData/Roaming/Sample Quest",
                    Some(newer.as_str())
                ),
                (
                    DOCS,
                    "${PREFIX}/drive_c/users/steamuser/Documents/My Games/Sample Quest",
                    Some(older.as_str())
                ),
            ],
            "{source}"
        );
        assert_eq!(r.save_hint.as_deref(), Some(ROAMING), "{source}");
    }
}

/// Every write-side event below `roots`, the folders watched one by one.
struct Watch {
    fd: std::os::fd::OwnedFd,
}

impl Watch {
    fn new(roots: &[PathBuf]) -> Watch {
        use inotify::WatchFlags as W;
        let fd = inotify::init(inotify::CreateFlags::NONBLOCK).unwrap();
        let flags = W::CLOSE_WRITE
            | W::MODIFY
            | W::CREATE
            | W::DELETE
            | W::MOVED_FROM
            | W::MOVED_TO
            | W::ATTRIB;
        let mut todo = roots.to_vec();
        while let Some(dir) = todo.pop() {
            inotify::add_watch(&fd, &dir, flags).unwrap();
            for e in fs::read_dir(&dir).unwrap() {
                let e = e.unwrap();
                if e.file_type().unwrap().is_dir() {
                    todo.push(e.path());
                }
            }
        }
        Watch { fd }
    }

    fn events(&self) -> BTreeSet<String> {
        let mut buf = [MaybeUninit::uninit(); 4096];
        let mut reader = inotify::Reader::new(&self.fd, &mut buf);
        let mut out = BTreeSet::new();
        loop {
            match reader.next() {
                Ok(e) => {
                    out.insert(format!("{:?} {:?}", e.events(), e.file_name()));
                }
                Err(rustix::io::Errno::AGAIN) => return out,
                Err(e) => panic!("inotify: {e}"),
            }
        }
    }
}

#[test]
fn test_readers_open_nothing_for_writing() {
    covers!("F-SRC-02", "F-SRC-03", "F-SAV-08");
    let f = fix("");
    let d = Desk::new(&f);
    launchers(&d);
    let watch = Watch::new(&[
        d.path(".config/heroic"),
        d.path(".config/lutris"),
        d.path(".local/share/lutris"),
        d.path("prefixes"),
        d.path("games"),
    ]);
    for (source, _, name, _) in WINE {
        assert_eq!(row(&rows(&f, source), name).save_candidates.len(), 2);
    }
    assert_eq!(watch.events(), BTreeSet::new());
    // The watch sees an open for writing that changes nothing.
    drop(
        File::options()
            .write(true)
            .open(d.path("prefixes/heroic-wine/user.reg"))
            .unwrap(),
    );
    assert!(!watch.events().is_empty());
}

#[test]
fn test_added_game_has_the_chosen_pairs() {
    covers!("R-GAM-24", "F-GAC-16", "F-SAV-08");
    for (source, key, name, prefix) in WINE {
        let f = fix("");
        let d = Desk::new(&f);
        launchers(&d);
        // The older folder, not the one `save` would take.
        let chosen = host_of(prefix, DOCS);
        let res =
            games::batch_add(&f.ctx(), local(), pick(source, key, &[&chosen]), &Quiet).unwrap();
        assert!(res.skipped.is_empty(), "{res:?}");
        assert!(
            res.notes.iter().all(|n| n.code.as_str() == "unpinned_umu"),
            "{res:?}"
        );
        let game = raw(&f, res.added_items[0].id.as_str());
        assert_eq!(game.name, name);
        assert_eq!(game.prefix_mode, PrefixMode::Shared);
        assert_eq!(
            game.saves,
            [SavePair {
                host: chosen,
                sandbox: "${PREFIX}/drive_c/users/steamuser/Documents/My Games/Sample Quest"
                    .to_owned(),
            }]
        );
    }
}

#[test]
fn test_a_pick_that_is_no_candidate_adds_nothing() {
    covers!("R-GAM-24", "F-GAC-16");
    let f = fix("");
    let d = Desk::new(&f);
    launchers(&d);
    let before = config_text(&f);
    let good = host_of("heroic-wine", DOCS);
    // A path of the client's own, a folder of another game's prefix, and a
    // candidate of a Proton row (which offers none).
    let other = host_of("lutris-wine", DOCS);
    for (source, key, pairs) in [
        ("heroic", "heroic:sideload:side1", vec!["~/.ssh"]),
        (
            "heroic",
            "heroic:sideload:side1",
            vec![good.as_str(), other.as_str()],
        ),
        (
            "heroic",
            "heroic:sideload:side2",
            vec!["~/prefixes/heroic-proton/drive_c/users/player/Documents/My Games/Sample Quest"],
        ),
    ] {
        let mut req = pick(source, key, &pairs);
        req.items[0].prefix = Some(ApiMode::Shared);
        let res = games::batch_add(&f.ctx(), local(), req, &Quiet).unwrap();
        assert_eq!(res.skipped.len(), 1, "{pairs:?}: {res:?}");
        assert_eq!(res.skipped[0].code, Code::Invalid, "{res:?}");
        assert!(res.added_items.is_empty(), "{res:?}");
        assert_eq!(config_text(&f), before, "{pairs:?}");
    }
    // The shape is refused before anything is read.
    let mut both = pick("heroic", "heroic:sideload:side1", &[&good]);
    both.items[0].save = true;
    let mut in_place = pick("heroic", "heroic:sideload:side2", &[&good]);
    in_place.items[0].prefix = Some(ApiMode::Desktop);
    for req in [both, in_place] {
        let e = games::batch_add(&f.ctx(), local(), req, &Quiet).unwrap_err();
        assert!(fields(&e).get("items[0].save_pairs").is_some(), "{e:?}");
    }
    assert_eq!(config_text(&f), before);
}

#[test]
fn test_proton_rows_are_unchanged() {
    covers!("F-SRC-02", "F-SRC-03", "R-GAM-24");
    let f = fix("");
    let mut d = Desk::new(&f);
    launchers(&d);
    d.set(&[example()]);
    d.started(EXAMPLE_ID);
    d.save(EXAMPLE_ID, "Saved Games/Example Game/s.sav");
    for (source, name) in [
        ("heroic", "Demo Racer"),
        ("lutris", "Demo Racer"),
        ("desktop-steam", "Example Game"),
    ] {
        let rows = rows(&f, source);
        let r = row(&rows, name);
        assert_eq!(r.blocked, "", "{r:?}");
        assert!(r.save_candidates.is_empty(), "{source}: {r:?}");
        assert!(
            r.prefix_choices.contains(&ApiMode::Desktop),
            "{source}: {r:?}"
        );
        // Added in place, no row has a hint; a Desktop Steam row's hint
        // on a copy is pinned in `takeover.rs`.
        assert_eq!(r.prefix, Some(ApiMode::Desktop), "{source}: {r:?}");
        assert_eq!(r.save_hint, None, "{source}: {r:?}");
    }
}

#[test]
fn test_two_folders_and_a_repeat_are_picked_once_each() {
    covers!("R-GAM-24", "F-GAC-16", "F-SAV-08");
    let f = fix("");
    let d = Desk::new(&f);
    launchers(&d);
    let (docs, roaming) = (
        host_of("heroic-wine", DOCS),
        host_of("heroic-wine", ROAMING),
    );
    // Both folders, the documents one named twice: one pair each.
    let req = pick("heroic", "heroic:sideload:side1", &[&docs, &roaming, &docs]);
    let res = games::batch_add(&f.ctx(), local(), req, &Quiet).unwrap();
    assert!(res.skipped.is_empty(), "{res:?}");
    let game = raw(&f, res.added_items[0].id.as_str());
    let hosts: Vec<&str> = game.saves.iter().map(|p| p.host.as_str()).collect();
    assert_eq!(hosts, [docs.as_str(), roaming.as_str()]);
}

#[test]
fn test_two_wine_users_with_one_folder_name_are_refused_together() {
    covers!("R-GAM-24", "F-GAC-16");
    let f = fix("");
    let d = Desk::new(&f);
    launchers(&d);
    // A second Wine user with the same folder: both sync into one session
    // folder (the session's user is `steamuser`).
    put(
        &d.path("prefixes/heroic-wine/drive_c/users/other")
            .join(DOCS)
            .join("s.sav"),
        "save",
    );
    let before = config_text(&f);
    let other = "~/prefixes/heroic-wine/drive_c/users/other/Documents/My Games/Sample Quest";
    let req = pick(
        "heroic",
        "heroic:sideload:side1",
        &[&host_of("heroic-wine", DOCS), other],
    );
    let res = games::batch_add(&f.ctx(), local(), req, &Quiet).unwrap();
    assert_eq!(res.skipped.len(), 1, "{res:?}");
    assert_eq!(res.skipped[0].code, Code::Invalid, "{res:?}");
    assert!(
        res.skipped[0].detail.contains("same session folder"),
        "{res:?}"
    );
    assert_eq!(config_text(&f), before);
}

#[test]
fn test_picked_folders_dropped_with_the_copy_are_named() {
    covers!("R-GAM-24", "F-GAC-16", "F-SAV-08");
    let f = fix("");
    let d = Desk::new(&f);
    launchers(&d);
    // Under the copy's guard a stopped change of the game turns up: the
    // copy is refused after it began, the entry stays in place.
    let journal = f.game_dir("sample-quest").join("switch.json");
    podstage_core::fsx::failpoint::set_hook({
        let journal = journal.clone();
        move |name, _| {
            if name == "prefix global" && !journal.exists() {
                fs::create_dir_all(journal.parent().unwrap()).unwrap();
                fs::write(&journal, "{not json").unwrap();
            }
        }
    });
    let docs = host_of("heroic-wine", DOCS);
    let req = pick("heroic", "heroic:sideload:side1", &[&docs]);
    let res = games::batch_add(&f.ctx(), local(), req, &Quiet).unwrap();
    podstage_core::fsx::failpoint::disarm();
    assert!(journal.exists(), "the hook never ran");
    assert_eq!(res.added_items.len(), 1, "{res:?}");
    let codes: Vec<&str> = res.notes.iter().map(|n| n.code.as_str()).collect();
    assert!(codes.contains(&"prefix_not_copied"), "{res:?}");
    // The pick is not kept, and the note says which folder it was.
    let dropped = res
        .notes
        .iter()
        .find(|n| n.code.as_str() == "save_not_added")
        .unwrap_or_else(|| panic!("{res:?}"));
    assert!(dropped.detail.contains(&docs), "{dropped:?}");
    // A catalog key and its parameters, so a surface words it in its
    // language.
    let note = dropped
        .note
        .as_ref()
        .unwrap_or_else(|| panic!("{dropped:?}"));
    assert_eq!(
        note.key,
        "save folders not added, the prefix was not copied: pick {hosts} again after Detach"
    );
    assert_eq!(note.params.get("hosts"), Some(&docs), "{note:?}");
    assert!(raw(&f, "sample-quest").saves.is_empty());
}
