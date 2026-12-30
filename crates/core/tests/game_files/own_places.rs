//! Own files: the walk follows no link below a folder any session writes
//! (`games::places`), not only the folders of the scope's own sandbox.

use std::fs;
use std::os::unix::fs::symlink;

use podstage_core::config::{self, Config};
use podstage_core::games::model::{Game, Roots};
use podstage_core::games::own;
use podstage_proto::Code;
use podstage_testkit::covers;

use super::fix::*;

/// `stream-b` writes the folder that holds the game's folder: its session
/// can swap the game's folder for a link, and `stream-a`'s own file is
/// then not read through it. Without that mount the link is the user's.
#[test]
fn test_own_file_below_a_link_another_sandbox_planted_is_refused() {
    covers!("F-GAC-09", "R-GAM-17", "R-GAM-19");
    let f = fix();
    let games = f.folder.parent().unwrap().to_path_buf();
    config::update(&f.ctx, |c: &mut Config| {
        c.sandboxes[1].extra_mounts = vec![format!("{}:rw", games.display())];
        Ok(())
    })
    .unwrap();
    fs::write(f.host(), "real").unwrap();
    let name = f.host().to_str().unwrap().to_owned();
    let scope = rescope(&f);
    assert_eq!(
        own::read(&f.ctx, &scope, &f.game, &name).unwrap().text,
        "real"
    );

    let elsewhere = f.outside();
    fs::write(elsewhere.join("settings.ini"), "from elsewhere").unwrap();
    fs::remove_dir_all(&f.folder).unwrap();
    symlink(&elsewhere, &f.folder).unwrap();
    let scope = rescope(&f);
    thread_log();
    for e in [
        own::read(&f.ctx, &scope, &f.game, &name).unwrap_err(),
        own::ensure_copy(&f.ctx, &scope, &f.game, &f.host()).unwrap_err(),
        own::reset(&f.ctx, &scope, &f.game, &f.host()).unwrap_err(),
    ] {
        assert_eq!(e.code, Code::Forbidden, "{e}");
        f.no_path(&e);
    }
    let lines = thread_log();
    assert!(
        lines
            .iter()
            .any(|l| l.contains("link below the shared folder")),
        "{lines:?}"
    );

    config::update(&f.ctx, |c: &mut Config| {
        c.sandboxes[1].extra_mounts.clear();
        Ok(())
    })
    .unwrap();
    let scope = rescope(&f);
    assert_eq!(
        own::read(&f.ctx, &scope, &f.game, &name).unwrap().text,
        "from elsewhere"
    );
}

/// A host library `stream-b` writes under `library_rw` that cannot be
/// read: no walk sees a link planted below it. `stream-a`'s own file there
/// is refused by where it lies, with the reason in the log; its own file
/// elsewhere is read.
#[test]
fn test_own_file_below_an_unreadable_library_is_refused_others_go_on() {
    covers!("F-GAC-09", "R-GAM-17", "R-GAM-19");
    let f = fix();
    let steam = f.world.host_steam().library("lib2");
    let looped = f.world.root().join("lib-loop");
    symlink(&looped, &looped).unwrap();
    let entries: String = [steam.library_path("lib2"), looped.clone()]
        .iter()
        .enumerate()
        .map(|(i, p)| {
            format!(
                "\t\"{i}\"\n\t{{\n\t\t\"path\"\t\t{:?}\n\t}}\n",
                p.to_str().unwrap()
            )
        })
        .collect();
    fs::write(
        steam.steam().join("steamapps/libraryfolders.vdf"),
        format!("\"libraryfolders\"\n{{\n{entries}}}\n"),
    )
    .unwrap();
    let prefix = looped.join("steamapps/compatdata/4242");
    let below = prefix.join("pfx/x.ini");
    config::update(&f.ctx, |c: &mut Config| {
        c.sandboxes[1].library_rw = true;
        c.games[0].mounts.push(format!("{}:rw", prefix.display()));
        c.games[0]
            .own_files
            .push(below.to_str().unwrap().to_owned());
        Ok(())
    })
    .unwrap();
    let cfg = config::load(&f.ctx).unwrap();
    let game = Game::parse(&cfg.games[0], &Roots::resolve(&f.ctx.paths)).unwrap();
    let scope = rescope(&f);
    thread_log();
    let e = own::read(&f.ctx, &scope, &game, below.to_str().unwrap()).unwrap_err();
    assert_eq!(e.code, Code::Forbidden, "{e}");
    f.no_path(&e);
    let lines = thread_log();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].contains("below a host library that cannot be read"),
        "{lines:?}"
    );
    fs::write(f.host(), "real").unwrap();
    let name = f.host().to_str().unwrap().to_owned();
    assert_eq!(
        own::read(&f.ctx, &scope, &game, &name).unwrap().text,
        "real"
    );

    // Under `library_rw` on `stream-a` too: the scope stands.
    config::update(&f.ctx, |c: &mut Config| {
        c.sandboxes[0].library_rw = true;
        Ok(())
    })
    .unwrap();
    let scope = rescope(&f);
    let e = own::read(&f.ctx, &scope, &game, below.to_str().unwrap()).unwrap_err();
    assert_eq!(e.code, Code::Forbidden, "{e}");
    assert_eq!(
        own::read(&f.ctx, &scope, &game, &name).unwrap().text,
        "real"
    );
}
