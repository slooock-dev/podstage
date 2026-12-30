//! Own copies: made once, text limits, links.

use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};

use podstage_core::config::{self, Config};
use podstage_core::games::model::{self, Game, Roots};
use podstage_core::games::own::{self, Scope};
use podstage_proto::Code;
use podstage_proto::api::OwnSource;
use podstage_proto::api::limits::OWN_TEXT_BYTES_MAX;
use podstage_testkit::covers;

use super::fix::*;
use crate::game_support::{id, native, sid};

#[test]
fn test_own_copy_made_once_and_never_refreshed() {
    covers!("F-GAM-14", "R-GAM-16", "T-GAM-25");
    let f = fix();
    let host = f.host();
    fs::write(&host, "one").unwrap();
    fs::set_permissions(&host, fs::Permissions::from_mode(0o640)).unwrap();

    let before = own::state(&f.ctx, &f.scope, &f.game);
    assert_eq!(before.len(), 1);
    assert!(!before[0].copied && !before[0].desktop_missing && before[0].live());

    let copy = f.ensure().unwrap();
    assert_eq!(copy, f.copy(&f.a));
    assert!(copy.starts_with(f.ctx.paths.own_dir().join("stream-a/example-game")));
    assert_eq!(fs::read_to_string(&copy).unwrap(), "one");
    assert_eq!(
        fs::metadata(&copy).unwrap().permissions().mode() & 0o777,
        0o640
    );
    assert_eq!(
        fs::metadata(&copy).unwrap().modified().unwrap(),
        fs::metadata(&host).unwrap().modified().unwrap()
    );
    assert!(own::state(&f.ctx, &f.scope, &f.game)[0].copied);

    // The host file changes, the copy keeps the sandbox's version, in the
    // same inode.
    let inode = fs::metadata(&copy).unwrap().ino();
    fs::write(&host, "two").unwrap();
    assert_eq!(f.ensure().unwrap(), copy);
    assert_eq!(fs::read_to_string(&copy).unwrap(), "one");
    assert_eq!(fs::metadata(&copy).unwrap().ino(), inode);

    // Reset copies again, as a new file; another sandbox has its own copy.
    own::reset(&f.ctx, &f.scope, &f.game, &host).unwrap();
    assert_eq!(fs::read_to_string(&copy).unwrap(), "two");
    assert_ne!(fs::metadata(&copy).unwrap().ino(), inode);
    let scope_b = Scope::new(&f.ctx, &config::load(&f.ctx).unwrap(), &f.b).unwrap();
    let b = own::ensure_copy(&f.ctx, &scope_b, &f.game, &host).unwrap();
    assert_ne!(b, copy);
    fs::write(&b, "b's own").unwrap();

    // A file the game does not list is not copied.
    let e = own::ensure_copy(&f.ctx, &f.scope, &f.game, &f.folder.join("other.ini"));
    assert_eq!(e.unwrap_err().code, Code::NotFound);

    // The binds: the copy over the host file; a missing file gets none and
    // keeps its copy; a link or a folder at the path is never bound.
    let games = [f.game.clone()];
    let (binds, messages) = own::binds(&f.ctx, &f.scope, &games).unwrap();
    assert_eq!(binds.len(), 1);
    assert_eq!(
        (binds[0].copy.as_path(), binds[0].host.as_path()),
        (copy.as_path(), host.as_path())
    );
    assert!(messages.is_empty());
    fs::remove_file(&host).unwrap();
    let (binds, messages) = own::binds(&f.ctx, &f.scope, &games).unwrap();
    assert!(binds.is_empty() && copy.exists());
    assert_eq!(messages.len(), 1);
    assert!(
        messages[0].contains("settings.ini")
            && !messages[0].contains(f.world.root().to_str().unwrap())
    );
    assert!(own::state(&f.ctx, &f.scope, &f.game)[0].desktop_missing);
    fs::create_dir(&host).unwrap();
    let (binds, messages) = own::binds(&f.ctx, &f.scope, &games).unwrap();
    assert!(binds.is_empty() && messages.len() == 1);
    assert!(own::state(&f.ctx, &f.scope, &f.game)[0].not_regular);

    // Dropping a game's copies takes one sandbox's only.
    own::drop_all(&f.ctx, &f.a, &f.game.id).unwrap();
    assert!(!copy.exists() && b.exists());
    own::drop_all(&f.ctx, &f.a, &f.game.id).unwrap();
}

#[test]
fn test_own_write_limits() {
    covers!("F-GAC-09", "R-GAM-17");
    let f = fix();
    let host = f.host();
    fs::write(&host, "host text").unwrap();
    fs::set_permissions(&host, fs::Permissions::from_mode(0o600)).unwrap();

    // Before a copy the host file is read, and reading makes nothing.
    let r = f.read().unwrap();
    assert_eq!(
        (r.text.as_str(), r.size, r.source, r.newline),
        ("host text", 9, OwnSource::Desktop, "\n")
    );
    assert!(!f.copy(&f.a).exists());

    // The cap is 500 KiB: the cap itself passes, one byte more does not.
    assert_eq!(OWN_TEXT_BYTES_MAX, 500 * 1024);
    let max = "a".repeat(OWN_TEXT_BYTES_MAX as usize);
    f.write(&max, None).unwrap();
    let r = f.read().unwrap();
    assert_eq!((r.size, r.source), (OWN_TEXT_BYTES_MAX, OwnSource::Copy));
    // A first copy takes the host file's permissions; the host file stays.
    assert_eq!(
        fs::metadata(f.copy(&f.a)).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(fs::read_to_string(&host).unwrap(), "host text");
    let e = f.write(&format!("{max}a"), None).unwrap_err();
    assert_eq!(e.code, Code::TooLarge, "{e}");
    assert_eq!(f.read().unwrap().size, OWN_TEXT_BYTES_MAX);
    // The cap counts the bytes after the line breaks are converted.
    let lines = "\n".repeat(OWN_TEXT_BYTES_MAX as usize / 2 + 1);
    assert_eq!(
        f.write(&lines, Some("\r\n")).unwrap_err().code,
        Code::TooLarge
    );

    // Control characters: tab and the line breaks pass, the rest of the
    // ASCII controls do not; DEL does, as in the reference.
    for bad in [
        "a\0b", "a\u{1}b", "a\u{8}b", "a\u{b}b", "a\u{c}b", "a\u{e}b", "a\u{1f}b",
    ] {
        let e = f.write(bad, None).unwrap_err();
        assert_eq!(field_keys(&e), ["text"], "{bad:?}");
    }
    f.write("tab\there\r\nnext\u{7f}\n", None).unwrap();
    assert_eq!(f.read().unwrap().text, "tab\there\r\nnext\u{7f}\n");
    assert_eq!(
        field_keys(&f.write("x", Some("crlf")).unwrap_err()),
        ["newline"]
    );

    // Line breaks are turned into the file's, nothing is changed without.
    f.write("a\nb\r\nc\rd", Some("\r\n")).unwrap();
    assert_eq!(fs::read(f.copy(&f.a)).unwrap(), b"a\r\nb\r\nc\r\nd");
    assert_eq!(f.read().unwrap().newline, "\r\n");
    f.write("a\nb\r\nc\rd", Some("\r")).unwrap();
    assert_eq!(fs::read(f.copy(&f.a)).unwrap(), b"a\rb\rc\rd");
    assert_eq!(f.read().unwrap().newline, "\r");
    f.write("a\nb\r\nc\rd", None).unwrap();
    assert_eq!(fs::read(f.copy(&f.a)).unwrap(), b"a\nb\r\nc\rd");
    assert_eq!(f.read().unwrap().newline, "\r\n");

    // A copy that is no UTF-8 text, or too large, is refused when read.
    let copy = f.copy(&f.a);
    for bytes in [&b"\xff\xfe"[..], b"nul\0byte", b"bell\x07"] {
        fs::write(&copy, bytes).unwrap();
        assert_eq!(f.read().unwrap_err().code, Code::NotText);
    }
    fs::write(&copy, vec![b'a'; OWN_TEXT_BYTES_MAX as usize + 1]).unwrap();
    assert_eq!(f.read().unwrap_err().code, Code::TooLarge);

    // Which file: unlisted and malformed paths, a host file gone.
    let stranger = own::read(&f.ctx, &f.scope, &f.game, "/srv/games/other.ini");
    assert_eq!(stranger.unwrap_err().code, Code::NotFound);
    let relative = own::read(&f.ctx, &f.scope, &f.game, "settings.ini");
    assert_eq!(relative.unwrap_err().code, Code::Invalid);
    fs::remove_file(&copy).unwrap();
    fs::remove_file(&host).unwrap();
    assert_eq!(f.read().unwrap_err().code, Code::OwnRefused);
    assert_eq!(f.write("x", None).unwrap_err().code, Code::OwnRefused);
}

#[test]
fn test_second_spelling_is_the_same_copy() {
    covers!("R-GAM-16", "F-GAM-14", "T-GAM-25");
    let f = fix();
    let real = f.world.root().join("home");
    let link = f.world.root().join("home-link");
    symlink(&real, &link).unwrap();
    let roots = Roots {
        home: Some(link.clone()),
        host_home: Some(real.clone()),
        games_dir: f.ctx.paths.games_dir(),
        locks_dir: f.ctx.paths.locks_dir(),
    };
    let spellings = [
        format!("{}/games/example/settings.ini", link.display()),
        format!("{}/games/example/settings.ini", real.display()),
        format!("{}/games/other/../example/./settings.ini", link.display()),
        "~/games/example/settings.ini".to_owned(),
        "${HOST_HOME}/games/example/settings.ini".to_owned(),
    ];
    let paths: Vec<PathBuf> = spellings
        .iter()
        .map(|s| model::own_path(s, &roots).unwrap())
        .collect();
    assert!(paths.iter().all(|p| *p == paths[0]), "{paths:?}");
    assert_eq!(paths[0], real.join("games/example/settings.ini"));
    let copies: Vec<PathBuf> = paths
        .iter()
        .map(|p| own::copy_path(&f.ctx.paths, &f.a, &f.game.id, p))
        .collect();
    assert!(copies.iter().all(|c| *c == copies[0]));

    // The entry keeps one spelling, and a caller's any spelling reaches it.
    let mut raw = native(
        "demo-racer",
        "Demo Racer",
        &format!("{}/games/example/run.sh", real.display()),
    );
    raw.mounts = vec![format!("{}/games/example:rw", real.display())];
    raw.own_files = vec![spellings[0].clone()];
    let game = Game::parse(&raw, &roots).unwrap();
    assert_eq!(game.own_files, [paths[0].clone()]);
    fs::write(f.host(), "text").unwrap();
    for spelling in &spellings {
        // The world's own roots know the home `world/home`, not the link.
        if spelling.contains("home-link") {
            continue;
        }
        let r = own::read(&f.ctx, &f.scope, &f.game, spelling).unwrap();
        assert_eq!(r.host, f.host(), "{spelling}");
    }
    assert!(own::read(&f.ctx, &f.scope, &f.game, "").is_err());
}

#[test]
fn test_own_copy_name_formula() {
    covers!("R-GAM-16", "F-GAM-14");
    // sha1 of the path, the first 12 hex digits, a dash, the file name.
    for (path, name) in [
        (
            "/srv/games/example/settings.ini",
            "e1d8813d5851-settings.ini",
        ),
        (
            "/home/player/Games/Demo Racer/user.cfg",
            "aff26eadee12-user.cfg",
        ),
        (
            "/srv/games/example/a/settings.ini",
            "2d7d37091206-settings.ini",
        ),
    ] {
        assert_eq!(own::copy_name(Path::new(path)), name);
    }
    let paths = podstage_core::paths::Paths::under(Path::new("/scratch"));
    assert_eq!(
        own::copy_path(
            &paths,
            &sid("stream-a"),
            &id("example-game"),
            Path::new("/srv/games/example/settings.ini")
        ),
        Path::new("/scratch/data/own/stream-a/example-game/e1d8813d5851-settings.ini")
    );
}
#[test]
fn test_a_gone_host_file_makes_no_copy_folder() {
    covers!("F-GAC-09", "R-GAM-17");
    let f = fix();
    let name = f.host().to_str().unwrap().to_owned();
    assert_eq!(f.write("x", None).unwrap_err().code, Code::OwnRefused);
    assert_eq!(f.ensure().unwrap_err().code, Code::OwnRefused);
    assert_eq!(
        own::reset(&f.ctx, &f.scope, &f.game, &f.host())
            .unwrap_err()
            .code,
        Code::OwnRefused
    );
    assert!(own::read(&f.ctx, &f.scope, &f.game, &name).is_err());
    assert!(!f.ctx.paths.own_dir().exists());
}

#[test]
fn test_add_checks_the_line_and_writes_nothing() {
    covers!("F-GAC-09", "R-GAM-16");
    let f = fix();
    let other = f.folder.join("other.ini");
    fs::write(&other, "x").unwrap();
    let added = own::add(&f.ctx, &f.scope, &f.game, other.to_str().unwrap()).unwrap();
    assert_eq!(added.line, "~/games/example/other.ini");
    assert_eq!(added.host, other);
    // Any spelling gives the same line; the file need not exist yet.
    let again = own::add(&f.ctx, &f.scope, &f.game, "~/games/example/./new.ini").unwrap();
    assert_eq!(again.line, "~/games/example/new.ini");

    let refused = |path: &str| own::add(&f.ctx, &f.scope, &f.game, path).unwrap_err();
    for path in [
        f.host().to_str().unwrap(),
        "/srv/games/elsewhere.ini",
        "relative.ini",
        "",
    ] {
        assert_eq!(field_keys(&refused(path)), ["path"], "{path:?}");
    }
    // A folder, a link, a file in a read-only row, a fenced folder.
    fs::create_dir(f.folder.join("dir.ini")).unwrap();
    symlink(&other, f.folder.join("link.ini")).unwrap();
    assert_eq!(
        field_keys(&refused(f.folder.join("dir.ini").to_str().unwrap())),
        ["path"]
    );
    assert_eq!(
        field_keys(&refused(f.folder.join("link.ini").to_str().unwrap())),
        ["path"]
    );
    let b_home = f.folder.join("boxes/b");
    fs::create_dir_all(&b_home).unwrap();
    config::update(&f.ctx, |c: &mut Config| {
        c.sandboxes[1].home = b_home.to_str().unwrap().to_owned();
        Ok(())
    })
    .unwrap();
    let scope = rescope(&f);
    let e = own::add(
        &f.ctx,
        &scope,
        &f.game,
        b_home.join("save.ini").to_str().unwrap(),
    )
    .unwrap_err();
    assert_eq!(field_keys(&e), ["path"]);
    f.no_path(&e);
    assert!(!f.ctx.paths.own_dir().exists());
}

#[test]
fn test_one_own_copy_is_dropped_alone() {
    covers!("F-GAM-14", "R-GAM-16", "T-GAM-25");
    let f = fix();
    fs::write(f.host(), "text").unwrap();
    let copy = f.ensure().unwrap();
    let neighbour = copy.with_file_name(own::copy_name(Path::new("/srv/games/example/b.ini")));
    fs::write(&neighbour, "keep").unwrap();
    assert!(own::drop_one(&f.ctx, &f.a, &f.game.id, &f.host()).unwrap());
    assert!(!copy.exists() && neighbour.exists() && f.host().exists());
    assert!(!own::drop_one(&f.ctx, &f.a, &f.game.id, &f.host()).unwrap());
    // A link at the copy goes as a link.
    let outside = f.outside();
    symlink(outside.join("secret"), &copy).unwrap();
    assert!(own::drop_one(&f.ctx, &f.a, &f.game.id, &f.host()).unwrap());
    assert!(outside.join("secret").exists());
    // No folder, no error.
    assert!(!own::drop_one(&f.ctx, &f.b, &f.game.id, &f.host()).unwrap());
}
