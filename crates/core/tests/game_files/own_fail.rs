//! Own files: a failure that concerns one own file is that file's message;
//! only a scope that cannot be built stops a start.

use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use podstage_core::config::{self, Config};
use podstage_core::fsx;
use podstage_core::games::own::{self, Scope};
use podstage_proto::Code;
use podstage_testkit::covers;

use crate::fix::*;

/// Gives a folder its mode back when the test ends, so the temp dir goes.
struct Unlock<'a>(&'a Path);

impl Drop for Unlock<'_> {
    fn drop(&mut self) {
        let _ = fs::set_permissions(self.0, fs::Permissions::from_mode(0o755));
    }
}

#[test]
fn test_one_own_file_behind_a_locked_folder_fails_alone() {
    covers!("F-GAC-09", "R-GAM-17");
    let f = fix();
    let locked = f.folder.join("locked");
    fs::create_dir_all(&locked).unwrap();
    let files = [
        f.folder.join("a.ini"),
        locked.join("b.ini"),
        f.folder.join("c.ini"),
    ];
    for file in &files {
        fs::write(file, "x").unwrap();
    }
    let names: Vec<&str> = files.iter().map(|p| p.to_str().unwrap()).collect();
    let mounts = [format!("{}:rw", f.folder.display())];
    let (scope, game) = with_game(&f, &mounts, &names);
    // A game in the session takes the mode off a subfolder of its folder.
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    let _unlock = Unlock(&locked);
    if fs::read_dir(&locked).is_ok() {
        return; // root: the mode locks nobody out, the case cannot be built
    }
    thread_log();
    let (binds, messages) = own::binds(&f.ctx, &scope, std::slice::from_ref(&game)).unwrap();
    let bound: Vec<&Path> = binds.iter().map(|b| b.host.as_path()).collect();
    assert_eq!(bound, [files[0].as_path(), files[2].as_path()]);
    assert_eq!(messages.len(), 1, "{messages:?}");
    assert!(messages[0].contains("b.ini"), "{messages:?}");
    let root = f.world.root().to_str().unwrap();
    assert!(!messages[0].contains(root), "{messages:?}");
    let lines = thread_log();
    assert!(
        lines
            .iter()
            .any(|l| l.contains("EACCES") && l.contains("stream-a")),
        "{lines:?}"
    );
    assert!(lines.iter().all(|l| !l.contains(root)), "{lines:?}");
    // The other functions answer for that file alone.
    let e = own::ensure_copy(&f.ctx, &scope, &game, &files[1]).unwrap_err();
    assert_eq!(e.code, Code::OwnFailed, "{e}");
    f.no_path(&e);
    let st = own::state(&f.ctx, &scope, &game);
    assert!(st[0].live() && !st[1].live() && st[2].live(), "{st:?}");
}

#[test]
fn test_a_failed_copy_is_one_files_message_and_the_start_goes_on() {
    covers!("F-GAC-09", "R-GAM-17");
    let f = fix();
    let files = [
        f.folder.join("a.ini"),
        f.folder.join("b.ini"),
        f.folder.join("c.ini"),
    ];
    for file in &files {
        fs::write(file, "x").unwrap();
    }
    let names: Vec<&str> = files.iter().map(|p| p.to_str().unwrap()).collect();
    let mounts = [format!("{}:rw", f.folder.display())];
    let (scope, game) = with_game(&f, &mounts, &names);
    thread_log();
    // A copy writes five steps (create, write, sync, rename, sync folder):
    // the sixth is the first step of the second file's copy.
    fsx::failpoint::arm(6);
    let result = own::binds(&f.ctx, &scope, std::slice::from_ref(&game));
    fsx::failpoint::disarm();
    let (binds, messages) = result.unwrap();
    let bound: Vec<&Path> = binds.iter().map(|b| b.host.as_path()).collect();
    assert_eq!(bound, [files[0].as_path(), files[2].as_path()]);
    assert_eq!(messages.len(), 1, "{messages:?}");
    assert!(messages[0].contains("b.ini"), "{messages:?}");
    let lines = thread_log();
    let root = f.world.root().to_str().unwrap();
    assert!(
        lines
            .iter()
            .any(|l| l.contains("stream-a") && l.contains("example-game")),
        "{lines:?}"
    );
    assert!(lines.iter().all(|l| !l.contains(root)), "{lines:?}");
    // The next start makes the copy that failed.
    let (binds, messages) = own::binds(&f.ctx, &scope, std::slice::from_ref(&game)).unwrap();
    assert_eq!((binds.len(), messages.len()), (3, 0));
}

#[test]
fn test_one_bad_manifest_under_library_rw_keeps_the_scope_and_the_binds() {
    covers!("F-GAC-09", "R-GAM-17");
    let f = fix();
    let steam = f.world.host_steam().library("lib2");
    let steamapps = steam.library_path("lib2").join("steamapps");
    // A manifest that does not parse and one whose name is no UTF-8: each
    // leaves its library in the list and the mounts as they are.
    fs::write(steamapps.join("appmanifest_4242.acf"), "\"AppState\" {").unwrap();
    let odd = std::ffi::OsStr::from_bytes(b"appmanifest_\xff.acf");
    fs::write(steamapps.join(odd), "x").unwrap();
    config::update(&f.ctx, |c: &mut Config| {
        c.sandboxes[0].library_rw = true;
        Ok(())
    })
    .unwrap();
    let cfg = config::load(&f.ctx).unwrap();
    let scope = Scope::new(&f.ctx, &cfg, &f.a).unwrap();
    fs::write(f.host(), "x").unwrap();
    let (binds, messages) = own::binds(&f.ctx, &scope, std::slice::from_ref(&f.game)).unwrap();
    assert_eq!((binds.len(), messages.len()), (1, 0), "{messages:?}");
    // A library list that does not parse names no library: the scope
    // stands, each own file is refused with the reason in the log, and the
    // start goes on.
    fs::write(
        steam.steam().join("steamapps/libraryfolders.vdf"),
        "\"libraryfolders\" {",
    )
    .unwrap();
    let scope = Scope::new(&f.ctx, &cfg, &f.a).unwrap();
    thread_log();
    let (binds, messages) = own::binds(&f.ctx, &scope, std::slice::from_ref(&f.game)).unwrap();
    assert_eq!((binds.len(), messages.len()), (0, 1), "{messages:?}");
    let lines = thread_log();
    assert!(
        lines
            .iter()
            .any(|l| l.contains("the host library list cannot be read")),
        "{lines:?}"
    );
    f.no_path(&own::read(&f.ctx, &scope, &f.game, f.host().to_str().unwrap()).unwrap_err());
}

#[test]
fn test_a_game_folder_that_cannot_be_read_under_library_rw_keeps_the_scope() {
    covers!("F-GAC-09", "R-GAM-17");
    let f = fix();
    let steam = f.world.host_steam().library("lib2");
    let steamapps = steam.library_path("lib2").join("steamapps");
    // A manifest names a game folder below a `common` nobody can search:
    // that one app cannot be looked at, its library stays in the list.
    fs::write(
        steamapps.join("appmanifest_4242.acf"),
        "\"AppState\" { \"appid\" \"4242\" \"name\" \"Demo Racer\" \"installdir\" \"Demo Racer\" }",
    )
    .unwrap();
    let common = steamapps.join("common");
    fs::create_dir_all(common.join("Demo Racer")).unwrap();
    fs::set_permissions(&common, fs::Permissions::from_mode(0o000)).unwrap();
    let _unlock = Unlock(&common);
    if fs::read_dir(&common).is_ok() {
        return; // root: the mode locks nobody out, the case cannot be built
    }
    // The case is the game folder's: the read names it unreadable and keeps
    // its library (a manifest that does not parse would read the same).
    let read = podstage_core::steam::libraries::host(&f.ctx).unwrap();
    let game_dir = |u: &&podstage_core::steam::libraries::Unreadable| {
        u.path.ends_with("steamapps/common/Demo Racer") && !u.library
    };
    assert_eq!(
        read.unreadable.iter().filter(game_dir).count(),
        1,
        "{:?}",
        read.unreadable
    );
    assert!(
        read.unreadable.iter().all(|u| !u.library),
        "{:?}",
        read.unreadable
    );
    assert!(read.folders.iter().any(|l| l.steamapps() == steamapps));
    config::update(&f.ctx, |c: &mut Config| {
        c.sandboxes[0].library_rw = true;
        Ok(())
    })
    .unwrap();
    let cfg = config::load(&f.ctx).unwrap();
    let scope = Scope::new(&f.ctx, &cfg, &f.a).unwrap();
    fs::write(f.host(), "x").unwrap();
    let (binds, messages) = own::binds(&f.ctx, &scope, std::slice::from_ref(&f.game)).unwrap();
    assert_eq!((binds.len(), messages.len()), (1, 0), "{messages:?}");
}

#[test]
fn test_own_failed_is_a_field_error_of_add_and_a_code_of_the_read_route() {
    covers!("F-GAC-09", "R-GAM-17");
    let f = fix();
    let locked = f.folder.join("locked");
    fs::create_dir_all(&locked).unwrap();
    fs::write(locked.join("b.ini"), "x").unwrap();
    let mounts = [format!("{}:rw", f.folder.display())];
    let (scope, bare) = with_game(&f, &mounts, &[]);
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    let _unlock = Unlock(&locked);
    if fs::read_dir(&locked).is_ok() {
        return; // root: the mode locks nobody out, the case cannot be built
    }
    // A folder on the way that cannot be searched (another user's home):
    // the editor's check answers on its field, never a failure of its own.
    let e = own::add(
        &f.ctx,
        &scope,
        &bare,
        locked.join("b.ini").to_str().unwrap(),
    )
    .unwrap_err();
    assert_eq!(field_keys(&e), ["path"], "{e}");
    assert!(e.detail.contains("EACCES"), "{e}");
    f.no_path(&e);
    assert!(!format!("{:?}", e.extra).contains("errno"), "{e:?}");
    // The read of a listed file behind it fails, and the route says so.
    let host = locked.join("b.ini");
    let (scope, game) = with_game(&f, &mounts, &[host.to_str().unwrap()]);
    let e = own::read(&f.ctx, &scope, &game, host.to_str().unwrap()).unwrap_err();
    assert_eq!(e.code, Code::OwnFailed, "{e}");
    let route = podstage_proto::api::ROUTES
        .iter()
        .find(|r| r.id == "games.own_read")
        .unwrap();
    assert!(route.codes.contains(&Code::OwnFailed), "{:?}", route.codes);
}

#[test]
fn test_a_failed_read_or_write_of_a_copy_is_logged_without_a_path() {
    covers!("F-GAC-09", "R-GAM-17");
    let f = fix();
    fs::write(f.host(), "x").unwrap();
    let copy = f.ensure().unwrap();
    let root = f.world.root().to_str().unwrap();
    // The copy cannot be opened.
    fs::set_permissions(&copy, fs::Permissions::from_mode(0o000)).unwrap();
    let _unlock = Unlock(&copy);
    if fs::read(&copy).is_ok() {
        return; // root: the mode locks nobody out, the case cannot be built
    }
    thread_log();
    let e = f.read().unwrap_err();
    assert_eq!(e.code, Code::OwnFailed, "{e}");
    let lines = thread_log();
    assert!(
        lines
            .iter()
            .any(|l| l.contains("stream-a") && l.contains("example-game") && l.contains("EACCES")),
        "{lines:?}"
    );
    assert!(lines.iter().all(|l| !l.contains(root)), "{lines:?}");
    // The write of the copy fails at its rename.
    fs::set_permissions(&copy, fs::Permissions::from_mode(0o644)).unwrap();
    thread_log();
    fsx::failpoint::arm(4);
    let e = f.write("y", None).unwrap_err();
    fsx::failpoint::disarm();
    assert_eq!(e.code, Code::OwnFailed, "{e}");
    let lines = thread_log();
    assert!(
        lines
            .iter()
            .any(|l| l.contains("stream-a") && l.contains("example-game")),
        "{lines:?}"
    );
    assert!(lines.iter().all(|l| !l.contains(root)), "{lines:?}");
    assert_eq!(fs::read_to_string(&copy).unwrap(), "x");
}
