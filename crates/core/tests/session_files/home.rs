//! The files below the sandbox HOME besides the games list: the stubs, the
//! staged binary and the art copies, each reached beneath the HOME with no
//! link followed.

use std::fs;
use std::io::Read;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;
use std::process::Command;

use podstage_core::config::SANDBOX_HOME;
use podstage_core::games::model::{Reason, stub_path};
use podstage_core::runner::STAGED;
use podstage_core::session::files;
use podstage_testkit::covers;

use crate::fix::{STARTED, exists, fix, gid, ino, mode, names, sid};
use crate::game_support::native;
use crate::scene::put;

#[test]
fn test_stub_text_and_mode() {
    covers!("F-GAM-09");
    let f = fix();
    f.set(f.three(), |_| {});
    let games = f.games(&[]);
    f.write(&games);
    for id in ["example-game", "demo-racer", "sample-quest"] {
        // Where the shortcut's Exe points, below the host's HOME.
        let in_session = stub_path(&gid(id));
        let rel = in_session.strip_prefix(SANDBOX_HOME).unwrap();
        let stub = f.home().join(rel);
        assert_eq!(mode(&stub), 0o755, "{id}");
        assert_eq!(
            fs::read_to_string(&stub).unwrap(),
            format!("#!/bin/sh\nexec {SANDBOX_HOME}/{STAGED} game-run {id} \"$@\"\n"),
        );
    }
    // A stub whose mode was changed gets 0755 again, its text unchanged.
    let stub = f.own().join("launchers/demo-racer.sh");
    fs::set_permissions(&stub, fs::Permissions::from_mode(0o644)).unwrap();
    f.write(&games);
    assert_eq!(mode(&stub), 0o755);
}

#[test]
fn test_stale_stubs_removed() {
    covers!("F-GAM-09");
    let f = fix();
    f.set(f.three(), |_| {});
    let launchers = f.own().join("launchers");
    put(&launchers.join("stale.sh"), b"#!/bin/sh\n");
    put(&launchers.join("example-game-wrap.sh"), b"#!/bin/sh\n");
    put(&launchers.join("notes.txt"), b"kept\n");
    put(&f.root().join("outside.sh"), b"#!/bin/sh\n");
    symlink(f.root().join("outside.sh"), launchers.join("linked.sh")).unwrap();

    // Demo Racer is left out of this start: no stub for it.
    f.write(&f.games(&[("demo-racer", Reason::OnDesktop)]));

    assert_eq!(
        names(&launchers),
        ["example-game.sh", "notes.txt", "sample-quest.sh"]
    );
    // The link went as a link: its target is untouched.
    assert_eq!(
        fs::read(f.root().join("outside.sh")).unwrap(),
        b"#!/bin/sh\n"
    );
}

#[test]
fn test_binary_written_only_when_different() {
    covers!("F-GAM-09");
    let f = fix();
    f.set(Vec::new(), |_| {});
    let games = f.games(&[]);
    let staged = f.staged();
    assert_eq!(staged, f.own().join("bin/podstage"));
    f.write(&games);
    assert_eq!(fs::read(&staged).unwrap(), fs::read(f.exe()).unwrap());
    assert_eq!(mode(&staged), 0o755);
    let first = ino(&staged);

    f.write(&games);
    assert_eq!(ino(&staged), first, "same bytes: not written again");

    put(&f.exe(), b"\x7fELF second build");
    f.write(&games);
    assert_ne!(ino(&staged), first);
    assert_eq!(fs::read(&staged).unwrap(), b"\x7fELF second build");
    assert_eq!(
        names(&f.own().join("bin")),
        ["podstage"],
        "no temp file left"
    );
}

#[test]
fn test_binary_swap_is_a_rename() {
    covers!("F-GAM-09");
    let f = fix();
    f.set(Vec::new(), |_| {});
    let games = f.games(&[]);
    f.write(&games);
    let staged = f.staged();
    // A running copy: its file stays open while the next start writes.
    let mut running = fs::File::open(&staged).unwrap();
    let old = ino(&staged);

    put(&f.exe(), b"\x7fELF second build");
    f.write(&games);

    let mut seen = Vec::new();
    running.read_to_end(&mut seen).unwrap();
    assert_eq!(
        seen, b"\x7fELF first build",
        "the running copy keeps its inode"
    );
    assert_ne!(ino(&staged), old);
    assert_eq!(fs::read(&staged).unwrap(), b"\x7fELF second build");
}

#[test]
fn test_a_temp_copy_left_by_a_kill_goes_with_the_next_stage() {
    covers!("F-GAM-09");
    let f = fix();
    f.set(Vec::new(), |_| {});
    let games = f.games(&[]);
    put(&f.own().join("bin/podstage.tmp"), b"\x7fELF cut short");
    f.write(&games);
    assert_eq!(fs::read(f.staged()).unwrap(), b"\x7fELF first build");
    assert_eq!(names(&f.own().join("bin")), ["podstage"]);
    // A staged file of another length is replaced without reading it.
    put(&f.staged(), b"\x7fELF a longer file the session wrote");
    fs::set_permissions(f.staged(), fs::Permissions::from_mode(0o755)).unwrap();
    f.write(&games);
    assert_eq!(fs::read(f.staged()).unwrap(), b"\x7fELF first build");
}

#[test]
fn test_no_running_program_refuses() {
    covers!("F-GAM-09");
    let mut f = fix();
    f.set(Vec::new(), |_| {});
    let games = f.games(&[]);
    f.s.w.ctx.paths.exe = None;
    let e = files::write(f.ctx(), &f.cfg(), &sid("stream-a"), &games, STARTED).unwrap_err();
    assert_eq!(e.code, podstage_proto::Code::Internal, "{e}");
    assert!(!exists(&f.staged()));
}

#[test]
fn test_a_link_below_the_home_is_never_followed() {
    covers!("F-GAM-09");
    let f = fix();
    let racer = f.folder("games/Demo Racer");
    f.set(
        vec![native(
            "demo-racer",
            "Demo Racer",
            racer.join("racer.sh").to_str().unwrap(),
        )],
        |_| {},
    );
    let games = f.games(&[]);
    // A game in the session made `.local/share` a link out of the HOME.
    let outside = f.folder("elsewhere");
    fs::create_dir_all(f.home().join(".local")).unwrap();
    symlink(&outside, f.home().join(".local/share")).unwrap();

    assert!(files::write(f.ctx(), &f.cfg(), &sid("stream-a"), &games, STARTED).is_err());
    assert!(names(&outside).is_empty(), "{:?}", names(&outside));
}

#[test]
fn test_art_copies_follow_the_entries() {
    covers!("F-GAM-09");
    let f = fix();
    let racer = f.folder("games/Demo Racer");
    let art = f.folder("pictures");
    put(&art.join("grid.png"), b"\x89PNG\r\n\x1a\ngrid");
    put(&art.join("hero.jpg"), b"\xff\xd8\xffhero");
    put(&art.join("logo.gif"), b"GIF89a");
    let mut game = native(
        "demo-racer",
        "Demo Racer",
        racer.join("racer.sh").to_str().unwrap(),
    );
    game.art.grid = art.join("grid.png").to_str().unwrap().to_owned();
    game.art.hero = art.join("hero.jpg").to_str().unwrap().to_owned();
    game.art.logo = art.join("logo.gif").to_str().unwrap().to_owned();
    game.art.icon = art.join("missing.png").to_str().unwrap().to_owned();
    f.set(vec![game], |_| {});
    let copies = f.own().join("art");
    put(&copies.join("old-grid.png"), b"old");

    let lines = f.write(&f.games(&[]));
    assert!(lines.is_empty(), "{lines:?}");
    assert_eq!(
        names(&copies),
        ["demo-racer-grid.png", "demo-racer-hero.jpg"]
    );
    let manifest = crate::fix::json(&f.own().join("games.json"));
    assert_eq!(
        manifest["games"][0]["art"],
        serde_json::json!({"grid": "art/demo-racer-grid.png", "hero": "art/demo-racer-hero.jpg"})
    );
    let grid = copies.join("demo-racer-grid.png");
    let first = ino(&grid);
    f.write(&f.games(&[]));
    assert_eq!(ino(&grid), first, "same bytes: not copied again");

    // A picture that cannot be read: one line, the start goes on.
    fs::set_permissions(art.join("grid.png"), fs::Permissions::from_mode(0o000)).unwrap();
    let readable = fs::File::open(art.join("grid.png")).is_ok();
    let lines = f.write(&f.games(&[]));
    fs::set_permissions(art.join("grid.png"), fs::Permissions::from_mode(0o644)).unwrap();
    if !readable {
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].starts_with("Demo Racer: picture "), "{lines:?}");
        assert!(lines[0].contains(" not copied: "), "{lines:?}");
    }
}

/// Bytes that start as a PNG picture does.
const PNG: &[u8] = b"\x89PNG\r\n\x1a\npicture";

fn text_of(path: &Path) -> String {
    path.to_str().unwrap().to_owned()
}

#[test]
fn test_art_copy_takes_only_pictures() {
    covers!("F-GAM-09");
    let f = fix();
    // The game's folder is writable in the session: a game puts a link, a
    // fifo or any bytes under the name an art value holds.
    let racer = f.folder("games/Demo Racer");
    let secret = f.folder("keys").join("id_key");
    put(&secret, b"PRIVATE KEY");
    symlink(&secret, racer.join("grid.png")).unwrap();
    let fifo = racer.join("wide.png");
    assert!(
        Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success()
    );
    put(&racer.join("hero.png"), b"not a picture");
    // A picture in the sandbox HOME is the session's to swap at any time.
    let in_home = f.home().join("Pictures/logo.png");
    put(&in_home, PNG);
    // A link to a picture outside every fence is followed.
    let pictures = f.folder("pictures");
    put(&pictures.join("icon.png"), PNG);
    symlink(pictures.join("icon.png"), racer.join("icon.png")).unwrap();
    let mut game = native(
        "demo-racer",
        "Demo Racer",
        &text_of(&racer.join("racer.sh")),
    );
    game.art.grid = text_of(&racer.join("grid.png"));
    game.art.wide = text_of(&fifo);
    game.art.hero = text_of(&racer.join("hero.png"));
    game.art.logo = text_of(&in_home);
    game.art.icon = text_of(&racer.join("icon.png"));
    f.set(vec![game], |_| {});

    let lines = f.write(&f.games(&[]));
    let copies = f.own().join("art");
    assert_eq!(names(&copies), ["demo-racer-icon.png"]);
    assert_eq!(fs::read(copies.join("demo-racer-icon.png")).unwrap(), PNG);
    let wanted = [
        racer.join("grid.png"),
        fifo.clone(),
        racer.join("hero.png"),
        in_home.clone(),
    ];
    assert_eq!(lines.len(), wanted.len(), "{lines:?}");
    for (line, src) in lines.iter().zip(&wanted) {
        let head = format!("Demo Racer: picture {} not copied: ", src.display());
        assert!(line.starts_with(&head), "{line}");
    }
    let manifest = crate::fix::json(&f.own().join("games.json"));
    assert_eq!(
        manifest["games"][0]["art"],
        serde_json::json!({"icon": "art/demo-racer-icon.png"})
    );
    assert_eq!(fs::read(&secret).unwrap(), b"PRIVATE KEY");
}
