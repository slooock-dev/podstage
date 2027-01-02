//! What provisioning leaves alone: the apps of a library it cannot see,
//! and everything while a Steam or a session may use the HOME.

use std::fs;
use std::os::unix::fs::symlink;

use podstage_core::sandbox::provision;
use podstage_core::steam::Fact;
use podstage_core::{lease, locks};
use podstage_proto::Code;
use podstage_testkit::{FakeProcs, Lines, covers, golden};

use super::scene::{HOST_STEAM, STEAMAPPS, Scene, put, sid, steam_of};

/// The desktop Steam's library list naming `libraries` below the root.
pub fn library_list(s: &Scene, libraries: &[&str]) {
    let mut text = String::from("\"libraryfolders\"\n{\n");
    for (i, rel) in libraries.iter().enumerate() {
        text.push_str(&format!(
            "\t\"{i}\"\n\t{{\n\t\t\"path\"\t\t\"{}\"\n\t}}\n",
            s.at(rel).display()
        ));
    }
    text.push_str("}\n");
    put(
        s.at(HOST_STEAM).join("steamapps/libraryfolders.vdf"),
        text.as_bytes(),
    );
}

#[test]
fn test_missing_library_is_skipped_not_emptied() {
    covers!("F-PRV-05", "R-PRV-04");
    let case = golden::path("provision").join("shared-earlier");
    let s = Scene::planted(&case);
    s.config(&[], "");
    // lib-b is listed and unplugged. Sample Quest moved there: the
    // desktop no longer lists it in lib-a, the sandbox's link points into
    // lib-b and its updates sit in lib-b's overlay upper.
    library_list(&s, &[HOST_STEAM, "lib-a", "lib-b"]);
    fs::remove_file(s.at("lib-a/steamapps/appmanifest_1003.acf")).unwrap();
    fs::remove_dir_all(s.at("lib-a/steamapps/common/Sample Quest")).unwrap();
    let common = s.at(STEAMAPPS).join("common");
    fs::remove_file(common.join("Sample Quest")).unwrap();
    symlink(
        s.at("lib-b/steamapps/common/Sample Quest"),
        common.join("Sample Quest"),
    )
    .unwrap();
    let manifest = s.at(STEAMAPPS).join("appmanifest_1003.acf");
    // The names: the HOME's key, then the slots of the desktop's own
    // library, lib-a and lib-b.
    let names = s.overlay_names();
    let slot = s
        .paths
        .data_dir
        .join("overlays")
        .join(&names[0].1)
        .join(&names[3].1);
    let upper = slot.join("upper/common/Sample Quest/patched.bin");
    put(&upper, b"update");

    s.idle();
    let report = provision::run(&s.ctx(), &sid(), &Lines::default()).unwrap();
    s.fake.finish();
    // While a listed library is missing nothing is retracted, Old Game
    // (uninstalled from the readable lib-a) included: it may sit there.
    assert!(report.retracted.is_empty(), "{:?}", report.retracted);
    assert_eq!(report.retract_skipped, ["Sample Quest", "Old Game"]);
    assert!(fs::symlink_metadata(common.join("Sample Quest")).is_ok());
    assert!(fs::symlink_metadata(common.join("Old Game")).is_ok());
    assert!(manifest.exists());
    assert!(upper.exists());

    // A library list that cannot be read: no app counts as uninstalled,
    // whichever library it lies in.
    let s = Scene::planted(&case);
    s.config(&[], "");
    put(
        s.at(HOST_STEAM).join("steamapps/libraryfolders.vdf"),
        b"\"libraryfolders\"\n{\n\t\"1\"\n",
    );
    let before = s.listing(&["sessions/stream-a/.local/share/Steam/steamapps/common"]);
    s.idle();
    let report = provision::run(&s.ctx(), &sid(), &Lines::default()).unwrap();
    s.fake.finish();
    assert!(report.retracted.is_empty());
    assert_eq!(
        report.retract_skipped,
        ["Demo Racer", "Sample Quest", "Old Game"]
    );
    let after = s.listing(&["sessions/stream-a/.local/share/Steam/steamapps/common"]);
    // Only the desktop's own library was seen: its tool is shared, nothing
    // of lib-a is touched.
    let added: Vec<&String> = after.iter().filter(|l| !before.contains(l)).collect();
    assert_eq!(added.len(), 1, "{added:?}");
    assert!(added[0].contains("Proton - Experimental"));
    assert!(before.iter().all(|l| after.contains(l)));
    for id in [1002, 1003, 1005] {
        assert!(
            s.at(STEAMAPPS)
                .join(format!("appmanifest_{id}.acf"))
                .exists()
        );
    }
    let lib_a = s.place("/fix/data/overlays/fd32c05bbb65/lib-a-f6136cc4af/upper/common");
    for game in ["Demo Racer", "Old Game", "Sample Quest"] {
        assert!(lib_a.join(game).join("patched.bin").exists(), "{game}");
    }
}

/// The desktop Steam root goes missing: removed, or a link into a drive
/// that is not mounted. No library was read, so no app counts as
/// uninstalled and nothing of the sandbox is removed, no staging either.
#[test]
fn test_missing_desktop_steam_root_retracts_nothing() {
    covers!("F-PRV-05", "F-PRV-06", "R-PRV-04");
    let case = golden::path("provision").join("shared-earlier");
    let rels = ["sessions", "data"];
    for dangling in [false, true] {
        let s = Scene::planted(&case);
        s.config(&[], "");
        let root = s.at(HOST_STEAM);
        fs::rename(&root, s.at("home/player1/steam-elsewhere")).unwrap();
        if dangling {
            symlink(s.at("mnt/drive/Steam"), &root).unwrap();
        }
        let before = s.listing(&rels);
        s.idle();
        let report = provision::run(&s.ctx(), &sid(), &Lines::default()).unwrap();
        s.fake.finish();
        assert!(report.retracted.is_empty(), "dangling {dangling}");
        assert_eq!(
            report.retract_skipped,
            ["Example Game", "Demo Racer", "Sample Quest", "Old Game"],
            "dangling {dangling}"
        );
        assert_eq!(report.orphan_downloads_purged, 0);
        assert_eq!(s.listing(&rels), before, "dangling {dangling}");
        // One app: the same rule.
        s.idle();
        let one = provision::retract(&s.ctx(), &sid(), 1005).unwrap();
        s.fake.finish();
        assert_eq!(
            (one.retracted.len(), one.skipped),
            (0, vec!["Old Game".to_owned()])
        );
        assert_eq!(s.listing(&rels), before, "dangling {dangling}");
    }
}

#[test]
fn test_no_write_while_the_sandbox_steam_runs() {
    covers!("R-PRV-01");
    let case = golden::path("provision").join("fresh");
    let s = Scene::planted(&case);
    s.config(&[], "");
    let rels = ["sessions", "data"];
    let before = s.listing(&rels);
    let lines = Lines::default();
    let open = s.ctx_with(FakeProcs::of(|p| steam_of(p, &s.home())));
    let blind = s.ctx_with(FakeProcs::of(|p| p.fail_listing(true)));
    for ctx in [&open, &blind] {
        s.idle();
        let e = provision::run(ctx, &sid(), &lines).unwrap_err();
        assert_eq!(e.code, Code::SandboxSteamOpen, "{e}");
        s.idle();
        let e = provision::app(ctx, &sid(), 1001).unwrap_err();
        assert_eq!(e.code, Code::SandboxSteamOpen, "{e}");
        s.idle();
        let e = provision::retract(ctx, &sid(), 1001).unwrap_err();
        assert_eq!(e.code, Code::SandboxSteamOpen, "{e}");
        // Inside a start, which holds the lock: the same guards, podman
        // asked once more.
        let _lock = locks::sandbox(ctx, &sid(), locks::SESSION_WAIT).unwrap();
        s.idle();
        let e = provision::run(ctx, &sid(), &lines).unwrap_err();
        assert_eq!(e.code, Code::SandboxSteamOpen, "{e}");
        s.running();
        let e = provision::run(ctx, &sid(), &lines).unwrap_err();
        assert_eq!(e.code, Code::SessionRunning, "{e}");
    }
    // A host login under way: its Steam may start at any moment.
    {
        let _lock = locks::sandbox(&s.ctx(), &sid(), locks::SESSION_WAIT).unwrap();
        lease::take(&s.ctx(), &sid(), Fact::No).unwrap();
    }
    s.idle();
    let e = provision::run(&s.ctx(), &sid(), &lines).unwrap_err();
    assert_eq!(e.code, Code::SandboxSteamOpen, "{e}");
    // A session of the sandbox, or of the older version, may use the HOME.
    lease::end(&s.ctx(), &sid(), None).unwrap();
    for (podman, want) in [
        (Scene::running as fn(&Scene), Code::SessionRunning),
        (Scene::foreign, Code::OtherSession),
    ] {
        podman(&s);
        let e = provision::run(&s.ctx(), &sid(), &lines).unwrap_err();
        assert_eq!(e.code, want, "{e}");
    }
    s.fake.finish();
    assert_eq!(s.listing(&rels), before);
    assert!(lines.take().is_empty());
}

/// The desktop's newer manifest over a game the sandbox installed itself
/// would tell Steam that the sandbox's older files are the newer version.
#[test]
fn test_a_newer_desktop_install_leaves_the_sandboxs_own_alone() {
    covers!("R-PRV-02", "R-PRV-03");
    let case = golden::path("provision").join("shared-earlier");
    let s = Scene::planted(&case);
    s.config(&[], "");
    // The desktop's Demo Racer is at build 200, the sandbox's at 190.
    let game = s.at(STEAMAPPS).join("common/Demo Racer");
    fs::remove_file(&game).unwrap();
    put(game.join("game.bin"), b"own");
    let manifest = s.at(STEAMAPPS).join("appmanifest_1002.acf");
    let before = fs::read_to_string(&manifest).unwrap();
    assert!(before.contains("\"190\""), "{before}");

    s.idle();
    let lines = Lines::default();
    let report = provision::run(&s.ctx(), &sid(), &lines).unwrap();
    s.fake.finish();
    assert_eq!(fs::read_to_string(&manifest).unwrap(), before);
    assert_eq!(fs::read(game.join("game.bin")).unwrap(), b"own");
    assert!(!report.games.contains(&"Demo Racer".to_owned()));
    assert!(report.games.contains(&"Example Game".to_owned()));
}
