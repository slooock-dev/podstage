//! The host paths of an entry (R-GAM-19): every field of the entry
//! classified, blank ones left out, and every bound one bound by the
//! session's mount rows with the access its use names.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use podstage_core::config::{Art, GameKind, PrefixBase, PrefixMode, RawGame, SavePair};
use podstage_core::games::model::{Game, PathUse};
use podstage_core::games::mounts::{self, Origin};
use podstage_testkit::covers;

mod game_support;
use game_support::{id, roots};

const BASE: &str = "/srv/real/user1";

fn at(rel: &str) -> String {
    format!("{BASE}/{rel}")
}

/// An entry with every field set, written out without `..`: a new field
/// of the entry does not compile here until it is classified, here and in
/// `RawGame::host_paths`.
fn every_field(kind: GameKind) -> RawGame {
    RawGame {
        id: id("sample-quest"),
        name: "Sample Quest".into(),
        kind,
        target: at("games/Sample Quest/game.exe"),
        args: "-windowed".into(),
        workdir: at("games/Sample Quest/bin"),
        env: BTreeMap::from([("SAMPLE".to_owned(), "1".to_owned())]),
        compat_tool: at("tools/GE-Proton9-20"),
        prefix_mode: if kind == GameKind::Native {
            PrefixMode::None
        } else {
            PrefixMode::Desktop
        },
        prefix_path: at("prefixes/sample"),
        prefix_base: PrefixBase::Shared,
        mounts: vec![at("data/ro"), format!("{}:rw", at("data/rw"))],
        art: Art {
            grid: at("art/grid.png"),
            wide: at("art/wide.png"),
            hero: at("art/hero.png"),
            logo: at("art/logo.png"),
            icon: at("art/icon.png"),
        },
        host_lock: "sample".into(),
        saves: vec![SavePair {
            host: at("saves/sample"),
            sandbox: String::new(),
        }],
        own_files: vec![at("conf/sample.ini")],
        desktop_appid: 0,
        source: "scan".into(),
        source_ref: at("games/Sample Quest"),
        proton_drift_ok: false,
        save_sync: true,
    }
}

fn listed(raw: &RawGame) -> Vec<(String, String, PathUse)> {
    raw.host_paths()
        .into_iter()
        .map(|p| (p.key, p.text.to_owned(), p.uses))
        .collect()
}

#[test]
fn test_host_paths_name_every_path_field_with_its_use() {
    covers!("R-GAM-19");
    use PathUse::{BoundRo, BoundRw, Copied, Read};
    let row = |key: &str, rel: &str, uses| (key.to_owned(), at(rel), uses);
    assert_eq!(
        listed(&every_field(GameKind::Proton)),
        [
            row("target", "games/Sample Quest/game.exe", BoundRo),
            row("workdir", "games/Sample Quest/bin", BoundRo),
            row("compat_tool", "tools/GE-Proton9-20", BoundRo),
            row("prefix_path", "prefixes/sample", BoundRw),
            row("mounts[0]", "data/ro", BoundRo),
            row("mounts[1]", "data/rw", BoundRw),
            row("saves[0].host", "saves/sample", BoundRw),
            row("own_files[0]", "conf/sample.ini", Copied),
            row("art.grid", "art/grid.png", Read),
            row("art.wide", "art/wide.png", Read),
            row("art.hero", "art/hero.png", Read),
            row("art.logo", "art/logo.png", Read),
            row("art.icon", "art/icon.png", Read),
        ]
    );
    // A tool folder parked on a native game is bound only once the kind
    // changes; a tool name is no path.
    let native = listed(&every_field(GameKind::Native));
    assert!(
        !native.iter().any(|(k, ..)| k == "compat_tool"),
        "{native:?}"
    );
    let named = RawGame {
        compat_tool: "GE-Proton9-20".into(),
        ..every_field(GameKind::Proton)
    };
    assert!(!listed(&named).iter().any(|(k, ..)| k == "compat_tool"));
    // A folder below the home is a path in any spelling.
    let home = RawGame {
        compat_tool: "~/tools/GE-Proton9-20".into(),
        ..every_field(GameKind::Umu)
    };
    assert!(listed(&home).iter().any(|(k, ..)| k == "compat_tool"));
    // Blank values are no paths.
    let blank = RawGame {
        workdir: " ".into(),
        prefix_path: String::new(),
        own_files: vec![String::new()],
        art: Art::default(),
        ..every_field(GameKind::Proton)
    };
    let keys: Vec<String> = listed(&blank).into_iter().map(|(k, ..)| k).collect();
    assert_eq!(
        keys,
        [
            "target",
            "compat_tool",
            "mounts[0]",
            "mounts[1]",
            "saves[0].host"
        ]
    );
}

/// Every bound path but a save pair's (bound through the save plan's
/// staging) is a mount row of the session, writable exactly when its use
/// is, and every row the entry's fields make is such a path: a path the
/// list names and the rows do not bind, or bind with more access, is a
/// device check that guards the wrong thing; a row the list lacks is a
/// folder a device binds unchecked.
#[test]
fn test_bound_host_paths_are_the_mount_rows() {
    covers!("R-GAM-19", "R-GAM-13");
    // A desktop prefix keeps the desktop's saves: no pairs.
    let raw = RawGame {
        saves: Vec::new(),
        ..every_field(GameKind::Proton)
    };
    let game = Game::parse(&raw, &roots()).unwrap();
    let rows = mounts::rows(&game);
    let bound: Vec<(PathBuf, bool, String)> = raw
        .host_paths()
        .into_iter()
        .filter_map(|p| {
            let writable = match p.uses {
                PathUse::BoundRo => false,
                PathUse::BoundRw => true,
                PathUse::Copied | PathUse::Read => return None,
            };
            let path = match p.field {
                "target" => Path::new(p.text).parent().unwrap().to_path_buf(),
                _ => PathBuf::from(p.text),
            };
            Some((path, writable, p.key))
        })
        .collect();
    // target, workdir, compat_tool, prefix_path and both mounts.
    assert_eq!(bound.len(), 6);
    for (path, writable, key) in &bound {
        assert!(
            rows.iter()
                .any(|r| &r.path == path && r.writable == *writable),
            "{key} {path:?}: {rows:?}"
        );
    }
    // The prefix row binds `prefix_path` here (a desktop prefix); the lock
    // folder, and a shared prefix, are this program's folders.
    let from_fields: Vec<_> = rows
        .iter()
        .filter(|r| {
            matches!(
                r.origin,
                Origin::Target | Origin::Workdir | Origin::Proton | Origin::Prefix | Origin::Added
            )
        })
        .collect();
    assert_eq!(from_fields.len(), 6, "{rows:?}");
    for r in from_fields {
        assert!(
            bound
                .iter()
                .any(|(path, writable, _)| path == &r.path && *writable == r.writable),
            "{r:?} comes from no host path: {bound:?}"
        );
    }
}

/// The paths of an entry the host built from its own source (a
/// desktop shortcut, a scanned folder's files) carry that origin, and the
/// device bound judges only the others; the list itself is the same.
#[test]
fn test_host_paths_carry_their_origin() {
    covers!("R-GAM-19");
    let raw = every_field(GameKind::Proton);
    let named = raw.host_paths();
    let made = raw.host_paths_of(true);
    assert!(named.iter().all(|p| !p.host_made));
    assert!(made.iter().all(|p| p.host_made));
    let strip = |list: Vec<podstage_core::games::model::HostPath<'_>>| {
        list.into_iter()
            .map(|p| (p.key, p.uses))
            .collect::<Vec<_>>()
    };
    assert_eq!(strip(named), strip(made));
}
