//! Own files: the fence, the walk below the mount rows, links.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use podstage_core::config::{self, Art, Config, RawGame};
use podstage_core::error::Error;
use podstage_core::games::art;
use podstage_core::games::model::{Game, Roots};
use podstage_core::games::own::{self, Scope};
use podstage_core::ops::fs as host_fs;
use podstage_core::run::Caller;
use podstage_proto::{Code, DeviceId};
use podstage_testkit::covers;

use crate::fix::*;
use crate::game_support::{native, sid};

#[test]
fn test_own_write_never_follows_a_link() {
    covers!("F-GAC-09", "R-GAM-17", "R-GAM-16");
    let f = fix();
    let host = f.host();
    fs::write(&host, "host text").unwrap();
    let outside = f.outside();
    let secret = outside.join("secret");

    // The copy is a link to a file elsewhere.
    let copy = f.copy(&f.a);
    fs::create_dir_all(copy.parent().unwrap()).unwrap();
    symlink(&secret, &copy).unwrap();
    for e in [
        f.write("changed", None).unwrap_err(),
        f.read().unwrap_err(),
        f.ensure().unwrap_err(),
        own::reset(&f.ctx, &f.scope, &f.game, &host).unwrap_err(),
    ] {
        assert_eq!(e.code, Code::Forbidden, "{e}");
        f.no_path(&e);
    }
    assert_eq!(fs::read_to_string(&secret).unwrap(), "secret");
    fs::remove_file(&copy).unwrap();

    // The game's copy folder is a link to a folder elsewhere.
    fs::remove_dir(copy.parent().unwrap()).unwrap();
    symlink(&outside, copy.parent().unwrap()).unwrap();
    for e in [
        f.write("changed", None).unwrap_err(),
        f.read().unwrap_err(),
        f.ensure().unwrap_err(),
    ] {
        assert_eq!(e.code, Code::Forbidden, "{e}");
        f.no_path(&e);
    }
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 1);

    // The sandbox's folder is a link: nothing is deleted through it.
    let sandbox_dir = f.ctx.paths.own_dir().join("stream-a");
    fs::remove_file(copy.parent().unwrap()).unwrap();
    fs::remove_dir(&sandbox_dir).unwrap();
    symlink(&outside, &sandbox_dir).unwrap();
    fs::create_dir_all(outside.join("example-game")).unwrap();
    fs::write(outside.join("example-game/keep"), "keep").unwrap();
    let e = own::drop_all(&f.ctx, &f.a, &f.game.id).unwrap_err();
    assert_eq!(e.code, Code::Forbidden);
    assert!(outside.join("example-game/keep").exists());
    fs::remove_file(&sandbox_dir).unwrap();

    // A link at the game's folder is removed as a link, its target stays.
    fs::create_dir_all(&sandbox_dir).unwrap();
    symlink(&outside, sandbox_dir.join("example-game")).unwrap();
    own::drop_all(&f.ctx, &f.a, &f.game.id).unwrap();
    assert!(!sandbox_dir.join("example-game").exists());
    assert!(secret.exists());

    // The host file is a link: it is never bound, copied or read.
    fs::remove_file(&host).unwrap();
    symlink(&secret, &host).unwrap();
    assert_eq!(f.read().unwrap_err().code, Code::OwnRefused);
    assert_eq!(f.ensure().unwrap_err().code, Code::OwnRefused);
    assert_eq!(f.write("changed", None).unwrap_err().code, Code::OwnRefused);
    assert!(own::state(&f.ctx, &f.scope, &f.game)[0].not_regular);
    let (binds, messages) = own::binds(&f.ctx, &f.scope, std::slice::from_ref(&f.game)).unwrap();
    assert!(binds.is_empty() && messages.len() == 1);
    assert_eq!(fs::read_to_string(&secret).unwrap(), "secret");
}

#[test]
fn test_own_host_file_below_a_planted_link_is_never_read() {
    covers!("F-GAC-09", "R-GAM-17");
    // A game writes in its shared folder and plants `cfg` as a link.
    let f = fix_with("cfg/settings.ini");
    let outside = f.outside();
    fs::write(outside.join("settings.ini"), "from elsewhere").unwrap();
    symlink(&outside, f.folder.join("cfg")).unwrap();

    let e = f.read().unwrap_err();
    assert_eq!(e.code, Code::Forbidden, "{e}");
    f.no_path(&e);
    for e in [
        f.ensure().unwrap_err(),
        f.write("changed", None).unwrap_err(),
    ] {
        assert_eq!(e.code, Code::Forbidden, "{e}");
        f.no_path(&e);
    }
    assert!(!f.copy(&f.a).exists());
    let (binds, messages) = own::binds(&f.ctx, &f.scope, std::slice::from_ref(&f.game)).unwrap();
    assert!(binds.is_empty() && messages.len() == 1);
    assert!(!messages[0].contains(f.world.root().to_str().unwrap()));
    assert_eq!(
        fs::read_to_string(outside.join("settings.ini")).unwrap(),
        "from elsewhere"
    );

    // The real folder works.
    fs::remove_file(f.folder.join("cfg")).unwrap();
    fs::create_dir(f.folder.join("cfg")).unwrap();
    fs::write(f.host(), "real").unwrap();
    assert_eq!(f.read().unwrap().text, "real");
}

#[test]
fn test_own_files_in_a_sandbox_home_are_refused() {
    covers!("F-GAC-09", "R-GAM-17");
    // A shared folder that lies inside a sandbox HOME, here by a mount.
    let f = fix();
    let home = f.ctx.paths.data_dir.join("homes/stream-b");
    fs::create_dir_all(&home).unwrap();
    fs::write(home.join("settings.ini"), "login").unwrap();
    let mut raw: RawGame = native(
        "demo-racer",
        "Demo Racer",
        &format!("{}/run.sh", home.display()),
    );
    raw.mounts = vec![format!("{}:rw", home.display())];
    raw.own_files = vec![format!("{}/settings.ini", home.display())];
    let game = Game::parse(&raw, &Roots::resolve(&f.ctx.paths)).unwrap();
    let host = game.own_files[0].clone();
    let e = own::ensure_copy(&f.ctx, &f.scope, &game, &host).unwrap_err();
    assert_eq!(e.code, Code::Forbidden, "{e}");
    assert!(!e.detail.contains("stream-b"));
    let e = own::read(&f.ctx, &f.scope, &game, host.to_str().unwrap()).unwrap_err();
    assert_eq!(e.code, Code::Forbidden);
    // A file in a read-only folder has no copy: the overlay already is its own.
    let mut ro = native(
        "sample-quest",
        "Sample Quest",
        &format!("{}/run.sh", f.folder.display()),
    );
    ro.own_files = vec![format!("{}/settings.ini", f.folder.display())];
    let ro = Game::parse(&ro, &Roots::resolve(&f.ctx.paths)).unwrap();
    let e = own::ensure_copy(&f.ctx, &f.scope, &ro, &ro.own_files[0]).unwrap_err();
    assert_eq!(e.code, Code::OwnRefused);
    assert_eq!(own::problems(&ro).len(), 1);
    assert!(own::problems(&f.game).is_empty());
}

#[test]
fn test_own_file_in_a_fenced_folder_below_a_shared_row_is_refused() {
    covers!("F-GAC-09", "R-GAM-16", "R-GAM-17");
    // stream-b's HOME lies inside the game's writable folder, and the own
    // file lies in it: the row is not fenced, the file is.
    let f = fix_with("boxes/b/save.ini");
    let b_home = f.folder.join("boxes/b");
    fs::create_dir_all(&b_home).unwrap();
    fs::write(b_home.join("save.ini"), "login").unwrap();
    config::update(&f.ctx, |c: &mut Config| {
        c.sandboxes[1].home = b_home.to_str().unwrap().to_owned();
        Ok(())
    })
    .unwrap();
    let scope = rescope(&f);
    let host = f.host();
    let name = host.to_str().unwrap();
    let errors = [
        own::read(&f.ctx, &scope, &f.game, name).unwrap_err(),
        own::write(&f.ctx, &scope, &f.game, name, "x", None).unwrap_err(),
        own::ensure_copy(&f.ctx, &scope, &f.game, &host).unwrap_err(),
        own::reset(&f.ctx, &scope, &f.game, &host).unwrap_err(),
    ];
    for e in &errors {
        assert_eq!(e.code, Code::Forbidden, "{e}");
        f.no_path(e);
    }
    let (binds, messages) = own::binds(&f.ctx, &scope, std::slice::from_ref(&f.game)).unwrap();
    assert!(binds.is_empty());
    assert_eq!(messages.len(), 1);
    assert!(!own::state(&f.ctx, &scope, &f.game)[0].live());
    assert!(
        !f.ctx.paths.own_dir().exists(),
        "nothing was copied or made"
    );
    assert_eq!(
        fs::read_to_string(b_home.join("save.ini")).unwrap(),
        "login"
    );

    // The same for a writable mount above the folder of the HOMEs.
    let g = fix();
    let homes_file = g.ctx.paths.data_dir.join("homes/stream-b/save.ini");
    fs::create_dir_all(homes_file.parent().unwrap()).unwrap();
    fs::write(&homes_file, "login").unwrap();
    let mut raw: RawGame = native(
        "demo-racer",
        "Demo Racer",
        &format!("{}/run.sh", g.folder.display()),
    );
    raw.mounts = vec![format!("{}:rw", g.ctx.paths.data_dir.display())];
    raw.own_files = vec![homes_file.to_str().unwrap().to_owned()];
    let cfg = config::load(&g.ctx).unwrap();
    let game = Game::parse(&raw, &Roots::resolve(&g.ctx.paths)).unwrap();
    let scope = Scope::new(&g.ctx, &cfg, &g.a).unwrap();
    let e = own::ensure_copy(&g.ctx, &scope, &game, &homes_file).unwrap_err();
    assert_eq!(e.code, Code::Forbidden, "{e}");
    assert!(!g.ctx.paths.own_dir().exists());
}

#[test]
fn test_nested_writable_rows_walk_from_the_outermost() {
    covers!("F-GAC-09", "R-GAM-17");
    // The game mounts `outer/inner` writable; the sandbox mounts `outer`
    // writable. A game can replace `inner` with a link inside the session.
    let f = fix_with("outer/inner/settings.ini");
    let outer = f.folder.join("outer");
    let inner = outer.join("inner");
    fs::create_dir_all(&inner).unwrap();
    fs::write(inner.join("settings.ini"), "real").unwrap();
    config::update(&f.ctx, |c: &mut Config| {
        c.games[0].mounts = vec![format!("{}:rw", inner.display())];
        c.sandboxes[0].extra_mounts = vec![format!("{}:rw", outer.display())];
        Ok(())
    })
    .unwrap();
    let scope = rescope(&f);
    let cfg = config::load(&f.ctx).unwrap();
    let game = Game::parse(&cfg.games[0], &Roots::resolve(&f.ctx.paths)).unwrap();
    let host = game.own_files[0].clone();
    let name = host.to_str().unwrap();
    assert_eq!(own::read(&f.ctx, &scope, &game, name).unwrap().text, "real");
    own::ensure_copy(&f.ctx, &scope, &game, &host).unwrap();

    let elsewhere = f.outside();
    fs::write(elsewhere.join("settings.ini"), "from elsewhere").unwrap();
    fs::remove_dir_all(&inner).unwrap();
    symlink(&elsewhere, &inner).unwrap();
    let copy = own::copy_path(&f.ctx.paths, &f.a, &game.id, &host);
    fs::remove_file(&copy).unwrap();
    for e in [
        own::read(&f.ctx, &scope, &game, name).unwrap_err(),
        own::ensure_copy(&f.ctx, &scope, &game, &host).unwrap_err(),
        own::reset(&f.ctx, &scope, &game, &host).unwrap_err(),
    ] {
        assert_eq!(e.code, Code::Forbidden, "{e}");
        f.no_path(&e);
    }
    assert!(!copy.exists());
    assert_eq!(
        fs::read_to_string(elsewhere.join("settings.ini")).unwrap(),
        "from elsewhere"
    );
}

#[test]
fn test_state_reports_a_link_on_the_way_as_a_problem() {
    covers!("F-GAM-14", "R-GAM-16");
    let f = fix_with("cfg/settings.ini");
    let outside = f.outside();
    symlink(&outside, f.folder.join("cfg")).unwrap();
    let st = own::state(&f.ctx, &f.scope, &f.game);
    assert!(!st[0].live() && st[0].problem.is_some());
    assert!(!st[0].not_regular && !st[0].desktop_missing && !st[0].copied);
    f.no_path(&Error::new(Code::Forbidden, st[0].problem.clone().unwrap()));
}

#[test]
fn test_a_shared_folder_that_is_a_link_into_a_home_is_refused() {
    covers!("F-GAC-09", "R-GAM-17", "F-GAC-07");
    // The start IS a link into another sandbox's HOME when the call runs:
    // the walk judges its target before touching it, so every function
    // refuses. A start swapped after the rows' check: own_start.rs.
    let f = fix_with("link/save.ini");
    let b_home = f.ctx.paths.data_dir.join("homes/stream-b");
    fs::create_dir_all(&b_home).unwrap();
    fs::write(b_home.join("save.ini"), "login").unwrap();
    fs::write(b_home.join("p.png"), png(b"x")).unwrap();
    symlink(&b_home, f.folder.join("link")).unwrap();
    config::update(&f.ctx, |c: &mut Config| {
        c.games[0].mounts = vec![format!("{}/link:rw", f.folder.display())];
        Ok(())
    })
    .unwrap();
    let scope = rescope(&f);
    let cfg = config::load(&f.ctx).unwrap();
    let game = Game::parse(&cfg.games[0], &Roots::resolve(&f.ctx.paths)).unwrap();
    let host = game.own_files[0].clone();
    let errors = [
        own::read(&f.ctx, &scope, &game, host.to_str().unwrap()).unwrap_err(),
        own::write(&f.ctx, &scope, &game, host.to_str().unwrap(), "x", None).unwrap_err(),
        own::ensure_copy(&f.ctx, &scope, &game, &host).unwrap_err(),
        own::reset(&f.ctx, &scope, &game, &host).unwrap_err(),
    ];
    for e in &errors {
        assert_eq!(e.code, Code::Forbidden, "{e}");
        f.no_path(e);
    }
    let (binds, messages) = own::binds(&f.ctx, &scope, std::slice::from_ref(&game)).unwrap();
    assert!(binds.is_empty() && messages.len() == 1);
    assert!(!f.ctx.paths.own_dir().exists());
    // The picture of an entry that names that link is not served.
    let reach = host_fs::reach(
        &f.ctx,
        &Caller::Device(DeviceId::parse("0a1b2c3d").unwrap()),
    )
    .unwrap();
    let held = Art {
        grid: f.folder.join("link/p.png").to_str().unwrap().to_owned(),
        ..Art::default()
    };
    let e = art::serve(&f.ctx, &held, "grid", &|p, at| {
        reach.allows_at(p, at).is_ok()
    })
    .unwrap_err();
    assert_eq!(e.code, Code::NotFound);
    // A device is given one text for a fenced folder and for a link on the way.
    let outside = f.outside();
    let g = fix_with("cfg/settings.ini");
    symlink(&outside, g.folder.join("cfg")).unwrap();
    let linked = g.read().unwrap_err();
    assert_eq!(linked.detail, errors[0].detail);
}

#[test]
fn test_library_rw_makes_every_library_a_writable_folder() {
    covers!("F-GAC-09", "R-GAM-17");
    let f = fix();
    let steam = f.world.host_steam().library("lib2");
    let lib = steam.library_path("lib2");
    let compat = lib.join("steamapps/compatdata");
    let prefix = compat.join("4242");
    let own_file = prefix.join("pfx/x.ini");
    fs::create_dir_all(prefix.join("pfx")).unwrap();
    fs::write(&own_file, "real").unwrap();
    config::update(&f.ctx, |c: &mut Config| {
        c.games[0].mounts = vec![format!("{}:rw", prefix.display())];
        c.games[0].own_files = vec![own_file.to_str().unwrap().to_owned()];
        c.sandboxes[0].library_rw = true;
        Ok(())
    })
    .unwrap();
    let cfg = config::load(&f.ctx).unwrap();
    let game = Game::parse(&cfg.games[0], &Roots::resolve(&f.ctx.paths)).unwrap();
    let name = game.own_files[0].to_str().unwrap().to_owned();
    let scope = Scope::new(&f.ctx, &cfg, &f.a).unwrap();
    assert_eq!(
        own::read(&f.ctx, &scope, &game, &name).unwrap().text,
        "real"
    );

    // A game replaces a folder between the library and the row with a link.
    let elsewhere = f.outside();
    fs::create_dir_all(elsewhere.join("4242/pfx")).unwrap();
    fs::write(elsewhere.join("4242/pfx/x.ini"), "from elsewhere").unwrap();
    fs::remove_dir_all(&compat).unwrap();
    symlink(&elsewhere, &compat).unwrap();
    for e in [
        own::read(&f.ctx, &scope, &game, &name).unwrap_err(),
        own::ensure_copy(&f.ctx, &scope, &game, &game.own_files[0]).unwrap_err(),
        own::reset(&f.ctx, &scope, &game, &game.own_files[0]).unwrap_err(),
    ] {
        assert_eq!(e.code, Code::Forbidden, "{e}");
        f.no_path(&e);
    }
    // Without library_rw only the game's row is writable in the session.
    config::update(&f.ctx, |c: &mut Config| {
        c.sandboxes[0].library_rw = false;
        Ok(())
    })
    .unwrap();
    let cfg = config::load(&f.ctx).unwrap();
    let scope = Scope::new(&f.ctx, &cfg, &f.a).unwrap();
    assert_eq!(
        own::read(&f.ctx, &scope, &game, &name).unwrap().text,
        "from elsewhere"
    );

    // Steam's folders that cannot be named stop the scope: `internal`, the
    // code every route of a scope lists; `invalid` would need fields.
    config::update(&f.ctx, |c: &mut Config| {
        c.sandboxes[0].library_rw = true;
        Ok(())
    })
    .unwrap();
    let cfg = config::load(&f.ctx).unwrap();
    let mut ctx = f.ctx.clone();
    ctx.paths.home = None;
    let e = Scope::new(&ctx, &cfg, &f.a).unwrap_err();
    assert_eq!((e.code, e.extra.get("fields")), (Code::Internal, None));
    assert_eq!(
        Scope::new(&f.ctx, &cfg, &sid("stream-c")).unwrap_err().code,
        Code::NotFound
    );
}

#[test]
fn test_an_outer_folder_written_through_a_link_is_still_the_outermost() {
    covers!("F-GAC-09", "R-GAM-17");
    let f = fix_with("outer/inner/settings.ini");
    let outer = f.folder.join("outer");
    let inner = outer.join("inner");
    fs::create_dir_all(&inner).unwrap();
    let alias = f.world.root().join("alias");
    symlink(&f.folder, &alias).unwrap();
    config::update(&f.ctx, |c: &mut Config| {
        c.games[0].mounts = vec![format!("{}:rw", inner.display())];
        c.sandboxes[0].extra_mounts = vec![format!("{}/outer:rw", alias.display())];
        Ok(())
    })
    .unwrap();
    let scope = rescope(&f);
    let cfg = config::load(&f.ctx).unwrap();
    let game = Game::parse(&cfg.games[0], &Roots::resolve(&f.ctx.paths)).unwrap();
    let elsewhere = f.outside();
    fs::write(elsewhere.join("settings.ini"), "from elsewhere").unwrap();
    fs::remove_dir_all(&inner).unwrap();
    symlink(&elsewhere, &inner).unwrap();
    let e = own::read(&f.ctx, &scope, &game, game.own_files[0].to_str().unwrap()).unwrap_err();
    assert_eq!(e.code, Code::Forbidden, "{e}");
    let e = own::ensure_copy(&f.ctx, &scope, &game, &game.own_files[0]).unwrap_err();
    assert_eq!(e.code, Code::Forbidden, "{e}");
}

#[test]
fn test_own_files_in_the_programs_folders_are_refused_games_stay() {
    covers!("F-GAC-09", "R-GAM-17");
    let f = fix();
    let data = f.ctx.paths.data_dir.clone();
    let config_dir = f.ctx.paths.config_dir.clone();
    let runtime_dir = f.ctx.paths.runtime_dir.clone().unwrap();
    let reachable = data.join("games/demo-racer/prefix/user.ini");
    let refused = [
        data.join("saves/example-game/s.ini"),
        data.join("own/stream-a/example-game/o.ini"),
        data.join("state/s.ini"),
        data.join("art/a.ini"),
        data.join("runtime/r.ini"),
        data.join("locks/l.ini"),
        data.join("setup/s.ini"),
        data.join("top.ini"),
        config_dir.join("podstage.ini"),
        runtime_dir.join("podstage-sessions/stream-a/r.ini"),
        runtime_dir.join("podstage-api/a.ini"),
    ];
    for p in refused.iter().chain([&reachable]) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, "x").unwrap();
    }
    let cfg = config::load(&f.ctx).unwrap();
    let scope = Scope::new(&f.ctx, &cfg, &f.a).unwrap();
    let game_of = |files: &[&PathBuf], mount: &Path| {
        let mut raw = native(
            "demo-racer",
            "Demo Racer",
            &format!("{}/run.sh", f.folder.display()),
        );
        raw.mounts = vec![format!("{}:rw", mount.display())];
        raw.own_files = files
            .iter()
            .map(|p| p.to_str().unwrap().to_owned())
            .collect();
        Game::parse(&raw, &Roots::resolve(&f.ctx.paths)).unwrap()
    };
    for p in &refused {
        let mount = [&config_dir, &runtime_dir]
            .into_iter()
            .find(|dir| p.starts_with(dir))
            .unwrap_or(&data);
        let game = game_of(&[p], mount);
        let e = own::ensure_copy(&f.ctx, &scope, &game, p).unwrap_err();
        assert_eq!(e.code, Code::Forbidden, "{}: {e}", p.display());
    }
    let game = game_of(&[&reachable], &data);
    own::ensure_copy(&f.ctx, &scope, &game, &reachable).unwrap();
}

#[test]
fn test_a_shared_folder_that_is_a_single_file_says_so() {
    covers!("F-GAC-09", "R-GAM-17");
    let f = fix();
    fs::write(f.host(), "x").unwrap();
    config::update(&f.ctx, |c: &mut Config| {
        c.games[0].mounts = vec![format!("{}:rw", f.host().display())];
        Ok(())
    })
    .unwrap();
    let scope = rescope(&f);
    let cfg = config::load(&f.ctx).unwrap();
    let game = Game::parse(&cfg.games[0], &Roots::resolve(&f.ctx.paths)).unwrap();
    let e = own::ensure_copy(&f.ctx, &scope, &game, &f.host()).unwrap_err();
    assert_eq!(e.code, Code::OwnRefused);
    assert!(e.detail.contains("single file"), "{e}");
}

#[test]
fn test_add_and_state_give_one_text_for_a_home_a_link_and_a_program_folder() {
    covers!("F-GAC-09", "R-GAM-17");
    let f = fix();
    let data = f.ctx.paths.data_dir.clone();
    let home = data.join("homes/stream-b/x.ini");
    let saves = data.join("saves/x.ini");
    fs::create_dir_all(home.parent().unwrap()).unwrap();
    fs::create_dir_all(saves.parent().unwrap()).unwrap();
    let linked = f.folder.join("cfg");
    symlink(f.outside(), &linked).unwrap();
    let mounts = vec![
        format!("{}:rw", data.display()),
        format!("{}:rw", f.folder.display()),
    ];
    let mut texts = std::collections::BTreeSet::new();
    thread_log();
    for p in [home, saves, linked.join("x.ini")] {
        let (scope, game) = with_game(&f, &mounts, &[p.to_str().unwrap()]);
        let (_, bare) = with_game(&f, &mounts, &[]);
        let e = own::add(&f.ctx, &scope, &bare, p.to_str().unwrap()).unwrap_err();
        f.no_path(&e);
        texts.insert(e.detail.trim_start_matches("path: ").to_owned());
        thread_log();
        let st = own::state(&f.ctx, &scope, &game);
        assert!(thread_log().is_empty(), "state is polled and logs nothing");
        let problem = st[0].problem.clone().unwrap();
        f.no_path(&Error::new(Code::Forbidden, problem.clone()));
        texts.insert(problem);
    }
    assert_eq!(texts.len(), 1, "{texts:?}");
    assert!(!texts.iter().any(|t| t.contains("HOME")), "{texts:?}");
}

#[test]
fn test_a_refusal_logs_its_reason_without_a_path() {
    covers!("F-GAC-09", "R-GAM-17");
    let f = fix();
    let data = f.ctx.paths.data_dir.clone();
    let home = data.join("homes/stream-b/secret-name.ini");
    let saves = data.join("saves/secret-name.ini");
    fs::create_dir_all(home.parent().unwrap()).unwrap();
    fs::create_dir_all(saves.parent().unwrap()).unwrap();
    let linked = f.folder.join("cfg");
    symlink(f.outside(), &linked).unwrap();
    config::update(&f.ctx, |c: &mut Config| {
        c.games[0].mounts = vec![
            format!("{}:rw", data.display()),
            format!("{}:rw", f.folder.display()),
        ];
        Ok(())
    })
    .unwrap();
    let scope = rescope(&f);
    let cfg = config::load(&f.ctx).unwrap();
    let game = Game::parse(&cfg.games[0], &Roots::resolve(&f.ctx.paths)).unwrap();
    thread_log();
    for (p, reason) in [
        (&home, "sandbox HOME"),
        (&saves, "program folder"),
        (
            &linked.join("secret-name.ini"),
            "link below the shared folder",
        ),
    ] {
        own::add(&f.ctx, &scope, &game, p.to_str().unwrap()).unwrap_err();
        let lines = thread_log();
        assert_eq!(lines.len(), 1, "{lines:?}");
        let line = &lines[0];
        assert!(line.contains(reason), "{line}");
        assert!(
            line.contains("stream-a") && line.contains("example-game"),
            "{line}"
        );
        let root = f.world.root().to_str().unwrap();
        assert!(
            !line.contains(root) && !line.contains("secret-name"),
            "{line}"
        );
    }
}
