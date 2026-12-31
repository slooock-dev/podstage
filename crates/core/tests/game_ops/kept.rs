//! games.status, games.leftover and the Proton change mark: the probes the
//! list leaves out.

use std::time::Duration;

use podstage_core::games::places::KeptLibraries;
use podstage_core::ops::games;
use podstage_core::prefix::lock::{self, Holder};
use podstage_proto::Code;
use podstage_proto::api::{COMMON_CODES, LockHolder, ROUTES, VaultStatus};
use podstage_testkit::covers;
use serde_json::json;

use super::common::*;

/// Example Game shared on Steam's own Proton, with a save pair.
const SHARED: &str = r#"
[[game]]
id = "example-game"
name = "Example Game"
kind = "proton"
target = "/srv/games/example/Example.exe"
compat_tool = "proton_experimental"
prefix_mode = "shared"

[[game.saves]]
host = "/srv/saves/example"
sandbox = "${PREFIX}/drive_c/users/steamuser/Saved Games/Example"
"#;

#[test]
fn test_list_probes_no_lock_and_reads_no_vault() {
    covers!("F-GAC-01", "R-GAM-25");
    let f = fix(SHARED);
    let id = gid("example-game");
    put(
        f.data().join("saves/_shared/example-game/state.json"),
        "{broken",
    );
    let _held = game_holds(&f.ctx(), &f.s("example-game"));
    let list = games::list(&f.ctx(), local()).unwrap().games;
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].appears_in.len(), 2);
    games::get(&f.ctx(), local(), &id).unwrap();
    // The probes are status's: the vault that does not read shows there.
    let s = games::status(&f.ctx(), local(), &id).unwrap();
    assert_eq!(s.saves_status[0].status, VaultStatus::Problem);
}

/// A state entry past the pairs `pairs.json` lists belongs to a removed
/// pair: its old conflict does not hold the vault, as in the saves status.
#[test]
fn test_status_ignores_the_conflict_of_a_removed_pair() {
    covers!("F-GAC-01", "F-SAV-04");
    let f = fix(SHARED);
    let vault = f.data().join("saves/_shared/example-game");
    put(
        vault.join("pairs.json"),
        json!([{"host": "/srv/saves/example", "sandbox": "/y"}]).to_string(),
    );
    let state = json!({"pairs": {
        "0": {"status": "synced", "manifest": {}},
        "1": {"status": "conflict", "conflict": {}},
    }});
    put(vault.join("state.json"), state.to_string());
    let s = games::status(&f.ctx(), local(), &gid("example-game")).unwrap();
    assert_eq!(s.saves_status[0].status, VaultStatus::Synced);
}

#[test]
fn test_status_reports_lock_vaults_backups_and_the_pin_change() {
    covers!("F-GAC-01", "F-GAC-06");
    let f = fix(SHARED);
    let ctx = f.ctx();
    let id = gid("example-game");
    let s = games::status(&ctx, local(), &id).unwrap();
    assert_eq!(s.lock, None);
    assert_eq!(s.proton_change, None);
    assert_eq!(s.backups, 0);
    assert_eq!(s.saves_status.len(), 1);
    assert_eq!(s.saves_status[0].sandbox, None);
    assert_eq!(s.saves_status[0].status, VaultStatus::New);

    let held = game_holds(&ctx, &f.s("example-game"));
    let s = games::status(&ctx, local(), &id).unwrap();
    assert_eq!(
        s.lock,
        Some(LockHolder {
            sandbox: None,
            since: None
        })
    );
    drop(held);
    let holder = Holder {
        game: "example-game".into(),
        session: "stream-a".into(),
        records: ctx.paths.share_dir(&sid("stream-a")).join("app/locks"),
        since: "2027-01-15T08:00:00+00:00".into(),
    };
    let file = lock::path(&ctx, &f.s("example-game"));
    let held = lock::hold(&ctx, &file, &holder, Duration::from_millis(100)).unwrap();
    let s = games::status(&ctx, local(), &id).unwrap();
    let got = s.lock.unwrap();
    assert_eq!(got.sandbox, Some(sid("stream-a")));
    assert_eq!(got.since.as_deref(), Some("2027-01-15T08:00:00+00:00"));
    drop(held);

    let mark = json!({"from": "proton_experimental 9.0-1", "to": "proton_experimental 9.0-3",
                      "sandbox": "stream-b", "older": false,
                      "at": "2001-02-03T04:05:06+00:00", "dismissed": false});
    put(
        f.game_dir("example-game").join("proton-change"),
        mark.to_string(),
    );
    let backups = r#"[{"path": "/srv/old", "sandbox": "stream-a", "why": "not chosen"}]"#;
    put(f.game_dir("example-game").join("backups.json"), backups);
    let state = json!({"pairs": {"0": {"status": "conflict"}}});
    put(
        f.data().join("saves/_shared/example-game/state.json"),
        state.to_string(),
    );
    let s = games::status(&ctx, local(), &id).unwrap();
    let change = s.proton_change.unwrap();
    assert_eq!(change.sandbox, Some(sid("stream-b")));
    assert_eq!(change.at, 981_173_106);
    assert_eq!(s.backups, 1);
    assert_eq!(s.saves_status[0].status, VaultStatus::Conflict);

    games::clear_proton_change(&ctx, local(), &id).unwrap();
    assert_eq!(
        games::status(&ctx, local(), &id).unwrap().proton_change,
        None
    );
    let e = games::status(&ctx, local(), &gid("demo-racer")).unwrap_err();
    assert_eq!(e.code, Code::NotFound);
}

#[test]
fn test_status_lists_a_vault_per_showing_sandbox() {
    covers!("F-GAC-01");
    let parallel = SHARED
        .replace("prefix_mode = \"shared\"", "prefix_mode = \"parallel\"")
        .replace("proton_experimental", "GE-Proton9-20");
    let f = fix(&parallel);
    let id = gid("example-game");
    games::set_membership(
        &f.ctx(),
        local(),
        &sid("stream-a"),
        &id,
        member(json!({"shown": false})),
    )
    .unwrap();
    let state = json!({"pairs": {"0": {"status": "synced", "manifest": {}}}});
    put(
        f.data().join("saves/stream-b/example-game/state.json"),
        state.to_string(),
    );
    let s = games::status(&f.ctx(), local(), &id).unwrap();
    assert_eq!(s.saves_status.len(), 1);
    assert_eq!(s.saves_status[0].sandbox, Some(sid("stream-b")));
    assert_eq!(s.saves_status[0].status, VaultStatus::Synced);
}

/// A vault whose pair a sandbox's session cannot reach is no
/// "synced" there, whatever its state says; the files stay as they are.
#[test]
fn test_status_of_a_pair_out_of_the_session_is_a_problem() {
    covers!("F-GAC-01", "R-SAV-22");
    let native = r#"
[[game]]
id = "demo-racer"
name = "Demo Racer"
kind = "native"
target = "/srv/games/racer/racer.sh"
prefix_mode = "none"

[[game.saves]]
host = "/srv/saves/racer"
sandbox = "/srv/saves/racer"
"#;
    let f = fix(native);
    let id = gid("demo-racer");
    let state = json!({"pairs": {"0": {"status": "synced", "manifest": {}}}});
    let file = f.data().join("saves/stream-a/demo-racer/state.json");
    put(&file, state.to_string());
    let s = games::status(&f.ctx(), local(), &id).unwrap();
    let of = |name: &str| {
        s.saves_status
            .iter()
            .find(|v| v.sandbox == Some(sid(name)))
            .unwrap()
            .status
    };
    assert_eq!(of("stream-a"), VaultStatus::Problem);
    assert_eq!(of("stream-b"), VaultStatus::Problem, "no vault yet");
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        state.to_string(),
        "the status writes nothing"
    );
}

/// With save sync off nothing is bound: a pair outside the session is no
/// problem, and the vault shows what it last agreed.
#[test]
fn test_status_of_a_pair_out_of_the_session_without_sync() {
    covers!("F-GAC-01", "R-SAV-22");
    let native = r#"
[[game]]
id = "demo-racer"
name = "Demo Racer"
kind = "native"
target = "/srv/games/racer/racer.sh"
prefix_mode = "none"
save_sync = false

[[game.saves]]
host = "/srv/saves/racer"
sandbox = "/srv/saves/racer"
"#;
    let f = fix(native);
    let state = json!({"pairs": {"0": {"status": "synced", "manifest": {}}}});
    put(
        f.data().join("saves/stream-a/demo-racer/state.json"),
        state.to_string(),
    );
    let s = games::status(&f.ctx(), local(), &gid("demo-racer")).unwrap();
    let of = |name: &str| {
        let v = s.saves_status.iter().find(|v| v.sandbox == Some(sid(name)));
        v.unwrap().status
    };
    assert_eq!(of("stream-a"), VaultStatus::Synced);
    assert_eq!(of("stream-b"), VaultStatus::New);
}

/// The status judges a pair by what the start mounts: a side in an extra
/// mount the start leaves out (another sandbox's HOME) is a problem.
#[test]
fn test_status_judges_by_what_the_start_mounts() {
    covers!("F-GAC-01", "R-SAV-22");
    let f = fix("");
    let other = f.home("stream-b");
    let games = format!(
        r#"
[[game]]
id = "demo-racer"
name = "Demo Racer"
kind = "native"
target = "/srv/games/racer/racer.sh"
prefix_mode = "none"
[[game.saves]]
host = "/srv/saves/racer"
sandbox = "{}/racer"
"#,
        other.display()
    );
    f.w.config(&format!(
        "schema = 1\n\n[[sandbox]]\nname = \"stream-a\"\nport_base = 47989\n\
         extra_mounts = [\"{}\"]\n\n[[sandbox]]\nname = \"stream-b\"\n\
         port_base = 48289\n{games}",
        other.display()
    ));
    let racer = games::status(&f.ctx(), local(), &gid("demo-racer")).unwrap();
    let a = racer
        .saves_status
        .iter()
        .find(|v| v.sandbox == Some(sid("stream-a")));
    assert_eq!(a.unwrap().status, VaultStatus::Problem);
}

/// A game on a shared prefix has one vault, judged through the sandbox
/// the saves status reads it through (the first that shows it), as its
/// start there judges it: a side in that sandbox's `:rw` mount is a
/// problem in both.
#[test]
fn test_a_shared_vault_is_judged_through_the_first_sandbox() {
    covers!("F-GAC-01", "R-SAV-22");
    let f = fix("");
    let users = f.s("example-game").join("pfx/drive_c/users");
    std::fs::create_dir_all(&users).unwrap();
    f.w.config(&format!(
        "schema = 1\n\n[[sandbox]]\nname = \"stream-a\"\nport_base = 47989\n\
         extra_mounts = [\"{}:rw\"]\n\n[[sandbox]]\nname = \"stream-b\"\n\
         port_base = 48289\n{SHARED_SAVES}",
        users.display()
    ));
    let id = gid("example-game");
    let shared = games::status(&f.ctx(), local(), &id).unwrap();
    assert_eq!(shared.saves_status.len(), 1);
    let saves = podstage_core::ops::saves::status(&f.ctx(), local(), &sid("stream-b"), &id);
    assert_eq!(saves.unwrap().status, VaultStatus::Problem);
    assert_eq!(shared.saves_status[0].status, VaultStatus::Problem);
}

const SHARED_SAVES: &str = r#"
[[game]]
id = "example-game"
name = "Example Game"
kind = "proton"
target = "/srv/games/example/Example.exe"
compat_tool = "GE-Proton9-20"
prefix_mode = "shared"
[[game.saves]]
host = "/srv/saves/example"
sandbox = "${PREFIX}/drive_c/users/steamuser/Saves"
"#;

/// The host libraries of the status reads: every read one value serves
/// shares one library scan. A library added on the host shows after a job
/// started or ended, or once the scan is the age old; N reads in between
/// scan nothing.
#[test]
fn test_status_reads_keep_the_library_scan_between_refreshes() {
    covers!("F-GAC-01", "R-SAV-22");
    let f = fix("");
    let steam = f.w.host_steam();
    let lib = f.root().join("libraries/lib2/steamapps");
    f.write_config(&format!(
        r#"
[[game]]
id = "demo-racer"
name = "Demo Racer"
kind = "native"
target = "/srv/games/racer/racer.sh"
prefix_mode = "none"
[[game.saves]]
host = "/srv/saves/racer"
sandbox = "{}/common/Racer/saves"
"#,
        lib.display()
    ));
    let (ctx, id) = (f.ctx(), gid("demo-racer"));
    let libs = KeptLibraries::new(Duration::from_secs(60));
    let of = || {
        let s = games::status_with(&ctx, local(), &id, &libs).unwrap();
        let a = s
            .saves_status
            .iter()
            .find(|v| v.sandbox == Some(sid("stream-a")));
        a.unwrap().status
    };
    let list = steam.steam().join("steamapps/libraryfolders.vdf");
    let without = std::fs::read_to_string(&list).unwrap();
    libs.note(1);
    assert_eq!(of(), VaultStatus::Problem, "lib2 is no library yet");
    let _steam = steam.library("lib2");
    assert_eq!(lib, _steam.library_path("lib2").join("steamapps"));
    for _ in 0..5 {
        assert_eq!(of(), VaultStatus::Problem, "the scan is kept");
    }
    // A job started or ended: scanned anew.
    libs.note(2);
    assert_eq!(of(), VaultStatus::New);
    // The age: a library dropped from the host's list (its folder stays)
    // shows once the scan is old.
    std::fs::write(&list, without).unwrap();
    f.w.advance(Duration::from_secs(59));
    assert_eq!(of(), VaultStatus::New, "within the age");
    f.w.advance(Duration::from_secs(2));
    assert_eq!(of(), VaultStatus::Problem);
}

#[test]
fn test_route_codes_name_what_the_game_ops_answer() {
    covers!("F-GAC-01", "F-GAC-06");
    let codes = |id: &str| ROUTES.iter().find(|r| r.id == id).unwrap().codes;
    // config::update answers busy after its lock wait.
    for id in ["games.add", "games.save", "games.membership"] {
        assert!(codes(id).contains(&Code::Busy), "{id}");
    }
    // A state file that gives no value is store_invalid, never "nothing".
    let f = fix(SHARED);
    let ctx = f.ctx();
    let id = gid("example-game");
    put(f.game_dir("example-game").join("backups.json"), "{broken");
    put(f.game_dir("example-game").join("proton-change"), "{broken");
    put(f.game_dir("demo-racer").join("backups.json"), "{broken");
    make_prefix(&f.s("demo-racer"), "kept");
    let answers = [
        (
            "games.status",
            games::status(&ctx, local(), &id).map(|_| ()),
        ),
        ("games.leftover", games::leftover(&ctx, local()).map(|_| ())),
        (
            "games.proton_change_clear",
            games::clear_proton_change(&ctx, local(), &id),
        ),
    ];
    for (route, answer) in answers {
        let e = answer.unwrap_err();
        assert_eq!(e.code, Code::StoreInvalid, "{route}: {e:?}");
        // store_invalid is a code every route may answer (common_codes).
        assert!(
            codes(route).contains(&e.code) || COMMON_CODES.contains(&e.code),
            "{route}"
        );
    }
}
