//! The first pre after a vault merge (T-SAV-22): the merged state names
//! the shared prefix, the plan of the next start spells the same identity,
//! and pre finds both sides agreed.

use std::fs;
use std::path::Path;
use std::time::{Duration, UNIX_EPOCH};

use podstage_core::config;
use podstage_core::fsx::Folder;
use podstage_core::games::model::Game;
use podstage_core::ops::games as game_ops;
use podstage_core::run::Caller;
use podstage_core::saves::vault::Vault;
use podstage_core::saves::{engine, plan, tree};
use podstage_proto::api::{self, PrefixChange};
use podstage_proto::session_files::VaultPair;
use podstage_testkit::covers;
use serde_json::{Value, json};

use crate::plan_rules::games;
use crate::support::*;

const SAVE_DIR: &str = "drive_c/users/steamuser/Saved Games/Example";

fn stamp(path: &Path) {
    fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(UNIX_EPOCH + Duration::from_secs(1_700_000_000))
        .unwrap();
}

#[test]
fn test_first_pre_after_merge_records_no_conflict() {
    covers!("T-SAV-22", "R-SAV-26");
    let f = fix("");
    let host = f.root().join("host-saves/example");
    f.write_config(&format!(
        "{EXAMPLE}\n[[game.saves]]\nhost = \"{}\"\nsandbox = \"${{PREFIX}}/{SAVE_DIR}\"\n",
        host.display()
    ));
    let p = f.p("stream-a", "example-game");
    make_prefix(&p, "from stream-a");
    for side in [p.join("pfx").join(SAVE_DIR), host.clone()] {
        put(&side.join("save.dat"), "progress");
        stamp(&side.join("save.dat"));
    }
    let folder = Folder::open_beneath(&host, &[], false).unwrap();
    let manifest = tree::scan(&folder, &tree::walk(&folder).unwrap().files, None).unwrap();
    let appid = f.game("example-game").appid();
    let session =
        format!("/home/player/.local/share/Steam/steamapps/compatdata/{appid}/pfx/{SAVE_DIR}");
    let own = f.data().join("saves/stream-a/example-game");
    put(
        &own.join("state.json"),
        &json!({
            "last_sync": 1700000000.0,
            "pairs": {"0": {
                "identity": [host.display().to_string(), session],
                "manifest": manifest,
                "status": "synced",
                "synced_at": 1700000000.0
            }}
        })
        .to_string(),
    );
    put(
        &own.join("pairs.json"),
        &json!([{"host": host.display().to_string(), "sandbox": session}]).to_string(),
    );
    let change = PrefixChange {
        mode: api::PrefixMode::Shared,
        from_sandbox: None,
        keep_sync: None,
    };
    game_ops::set_prefix(
        &f.ctx(),
        Caller::Local,
        &gid("example-game"),
        change,
        &Quiet,
    )
    .unwrap();
    // The next start writes the pairs of the shared vault; the session
    // binds the host folder at the staging path, here the folder itself.
    let ctx = f.ctx();
    let cfg = config::load(&ctx).unwrap();
    let all = games(&f);
    let kept: Vec<&Game> = all.iter().collect();
    let p = plan::for_session(&ctx, &cfg, &sid("stream-a"), &kept, &|g| {
        podstage_core::podman::argv::reach(
            &ctx,
            &cfg,
            &sid("stream-a"),
            g,
            &podstage_core::games::places::KeptLibraries::for_call(),
        )
    })
    .unwrap();
    assert_eq!(p.shared_vaults, [gid("example-game")]);
    let shared = f.data().join("saves/_shared/example-game");
    let mut pairs: Vec<VaultPair> =
        serde_json::from_str(&fs::read_to_string(shared.join("pairs.json")).unwrap()).unwrap();
    let state: Value =
        serde_json::from_str(&fs::read_to_string(shared.join("state.json")).unwrap()).unwrap();
    assert_eq!(
        state["pairs"]["0"]["identity"],
        json!([pairs[0].host_real, pairs[0].sandbox]),
        "the plan spells the merged identity"
    );
    pairs[0].host = host.display().to_string();
    fs::write(
        shared.join("pairs.json"),
        serde_json::to_vec(&pairs).unwrap(),
    )
    .unwrap();
    let before = Vault::open(&shared).unwrap().snapshot_names();
    f.w.procs().add_complete(4242, "podstage");
    let out = engine::pre(&ctx, &Vault::open(&shared).unwrap(), "example-game", 4242).unwrap();
    let state: Value =
        serde_json::from_str(&fs::read_to_string(shared.join("state.json")).unwrap()).unwrap();
    assert_eq!(state["pairs"]["0"]["status"], "synced", "{:?}", out.lines);
    assert!(state["pairs"]["0"].get("conflict").is_none(), "{state}");
    assert_eq!(
        Vault::open(&shared).unwrap().snapshot_names(),
        before,
        "nothing snapshotted"
    );
    assert_eq!(
        fs::read_to_string(host.join("save.dat")).unwrap(),
        "progress"
    );
}
