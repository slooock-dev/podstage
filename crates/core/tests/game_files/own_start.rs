//! Own files: where the walk starts and what is judged on the opened path.

use std::fs;
use std::os::unix::fs::symlink;

use podstage_core::config::{self, Config};
use podstage_core::error::Error;
use podstage_core::fsx;
use podstage_core::games::own::{self, Scope};
use podstage_proto::Code;
use podstage_testkit::covers;

use super::fix::*;

#[test]
fn test_a_start_swapped_after_the_check_is_refused_on_the_opened_path() {
    covers!("F-GAC-09", "R-GAM-17", "F-GAC-07");
    // Between the folders' check and the walk to the file the start becomes
    // a link into another sandbox's HOME, to a folder or to a name that is
    // not there: both answer the one refusal.
    let f = fix();
    let shared = f.folder.join("shared");
    let host = shared.join("save.ini");
    let b_home = f.ctx.paths.data_dir.join("homes/stream-b");
    fs::create_dir_all(&b_home).unwrap();
    fs::write(b_home.join("save.ini"), "login").unwrap();
    let mounts = [format!("{}:rw", shared.display())];
    let (scope, game) = with_game(&f, &mounts, &[host.to_str().unwrap()]);
    let name = host.to_str().unwrap();
    let plant = || {
        let _ = fs::remove_file(&shared);
        let _ = fs::remove_dir_all(&shared);
        fs::create_dir_all(&shared).unwrap();
        fs::write(&host, "mine").unwrap();
    };
    plant();
    assert_eq!(own::read(&f.ctx, &scope, &game, name).unwrap().text, "mine");
    for target in [b_home.clone(), b_home.join("missing")] {
        let swap = shared.clone();
        fsx::failpoint::set_hook(move |at, _| {
            if at == "own start" && !swap.is_symlink() {
                fs::remove_dir_all(&swap).unwrap();
                symlink(&target, &swap).unwrap();
            }
        });
        let attempts: [&dyn Fn() -> Error; 4] = [
            &|| own::read(&f.ctx, &scope, &game, name).unwrap_err(),
            &|| own::write(&f.ctx, &scope, &game, name, "x", None).unwrap_err(),
            &|| own::ensure_copy(&f.ctx, &scope, &game, &host).unwrap_err(),
            &|| own::reset(&f.ctx, &scope, &game, &host).unwrap_err(),
        ];
        for attempt in attempts {
            plant();
            let e = attempt();
            assert_eq!(e.code, Code::Forbidden, "{e}");
            f.no_path(&e);
        }
        plant();
        let (binds, messages) = own::binds(&f.ctx, &scope, std::slice::from_ref(&game)).unwrap();
        assert!(binds.is_empty() && messages.len() == 1, "{messages:?}");
        assert!(messages[0].contains("may not be used"), "{messages:?}");
        fsx::failpoint::clear_hook();
    }
    assert_eq!(
        fs::read_to_string(b_home.join("save.ini")).unwrap(),
        "login"
    );
    assert!(!f.ctx.paths.own_dir().exists());
}

#[test]
fn test_a_fenced_row_answers_one_refusal_whatever_is_on_the_disk() {
    covers!("F-GAC-09", "R-GAM-17");
    let f = fix();
    let home_b = f.ctx.paths.data_dir.join("homes/stream-b");
    fs::create_dir_all(&home_b).unwrap();
    let mut seen: Vec<Vec<(Code, String)>> = Vec::new();
    for case in ["dir", "file", "missing"] {
        let row = home_b.join(case);
        match case {
            "dir" => fs::create_dir_all(&row).unwrap(),
            "file" => fs::write(&row, "x").unwrap(),
            _ => {}
        }
        let own_file = row.join("x.ini");
        let mounts = [format!("{}:rw", row.display())];
        let (scope, game) = with_game(&f, &mounts, &[own_file.to_str().unwrap()]);
        let (_, bare) = with_game(&f, &mounts, &[]);
        let name = own_file.to_str().unwrap();
        let strip = |e: Error| (e.code, e.detail);
        let added =
            own::add(&f.ctx, &scope, &bare, row.join("y.ini").to_str().unwrap()).unwrap_err();
        let state = own::state(&f.ctx, &scope, &game)[0]
            .problem
            .clone()
            .unwrap();
        seen.push(vec![
            strip(added),
            (Code::Forbidden, state),
            strip(own::read(&f.ctx, &scope, &game, name).unwrap_err()),
            strip(own::ensure_copy(&f.ctx, &scope, &game, &own_file).unwrap_err()),
            strip(own::reset(&f.ctx, &scope, &game, &own_file).unwrap_err()),
        ]);
    }
    assert!(seen.windows(2).all(|w| w[0] == w[1]), "{seen:?}");
    let first = &seen[0];
    assert_eq!(first[1].1, first[2].1);
    assert_eq!(first[2], first[3]);
    assert_eq!(first[0].1.trim_start_matches("path: "), first[2].1);
    assert_eq!(first[2].0, Code::Forbidden);
}

#[test]
fn test_a_start_that_cannot_be_opened_is_a_refusal_and_the_start_goes_on() {
    covers!("F-GAC-09", "R-GAM-17");
    let f = fix();
    let (afile, looped, good) = (
        f.folder.join("afile"),
        f.folder.join("loop"),
        f.folder.join("good"),
    );
    fs::write(&afile, "x").unwrap();
    symlink(&looped, &looped).unwrap();
    fs::create_dir_all(&good).unwrap();
    fs::write(good.join("b.ini"), "b").unwrap();
    let files = [
        afile.join("a.ini"),
        looped.join("c.ini"),
        good.join("b.ini"),
    ];
    let mounts: Vec<String> = [&afile, &looped, &good]
        .iter()
        .map(|p| format!("{}:rw", p.display()))
        .collect();
    let names: Vec<&str> = files.iter().map(|p| p.to_str().unwrap()).collect();
    let (scope, game) = with_game(&f, &mounts, &names);
    let (binds, messages) = own::binds(&f.ctx, &scope, std::slice::from_ref(&game)).unwrap();
    assert_eq!(binds.len(), 1, "{messages:?}");
    assert_eq!(binds[0].host, files[2]);
    assert_eq!(messages.len(), 2, "{messages:?}");
    let st = own::state(&f.ctx, &scope, &game);
    assert!(st[0].problem.is_some() && st[1].problem.is_some() && st[2].problem.is_none());
    let (_, bare) = with_game(&f, &mounts, &[]);
    for p in [afile.join("n.ini"), looped.join("n.ini")] {
        let e = own::add(&f.ctx, &scope, &bare, p.to_str().unwrap()).unwrap_err();
        assert_eq!(e.code, Code::Invalid, "{e}");
        f.no_path(&e);
    }
    let e = own::ensure_copy(&f.ctx, &scope, &game, &files[0]).unwrap_err();
    assert_eq!(e.code, Code::Forbidden, "{e}");
}

#[test]
fn test_library_rw_refuses_what_it_cannot_judge_and_uses_what_is_mounted() {
    covers!("F-GAC-09", "R-GAM-17");
    let f = fix();
    let steam = f.world.host_steam().library("lib2");
    let lib = steam.library_path("lib2");
    let vdf = steam.steam().join("steamapps/libraryfolders.vdf");
    // The library's `steamapps` is a link of the user's.
    let real = f.world.root().join("elsewhere/steamapps-real");
    fs::create_dir_all(real.parent().unwrap()).unwrap();
    fs::rename(lib.join("steamapps"), &real).unwrap();
    symlink(&real, lib.join("steamapps")).unwrap();
    let prefix = lib.join("steamapps/compatdata/4242");
    let own_file = prefix.join("pfx/x.ini");
    fs::create_dir_all(prefix.join("pfx")).unwrap();
    fs::write(&own_file, "real").unwrap();
    config::update(&f.ctx, |c: &mut Config| {
        c.sandboxes[0].library_rw = true;
        Ok(())
    })
    .unwrap();
    let mounts = [format!("{}:rw", prefix.display())];
    let (scope, game) = with_game(&f, &mounts, &[own_file.to_str().unwrap()]);
    assert_eq!(
        own::read(&f.ctx, &scope, &game, own_file.to_str().unwrap())
            .unwrap()
            .text,
        "real"
    );
    // A library file that does not parse: the scope stands, the own file
    // is refused by where it lies (no library can be named).
    fs::write(&vdf, "\"libraryfolders\" {").unwrap();
    let cfg = config::load(&f.ctx).unwrap();
    let scope = Scope::new(&f.ctx, &cfg, &f.a).unwrap();
    let e = own::read(&f.ctx, &scope, &game, own_file.to_str().unwrap()).unwrap_err();
    assert_eq!(e.code, Code::Forbidden, "{e}");
    f.no_path(&e);
    assert!(!e.detail.contains("vdf"), "{e}");
}

#[test]
fn test_an_own_file_written_through_a_link_in_front_of_the_outer_row_starts_there() {
    covers!("F-GAC-09", "R-GAM-17");
    let f = fix();
    let alias = f.world.root().join("alias");
    symlink(&f.folder, &alias).unwrap();
    let inner = f.folder.join("outer/inner");
    fs::create_dir_all(&inner).unwrap();
    fs::write(inner.join("settings.ini"), "mine").unwrap();
    // The game's row and the file are written through the user's link, the
    // sandbox's outer row in its resolved spelling.
    let written = alias.join("outer/inner");
    config::update(&f.ctx, |c: &mut Config| {
        c.sandboxes[0].extra_mounts = vec![format!("{}/outer:rw", f.folder.display())];
        Ok(())
    })
    .unwrap();
    let file = written.join("settings.ini");
    let (scope, game) = with_game(
        &f,
        &[format!("{}:rw", written.display())],
        &[file.to_str().unwrap()],
    );
    let name = game.own_files[0].to_str().unwrap().to_owned();
    assert_eq!(
        own::read(&f.ctx, &scope, &game, &name).unwrap().text,
        "mine"
    );
    // A game swaps the inner folder for a link: refused from the outer row.
    let elsewhere = f.outside();
    fs::write(elsewhere.join("settings.ini"), "from elsewhere").unwrap();
    fs::remove_dir_all(&inner).unwrap();
    symlink(&elsewhere, &inner).unwrap();
    let e = own::read(&f.ctx, &scope, &game, &name).unwrap_err();
    assert_eq!(e.code, Code::Forbidden, "{e}");
}

#[test]
fn test_an_own_file_naming_its_row_says_folder_not_single_file() {
    covers!("F-GAC-09", "R-GAM-17");
    let f = fix();
    let row = f.folder.join("dirrow");
    fs::create_dir_all(&row).unwrap();
    let (scope, game) = with_game(
        &f,
        &[format!("{}:rw", row.display())],
        &[row.to_str().unwrap()],
    );
    let e = own::ensure_copy(&f.ctx, &scope, &game, &row).unwrap_err();
    assert_eq!(e.code, Code::OwnRefused, "{e}");
    assert!(
        e.detail.contains("folder") && !e.detail.contains("single"),
        "{e}"
    );
}
