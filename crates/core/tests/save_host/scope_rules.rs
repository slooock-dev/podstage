//! The vault scope of a game on a shared prefix: one vault for every
//! sandbox only while each pair's session side lies in the prefix, else
//! one per sandbox, so a sandbox's own copy never pushes over the host
//! and an older shared vault never decides a first sync (F-SAV-02).

use std::fs;
use std::path::{Component, Path, PathBuf};

use podstage_core::config::{self, SANDBOX_HOME};
use podstage_core::games::model::{Game, PrefixMode, Roots};
use podstage_core::prefix;
use podstage_core::saves::candidates;
use podstage_core::saves::engine::{self, Ending};
use podstage_core::saves::plan;
use podstage_core::saves::vault::Vault;
use podstage_proto::Code;
use podstage_proto::api::{SaveScope, Side};
use podstage_proto::session_files::{VaultPair, VaultStateFile};
use podstage_testkit::covers;

use super::bench::{self, Bench, GAME, RUNNER};
use super::plan_rules::plan_of;
use super::support::{fix, sid};
use podstage_core::prefix::lock;

/// `example-game` on the shared prefix, its one pair's session side as
/// `side`.
fn shared_with(side: &str) -> String {
    format!(
        r#"
[[game]]
id = "example-game"
name = "Example Game"
kind = "proton"
target = "/srv/games/example/Example.exe"
compat_tool = "GE-Proton9-20"
prefix_mode = "shared"
[[game.saves]]
host = "~/Saves/Example"
sandbox = "{side}"
"#
    )
}

/// A session side spelled below `${PREFIX}` that folds to
/// `${SANDBOX_HOME}/Saves/Example`: the config's rule reads the spelling,
/// the session the folded path.
fn out_of_prefix(root: &str) -> String {
    let ups = Path::new(root)
        .components()
        .filter(|c| matches!(c, Component::Normal(_)))
        .count();
    format!(
        "${{PREFIX}}{}{SANDBOX_HOME}/Saves/Example",
        "/..".repeat(ups)
    )
}

/// The game of a world whose pair leaves the shared prefix.
fn escaped(f: &super::support::Fix) -> Game {
    f.write_config(&shared_with("${PREFIX}/drive_c/users/steamuser/Saves"));
    let root = f.game(GAME).prefix().root().unwrap().to_owned();
    f.write_config(&shared_with(&out_of_prefix(&root)));
    f.game(GAME)
}

#[test]
fn test_a_save_folder_outside_the_shared_prefix_keeps_a_vault_per_sandbox() {
    covers!("F-SAV-02", "R-SAV-26");
    let f = fix(&shared_with("${SANDBOX_HOME}/Saves/Example"));
    // Written outside the prefix, the config refuses the game.
    let e = config::load(&f.ctx()).unwrap_err();
    assert_eq!(e.code, Code::ConfigInvalid, "{e}");
    assert!(e.detail.contains("must lie under ${PREFIX}"), "{e}");

    // Folded out of it: the game runs on the shared prefix, its saves are
    // each sandbox's own.
    let game = escaped(&f);
    let ctx = f.ctx();
    assert_eq!(game.prefix().mode(), PrefixMode::Shared);
    let pair = &game.saves[0];
    let side = plan::sandbox_path(
        &ctx.paths,
        &Roots::resolve(&ctx.paths),
        &game,
        &pair.host,
        &pair.sandbox,
    )
    .unwrap();
    assert_eq!(side, format!("{SANDBOX_HOME}/Saves/Example"));
    assert_eq!(prefix::outside_pair(&game), Some(pair.sandbox.as_str()));
    assert_eq!(plan::scope(&game), SaveScope::Sandbox);
    let saves = ctx.paths.saves_dir();
    for name in ["stream-a", "stream-b"] {
        assert_eq!(
            plan::vault_dir(&ctx.paths, &sid(name), &game),
            saves.join(name).join(GAME)
        );
        assert_eq!(
            plan::session_roots(&ctx.paths, &sid(name), &[&game]),
            [saves.join(name)]
        );
    }

    // A `..` that stays in the prefix keeps the one vault.
    f.write_config(&shared_with(
        "${PREFIX}/drive_c/users/../users/steamuser/Saves",
    ));
    let game = f.game(GAME);
    assert_eq!(prefix::outside_pair(&game), None);
    assert_eq!(plan::scope(&game), SaveScope::Shared);
    assert_eq!(
        plan::vault_dir(&ctx.paths, &sid("stream-a"), &game),
        saves.join("_shared").join(GAME)
    );
}

/// The copy of each sandbox, swapped into the bench's one sandbox
/// folder for its session: the pair's session spelling is the same in
/// every sandbox, the folder behind it is the sandbox's own.
struct Homes {
    stash: PathBuf,
}

impl Homes {
    fn new(b: &Bench) -> Homes {
        let stash = b.root.join("homes");
        for name in ["stream-a", "stream-b"] {
            fs::create_dir_all(stash.join(name)).unwrap();
        }
        fs::remove_dir_all(b.sandbox(0)).unwrap();
        Homes { stash }
    }

    fn of(&self, name: &str) -> PathBuf {
        self.stash.join(name)
    }

    /// A session of `name` with its vault at `dir`: pre, then `play` on
    /// the sandbox folder, then the runner's post.
    fn session(&self, b: &Bench, name: &str, dir: &Path, play: impl FnOnce(&Path)) {
        fs::rename(self.of(name), b.sandbox(0)).unwrap();
        let vault = vault_at(b, dir);
        engine::pre(&b.ctx, &vault, GAME, RUNNER).unwrap();
        play(&b.sandbox(0));
        engine::post(&b.ctx, &vault, Ending::Returned).unwrap();
        fs::rename(b.sandbox(0), self.of(name)).unwrap();
    }
}

/// The vault folder `dir` as a start makes it, with the bench's pair.
fn vault_at(b: &Bench, dir: &Path) -> Vault {
    fs::create_dir_all(dir).unwrap();
    fs::write(dir.join("lock"), "").unwrap();
    fs::write(
        dir.join("pairs.json"),
        serde_json::to_vec(&[b.pair(0)]).unwrap(),
    )
    .unwrap();
    Vault::open(dir).unwrap()
}

fn text(dir: &Path) -> String {
    fs::read_to_string(dir.join("s.sav")).unwrap()
}

#[test]
fn test_two_sandboxes_never_push_an_older_copy_over_the_host() {
    covers!("F-SAV-02", "R-SAV-03");
    let f = fix("");
    let game = escaped(&f);
    let b = Bench::new(1);
    let homes = Homes::new(&b);
    let a = plan::vault_dir(&b.ctx.paths, &sid("stream-a"), &game);
    let bv = plan::vault_dir(&b.ctx.paths, &sid("stream-b"), &game);
    bench::put(&b.host(0), "s.sav", "one");
    // stream-b takes the host's copy and plays nothing.
    homes.session(&b, "stream-b", &bv, |_| {});
    assert_eq!(text(&homes.of("stream-b")), "one");
    // stream-a takes it, saves anew, posts to the host.
    homes.session(&b, "stream-a", &a, |s| bench::put(s, "s.sav", "second"));
    assert_eq!(text(&b.host(0)), "second");
    // stream-b again with its older copy: the host's newer one comes in,
    // the older never goes out.
    homes.session(&b, "stream-b", &bv, |_| {});
    assert_eq!(text(&b.host(0)), "second");
    assert_eq!(text(&homes.of("stream-b")), "second");
}

#[test]
fn test_an_old_shared_vault_of_such_a_game_gives_a_safe_first_sync() {
    covers!("F-SAV-02", "R-SAV-04");
    let f = fix("");
    let game = escaped(&f);
    let b = Bench::new(1);
    let homes = Homes::new(&b);
    // The one vault the game kept while its saves counted as shared:
    // stream-b's copy agreed with the host there.
    let shared = b.ctx.paths.saves_dir().join("_shared").join(GAME);
    bench::put(&b.host(0), "s.sav", "host");
    homes.session(&b, "stream-b", &shared, |_| {});
    let kept = bench::files(&shared);
    // stream-a's own copy differs. Its first sync in its own vault keeps
    // both sides as they are, snapshots both and opens a conflict; the
    // old vault's agreed state decides nothing.
    bench::put(&homes.of("stream-a"), "s.sav", "older");
    let a = plan::vault_dir(&b.ctx.paths, &sid("stream-a"), &game);
    homes.session(&b, "stream-a", &a, |_| {});
    assert_eq!(text(&b.host(0)), "host");
    assert_eq!(text(&homes.of("stream-a")), "older");
    let state: VaultStateFile =
        serde_json::from_slice(&fs::read(a.join("state.json")).unwrap()).unwrap();
    assert_eq!(state.pairs["0"].status.as_deref(), Some("conflict"));
    let snapshots = fs::read_dir(a.join("snapshots")).unwrap().count();
    assert_eq!(snapshots, 2);
    assert_ne!(a, shared);
    assert_eq!(bench::files(&shared), kept);
}

#[test]
fn test_a_climbing_side_still_reads_and_locks_the_shared_prefix() {
    covers!("F-SAV-02", "R-SAV-14");
    let f = fix("");
    let game = escaped(&f);
    let ctx = f.ctx();
    let root = PathBuf::from(game.prefix().root().unwrap());
    fs::create_dir_all(root.join("drive_c")).unwrap();
    let place = candidates::own_place(&Roots::resolve(&ctx.paths), &game, None).unwrap();
    assert_eq!(
        place.side,
        Side::Sandbox,
        "the shared prefix is no host folder"
    );

    plan_of(&f);
    let dir = plan::vault_dir(&ctx.paths, &sid("stream-a"), &game);
    let pairs: Vec<VaultPair> =
        serde_json::from_slice(&fs::read(dir.join("pairs.json")).unwrap()).unwrap();
    let held = lock::path(&ctx, game.prefix().host_folder().unwrap().path());
    assert_eq!(pairs[0].lock.as_deref(), held.to_str());
}
