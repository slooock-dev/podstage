//! Links: a row through a link below another mount, a link planted from
//! another sandbox's writable folder, and the session's `/home` folder
//! with its one link.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use podstage_core::games::model::{self, Game, Roots};
use podstage_core::games::mounts::{self, Cause, HomeLink};
use podstage_core::podman::argv::{self, Bind, Mount, Parts, RunSpec, Storage};
use podstage_core::saves::plan;
use podstage_proto::Code;
use podstage_testkit::covers;

use super::scene::{
    Scene, dests, dir, env_of, joined, left, mounts, put, rw, scene, scene_with, sid, two, values,
};

#[test]
fn test_row_through_a_link_below_another_row_is_left_out() {
    covers!("R-RUN-20");
    let s = scene("amd");
    // A writable folder inside the game's read-only folder stays a row of
    // its own. Below the outer row, a link: the container resolves the
    // destination inside its own tree, so the mount would land wherever
    // the link points there (here /etc).
    let game = s.root().join("games/Demo Racer");
    symlink("/etc", game.join("conf")).unwrap();
    dir(&game.join("saves"));
    let mut parts = s.parts();
    for name in ["conf", "saves"] {
        parts.mounts.push(Mount {
            path: game.join(name),
            writable: true,
        });
    }
    let spec = s.stream(parts);
    let inside = Cause::LinkInside(game.clone());
    assert_eq!(left(&spec), [(game.join("conf"), inside.clone())]);
    assert!(inside.detail().contains(game.to_str().unwrap()));
    let args = argv::args(&spec);
    assert!(!joined(&args).contains("/conf"), "{args:?}");
    let saves = game.join("saves");
    assert!(values(&args, "-v").contains(&format!("{0}:{0}", saves.display())));

    // A link written into the overlay's upper counts as well: the session
    // sees the upper over the host folder.
    let s = scene("amd");
    let game = s.root().join("games/Demo Racer");
    let mut parts = s.parts();
    parts.mounts.push(Mount {
        path: game.join("saves"),
        writable: true,
    });
    dir(&game.join("saves"));
    let spec = s.stream(parts.clone());
    let upper = match &spec
        .folders
        .iter()
        .find(|f| f.path == game)
        .unwrap()
        .storage
    {
        Storage::Overlay(d) => d.upper.clone(),
        other => panic!("the game folder is an overlay, not {other:?}"),
    };
    dir(&upper);
    symlink("/usr", upper.join("saves")).unwrap();
    let spec = s.stream(parts);
    assert_eq!(spec.left_out.len(), 1, "{:?}", spec.left_out);
    assert_eq!(spec.left_out[0].cause, Cause::LinkInside(upper));

    // A bind whose destination passes a link inside the HOME refuses.
    let home = s.w.homes().join("stream-a");
    symlink("/usr", home.join("lib")).unwrap();
    let file = s.root().join("data/own/x.ini");
    put(&file, b"");
    let mut parts = s.parts();
    parts.binds.push(Bind {
        host: file,
        dest: "/home/player/lib/x.ini".into(),
        read_only: true,
    });
    assert_eq!(s.refused(parts).code, Code::Invalid);
}

/// Sandbox A writes `shared`; sandbox B mounts `shared/X` writable. A's
/// container replaced `shared/X` by a link to another host folder: B's
/// next start would mount that folder writable. The writable rows of
/// every sandbox of the instance are outer rows of the link check.
#[test]
fn test_link_planted_from_another_sandbox_is_left_out() {
    covers!("R-RUN-20");
    let s = scene("amd");
    let shared = dir(&s.root().join("shared"));
    let target = dir(&s.root().join("elsewhere"));
    symlink(&target, shared.join("X")).unwrap();
    let x = shared.join("X");
    let inside = Cause::LinkInside(fs::canonicalize(&shared).unwrap());
    let b = sid("stream-b");
    let gather = |parts: Parts| s.gather(&b, argv::Mode::Stream, parts);

    // B alone: the link is the user's own, and podman follows it.
    s.config(&format!(
        "[[sandbox]]\nname = \"stream-b\"\nport_base = 52300\n{}\n",
        rw(&x)
    ));
    dir(&s.w.homes().join("stream-b"));
    let spec = gather(Parts::default()).unwrap();
    assert!(left(&spec).is_empty(), "{:?}", spec.left_out);

    // A writes the folder above it: the row of B is left out, and so is
    // a game folder below it.
    two(&s, &rw(&shared), &rw(&x));
    let spec = gather(Parts::default()).unwrap();
    assert_eq!(left(&spec), [(x.clone(), inside.clone())]);
    assert!(!joined(&argv::args(&spec)).contains("shared/X"));
    two(&s, &rw(&shared), "");
    dir(&target.join("save"));
    let spec = gather(mounts(&[(&x.join("save"), false)])).unwrap();
    assert_eq!(left(&spec), [(x.join("save"), inside.clone())]);

    // A bind source below it, and a HOME below it, refuse the start.
    put(target.join("file"), b"");
    let mut parts = Parts::default();
    parts.binds.push(Bind {
        host: x.join("file"),
        dest: "/run/podstage-saves/x".into(),
        read_only: true,
    });
    let e = s.gather_bare(&b, argv::Mode::Stream, parts).unwrap_err();
    assert_eq!(e.code, Code::Invalid, "{e}");
    // An entry of A that holds B's HOME in either spelling is no mount of
    // A (`Cause::OwnFolder`): the HOME is spelled through a link of its
    // own, whose target passes the planted one.
    dir(&target.join("home"));
    let via = s.root().join("via-x");
    symlink(&x, &via).unwrap();
    two(
        &s,
        &rw(&shared),
        &format!("home = {:?}", via.join("home").to_str().unwrap()),
    );
    let e = s
        .gather_bare(&b, argv::Mode::Stream, Parts::default())
        .unwrap_err();
    assert_eq!(e.code, Code::Invalid, "{e}");

    // A game's write mount in the config counts like an extra mount.
    two(&s, "", &rw(&x));
    let text = s.w.file_text();
    s.config(&format!(
        "{}\n[[game]]\nid = \"sample-quest\"\nname = \"Sample Quest\"\nkind = \"native\"\n\
         target = {:?}\nprefix_mode = \"none\"\nmounts = [{:?}]\n",
        text.trim_start_matches("schema = 1\n"),
        s.root().join("games/Sample Quest/run.sh").to_str().unwrap(),
        format!("{}:rw", shared.display()),
    ));
    let spec = gather(Parts::default()).unwrap();
    assert_eq!(left(&spec), [(x, inside)]);
}

/// `s` with the `/home/<user>` link of user `player1`, whose home resolves
/// to the test's user folder; `gather`'s spec and the link folder.
fn linked(s: &mut Scene) -> (RunSpec, PathBuf) {
    s.link = Some(HomeLink {
        user: "player1".into(),
        home: s.w.user(),
    });
    let spec = s.stream(Parts::default());
    let link_dir = s.root().join("data/setup/home-link");
    assert_eq!(spec.home_link.as_ref().map(|l| &l.dir), Some(&link_dir));
    (spec, link_dir)
}

#[test]
fn test_home_link_serves_both_spellings() {
    covers!("F-GAM-06", "T-RUN-19");
    // The link exists where /home/<user> resolves elsewhere, never for a
    // user named like the sandbox user.
    let link = argv::home_link(Path::new("/home/player1"), Path::new("/var/home/player1"));
    assert_eq!(
        link,
        Some(HomeLink {
            user: "player1".into(),
            home: "/var/home/player1".into(),
        })
    );
    // A home that resolves to another folder below `/home` gets none: the
    // read-only link folder holds no mount point for a row there, and
    // without the link the rows mount in the image's own `/home`.
    for (home, resolved) in [
        ("/home/player1", "/home/player1"),
        ("/home/player", "/var/home/player"),
        ("/srv/player1", "/var/player1"),
        ("/home/player1", "/home/data/player1"),
    ] {
        assert_eq!(argv::home_link(Path::new(home), Path::new(resolved)), None);
    }
    // A row spelled through the link (`~/Games` of an extra mount) is
    // mounted at the resolved spelling: through the link it would count as
    // a mount through a link.
    let link = link.unwrap();
    for (from, to) in [
        ("/home/player1/Games", Some("/var/home/player1/Games")),
        ("/home/player1", Some("/var/home/player1")),
        ("/home/player10/Games", None),
    ] {
        assert_eq!(
            mounts::unalias(Path::new(from), &link),
            to.map(PathBuf::from)
        );
    }
    assert_eq!(
        mounts::alias(Path::new("/var/home/player1/Games"), &link),
        Some(PathBuf::from("/home/player1/Games"))
    );

    // Without the link no /home bind and no alias.
    let mut s = scene("amd");
    let spec = s.stream(Parts::default());
    assert_eq!(spec.home_link, None, "the test root is no /home/<user>");
    let compat = |args: &[String]| env_of(args)["STEAM_COMPAT_MOUNTS"].clone();
    let plain = compat(&argv::args(&spec));
    assert!(!plain.contains("/home/player1"), "{plain}");
    assert!(!dests(&argv::args(&spec)).contains(&"/home".to_owned()));
    let steamapps = s.w.user().join(".local/share/Steam/steamapps");
    assert!(
        plain.split(':').any(|p| Path::new(p) == steamapps),
        "{plain}"
    );

    // With it: the folder at /home, read-only, before the HOME; each
    // library below the home also in its /home/<user> spelling.
    let (spec, link_dir) = linked(&mut s);
    let args = argv::args(&spec);
    let v = values(&args, "-v");
    let at_home = v
        .iter()
        .position(|x| x == &format!("{}:/home:ro", link_dir.display()));
    let at_player = v.iter().position(|x| x.ends_with(":/home/player"));
    assert!(at_home.unwrap() < at_player.unwrap(), "{v:?}");
    let aliased = compat(&args);
    let list: Vec<&str> = aliased.split(':').collect();
    let at = list.iter().position(|p| Path::new(p) == steamapps).unwrap();
    assert_eq!(list[at + 1], "/home/player1/.local/share/Steam/steamapps");

    // prepare: the overlay folders, the mount point of the HOME and the
    // one link.
    argv::prepare(&spec).unwrap();
    assert!(link_dir.join("player").is_dir());
    assert_eq!(fs::read_link(link_dir.join("player1")).unwrap(), s.w.user());
    for folder in spec.libraries.iter().chain(&spec.folders) {
        if let Storage::Overlay(d) = &folder.storage {
            assert!(d.upper.is_dir() && d.work.is_dir(), "{d:?}");
        }
    }
    // Again: nothing changes, nothing fails.
    argv::prepare(&spec).unwrap();
    assert_eq!(fs::read_link(link_dir.join("player1")).unwrap(), s.w.user());
}

/// A host home that resolves to another folder below `/home` gets no
/// link: a row below it passes every rule at its written spelling, where
/// with the link it would be unaliased into `/home/data` and left out as
/// `OtherHome`. The test host has no such folder, so the row is then
/// refused as not on this host, naming the written spelling.
#[test]
fn test_row_below_a_home_resolving_below_home_is_not_other_home() {
    covers!("F-GAM-06");
    let mut s = scene("amd");
    s.link = argv::home_link(Path::new("/home/player1"), Path::new("/home/data/player1"));
    for row in ["/home/player1/Games", "/home/data/player1/Games"] {
        let e = s.refused(mounts(&[(Path::new(row), false)]));
        assert_eq!(e.code, Code::NotFound, "{row}: {e}");
        assert!(e.detail.contains(row), "{row}: {e}");
    }
}

/// The entries of `dir`, sorted.
fn entries(dir: &Path) -> Vec<String> {
    let mut out: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    out.sort();
    out
}

/// `prepare` puts the `/home` folder right whatever it finds: what holds
/// no data (a link, an empty file, folders of empty folders a runtime made
/// as mount points) is replaced; what holds data is never deleted, and
/// the start is refused naming it. `gather` leaves the folder to it: a
/// link there refuses nothing, else it would never heal.
#[test]
fn test_home_link_folder_is_put_right() {
    covers!("F-GAM-06");
    let mut s = scene("amd");
    let (_, link_dir) = linked(&mut s);
    let user = s.w.user();
    let reset = || {
        if fs::symlink_metadata(&link_dir).is_ok_and(|m| m.is_dir()) {
            fs::remove_dir_all(&link_dir).unwrap();
        } else {
            let _ = fs::remove_file(&link_dir);
        }
    };
    let right = || {
        assert_eq!(entries(&link_dir), ["player", "player1"]);
        assert!(link_dir.join("player").is_dir());
        assert_eq!(fs::read_link(link_dir.join("player1")).unwrap(), user);
    };

    // In the link's place: a wrong link, an empty file, folders of empty
    // folders. Beside it: a stale link and an empty folder of another
    // name. The mount point as a link.
    type Plant = fn(&Path);
    let plants: [Plant; 6] = [
        |d| symlink("/nowhere", d.join("player1")).unwrap(),
        |d| put(d.join("player1"), b""),
        |d| drop(dir(&d.join("player1/Games/Example Game"))),
        |d| symlink("/nowhere", d.join("old-user")).unwrap(),
        |d| drop(dir(&d.join("other/Games"))),
        |d| symlink("/usr", d.join("player")).unwrap(),
    ];
    for plant in plants {
        reset();
        dir(&link_dir);
        plant(&link_dir);
        let spec = s.stream(Parts::default());
        argv::prepare(&spec).unwrap();
        right();
    }

    // The folder itself as a link: the link goes, its target stays.
    reset();
    let elsewhere = dir(&s.root().join("elsewhere"));
    put(elsewhere.join("keep"), b"data");
    symlink(&elsewhere, &link_dir).unwrap();
    let spec = s.stream(Parts::default());
    argv::prepare(&spec).unwrap();
    right();
    assert!(elsewhere.join("keep").is_file());

    // Data in the link's place, in the mount point's place or beside them:
    // refused, nothing of it deleted.
    for (name, file) in [
        ("player1", "player1/notes.txt"),
        ("player", "player"),
        ("other", "other/notes.txt"),
    ] {
        reset();
        put(link_dir.join(file), b"data");
        let spec = s.stream(Parts::default());
        let e = argv::prepare(&spec).unwrap_err();
        assert_eq!(e.code, Code::TargetExists, "{name}: {e}");
        assert!(
            e.detail.contains(link_dir.join(name).to_str().unwrap()),
            "{e}"
        );
        assert_eq!(fs::read(link_dir.join(file)).unwrap(), b"data");
    }
}

/// The start-time recheck of every bind source (hardening item 4): a
/// device saved game B's mount `shared/X`, inside `shared`, which game A
/// mounts writable. A session with A then made `X` a link to a host
/// folder (here `user/.ssh`). B's next start walks the source again: the
/// row is left out, nothing is mounted through the link.
#[test]
fn test_mount_made_a_link_later_is_left_out_at_start() {
    covers!("R-RUN-20", "R-GAM-19");
    let s = scene("amd");
    let shared = dir(&s.root().join("shared"));
    let secret = dir(&s.root().join("user/.ssh"));
    let x = shared.join("X");
    let text = s.w.file_text();
    s.config(&format!(
        "{}\n[[game]]\nid = \"sample-quest\"\nname = \"Sample Quest\"\nkind = \"native\"\n\
         target = {:?}\nprefix_mode = \"none\"\nmounts = [{:?}]\n",
        text.trim_start_matches("schema = 1\n"),
        s.root().join("games/Sample Quest/run.sh").to_str().unwrap(),
        format!("{}:rw", shared.display()),
    ));
    // B's session alone: a folder there is mounted.
    dir(&x);
    let spec = s.stream(mounts(&[(&x, false)]));
    assert!(left(&spec).is_empty(), "{:?}", spec.left_out);

    fs::remove_dir(&x).unwrap();
    symlink(&secret, &x).unwrap();
    let spec = s.stream(mounts(&[(&x, false)]));
    let inside = Cause::LinkInside(fs::canonicalize(&shared).unwrap());
    assert_eq!(left(&spec), [(x.clone(), inside)]);
    assert!(!joined(&argv::args(&spec)).contains(".ssh"));
}

/// One list of the places a session writes for the start and for host
/// writes: a link a session planted in a folder it writes (here
/// below game A's `:rw` mount) is refused by the start's link check and by
/// the save plan's host write of game B alike, and a link of the user
/// elsewhere is followed by both.
#[test]
fn test_the_start_and_a_host_write_judge_a_planted_link_alike() {
    covers!("R-RUN-20", "R-GAM-19", "R-SAV-21");
    let s = scene("amd");
    let shared = dir(&s.root().join("shared"));
    let outside = dir(&s.root().join("outside"));
    let disk = dir(&s.root().join("disk/Games"));
    symlink(&outside, shared.join("sub")).unwrap();
    symlink(&disk, s.root().join("user-games")).unwrap();
    let mine = s.root().join("user-games/racer/saves");
    let text = s.w.file_text();
    s.config(&format!(
        "{}\n[[game]]\nid = \"sample-quest\"\nname = \"Sample Quest\"\nkind = \"native\"\n\
         target = {:?}\nprefix_mode = \"none\"\nmounts = [{:?}]\n\
         [[game]]\nid = \"demo-racer\"\nname = \"Demo Racer\"\nkind = \"native\"\n\
         target = {:?}\nprefix_mode = \"none\"\n\
         [[game.saves]]\nhost = {:?}\nsandbox = \"${{SANDBOX_HOME}}/saves/1\"\n\
         [[game.saves]]\nhost = {:?}\nsandbox = \"${{SANDBOX_HOME}}/saves/2\"\n",
        text.trim_start_matches("schema = 1\n"),
        s.root().join("games/Sample Quest/run.sh").to_str().unwrap(),
        format!("{}:rw", shared.display()),
        s.root().join("games/Demo Racer/racer.sh").to_str().unwrap(),
        shared.join("sub/saves").to_str().unwrap(),
        mine.to_str().unwrap(),
    ));

    // The host write: the user's folder is made, the planted one waits.
    let cfg = s.w.cfg();
    let games = model::all(&cfg, &Roots::resolve(&s.w.ctx.paths)).unwrap();
    let kept: Vec<&Game> = games
        .iter()
        .filter(|g| g.id.as_str() == "demo-racer")
        .collect();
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
    assert!(!outside.join("saves").exists(), "made through the link");
    assert!(disk.join("racer/saves").is_dir(), "{:?}", plan.pending);
    let hosts: Vec<&Path> = plan.binds.iter().map(|b| b.host.as_path()).collect();
    assert_eq!(hosts, [mine.as_path()]);
    assert_eq!(plan.pending.len(), 1, "{:?}", plan.pending);
    assert!(
        plan.pending[0].contains("a link below a folder a session writes"),
        "{:?}",
        plan.pending
    );

    // The start: a bind through the planted link refuses it, one through
    // the user's link is mounted.
    let bind = |host: PathBuf| Bind {
        host,
        dest: PathBuf::from("/run/podstage-saves/demo-racer/1"),
        read_only: false,
    };
    let mut parts = s.parts();
    parts.binds.push(bind(shared.join("sub")));
    let e = s.refused(parts);
    assert_eq!(e.code, Code::Invalid, "{e:?}");
    assert!(e.detail.contains("through the link"), "{}", e.detail);
    let mut parts = s.parts();
    parts.binds.push(bind(mine.clone()));
    let spec = s.stream(parts);
    assert!(
        spec.binds.iter().any(|b| b.host == mine),
        "{:?}",
        spec.binds
    );
}

/// A host library a `library_rw` session writes that cannot be read: no
/// walk sees a link planted below it, so a host write there is refused by
/// where it lies, with the reason; a host write elsewhere is made.
#[test]
fn test_a_host_write_below_an_unreadable_library_is_refused_others_go_on() {
    covers!("R-RUN-20", "R-SAV-21", "R-GAM-19");
    let s = scene_with("amd", "library_rw = true\n");
    let looped = s.root().join("lib-loop");
    symlink(&looped, &looped).unwrap();
    s.w.desktop_steam(&[&s.root().join("lib-a"), &looped]);
    let below = looped.join("steamapps/compatdata/4242/saves");
    let mine = s.root().join("user-saves/racer");
    let text = s.w.file_text();
    s.config(&format!(
        "{}\n[[game]]\nid = \"demo-racer\"\nname = \"Demo Racer\"\nkind = \"native\"\n\
         target = {:?}\nprefix_mode = \"none\"\n\
         [[game.saves]]\nhost = {:?}\nsandbox = \"${{SANDBOX_HOME}}/saves/1\"\n\
         [[game.saves]]\nhost = {:?}\nsandbox = \"${{SANDBOX_HOME}}/saves/2\"\n",
        text.trim_start_matches("schema = 1\n"),
        s.root().join("games/Demo Racer/racer.sh").to_str().unwrap(),
        below.to_str().unwrap(),
        mine.to_str().unwrap(),
    ));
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
    assert!(mine.is_dir(), "{:?}", plan.pending);
    let hosts: Vec<&Path> = plan.binds.iter().map(|b| b.host.as_path()).collect();
    assert_eq!(hosts, [mine.as_path()]);
    assert_eq!(
        plan.pending,
        [format!(
            "game 'demo-racer': save folder {} cannot be created (below {}, a host library \
             that cannot be read: {}); not synced, the sandbox keeps its saves",
            below.display(),
            looped.join("steamapps").display(),
            fs::canonicalize(&looped).unwrap_err()
        )]
    );

    // A library list that cannot be read names no library: no host write
    // can be judged, the start still goes on.
    fs::remove_dir(&mine).unwrap();
    put(
        s.w.user()
            .join(".local/share/Steam/steamapps/libraryfolders.vdf"),
        b"\"libraryfolders\" {",
    );
    s.stream(Parts::default());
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
    assert!(plan.binds.is_empty() && !mine.exists(), "{:?}", plan.binds);
    assert_eq!(plan.pending.len(), 2, "{:?}", plan.pending);
    assert!(
        plan.pending.iter().all(|l| l.contains(
            "cannot be created (the host library list cannot be read, no folder can be judged: "
        )),
        "{:?}",
        plan.pending
    );
}
