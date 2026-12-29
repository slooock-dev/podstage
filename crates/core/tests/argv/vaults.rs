//! The saves: the only binds there are the vault binds `gather` builds
//! from `Parts::syncing`, in the session-files contract's form (each vault
//! root writable at its own path, each vault's `lock` read-only over
//! itself). A row or bind source a caller names in or holding the saves is
//! left out or refused, whichever vault it names, and a link a session
//! planted in a vault is found on every path that passes it.

use std::collections::BTreeMap;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use podstage_core::games::mounts::Cause;
use podstage_core::podman::argv::{self, Bind, Mode, Parts, Vaults};
use podstage_proto::{Code, GameId, Sid};
use podstage_testkit::covers;

use crate::scene::{Scene, dir, left, mounts, put, scene, sid, values};

fn game(id: &str) -> GameId {
    GameId::parse(id).unwrap()
}

/// `stream-a`'s vault of demo-racer and the shared vault of sample-quest,
/// each with its lock, as the service creates them before a start.
fn vaults(s: &Scene) -> (Parts, PathBuf, PathBuf) {
    let saves = s.w.ctx.paths.saves_dir();
    let own = saves.join("stream-a");
    let shared = saves.join("_shared/sample-quest");
    put(&own.join("demo-racer/lock"), b"");
    put(&shared.join("lock"), b"");
    let parts = Parts::syncing(Vaults {
        sandbox: vec![game("demo-racer")],
        shared: vec![game("sample-quest")],
    });
    (parts, own, shared)
}

fn own(s: &Scene) -> Cause {
    Cause::OwnFolder(s.w.ctx.paths.saves_dir())
}

#[test]
fn test_extra_mount_in_the_own_vault_root_is_left_out() {
    covers!("R-RUN-20");
    let s = scene("amd");
    let vault = dir(&s.w.ctx.paths.saves_dir().join("stream-a/demo-racer"));
    let text = s.w.file_text().replace(
        "extra_mounts = [",
        &format!("extra_mounts = [{:?}, ", vault.to_str().unwrap()),
    );
    s.config(text.trim_start_matches("schema = 1\n"));
    assert_eq!(left(&s.stream(Parts::default())), [(vault, own(&s))]);
}

#[test]
fn test_game_mount_in_a_shared_vault_is_left_out() {
    covers!("R-RUN-20");
    let s = scene("amd");
    let row = dir(&s.w.ctx.paths.saves_dir().join("_shared/demo-racer/x"));
    assert_eq!(left(&s.stream(mounts(&[(&row, true)]))), [(row, own(&s))]);
}

#[test]
fn test_bind_source_in_a_shared_vault_refuses() {
    covers!("R-RUN-20");
    let s = scene("amd");
    let file = s.w.ctx.paths.saves_dir().join("_shared/demo-racer/x/file");
    put(&file, b"");
    let mut parts = Parts::default();
    parts.binds.push(Bind {
        host: file,
        dest: "/run/podstage-saves/demo-racer/0".into(),
        read_only: false,
    });
    assert_eq!(s.refused(parts).code, Code::Invalid);
}

/// The runtime session has no vault at all: `Parts::runtime` sets none,
/// and a row below the shared vaults is left out like any other.
#[test]
fn test_runtime_session_has_no_vault() {
    covers!("R-RUN-20");
    let s = scene("amd");
    let row = dir(&s.w.ctx.paths.saves_dir().join("_shared/demo-racer"));
    let home = dir(&s.root().join("runtime-home"));
    let mut parts = Parts::runtime(home, BTreeMap::new());
    parts.mounts = mounts(&[(&row, false)]).mounts;
    let spec = s.gather(&Sid::RUNTIME, Mode::Shell, parts).unwrap();
    assert_eq!(left(&spec), [(row, own(&s))]);
}

#[test]
fn test_vault_binds_are_built_from_the_vaults() {
    covers!("R-RUN-20");
    let s = scene("amd");
    let (parts, own, shared) = vaults(&s);
    let spec = s.stream(parts.clone());
    assert!(left(&spec).is_empty(), "{:?}", spec.left_out);
    let v = values(&argv::args(&spec), "-v");
    for want in [
        format!("{0}:{0}", own.display()),
        format!("{0}:{0}:ro", own.join("demo-racer/lock").display()),
        format!("{0}:{0}", shared.display()),
        format!("{0}:{0}:ro", shared.join("lock").display()),
    ] {
        assert!(v.contains(&want), "{want} in {v:?}");
    }

    // A lock the service did not create refuses the start: podman would
    // create a folder in its place.
    std::fs::remove_file(shared.join("lock")).unwrap();
    let e = s.refused(parts);
    assert_eq!(e.code, Code::NotFound, "{e}");
    assert!(e.detail.contains("lock"), "{e}");
}

fn private(s: &Scene) -> PathBuf {
    let p = dir(&s.root().join("private"));
    put(&p.join("id_key"), b"secret");
    p
}

/// The saves count as a folder sessions write: a link a session planted
/// in a vault is found on the way of the vault's own binds and of any row
/// that passes it.
#[test]
fn test_link_planted_on_the_way_of_a_vault_bind_is_found() {
    covers!("R-RUN-20");
    let refused = |s: &Scene, parts: Parts, link: &Path| {
        let e = s.gather(&sid("stream-a"), Mode::Stream, parts).unwrap_err();
        assert_eq!(e.code, Code::Invalid, "{e}");
        assert!(e.detail.contains(link.to_str().unwrap()), "{e}");
    };
    // The shared vault's lock replaced by a link.
    let s = scene("amd");
    let (parts, _, shared) = vaults(&s);
    std::fs::remove_file(shared.join("lock")).unwrap();
    symlink(private(&s).join("id_key"), shared.join("lock")).unwrap();
    refused(&s, parts, &shared.join("lock"));

    // The sandbox's vault folder replaced by a link to a folder with a lock.
    let s = scene("amd");
    let (parts, own, _) = vaults(&s);
    std::fs::remove_dir_all(own.join("demo-racer")).unwrap();
    symlink(elsewhere_with_lock(&s), own.join("demo-racer")).unwrap();
    refused(&s, parts, &own.join("demo-racer"));

    // A shared vault root replaced by a link: no other mount of the
    // session holds it, the walk of its source finds it in the saves.
    let s = scene("amd");
    let (parts, _, shared) = vaults(&s);
    std::fs::remove_dir_all(&shared).unwrap();
    symlink(elsewhere_with_lock(&s), &shared).unwrap();
    refused(&s, parts, &shared);
}

fn elsewhere_with_lock(s: &Scene) -> PathBuf {
    let elsewhere = dir(&s.root().join("elsewhere"));
    put(&elsewhere.join("lock"), b"");
    elsewhere
}

#[test]
fn test_row_through_a_link_planted_in_a_shared_vault_is_left_out() {
    covers!("R-RUN-20");
    let s = scene("amd");
    let (_, _, shared) = vaults(&s);
    symlink(private(&s), shared.join("x")).unwrap();
    let alias = s.root().join("alias");
    symlink(shared.join("x"), &alias).unwrap();
    let saves = std::fs::canonicalize(s.w.ctx.paths.saves_dir()).unwrap();
    assert_eq!(
        left(&s.stream(mounts(&[(Path::new(&alias), false)]))),
        [(alias, Cause::LinkInside(saves))]
    );
}

/// The vault binds pass every guarded folder but the saves, which hold
/// them: a config folder a vault is, holds or lies in refuses the start,
/// in either spelling, also where the config folder is the saves.
/// Otherwise the sandbox would see the config.
#[test]
fn test_vault_bind_meeting_the_config_folder_refuses() {
    covers!("R-RUN-20");
    let refused = |config: &dyn Fn(&Scene) -> PathBuf| {
        let mut s = scene("amd");
        let (parts, _, _) = vaults(&s);
        let text = s.w.file_text();
        let at = config(&s);
        s.w.ctx.paths.config_dir = at.clone();
        s.config(text.trim_start_matches("schema = 1\n"));
        let e = s.refused(parts);
        assert_eq!(e.code, Code::Invalid, "{} {e}", at.display());
        assert!(e.detail.contains(at.to_str().unwrap()), "{e}");
    };
    let linked = |s: &Scene, target: &Path| {
        let link = s.root().join("config-link");
        symlink(target, &link).unwrap();
        link
    };
    let saves = |s: &Scene| s.w.ctx.paths.saves_dir();
    // In the sandbox's vault root, written and through a link.
    refused(&|s| dir(&saves(s).join("stream-a/config")));
    refused(&|s| linked(s, &dir(&saves(s).join("stream-a/config"))));
    // In a shared vault.
    refused(&|s| dir(&saves(s).join("_shared/sample-quest/config")));
    // The saves themselves, written and through a link.
    refused(&saves);
    refused(&|s| linked(s, &saves(s)));
}
