//! What the session's binds need on the host, made by the files step, and
//! the parts of the start that come from the kept games, pinned on the
//! built `podman run` arguments: a missing bind or variable shows only as
//! exit 1 or 2 inside the session.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;

use podstage_core::config::PrefixMode;
use podstage_core::games::model::Reason;
use podstage_core::games::mounts;
use podstage_core::podman::argv;
use podstage_core::prefix::lock;
use podstage_core::session::files;
use podstage_proto::Code;
use podstage_testkit::covers;

use super::fix::{Fix, STARTED, exists, fix, json, sid, text};
use super::scene::{env_of, values};
use crate::game_support::proton;

fn spec_args(f: &Fix) -> (Vec<String>, Vec<String>) {
    let games = f.games(&[]);
    let lines = f.write(&games);
    assert!(lines.is_empty(), "{lines:?}");
    let cfg = f.cfg();
    let (parts, missing) = files::parts(&cfg.sandboxes[0], &games, STARTED).unwrap();
    (argv::args(&f.s.stream(parts)), missing)
}

fn bind(path: &Path, ro: bool) -> String {
    format!("{0}:{0}{1}", path.display(), if ro { ":ro" } else { "" })
}

#[test]
fn test_binds_and_env_of_the_kept_games() {
    covers!("F-GAM-09", "R-SES-04");
    let f = fix();
    f.set(f.three(), |_| {});
    let (args, missing) = spec_args(&f);
    assert!(missing.is_empty(), "{missing:?}");
    let v = values(&args, "-v");
    let data = f.data();
    let locks = f.ctx().paths.locks_dir();
    let example = data.join("games/example-game");
    let racer_vault = data.join("saves/stream-a/demo-racer");
    let shared_vault = data.join("saves/_shared/example-game");
    for want in [
        bind(&locks, true),
        bind(&example, false),
        bind(&example.join(".backups.lock"), true),
        bind(&data.join("saves/stream-a"), false),
        bind(&racer_vault.join("lock"), true),
        bind(&shared_vault, false),
        bind(&shared_vault.join("lock"), true),
    ] {
        assert!(v.contains(&want), "{want} in {v:?}");
    }
    // The folder of an owned prefix once, by the data bind; no other
    // game's folder.
    let games_dir = f.ctx().paths.games_dir();
    let below: Vec<&String> = v
        .iter()
        .filter(|b| b.starts_with(games_dir.to_str().unwrap()))
        .collect();
    assert_eq!(below.len(), 2, "{below:?}");
    // The desktop prefix folder is a game folder, writable at its own path.
    let quest_prefix = f.root().join("prefixes/quest");
    assert!(v.contains(&bind(&quest_prefix, false)), "{v:?}");

    let env = env_of(&args);
    assert_eq!(env["PS_STARTED"], STARTED.to_string());
    assert_eq!(env["PS_DATA_DIR"], data.to_str().unwrap());
    // The vault roots in the games list's spelling: a per-sandbox vault
    // below the first root, a shared vault is a root itself.
    let roots: Vec<&str> = env["PS_SAVES_VAULT"].split(':').collect();
    let manifest = json(&f.own().join("games.json"));
    let vault = |id: &str| {
        manifest["games"]
            .as_array()
            .unwrap()
            .iter()
            .find(|g| g["id"] == id)
            .unwrap()["vault"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    assert_eq!(roots.len(), 2, "{roots:?}");
    assert_eq!(
        Path::new(&vault("demo-racer")).parent().unwrap(),
        Path::new(roots[0])
    );
    assert_eq!(vault("example-game"), roots[1]);
    assert_eq!(vault("sample-quest"), "");

    // The stream ports of session.json, each published.
    let ports = values(&args, "-p");
    for want in [
        "52021:52021/tcp",
        "52009:52009/udp",
        "52010:52010/udp",
        "52011:52011/udp",
        "52111:52111/udp",
    ] {
        assert!(ports.contains(&want.to_owned()), "{want} in {ports:?}");
    }
}

#[test]
fn test_lock_files_exist_before_the_start() {
    covers!("F-GAM-09");
    let f = fix();
    f.set(f.three(), |_| {});
    let games = f.games(&[]);
    f.write(&games);
    let manifest = json(&f.own().join("games.json"));
    let mut taken = 0;
    for g in manifest["games"].as_array().unwrap() {
        let claim = g["lock"].as_str().unwrap();
        if claim.is_empty() {
            continue;
        }
        taken += 1;
        let file = Path::new(claim);
        assert_eq!(file.parent().unwrap(), f.ctx().paths.locks_dir());
        assert!(fs::symlink_metadata(file).unwrap().is_file(), "{claim}");
    }
    assert_eq!(taken, 2, "the shared and the desktop prefix");
    let example = f.ctx().paths.games_dir().join("example-game");
    assert!(
        fs::symlink_metadata(example.join(".backups.lock"))
            .unwrap()
            .is_file()
    );
    // The runner's save locks come from the save plan.
    for id in ["example-game", "demo-racer"] {
        let save = f.ctx().paths.locks_dir().join(format!("save-{id}.lock"));
        assert!(exists(&save), "{id}");
    }
}

#[test]
fn test_shared_prefixes_are_the_games_the_rows_leave_out() {
    covers!("F-GAM-09");
    let f = fix();
    let mut games = f.three();
    let quest = f.folder("games/Demo Quest");
    games.push(proton(
        "demo-quest",
        "Demo Quest",
        &text(&quest.join("quest.exe")),
        PrefixMode::Parallel,
    ));
    f.set(games, |_| {});
    let session = f.games(&[]);
    let owned: Vec<&str> = session
        .kept
        .iter()
        .filter(|g| mounts::owned_prefix(g))
        .map(|g| g.id.as_str())
        .collect();
    assert_eq!(owned, ["example-game"]);
    let (rows, _) = mounts::for_session(&session.kept);
    let games_dir = f.ctx().paths.games_dir();
    assert!(
        rows.iter().all(|r| !r.path.starts_with(&games_dir)),
        "{rows:?}"
    );
    let (args, _) = spec_args(&f);
    let v = values(&args, "-v");
    assert!(v.contains(&bind(&games_dir.join("example-game"), false)));
    assert!(!v.iter().any(|b| b.contains("games/demo-quest")), "{v:?}");
}

#[test]
fn test_nothing_syncs_no_vault_variable() {
    covers!("F-GAM-09", "R-SES-04");
    let f = fix();
    f.set(Vec::new(), |_| {});
    let (args, _) = spec_args(&f);
    let env = env_of(&args);
    assert!(!env.contains_key("PS_SAVES_VAULT"), "{env:?}");
    assert_eq!(env["PS_STARTED"], STARTED.to_string());
    let locks = f.ctx().paths.locks_dir();
    assert!(values(&args, "-v").contains(&bind(&locks, true)));
}

#[test]
fn test_a_lock_in_place_that_is_no_file_refuses_the_start() {
    covers!("F-GAM-09");
    // A folder where the prefix lock belongs.
    let f = fix();
    f.set(f.three(), |_| {});
    let games = f.games(&[]);
    let example = games
        .kept
        .iter()
        .find(|g| g.id.as_str() == "example-game")
        .unwrap();
    let prefix_lock = lock::path(f.ctx(), example.prefix().host_folder().unwrap().path());
    fs::create_dir_all(&prefix_lock).unwrap();
    let e = files::write(f.ctx(), &f.cfg(), &sid("stream-a"), &games, STARTED).unwrap_err();
    assert_eq!(e.code, Code::Invalid, "{e}");

    // A link where the backups lock belongs: refused, its target not made.
    let f = fix();
    f.set(f.three(), |_| {});
    let games = f.games(&[]);
    let folder = f.ctx().paths.games_dir().join("example-game");
    fs::create_dir_all(&folder).unwrap();
    let target = f.root().join("planted.lock");
    symlink(&target, folder.join(".backups.lock")).unwrap();
    let e = files::write(f.ctx(), &f.cfg(), &sid("stream-a"), &games, STARTED).unwrap_err();
    assert_eq!(e.code, Code::Invalid, "{e}");
    assert!(!exists(&target));
}

#[test]
fn test_missing_game_folders_are_named() {
    covers!("F-GAM-09");
    let f = fix();
    let games = f.three();
    f.set(games, |_| {});
    fs::remove_dir_all(f.root().join("games/Sample Quest")).unwrap();
    let session = f.games(&[("demo-racer", Reason::OnDesktop)]);
    f.write(&session);
    let cfg = f.cfg();
    let (parts, missing) = files::parts(&cfg.sandboxes[0], &session, STARTED).unwrap();
    assert_eq!(missing.len(), 1, "{missing:?}");
    assert!(missing[0].contains("sample-quest"), "{missing:?}");
    assert!(missing[0].contains("games/Sample Quest"), "{missing:?}");
    assert!(
        !parts
            .mounts
            .iter()
            .any(|m| m.path.ends_with("Sample Quest")),
        "{:?}",
        parts.mounts
    );
}
