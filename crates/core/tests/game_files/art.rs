//! Artwork: uploads, stored names, expiry.

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;
use std::time::Duration;

use podstage_core::config::Art;
use podstage_core::fsx::Place;
use podstage_core::games::art;
use podstage_core::ops::fs as host_fs;
use podstage_core::run::Caller;
use podstage_proto::Code;
use podstage_proto::api::limits::ART_BYTES_MAX;
use podstage_testkit::covers;

use crate::fix::*;
use crate::game_support::{id, native};

#[test]
fn test_upload_type_by_magic_bytes_and_size_limits() {
    covers!("F-GAC-07", "R-GAM-18");
    let f = fix();
    let game = id("example-game");
    let staged = f.art_dir().join("_shared/staged");

    let p = art::stage(&f.ctx, &game, "grid", &png(b"one")).unwrap();
    assert_eq!(p, staged.join("example-game-grid.png"));
    assert_eq!(fs::read(&p).unwrap(), png(b"one"));
    assert_eq!(
        fs::metadata(&p).unwrap().permissions().mode() & 0o777,
        0o644
    );

    // The bytes decide, and a picture of the other type replaces the first.
    let jpg = art::stage(&f.ctx, &game, "grid", &[JPEG, b"two"].concat()).unwrap();
    assert_eq!(jpg, staged.join("example-game-grid.jpg"));
    assert!(!p.exists());

    // Not a PNG or JPEG picture, whatever else it looks like.
    for data in [
        &b"GIF89a....."[..],
        b"<html></html>",
        b"\x89PNG",
        b"\xff\xd8",
    ] {
        let e = art::stage(&f.ctx, &game, "grid", data).unwrap_err();
        assert_eq!(e.code, Code::UnsupportedType, "{e}");
    }
    assert_eq!(
        art::stage(&f.ctx, &game, "grid", b"").unwrap_err().code,
        Code::Invalid
    );
    let e = art::stage(&f.ctx, &game, "banner", &png(b"x")).unwrap_err();
    assert_eq!(field_keys(&e), ["slot"]);
    assert_eq!(art::slots(), ["grid", "wide", "hero", "logo", "icon"]);

    // 1 byte is too short for a picture, the cap itself is accepted, one
    // byte more is not.
    let mut full = png(b"");
    full.resize(ART_BYTES_MAX as usize, 0);
    art::stage(&f.ctx, &game, "hero", &full).unwrap();
    full.push(0);
    let e = art::stage(&f.ctx, &game, "logo", &full).unwrap_err();
    assert_eq!(e.code, Code::TooLarge);
    assert!(!staged.join("example-game-logo.png").exists());
}

#[test]
fn test_stored_name_carries_the_hash() {
    covers!("F-GAC-07", "R-GAM-18", "T-GAM-33");
    let f = fix();
    let game = id("example-game");
    let shared = f.art_dir().join("_shared");

    let data = png(b"cover");
    let staged = art::stage(&f.ctx, &game, "grid", &data).unwrap();
    let held = Art {
        grid: staged.to_str().unwrap().to_owned(),
        icon: "/srv/art/icon.png".to_owned(),
        ..Art::default()
    };
    let stored = art::store(&f.ctx, &game, &held).unwrap();
    let want = shared.join(format!("example-game-grid-{}.png", hash12(&data)));
    assert_eq!(stored.grid, want.to_str().unwrap());
    assert_eq!(stored.icon, "/srv/art/icon.png");
    assert_eq!(fs::read(&want).unwrap(), data);
    // The staged upload stays until its own expiry or a discard.
    assert!(staged.exists());

    // The same content stores under the same name; other content under
    // another, and the first stays for the entry that still names it.
    assert_eq!(art::store(&f.ctx, &game, &held).unwrap(), stored);
    let more = png(b"cover 2");
    let staged2 = art::stage(&f.ctx, &game, "grid", &more).unwrap();
    let held2 = Art {
        grid: staged2.to_str().unwrap().to_owned(),
        ..Art::default()
    };
    let stored2 = art::store(&f.ctx, &game, &held2).unwrap();
    assert_ne!(stored2.grid, stored.grid);
    assert!(want.exists());

    // Another game's staged upload, or another slot's own, is a field error.
    let other = art::stage(&f.ctx, &id("demo-racer"), "hero", &png(b"x")).unwrap();
    let wrong = Art {
        hero: other.to_str().unwrap().to_owned(),
        wide: staged2.to_str().unwrap().to_owned(),
        ..Art::default()
    };
    let e = art::store(&f.ctx, &game, &wrong).unwrap_err();
    assert_eq!(field_keys(&e), ["art.hero", "art.wide"]);
    // A staged path whose file is gone is a field error as well.
    art::discard(&f.ctx, &game).unwrap();
    let e = art::store(&f.ctx, &game, &held2).unwrap_err();
    assert_eq!(field_keys(&e), ["art.grid"]);

    // Sweeping deletes what no entry names any more, and only stored pictures.
    let outside = f.world.root().join("elsewhere.png");
    fs::write(&outside, "x").unwrap();
    let before = [
        stored.clone(),
        Art {
            icon: outside.to_str().unwrap().to_owned(),
            hero: other.to_str().unwrap().to_owned(),
            ..Art::default()
        },
    ];
    let mut kept = native("demo-racer", "Demo Racer", "/srv/games/racer/run.sh");
    kept.art = stored2.clone();
    assert_eq!(art::sweep(&f.ctx, &before, &[kept]).unwrap(), 1);
    assert!(!want.exists());
    assert!(Path::new(&stored2.grid).exists());
    assert!(outside.exists());
    assert!(other.exists());
}

#[test]
fn test_staged_files_expire() {
    covers!("F-GAC-07", "R-GAM-18");
    let f = fix();
    let game = id("example-game");
    let staged_dir = f.art_dir().join("_shared/staged");

    let grid = art::stage(&f.ctx, &game, "grid", &png(b"1")).unwrap();
    let hero = art::stage(&f.ctx, &game, "hero", &png(b"2")).unwrap();
    f.world.advance(Duration::from_secs(24 * 3600 - 60));
    assert_eq!(art::prune_staged(&f.ctx).unwrap(), 0);
    let logo = art::stage(&f.ctx, &game, "logo", &png(b"3")).unwrap();
    assert!(grid.exists() && hero.exists() && logo.exists());

    // A link in the staged folder is neither followed nor deleted, and
    // neither is a folder of the artwork folder that is a link.
    let outside = f.outside();
    fs::write(outside.join("old.png"), "old").unwrap();
    symlink(outside.join("old.png"), staged_dir.join("link.png")).unwrap();
    fs::create_dir_all(outside.join("staged")).unwrap();
    fs::write(outside.join("staged/old.png"), "old").unwrap();
    symlink(&outside, f.art_dir().join("other")).unwrap();

    f.world.advance(Duration::from_secs(120));
    assert_eq!(art::prune_staged(&f.ctx).unwrap(), 2);
    assert!(!grid.exists() && !hero.exists());
    assert!(logo.exists());
    assert!(staged_dir.join("link.png").is_symlink());
    assert!(outside.join("old.png").exists());
    assert!(outside.join("staged/old.png").exists());

    // An upload prunes first: the old logo goes with the next stage.
    f.world.advance(Duration::from_secs(24 * 3600));
    art::stage(&f.ctx, &game, "icon", &png(b"4")).unwrap();
    assert!(!logo.exists());
}

#[test]
fn test_staging_never_writes_through_a_link() {
    covers!("F-GAC-07", "R-GAM-18");
    let f = fix();
    let game = id("example-game");
    let outside = f.outside();
    let staged = f.art_dir().join("_shared/staged");
    art::stage(&f.ctx, &game, "grid", &png(b"1")).unwrap();

    // The staging folder is a link.
    fs::remove_dir_all(&staged).unwrap();
    symlink(&outside, &staged).unwrap();
    let e = art::stage(&f.ctx, &game, "grid", &png(b"2")).unwrap_err();
    assert_eq!(e.code, Code::Forbidden, "{e}");
    f.no_path(&e);
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 1);

    // The shared folder is a link.
    fs::remove_file(&staged).unwrap();
    let shared = f.art_dir().join("_shared");
    fs::remove_dir_all(&shared).unwrap();
    symlink(&outside, &shared).unwrap();
    let e = art::stage(&f.ctx, &game, "grid", &png(b"3")).unwrap_err();
    assert_eq!(e.code, Code::Forbidden, "{e}");
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 1);

    // A link where the staged file goes is replaced, not written through.
    fs::remove_file(&shared).unwrap();
    art::stage(&f.ctx, &game, "grid", &png(b"4")).unwrap();
    let file = staged.join("example-game-grid.png");
    fs::remove_file(&file).unwrap();
    symlink(outside.join("secret"), &file).unwrap();
    art::stage(&f.ctx, &game, "grid", &png(b"5")).unwrap();
    assert_eq!(
        fs::read_to_string(outside.join("secret")).unwrap(),
        "secret"
    );
    assert!(!file.is_symlink());
}

#[test]
fn test_serve_answers_a_stored_picture() {
    covers!("F-GAC-07", "R-GAM-18");
    let f = fix();
    // The home is the world's root, so data and config lie inside a browse
    // root: only the program-folder rule can refuse a picture there.
    let mut browse = f.ctx.clone();
    browse.paths.home = Some(f.world.root().to_owned());
    assert_eq!(
        host_fs::roots(&browse, &Caller::Local).unwrap(),
        [f.world.root().to_owned()]
    );
    // The rule of a picture, whoever asks: the local caller's roots, one
    // refusal text.
    let reach = host_fs::listing_reach(&browse, &podstage_core::config::load(&browse).unwrap());
    let allows = |p: &Path, at: Place| reach.allows_at(p, at).is_ok();
    let pics = f.world.root().join("home/pics");
    fs::create_dir_all(&pics).unwrap();
    let serve = |path: &Path| {
        let held = Art {
            grid: path.to_str().unwrap().to_owned(),
            ..Art::default()
        };
        art::serve(&f.ctx, &held, "grid", &allows)
    };

    // The bytes decide the type, whatever the name says; `.jpeg` and any case pass.
    fs::write(pics.join("a.png"), png(b"one")).unwrap();
    let a = serve(&pics.join("a.png")).unwrap();
    assert_eq!(
        (a.mime, a.data.as_slice()),
        ("image/png", png(b"one").as_slice())
    );
    fs::write(pics.join("b.PNG"), [JPEG, b"x"].concat()).unwrap();
    assert_eq!(serve(&pics.join("b.PNG")).unwrap().mime, "image/jpeg");
    fs::write(pics.join("c.jpeg"), [JPEG, b"x"].concat()).unwrap();
    assert_eq!(serve(&pics.join("c.jpeg")).unwrap().mime, "image/jpeg");
    // The ETag is stable and changes with the file.
    let etag = a.etag.clone();
    assert!(etag.starts_with('"') && etag.ends_with('"'));
    assert_eq!(serve(&pics.join("a.png")).unwrap().etag, etag);
    fs::write(pics.join("a.png"), png(b"longer than before")).unwrap();
    assert_ne!(serve(&pics.join("a.png")).unwrap().etag, etag);

    // Everything else is `not_found`, with one text.
    fs::write(pics.join("d.png"), "text").unwrap();
    fs::write(pics.join("e.gif"), png(b"x")).unwrap();
    let outside_dir = tempfile::tempdir().unwrap();
    let outside = outside_dir.path().canonicalize().unwrap();
    fs::write(outside.join("o.png"), png(b"x")).unwrap();
    symlink(outside.join("o.png"), pics.join("f.png")).unwrap();
    symlink(&outside, pics.join("dir")).unwrap();
    let mut big = png(b"");
    big.resize(
        podstage_proto::api::limits::BODY_IMAGE_BYTES as usize + 1,
        0,
    );
    fs::write(pics.join("big.png"), big).unwrap();
    let homes_pic = f.ctx.paths.data_dir.join("homes/stream-a/p.png");
    fs::create_dir_all(homes_pic.parent().unwrap()).unwrap();
    fs::write(&homes_pic, png(b"x")).unwrap();
    // The program's own folders are no pictures to serve: another sandbox's
    // own copy, a save vault.
    let data = &f.ctx.paths.data_dir;
    let private = [
        data.join("own/stream-b/example-game/p.png"),
        data.join("saves/example-game/p.png"),
        f.ctx.paths.config_dir.join("p.png"),
    ];
    for p in &private {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, png(b"x")).unwrap();
    }
    let mut texts = std::collections::BTreeSet::new();
    for path in private.into_iter().chain([
        pics.join("d.png"),
        pics.join("e.gif"),
        pics.join("f.png"),
        pics.join("dir/o.png"),
        pics.join("big.png"),
        pics.join("missing.png"),
        outside.join("o.png"),
        homes_pic,
    ]) {
        let e = serve(&path).unwrap_err();
        assert_eq!(e.code, Code::NotFound, "{}: {e}", path.display());
        f.no_path(&e);
        texts.insert(e.detail);
    }
    assert_eq!(texts.len(), 1);
    // No picture stored, an unknown slot.
    let none = art::serve(&f.ctx, &Art::default(), "grid", &allows).unwrap_err();
    assert_eq!(none.code, Code::NotFound);
    let e = art::serve(&f.ctx, &Art::default(), "banner", &allows).unwrap_err();
    assert_eq!(field_keys(&e), ["slot"]);

    // A stored upload below the artwork folder is served though it is no root.
    let staged = art::stage(&f.ctx, &id("example-game"), "grid", &png(b"cover")).unwrap();
    let stored = art::store(
        &f.ctx,
        &id("example-game"),
        &Art {
            grid: staged.to_str().unwrap().to_owned(),
            ..Art::default()
        },
    )
    .unwrap();
    let served = art::serve(&f.ctx, &stored, "grid", &allows).unwrap();
    assert_eq!(served.data, png(b"cover"));
}

#[test]
fn test_staged_path_second_spelling_is_the_same_upload() {
    covers!("F-GAC-07", "R-GAM-18");
    let f = fix();
    let game = id("example-game");
    let staged = art::stage(&f.ctx, &game, "grid", &png(b"cover")).unwrap();
    // The data folder spelled through a link and through `..`.
    let alias = f.world.root().join("alias");
    symlink(f.world.root().join("data"), &alias).unwrap();
    let spelled = alias.join("art/_shared/../_shared/staged/example-game-grid.png");
    assert_ne!(spelled, staged);
    let held = Art {
        grid: spelled.to_str().unwrap().to_owned(),
        ..Art::default()
    };
    let stored = art::store(&f.ctx, &game, &held).unwrap();
    assert!(
        stored
            .grid
            .ends_with(&format!("example-game-grid-{}.png", hash12(&png(b"cover"))))
    );
    // Another game's upload in a second spelling is still refused.
    let other = art::stage(&f.ctx, &id("demo-racer"), "hero", &png(b"x")).unwrap();
    let spelled = alias
        .join("art/_shared/staged/")
        .join(other.file_name().unwrap());
    let wrong = Art {
        hero: spelled.to_str().unwrap().to_owned(),
        ..Art::default()
    };
    assert_eq!(
        field_keys(&art::store(&f.ctx, &game, &wrong).unwrap_err()),
        ["art.hero"]
    );
    // `_shared` is the folder of stored pictures, never a game id.
    assert!(podstage_proto::GameId::parse("_shared").is_err());
}
