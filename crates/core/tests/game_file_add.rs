//! The editor's *Add file* (`ops::game_files::own_add`): the line for a
//! path checked against the entry as the editor holds it. Only the shape
//! of what it reads is judged; the load rules are the save's.

mod game_support;

#[path = "game_files/fix.rs"]
mod fix;

use std::path::Path;

use podstage_core::error::Result;
use podstage_core::ops::game_files as ops;
use podstage_core::run::Caller;
use podstage_proto::DeviceId;
use podstage_proto::api::{GameKind, GamePatch, OwnAdd, OwnLine, PrefixMode};
use podstage_testkit::covers;

use fix::*;

/// The fixture with the folder above its game as the one game folder: a
/// device names paths inside the game folders only.
fn fix() -> Fix {
    let f = fix::fix();
    game_dirs(&f, &[f.folder.parent().unwrap()]);
    f
}

fn device() -> Caller {
    Caller::Device(DeviceId::parse("0a1b2c3d").unwrap())
}

fn add(
    f: &Fix,
    caller: Caller,
    original: Option<&str>,
    patch: GamePatch,
    path: &Path,
) -> Result<OwnLine> {
    let req = OwnAdd {
        original_id: original.map(str::to_owned),
        game: patch,
        path: path.to_str().unwrap().to_owned(),
    };
    ops::own_add(&f.ctx, caller, &f.a, req)
}

#[test]
fn test_add_file_takes_the_stored_entry_with_the_editors_fields() {
    covers!("F-GAC-09", "R-GAM-16", "R-GAM-17");
    let f = fix();
    let other = f.folder.join("other.ini");
    let line = add(
        &f,
        device(),
        Some("example-game"),
        GamePatch::default(),
        &other,
    )
    .unwrap();
    assert_eq!(
        line,
        OwnLine {
            line: "~/games/example/other.ini".into(),
            host: other.to_str().unwrap().into(),
        }
    );
    let listed = add(
        &f,
        Caller::Local,
        Some("example-game"),
        GamePatch::default(),
        &f.host(),
    );
    assert_eq!(field_keys(&listed.unwrap_err()), ["path"]);
    // A folder the patch shares: the local caller may add a file there, a
    // device only inside the browse roots.
    let outside = f.outside().join("game.ini");
    let shared = GamePatch {
        mounts: Some(vec![format!("{}:rw", outside.parent().unwrap().display())]),
        ..GamePatch::default()
    };
    assert!(
        add(
            &f,
            Caller::Local,
            Some("example-game"),
            shared.clone(),
            &outside
        )
        .is_ok()
    );
    let e = add(&f, device(), Some("example-game"), shared, &outside).unwrap_err();
    assert_eq!(field_keys(&e), ["path"]);
    f.no_path(&e);
    let e = add(
        &f,
        Caller::Local,
        Some("example-game"),
        GamePatch::default(),
        &outside,
    )
    .unwrap_err();
    assert_eq!(field_keys(&e), ["path"]);
    // A new game: the patch is the whole entry.
    let new = GamePatch {
        name: Some("Demo Racer".into()),
        kind: Some(GameKind::Native),
        target: Some(f.folder.join("run.sh").to_str().unwrap().into()),
        mounts: Some(vec![format!("{}:rw", f.folder.display())]),
        ..GamePatch::default()
    };
    assert!(add(&f, device(), None, new.clone(), &other).is_ok());
    let pictures = GamePatch {
        art: Some([("banner".to_owned(), "/x.png".to_owned())].into()),
        ..new
    };
    let e = add(&f, device(), None, pictures, &other).unwrap_err();
    assert_eq!(field_keys(&e), ["game.art.banner"]);
}

#[test]
fn test_add_file_on_a_new_game_without_name_or_start_file() {
    covers!("F-GAC-09", "R-GAM-16");
    let f = fix();
    let other = f.folder.join("other.ini");
    // The editor of a new game before anything is typed but a mount.
    let bare = GamePatch {
        mounts: Some(vec![format!("{}:rw", f.folder.display())]),
        ..GamePatch::default()
    };
    let line = add(&f, device(), None, bare.clone(), &other).unwrap();
    assert_eq!(line.host, other.to_str().unwrap());
    let blank = GamePatch {
        name: Some("  ".into()),
        target: Some(String::new()),
        ..bare
    };
    assert!(add(&f, device(), None, blank, &other).is_ok());
}

#[test]
fn test_add_file_on_an_entry_whose_editor_state_fails_a_load_rule() {
    covers!("F-GAC-09", "R-GAM-16");
    let f = fix();
    let other = f.folder.join("other.ini");
    // A blank name, a relative workdir, a Windows kind without a prefix
    // mode and a desktop prefix without its folder: each a load rule.
    for patch in [
        GamePatch {
            name: Some(String::new()),
            ..GamePatch::default()
        },
        GamePatch {
            workdir: Some("bin".into()),
            ..GamePatch::default()
        },
        GamePatch {
            kind: Some(GameKind::Proton),
            ..GamePatch::default()
        },
        GamePatch {
            kind: Some(GameKind::Umu),
            prefix_mode: Some(PrefixMode::Desktop),
            ..GamePatch::default()
        },
    ] {
        let line = add(&f, device(), Some("example-game"), patch.clone(), &other);
        assert_eq!(line.unwrap().host, other.to_str().unwrap(), "{patch:?}");
    }
}

#[test]
fn test_add_file_refuses_a_mount_or_own_file_of_the_wrong_shape() {
    covers!("F-GAC-09", "R-GAM-16");
    let f = fix();
    let other = f.folder.join("other.ini");
    let shared = format!("{}:rw", f.folder.display());
    for (mounts, own_files, key) in [
        (
            vec![shared.clone(), "games/example:rw".into()],
            vec![],
            "game.mounts[1]",
        ),
        (
            vec![shared.clone(), "/etc:rw".into()],
            vec![],
            "game.mounts[1]",
        ),
        (
            vec![shared.clone()],
            vec!["settings.ini".into()],
            "game.own_files[0]",
        ),
        (
            vec![shared.clone()],
            vec!["/srv/a:b.ini".into()],
            "game.own_files[0]",
        ),
    ] {
        let patch = GamePatch {
            mounts: Some(mounts),
            own_files: Some(own_files),
            ..GamePatch::default()
        };
        let e = add(&f, device(), None, patch, &other).unwrap_err();
        assert_eq!(field_keys(&e), [key]);
    }
}
