//! The data folder binds: `DATA_DIR/locks` read-only and the folder of
//! each shared-prefix game the start names, with its `.backups.lock`
//! read-only over itself, each at its own path; `PS_DATA_DIR` names the
//! data folder in the session. Nothing else of the data folder is bound.

use std::collections::BTreeMap;
use std::path::PathBuf;

use podstage_core::config::RawGame;
use podstage_core::games::model::{Game, Roots};
use podstage_core::games::mounts;
use podstage_core::podman::argv::{self, Mode, Mount, Parts};
use podstage_proto::{Code, GameId, Sid};
use podstage_testkit::covers;

use crate::scene::{Scene, dests, dir, env_of, put, scene, values};

fn game(id: &str) -> GameId {
    GameId::parse(id).unwrap()
}

/// The folders of demo-racer and sample-quest with their backups locks,
/// as the service creates them before a start.
fn folders(s: &Scene) -> (PathBuf, PathBuf, PathBuf) {
    let games = s.w.ctx.paths.games_dir();
    let racer = games.join("demo-racer");
    let quest = games.join("sample-quest");
    put(&racer.join(".backups.lock"), b"");
    put(&quest.join(".backups.lock"), b"");
    (s.w.ctx.paths.locks_dir(), racer, quest)
}

#[test]
fn test_data_binds_land_at_their_own_path() {
    covers!("R-RUN-20", "F-GRN-05", "F-GRN-06");
    let s = scene("amd");
    let (locks, racer, quest) = folders(&s);
    let parts = Parts::default().shared_prefixes(vec![game("demo-racer")]);
    let args = argv::args(&s.stream(parts));
    let v = values(&args, "-v");
    for want in [
        format!("{0}:{0}:ro", locks.display()),
        format!("{0}:{0}", racer.display()),
        format!("{0}:{0}:ro", racer.join(".backups.lock").display()),
    ] {
        assert!(v.contains(&want), "{want} in {v:?}");
    }
    // Only the session's games: not the games folder, no other game.
    let games = s.w.ctx.paths.games_dir();
    let below: Vec<&String> = v
        .iter()
        .filter(|b| b.starts_with(games.to_str().unwrap()))
        .collect();
    assert_eq!(below.len(), 2, "{below:?}");
    assert!(
        below
            .iter()
            .all(|b| b.starts_with(&format!("{}", racer.display())))
    );
    assert!(!v.iter().any(|b| b.contains(quest.to_str().unwrap())));
    let data = s.w.ctx.paths.data_dir.display().to_string();
    assert_eq!(env_of(&args)["PS_DATA_DIR"], data);
}

#[test]
fn test_without_shared_prefix_games_only_the_locks_are_bound() {
    covers!("F-GRN-05");
    let s = scene("amd");
    let (locks, racer, _) = folders(&s);
    let v = values(&argv::args(&s.stream(Parts::default())), "-v");
    assert!(v.contains(&format!("{0}:{0}:ro", locks.display())), "{v:?}");
    assert!(!v.iter().any(|b| b.contains(racer.to_str().unwrap())));

    // The runtime session gets neither.
    let home = dir(&s.root().join("runtime-home"));
    let spec = s
        .gather(
            &Sid::RUNTIME,
            Mode::Shell,
            Parts::runtime(home, BTreeMap::new()),
        )
        .unwrap();
    let v = values(&argv::args(&spec), "-v");
    assert!(
        !v.iter().any(|b| b.contains(locks.to_str().unwrap())),
        "{v:?}"
    );
}

/// A game folder is named by a game id, which can hold neither a slash nor
/// `..`: the start layer cannot name a folder outside `DATA_DIR/games`.
#[test]
fn test_game_id_that_would_leave_the_folder_is_refused() {
    covers!("F-GRN-06");
    for id in [
        "..",
        "../demo-racer",
        "demo-racer/..",
        "a/b",
        ".",
        "/demo-racer",
    ] {
        assert!(GameId::parse(id).is_err(), "{id}");
        let quoted = serde_json::to_string(id).unwrap();
        assert!(serde_json::from_str::<GameId>(&quoted).is_err(), "{id}");
    }
}

/// A missing lock folder, game folder or backups lock refuses the start,
/// as every other bind source: podman would create it empty.
#[test]
fn test_missing_data_folder_refuses() {
    covers!("F-GRN-05", "T-PLK-03");
    let s = scene("amd");
    let (locks, racer, _) = folders(&s);
    let parts = Parts::default().shared_prefixes(vec![game("demo-racer")]);

    std::fs::remove_file(racer.join(".backups.lock")).unwrap();
    let e = s.refused(parts.clone());
    assert_eq!(e.code, Code::NotFound, "{e}");
    assert!(e.detail.contains(".backups.lock"), "{e}");

    // A link in its place binds nothing the link points to.
    let private = s.root().join("id_key");
    put(&private, b"secret");
    std::os::unix::fs::symlink(&private, racer.join(".backups.lock")).unwrap();
    let e = s.refused(parts.clone());
    assert_eq!(e.code, Code::Invalid, "{e}");
    assert!(e.detail.contains("no plain file"), "{e}");

    std::fs::remove_dir_all(&racer).unwrap();
    let e = s.refused(parts.clone());
    assert_eq!(e.code, Code::NotFound, "{e}");
    assert!(e.detail.contains("game folder"), "{e}");

    std::fs::remove_dir_all(&locks).unwrap();
    let e = s.refused(Parts::default());
    assert_eq!(e.code, Code::NotFound, "{e}");
    assert!(e.detail.contains("lock folder"), "{e}");
    assert!(!locks.exists(), "the lock folder was created");
}

/// A game of the global list, parsed as the start layer parses it.
fn parsed(s: &Scene, toml: &str) -> Game {
    let raw: RawGame = toml::from_str(toml).unwrap();
    Game::parse(&raw, &Roots::resolve(&s.w.ctx.paths)).unwrap()
}

/// The start layer's input for a shared-prefix and a desktop-prefix game:
/// their session rows (`games::mounts::for_session`) and the shared game
/// in `shared_prefixes`, through the full gather. Each destination comes
/// once, the lock folder read-only, the shared game's folder once and
/// writable: a second source of either would make podman refuse the start
/// or leave the lock folder writable.
#[test]
fn test_session_rows_and_data_binds_name_each_folder_once() {
    covers!("R-RUN-20", "F-GRN-05", "F-GRN-06");
    let s = scene("amd");
    let (locks, racer, _) = folders(&s);
    dir(&racer.join("prefix"));
    let desktop = dir(&s.root().join("desktop/compatdata/4242"));
    let games = s.root().join("games");
    let shared = parsed(
        &s,
        &format!(
            "id = \"demo-racer\"\nname = \"Demo Racer\"\nkind = \"proton\"\n\
             target = {:?}\ncompat_tool = \"GE-Proton9-20\"\nprefix_mode = \"shared\"\n",
            games.join("Demo Racer/racer.exe").to_str().unwrap()
        ),
    );
    let own = parsed(
        &s,
        &format!(
            "id = \"sample-quest\"\nname = \"Sample Quest\"\nkind = \"proton\"\n\
             target = {:?}\ncompat_tool = \"GE-Proton9-20\"\nprefix_mode = \"desktop\"\n\
             prefix_path = {:?}\n",
            games.join("Demo Racer/quest.exe").to_str().unwrap(),
            desktop.to_str().unwrap()
        ),
    );
    // Both games take the prefix lock beside their host prefix.
    for g in [&shared, &own] {
        assert!(
            mounts::rows(g).iter().any(|r| r.path == locks),
            "{:?}",
            g.id
        );
    }
    let (rows, missing) = mounts::for_session(&[shared, own]);
    assert!(missing.is_empty(), "{missing:?}");
    let mut parts = Parts::default().shared_prefixes(vec![game("demo-racer")]);
    parts.mounts = rows
        .into_iter()
        .map(|r| Mount {
            path: r.path,
            writable: r.writable,
        })
        .collect();
    let args = argv::args(&s.stream(parts));

    let all = dests(&args);
    let mut once = all.clone();
    once.sort();
    once.dedup();
    assert_eq!(once.len(), all.len(), "a destination twice: {all:?}");
    let v = values(&args, "-v");
    let of = |p: &std::path::Path| -> Vec<&String> {
        v.iter()
            .filter(|b| b.starts_with(&format!("{}:", p.display())))
            .collect()
    };
    assert_eq!(of(&locks), [&format!("{0}:{0}:ro", locks.display())]);
    assert_eq!(of(&racer), [&format!("{0}:{0}", racer.display())]);
    assert_eq!(of(&desktop), [&format!("{0}:{0}", desktop.display())]);
}
