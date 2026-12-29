//! The save plan of a session start: staging binds, vault folders with
//! their locks and `pairs.json`, the scope per game, and what is left out
//! (F-SAV-01 to F-SAV-03, R-SAV-21 to R-SAV-23, R-SAV-26).

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use podstage_core::config;
use podstage_core::games::model::{self, Game, Roots};
use podstage_core::podman::argv;
use podstage_core::prefix::lock;
use podstage_core::run::Outcome;
use podstage_core::saves::host;
use podstage_core::saves::plan::{self, Missing, StagingBind};
use podstage_testkit::covers;

use crate::support::*;

const SHARED: &str = r#"
[[game]]
id = "example-game"
name = "Example Game"
kind = "proton"
target = "/srv/games/example/Example.exe"
compat_tool = "GE-Proton9-20"
prefix_mode = "shared"
[[game.saves]]
host = "~/Documents/Example Game"
sandbox = "${PREFIX}/drive_c/users/steamuser/Documents/Example Game"
"#;

const NATIVE: &str = r#"
[[game]]
id = "demo-racer"
name = "Demo Racer"
kind = "native"
target = "/srv/games/racer/racer.sh"
prefix_mode = "none"
[[game.saves]]
host = "~/.local/share/demo-racer"
"#;

const OFF: &str = r#"
[[game]]
id = "sample-quest"
name = "Sample Quest"
kind = "proton"
target = "/srv/games/quest/Quest.exe"
compat_tool = "proton_experimental"
prefix_mode = "parallel"
save_sync = false
[[game.saves]]
host = "~/quest"
"#;

const LOCKED: &str = r#"
[[game]]
id = "demo-racer"
name = "Demo Racer"
kind = "proton"
target = "/srv/games/racer/racer.exe"
compat_tool = "GE-Proton9-20"
prefix_mode = "shared"
host_lock = "racer\\.exe --online"
[[game.saves]]
host = "~/racer"
sandbox = "${PREFIX}/drive_c/users/steamuser/Saved Games/Racer"
"#;

pub fn games(f: &Fix) -> Vec<Game> {
    let ctx = f.ctx();
    let cfg = config::load(&ctx).unwrap();
    model::all(&cfg, &Roots::resolve(&ctx.paths)).unwrap()
}

pub fn host_home(f: &Fix) -> PathBuf {
    Roots::resolve(&f.ctx().paths).host_home.unwrap()
}

pub fn plan_of(f: &Fix) -> plan::SavePlan {
    let ctx = f.ctx();
    let cfg = config::load(&ctx).unwrap();
    let all = games(f);
    let kept: Vec<&Game> = all.iter().collect();
    let reach = |g: &Game| {
        argv::reach(
            &ctx,
            &cfg,
            &sid("stream-a"),
            g,
            &podstage_core::games::places::KeptLibraries::for_call(),
        )
    };
    plan::for_session(&ctx, &cfg, &sid("stream-a"), &kept, &reach).unwrap()
}

fn text(path: &Path) -> String {
    fs::read_to_string(path).unwrap()
}

#[test]
fn test_pairs_and_binds_for_shared_and_per_sandbox_vaults() {
    covers!(
        "F-SAV-01", "F-SAV-02", "F-SAV-03", "F-GAM-17", "R-SAV-21", "R-SAV-26"
    );
    let f = fix(&format!("{SHARED}{NATIVE}{OFF}"));
    let home = host_home(&f);
    let data = f.data();
    let p = plan_of(&f);
    let example = home.join("Documents/Example Game");
    let racer = home.join(".local/share/demo-racer");
    assert_eq!(
        p.binds,
        [
            StagingBind {
                host: example.clone(),
                dest: "/run/podstage-saves/example-game/0".into()
            },
            StagingBind {
                host: racer.clone(),
                dest: "/run/podstage-saves/demo-racer/0".into()
            }
        ]
    );
    assert!(example.is_dir() && racer.is_dir(), "never synced: made");
    assert!(
        !home.join("quest").exists(),
        "sync off: nothing bound or made"
    );
    assert_eq!(p.shared_vaults, [gid("example-game")]);
    assert_eq!(p.sandbox_vaults, [gid("demo-racer")]);
    let shared = data.join("saves/_shared/example-game");
    let own = data.join("saves/stream-a/demo-racer");
    assert_eq!(p.roots, [data.join("saves/stream-a"), shared.clone()]);
    assert_eq!(
        p.env(),
        format!(
            "{}:{}",
            data.join("saves/stream-a").display(),
            shared.display()
        )
    );
    assert_eq!(p.vaults.get(&gid("demo-racer")), Some(&own));
    assert!(p.pending.is_empty(), "{:?}", p.pending);
    let prefix_lock = lock::path(&f.ctx(), &f.s("example-game"));
    assert_eq!(
        text(&shared.join("pairs.json")),
        format!(
            "[\n {{\n  \"host\": \"/run/podstage-saves/example-game/0\",\n  \"sandbox\": \"{}\",\n  \
             \"host_real\": \"{}\",\n  \"lock\": \"{}\"\n }}\n]\n",
            f.s("example-game")
                .join("pfx/drive_c/users/steamuser/Documents/Example Game")
                .display(),
            example.display(),
            prefix_lock.display()
        )
    );
    assert_eq!(
        text(&own.join("pairs.json")),
        format!(
            "[\n {{\n  \"host\": \"/run/podstage-saves/demo-racer/0\",\n  \"sandbox\": \
             \"/home/player/.local/share/demo-racer\",\n  \"host_real\": \"{}\"\n }}\n]\n",
            racer.display()
        )
    );
    for lock in [
        shared.join("lock"),
        own.join("lock"),
        data.join("locks/save-example-game.lock"),
        data.join("locks/save-demo-racer.lock"),
    ] {
        assert!(lock.is_file(), "{}", lock.display());
    }
    assert_eq!(
        p.save_locks,
        [
            data.join("locks/save-example-game.lock"),
            data.join("locks/save-demo-racer.lock")
        ]
    );
    assert!(!data.join("saves/stream-a/sample-quest").exists());
    // A second start with the same pairs leaves the file as it is.
    let old = SystemTime::now() - Duration::from_secs(3600);
    let file = fs::File::options()
        .write(true)
        .open(own.join("pairs.json"))
        .unwrap();
    file.set_modified(old).unwrap();
    plan_of(&f);
    let mtime = fs::metadata(own.join("pairs.json"))
        .unwrap()
        .modified()
        .unwrap();
    assert_eq!(mtime, old, "written only on change");
    // The vault follows the id, not the name (R-SAV-26).
    f.write_config(&format!(
        "{SHARED}{}{OFF}",
        NATIVE.replace("name = \"Demo Racer\"", "name = \"Demo Racer Deluxe\"")
    ));
    let renamed = games(&f)
        .into_iter()
        .find(|g| g.id == gid("demo-racer"))
        .unwrap();
    assert_eq!(
        plan::vault_dir(&f.ctx().paths, &sid("stream-a"), &renamed),
        own
    );
    // A host folder in a Wine user folder maps into the game's own prefix
    // (proton, umu); below the host home into the sandbox home.
    let roots = Roots::resolve(&f.ctx().paths);
    let quest = games(&f)
        .into_iter()
        .find(|g| g.id == gid("sample-quest"))
        .unwrap();
    assert_eq!(
        plan::default_sandbox_path(
            &f.ctx().paths,
            &roots,
            &quest,
            "/srv/prefixes/q/drive_c/users/me/Saved Games/Quest"
        ),
        "${PREFIX}/drive_c/users/steamuser/Saved Games/Quest"
    );
    assert_eq!(
        plan::default_sandbox_path(
            &f.ctx().paths,
            &roots,
            &renamed,
            "/srv/prefixes/q/drive_c/users/me/x"
        ),
        "/srv/prefixes/q/drive_c/users/me/x",
        "native: no prefix"
    );
}

#[test]
fn test_host_locked_vault_is_skipped_with_a_reason() {
    covers!("R-SAV-17", "R-SAV-23", "T-SAV-14");
    let f = fix(&format!("{SHARED}{LOCKED}"));
    f.w.procs().add_complete(2001, "racer.exe").cmdline([
        "/srv/games/racer/racer.exe",
        "--online",
        "",
    ]);
    let data = f.data();
    let p = plan_of(&f);
    assert_eq!(
        p.pending,
        [
            "game 'demo-racer' runs on the desktop (pid 2001): save folders not synced in this \
          session, the sandbox keeps its saves"
        ]
    );
    assert!(
        p.binds
            .iter()
            .all(|b| !b.dest.starts_with("/run/podstage-saves/demo-racer"))
    );
    assert!(
        !data.join("saves/_shared/demo-racer").exists(),
        "no vault write"
    );
    assert!(!host_home(&f).join("racer").exists(), "no host folder made");
    assert_eq!(p.shared_vaults, [gid("example-game")]);
    // The final reconcile at the stop skips its vault, by path.
    f.session_runs("stream-a");
    f.w.run()
        .on(
            "podman",
            ["container", "inspect", "--format", "{{.State.Pid}}"],
        )
        .ok("3000\n");
    f.w.procs()
        .add_complete(3000, "catatonit")
        .ns(4_026_532_900)
        .cmdline(["/run/podman-init"]);
    f.w.run().on("podman", ["exec"]).answer(Outcome::Ran {
        status: 0,
        out: String::new(),
        err: String::new(),
        truncated: false,
    });
    let all = games(&f);
    let kept: Vec<&Game> = all.iter().collect();
    host::at_stop(&f.ctx(), &sid("stream-a"), "aaaaaaaaaaaa", &kept, &[]).unwrap();
    let exec =
        f.w.run()
            .calls()
            .into_iter()
            .find(|c| c.args.first().is_some_and(|a| a == "exec"))
            .unwrap();
    let args: Vec<String> = exec
        .args
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let at = args.iter().position(|a| a == "saves").unwrap();
    assert_eq!(
        args[at..],
        [
            "saves".to_owned(),
            "reconcile".into(),
            format!(
                "{}:{}",
                data.join("saves/_shared/example-game").display(),
                data.join("saves/_shared/demo-racer").display()
            ),
            "--final".into(),
            "--skip".into(),
            data.join("saves/_shared/demo-racer").display().to_string()
        ]
    );
    // A held prefix lock: the vault's pairs.json is left as it is.
    f.w.procs().remove(2001);
    fs::remove_file(data.join("saves/_shared/example-game/pairs.json")).unwrap();
    let _held = game_holds(&f.ctx(), &f.s("example-game"));
    let p = plan_of(&f);
    assert_eq!(p.pending.len(), 1, "{:?}", p.pending);
    assert!(
        p.pending[0].starts_with("game 'example-game': its prefix is in use; "),
        "{:?}",
        p.pending
    );
    assert!(!data.join("saves/_shared/example-game/pairs.json").exists());
}

#[test]
fn test_synced_host_folder_is_never_recreated() {
    covers!("R-SAV-21", "T-SAV-19");
    let f = fix(NATIVE);
    let home = host_home(&f);
    let racer = home.join(".local/share/demo-racer");
    // Synced before, for these folders: missing now means unmounted.
    let vault = f.data().join("saves/stream-a/demo-racer");
    let identity = [
        racer.display().to_string(),
        "/home/player/.local/share/demo-racer".to_owned(),
    ];
    put(
        &vault.join("state.json"),
        &serde_json::json!({"pairs": {"0": {"identity": identity, "manifest": {}, "status": "synced"}}})
            .to_string(),
    );
    let p = plan_of(&f);
    assert!(p.binds.is_empty());
    assert_eq!(
        p.pending,
        [format!(
            "game 'demo-racer': save folder {} is missing; it synced before, so it is not \
             recreated empty (unmounted drive or moved folder?); not synced, the sandbox keeps \
             its saves",
            racer.display()
        )]
    );
    assert!(!racer.exists());
    // A state that does not read counts as synced.
    put(&vault.join("state.json"), "{not json");
    assert!(plan_of(&f).binds.is_empty());
    assert!(!racer.exists());
    // Another identity (another session path): never synced, made.
    put(
        &vault.join("state.json"),
        &serde_json::json!({"pairs": {"0": {"identity": [identity[0], "/home/player/x"], "manifest": {}}}})
            .to_string(),
    );
    assert_eq!(plan_of(&f).binds.len(), 1);
    assert!(racer.is_dir());
    // Inside a Wine prefix without drive_c: the pair waits.
    let pfx = f.root().join("prefixes/q");
    fs::create_dir_all(&pfx).unwrap();
    let inside = pfx.join("drive_c/users/me/Saved Games/Quest");
    assert_eq!(
        plan::missing_host(&inside, false),
        Missing::Pending("lies in a Wine prefix that is not set up yet (no drive_c)".into())
    );
    let file = f.root().join("a-file");
    fs::write(&file, "").unwrap();
    assert_eq!(
        plan::missing_host(&file, false),
        Missing::Problem("is not a folder".into())
    );
    assert_eq!(
        plan::missing_host(&f.root().join("new/folder"), false),
        Missing::Create
    );
    assert!(!inside.exists());
}

const WRITES_SHARED: &str = r#"
[[game]]
id = "sample-quest"
name = "Sample Quest"
kind = "native"
target = "/srv/games/quest/quest.sh"
prefix_mode = "none"
mounts = ["~/shared:rw"]
"#;

const SAVES_BEHIND_LINKS: &str = r#"
[[game]]
id = "demo-racer"
name = "Demo Racer"
kind = "native"
target = "/srv/games/racer/racer.sh"
prefix_mode = "none"
[[game.saves]]
host = "~/shared/sub/saves"
[[game.saves]]
host = "~/Games/racer/saves"
"#;

/// A missing host folder is made with no link followed below a folder a
/// session writes: a link planted there leaves the pair waiting and
/// nothing is made where it points. A link of the user elsewhere (a games
/// folder on another disk) is followed.
#[test]
fn test_host_folder_is_made_through_no_planted_link() {
    covers!("R-SAV-21", "R-GAM-19");
    let f = fix(&format!("{WRITES_SHARED}{SAVES_BEHIND_LINKS}"));
    let home = host_home(&f);
    let (outside, disk) = (f.root().join("outside"), f.root().join("disk/Games"));
    for dir in [&home.join("shared"), &outside, &disk] {
        fs::create_dir_all(dir).unwrap();
    }
    std::os::unix::fs::symlink(&outside, home.join("shared/sub")).unwrap();
    std::os::unix::fs::symlink(&disk, home.join("Games")).unwrap();
    let p = plan_of(&f);
    assert!(!outside.join("saves").exists(), "made through the link");
    assert_eq!(
        p.binds,
        [StagingBind {
            host: home.join("Games/racer/saves"),
            dest: "/run/podstage-saves/demo-racer/1".into()
        }]
    );
    assert!(disk.join("racer/saves").is_dir());
    assert_eq!(
        p.pending,
        [format!(
            "game 'demo-racer': save folder {} cannot be created (a link below a folder a \
             session writes); not synced, the sandbox keeps its saves",
            home.join("shared/sub/saves").display()
        )]
    );
}
