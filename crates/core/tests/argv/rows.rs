//! The folder rows and binds `gather` mounts, leaves out or refuses: a
//! source that is not on the host, a path `-v` cannot spell, a system
//! path, a drive below `/run/media`, the program's own folders.

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};

use podstage_core::games::model::{self, Game, Roots};
use podstage_core::games::mounts::Cause;
use podstage_core::podman::argv::{self, Bind, Mount, Parts};
use podstage_core::saves::plan;
use podstage_proto::Code;
use podstage_testkit::covers;

use crate::scene::{
    Scene, dests, dir, joined, left, library, mounts, put, scene, scene_with, sid, values,
};

/// The scene's config with `entries` before its own extra mounts.
fn with_extra(s: &Scene, entries: &[&str]) {
    let quoted: Vec<String> = entries.iter().map(|e| format!("{e:?}, ")).collect();
    let text = s.w.file_text().replace(
        "extra_mounts = [",
        &format!("extra_mounts = [{}", quoted.concat()),
    );
    s.config(text.trim_start_matches("schema = 1\n"));
}

fn sorted(mut list: Vec<(PathBuf, Cause)>) -> Vec<(PathBuf, Cause)> {
    list.sort_by(|a, b| a.0.cmp(&b.0));
    list
}

#[test]
fn test_missing_mount_source_refuses_instead_of_letting_podman_create_it() {
    covers!("R-RUN-20");
    // An extra mount of the sandbox that is gone.
    let s = scene("amd");
    fs::remove_dir(s.root().join("launchers/tool")).unwrap();
    let e = s.refused(Parts::default());
    assert_eq!(e.code, Code::NotFound, "{e}");
    assert!(e.detail.contains("launchers/tool"), "{e}");
    assert!(!s.root().join("launchers/tool").exists(), "nothing created");

    // A game folder, a bind source, the HOME.
    let s = scene("amd");
    let mut parts = s.parts();
    parts.mounts[0].path = s.root().join("games/Sample Quest");
    assert_eq!(s.refused(parts).code, Code::NotFound);
    let mut parts = s.parts();
    parts.binds[1].host = s.root().join("home/.config/demo-racer/gone");
    assert_eq!(s.refused(parts).code, Code::NotFound);
    fs::remove_dir(s.w.homes().join("stream-a")).unwrap();
    assert_eq!(s.refused(s.parts()).code, Code::NotFound);
    assert!(!s.w.homes().join("stream-a").exists());

    // The share dir, like every other source of a -v.
    let s = scene("amd");
    let share = s.w.ctx.paths.share_dir(&sid("stream-a"));
    fs::remove_dir(&share).unwrap();
    let e = s.refused(s.parts());
    assert_eq!(e.code, Code::NotFound, "{e}");
    assert!(e.detail.contains(share.to_str().unwrap()), "{e}");
    assert!(!share.exists());

    // A file where a folder is needed.
    let s = scene("amd");
    let mut parts = s.parts();
    let file = s.root().join("games/not-a-folder");
    put(&file, b"");
    parts.mounts[0].path = file;
    assert_eq!(s.refused(parts).code, Code::NotFound);
}

#[test]
fn test_path_with_colon_is_left_out_with_a_reason() {
    covers!("R-RUN-20", "F-RUN-01");
    let s = scene("amd");
    let colon = dir(&s.root().join("games/Demo: Racer"));
    let comma = dir(&s.root().join("games/a,b/Sample Quest"));
    let mut parts = s.parts();
    parts.mounts.push(Mount {
        path: colon.clone(),
        writable: false,
    });
    // A `,` in the parent's name reaches the overlay's upperdir option.
    parts.mounts.push(Mount {
        path: comma.clone(),
        writable: false,
    });
    // An overlay's own path is its lowerdir option: podman 6.2.1 fails
    // the start on `-v 'Game, The:Game, The:O,upperdir=..'` (crun: mount
    // of the merged folder, Invalid argument).
    let own_name = dir(&s.root().join("games/e,f"));
    parts.mounts.push(Mount {
        path: own_name.clone(),
        writable: false,
    });
    // As a writable bind a folder has no option to break: a `,` in its
    // parent's name or its own passes.
    let rw = dir(&s.root().join("games/c,d/Example Game"));
    let rw_own = dir(&s.root().join("games/g,h"));
    for path in [&rw, &rw_own] {
        parts.mounts.push(Mount {
            path: path.clone(),
            writable: true,
        });
    }
    let spec = s.stream(parts);
    assert_eq!(
        sorted(left(&spec)),
        sorted(vec![
            (colon.clone(), Cause::Unspellable),
            (comma.clone(), Cause::Unspellable),
            (own_name.clone(), Cause::Unspellable),
        ])
    );
    assert!(Cause::Unspellable.detail().contains("overlay"));
    let args = argv::args(&spec);
    let text = joined(&args);
    assert!(!text.contains("Demo: Racer"), "{text}");
    assert!(!text.contains("a,b"), "{text}");
    assert!(!text.contains("e,f"), "{text}");
    for path in [&rw, &rw_own] {
        assert!(values(&args, "-v").contains(&format!("{0}:{0}", path.display())));
    }

    // An extra mount with `:` in its path is left out the same way,
    // whatever the path starts with; the start goes on.
    let s = scene("amd");
    let colon = dir(&s.root().join("games/x:y"));
    with_extra(
        &s,
        &["~/x:y", "~/x:y:rw", &format!("{}:rw", colon.display())],
    );
    let spec = s.stream(Parts::default());
    let home_xy = s.w.user().join("x:y");
    assert_eq!(
        sorted(left(&spec)),
        sorted(vec![
            (home_xy.clone(), Cause::Unspellable),
            (home_xy, Cause::Unspellable),
            (colon, Cause::Unspellable),
        ])
    );
    assert!(!joined(&argv::args(&spec)).contains("x:y"));

    // A bind and the HOME are no rows to leave out: the start is refused.
    // A `,` in the HOME reaches no option and passes.
    let mut parts = s.parts();
    parts.binds[1].dest = "/run/podstage-saves/a:b".into();
    assert_eq!(s.refused(parts).code, Code::Invalid);
    let s = scene_with("amd", "home = \"stream:a\"\n");
    dir(&s.w.homes().join("stream:a"));
    let e = s.refused(Parts::default());
    assert_eq!(e.code, Code::Invalid, "{e}");
    let s = scene_with("amd", "home = \"stream,a\"\n");
    let home = dir(&s.w.homes().join("stream,a"));
    let args = argv::args(&s.stream(Parts::default()));
    assert!(values(&args, "-v").contains(&format!("{}:/home/player", home.display())));
}

#[test]
fn test_system_path_in_extra_mounts_is_left_out() {
    covers!("R-RUN-20");
    let s = scene("amd");
    with_extra(&s, &["/etc/../usr/share"]);
    let spec = s.stream(Parts::default());
    assert_eq!(
        left(&spec),
        [(PathBuf::from("/usr/share"), Cause::HidesSystem)]
    );
    assert!(
        !dests(&argv::args(&spec))
            .iter()
            .any(|d| d.starts_with("/usr"))
    );
}

/// udisks mounts a second drive or an SD card at `/run/media/<user>/<label>`:
/// user data, mounted like any other folder. `/run/media` itself and the
/// rest of `/run` stay system paths. The host of the test has no such
/// drive: a row below it passes every rule and is then refused as not on
/// this host, where a system path would have been left out
/// (`argv::gather`'s unit tests mount the three kinds of row there).
#[test]
fn test_drive_below_run_media_is_user_data() {
    covers!("R-RUN-20", "F-GAM-05");
    let system = ["/run/media", "/run/user/1000/x", "/run/podstage/x"];
    let want: Vec<(PathBuf, Cause)> = system
        .iter()
        .map(|p| (PathBuf::from(p), Cause::HidesSystem))
        .collect();
    let s = scene("amd");
    with_extra(&s, &system);
    assert_eq!(
        sorted(left(&s.stream(Parts::default()))),
        sorted(want.clone())
    );
    let s = scene("amd");
    let rows: Vec<(&Path, bool)> = system.iter().map(|p| (Path::new(*p), true)).collect();
    assert_eq!(sorted(left(&s.stream(mounts(&rows)))), sorted(want));

    let drive = Path::new("/run/media/player_one/disk");
    for (extra, game) in [(true, false), (false, true)] {
        let s = scene("amd");
        let row = drive.join("Games");
        if extra {
            with_extra(&s, &[row.to_str().unwrap()]);
        }
        let parts = if game {
            mounts(&[(&row, false)])
        } else {
            Parts::default()
        };
        let e = s.refused(parts);
        assert_eq!(e.code, Code::NotFound, "{e}");
        assert!(e.detail.contains("/run/media/player_one/disk/Games"), "{e}");
    }
}

/// No row and no bind source is, holds or lies in the config folder or
/// the data folder's `setup` and `state`: a record there decides which file
/// a unit starts. A link spelled elsewhere counts by its target.
#[test]
fn test_own_folders_are_never_mounted() {
    covers!("R-RUN-20");
    let probe = scene("amd");
    let data = probe.w.data();
    let state = data.join("state");
    let config = probe.w.ctx.paths.config_dir.clone();
    // Each row, and the guarded folder it meets first.
    let own: Vec<(PathBuf, PathBuf)> = vec![
        (config.clone(), config.clone()),
        (config.join("x"), config.clone()),
        (data.join("setup"), data.join("setup")),
        (state.join("sessions"), state.clone()),
        (data.clone(), data.join("setup")),
        (probe.root().join("srv/to-state"), state.clone()),
    ];
    let at = |s: &Scene, p: &Path| s.root().join(p.strip_prefix(probe.root()).unwrap());
    for (i, (row, folder)) in own.iter().enumerate() {
        for (writable, extra) in [(false, false), (true, false), (true, true)] {
            let s = scene("amd");
            let row = s.root().join(row.strip_prefix(probe.root()).unwrap());
            dir(&s.w.data().join("setup"));
            dir(&s.w.data().join("state/sessions"));
            dir(&s.w.ctx.paths.config_dir.join("x"));
            fs::create_dir_all(s.root().join("srv")).unwrap();
            symlink(s.w.data().join("state"), s.root().join("srv/to-state")).unwrap();
            let parts = if extra {
                with_extra(&s, &[&format!("{}:rw", row.display())]);
                Parts::default()
            } else {
                mounts(&[(&row, writable)])
            };
            let spec = s.stream(parts);
            let cause = Cause::OwnFolder(at(&s, folder));
            assert_eq!(left(&spec), [(row.clone(), cause)], "{i}");
        }
    }
    let cause = Cause::OwnFolder(state.clone());
    assert!(cause.detail().contains(state.to_str().unwrap()));

    // A library of the desktop Steam in the state folder.
    let s = scene("amd");
    let lib = library(&s.w.data().join("state/lib"));
    let other = s.root().join("lib-a");
    s.w.desktop_steam(&[&other, lib.parent().unwrap()]);
    let spec = s.stream(Parts::default());
    let cause = Cause::OwnFolder(s.w.data().join("state"));
    assert_eq!(left(&spec), [(lib, cause)]);

    // A folder of the data folder that is neither (a shared prefix) is
    // mounted.
    let shared = dir(&s.w.data().join("games/sample-quest"));
    let args = argv::args(&s.stream(mounts(&[(&shared, true)])));
    assert!(values(&args, "-v").contains(&format!("{0}:{0}", shared.display())));

    // A bind source there refuses the start.
    for host in [
        "config/podstage.toml",
        "data/state/x",
        "data/setup",
        "srv/to-state/x",
    ] {
        let s = scene("amd");
        put(&s.w.data().join("state/x"), b"");
        dir(&s.w.data().join("setup"));
        fs::create_dir_all(s.root().join("srv")).unwrap();
        symlink(s.w.data().join("state"), s.root().join("srv/to-state")).unwrap();
        let mut parts = s.parts();
        parts.binds.push(Bind {
            host: s.root().join(host),
            dest: "/run/podstage-saves/x".into(),
            read_only: true,
        });
        let e = s.refused(parts);
        assert_eq!(e.code, Code::Invalid, "{host}: {e}");
    }
}

/// A library the host cannot read, and a compat tools folder it cannot
/// read, are left out with the reason: read as gone, a game of it would
/// look uninstalled; mounted, it would fail the start. A link that points
/// at itself cannot be resolved by anyone.
#[test]
fn test_unreadable_library_is_left_out_with_its_reason() {
    covers!("R-RUN-20");
    let s = scene("amd");
    let looped = s.root().join("lib-loop");
    symlink(&looped, &looped).unwrap();
    s.w.desktop_steam(&[&s.root().join("lib-a"), &looped]);
    let tools = s.w.user().join(".local/share/Steam/compatibilitytools.d");
    fs::remove_dir(&tools).unwrap();
    symlink(&tools, &tools).unwrap();
    let spec = s.stream(Parts::default());
    let got: Vec<&Path> = spec.left_out.iter().map(|l| l.path.as_path()).collect();
    assert_eq!(
        got,
        [looped.as_path(), tools.as_path()],
        "{:?}",
        spec.left_out
    );
    for l in &spec.left_out {
        let Cause::Unreadable(why) = &l.cause else {
            panic!("{l:?}");
        };
        assert!(!why.is_empty());
        assert!(l.cause.detail().contains(why.as_str()));
    }
    assert!(!joined(&argv::args(&spec)).contains("lib-loop"));
    assert_eq!(spec.libraries.len(), 2, "the root and lib-a stay");

    // Under `library_rw` too: the start goes on without it. A host write
    // below it is refused (the links tests).
    let s = scene_with("amd", "library_rw = true\n");
    let looped = s.root().join("lib-loop");
    symlink(&looped, &looped).unwrap();
    s.w.desktop_steam(&[&s.root().join("lib-a"), &looped]);
    let spec = s.stream(Parts::default());
    let got: Vec<&Path> = spec.left_out.iter().map(|l| l.path.as_path()).collect();
    assert_eq!(got, [looped.as_path()], "{:?}", spec.left_out);
    assert!(
        matches!(spec.left_out[0].cause, Cause::Unreadable(_)),
        "{:?}",
        spec.left_out
    );
    assert!(!joined(&argv::args(&spec)).contains("lib-loop"));
}

/// Gives a folder its mode back when the test ends, so the temp dir goes.
struct Restore<'a>(&'a Path);

impl Drop for Restore<'_> {
    fn drop(&mut self) {
        let _ = fs::set_permissions(self.0, fs::Permissions::from_mode(0o755));
    }
}

/// A `library_rw` session owns the `steamapps` it writes: it can plant a
/// link there and take away the folder's read bit, keeping search. The
/// library scan cannot list it, every walk still passes through it. The
/// start goes on without the library, and nothing reaches the link: the
/// save folder behind it waits, a row through it is left out.
#[test]
fn test_a_link_below_a_library_the_scan_cannot_read_is_never_mounted() {
    covers!("R-RUN-20", "R-SAV-21", "R-GAM-19");
    let s = scene_with("amd", "library_rw = true\n");
    let steamapps = s.root().join("lib-a/steamapps");
    let outside = dir(&s.root().join("outside"));
    dir(&steamapps.join("common/G"));
    let through = steamapps.join("common/G/saves");
    symlink(&outside, &through).unwrap();
    let text = s.w.file_text();
    s.config(&format!(
        "{}\n[[game]]\nid = \"demo-racer\"\nname = \"Demo Racer\"\nkind = \"native\"\n\
         target = {:?}\nprefix_mode = \"none\"\n[[game.saves]]\nhost = {:?}\n\
         sandbox = \"${{SANDBOX_HOME}}/saves\"\n",
        text.trim_start_matches("schema = 1\n"),
        s.root().join("games/Demo Racer/racer.sh").to_str().unwrap(),
        through.to_str().unwrap(),
    ));
    fs::set_permissions(&steamapps, fs::Permissions::from_mode(0o300)).unwrap();
    let _restore = Restore(&steamapps);
    if fs::read_dir(&steamapps).is_ok() {
        return; // root: the mode locks nobody out, the case cannot be built
    }

    let cfg = s.w.cfg();
    let games = model::all(&cfg, &Roots::resolve(&s.w.ctx.paths)).unwrap();
    let kept: Vec<&Game> = games.iter().collect();
    let plan = plan::for_session(&s.w.ctx, &cfg, &sid("stream-a"), &kept, &|g| {
        podstage_core::podman::argv::reach(
            &s.w.ctx,
            &cfg,
            &sid("stream-a"),
            g,
            &podstage_core::games::places::KeptLibraries::for_call(),
        )
    })
    .unwrap();
    assert!(plan.binds.is_empty(), "{:?}", plan.binds);
    assert_eq!(plan.pending.len(), 1, "{:?}", plan.pending);
    let why = format!(
        "cannot be bound (below {}, a host library that cannot be read: ",
        steamapps.display()
    );
    assert!(plan.pending[0].contains(&why), "{:?}", plan.pending);

    let mut parts = s.parts();
    parts.mounts.push(Mount {
        path: through.clone(),
        writable: false,
    });
    let spec = s.stream(parts);
    let left = left(&spec);
    assert!(
        left.contains(&(through.clone(), Cause::LinkInside(steamapps.clone()))),
        "{left:?}"
    );
    assert!(
        left.iter()
            .any(|(p, c)| p == &steamapps && matches!(c, Cause::Unreadable(_))),
        "{left:?}"
    );
    assert!(!joined(&argv::args(&spec)).contains("outside"));
}
