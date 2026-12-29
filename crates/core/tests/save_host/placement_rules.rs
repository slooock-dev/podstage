//! Where a save pair's session side may lie (R-SAV-22): the placement
//! rules, and what a session reaches of a game's files, read from what its
//! start mounts (`argv::reach`, the one source).

use std::cell::Cell;
use std::fs;
use std::path::Path;

use podstage_core::config::{self, Config};
use podstage_core::games::model::{Game, Roots};
use podstage_core::games::places::{Reach, SessionReach};
use podstage_core::podman::argv;
use podstage_core::saves::{plan, status};
use podstage_proto::api::VaultStatus;
use podstage_testkit::covers;

use super::plan_rules::{games, host_home, plan_of};
use crate::support::*;

/// The problems of `game`'s pairs in `sandbox`, with what its session
/// reaches as the start reads it.
fn problems_in(f: &Fix, cfg: &Config, sandbox: &str, game: &Game) -> Vec<String> {
    let ctx = f.ctx();
    let entry = cfg.sandboxes.iter().find(|s| s.name.as_str() == sandbox);
    let make = || {
        argv::reach(
            &ctx,
            cfg,
            &sid(sandbox),
            game,
            &podstage_core::games::places::KeptLibraries::for_call(),
        )
    };
    let roots = Roots::resolve(&ctx.paths);
    plan::problems(&ctx.paths, &roots, &Reach::new(&make), entry, game)
}

#[test]
fn test_pair_placement() {
    covers!("R-SAV-22");
    let f = fix("");
    let data = f.data();
    let share = f.root().join("srv/share");
    fs::create_dir_all(&share).unwrap();
    let pairs = [
        ("relative/x", ""),
        ("/srv/a:b", ""),
        ("/usr/lib/saves", ""),
        ("~", ""),
        (&*format!("{}/x", data.join("saves").display()), ""),
        (&*format!("{}/x", data.join("games").display()), ""),
        ("/srv/s1", "${PREFIX}/x"),
        ("/srv/s2", "/home/player"),
        ("/srv/s3", "/home/player/.local/share/Steam/config"),
        ("/srv/s4", "/home/player/.steam/x"),
        ("/srv/s5", "/run/podstage-saves/x"),
        ("/srv/s6", "/etc/x"),
        ("/srv/s7", &*format!("{}/x", share.display())),
        ("/srv/s8", "relative"),
        ("/srv/s9", "/home/player/.local/share/podstage/x"),
        ("/srv/ok", "/home/player/Saves/Racer"),
    ]
    .map(|(h, s)| (h.to_owned(), s.to_owned()));
    let mut toml = String::from(
        "\n[[game]]\nid = \"demo-racer\"\nname = \"Demo Racer\"\nkind = \"native\"\n\
         target = \"/srv/games/racer/racer.sh\"\nprefix_mode = \"none\"\n",
    );
    for (h, s) in &pairs {
        toml.push_str(&format!(
            "[[game.saves]]\nhost = \"{h}\"\nsandbox = \"{s}\"\n"
        ));
    }
    toml.push_str(
        "\n[[game]]\nid = \"example-game\"\nname = \"Example Game\"\nkind = \"proton\"\n\
         target = \"/srv/games/example/Example.exe\"\ncompat_tool = \"GE-Proton9-20\"\n\
         prefix_mode = \"parallel\"\n[[game.saves]]\nhost = \"/srv/e\"\nsandbox = \
         \"/home/player/.local/share/Steam/steamapps/compatdata/4242/pfx/drive_c/x\"\n",
    );
    f.w.config(&format!(
        "schema = 1\n\n[[sandbox]]\nname = \"stream-a\"\nport_base = 47989\n\
         extra_mounts = [\"{}:rw\"]\n{toml}",
        share.display()
    ));
    let ctx = f.ctx();
    let cfg = config::load(&ctx).unwrap();
    let all = games(&f);
    let home = host_home(&f);
    let why = problems_in(&f, &cfg, "stream-a", &all[0]);
    let tag = |i: usize| format!("game 'demo-racer', save folder {i}: ");
    let want = [
        "the host folder must be an absolute path (got 'relative/x')".to_owned(),
        "':' is not allowed in a save folder (/srv/a:b)".into(),
        "/usr/lib/saves is a system path".into(),
        format!("{} holds the whole host home", home.display()),
        format!(
            "{}/x overlaps the save sync vaults ({})",
            data.join("saves").display(),
            data.join("saves").display()
        ),
        format!(
            "{}/x overlaps podstage's game prefixes ({})",
            data.join("games").display(),
            data.join("games").display()
        ),
        "${PREFIX} needs a Wine prefix, the game is native".into(),
        "/home/player holds the whole sandbox home".into(),
        "/home/player/.local/share/Steam/config lies in the sandbox Steam (only below a Proton \
         prefix)"
            .into(),
        "/home/player/.steam/x overlaps the sandbox's .steam".into(),
        "/run/podstage-saves/x lies in the save sync staging folder /run/podstage-saves".into(),
        "/etc/x is a system path".into(),
        format!(
            "{}/x lies in {}, which the session shares live with the host; drop that share, \
             save sync replaces it",
            share.display(),
            share.display()
        ),
        "the session path must be an absolute path (got 'relative')".into(),
        "/home/player/.local/share/podstage/x overlaps the sandbox's .local/share/podstage".into(),
    ];
    let want: Vec<String> = want
        .iter()
        .enumerate()
        .map(|(i, w)| format!("{}{w}", tag(i + 1)))
        .collect();
    assert_eq!(why, want);
    // Below a Proton prefix in the sandbox Steam: allowed.
    assert!(problems_in(&f, &cfg, "stream-a", &all[1]).is_empty());
}

/// A session side the session does not have (outside the sandbox HOME and
/// every folder a start mounts) leaves its game out of the save plan with
/// the way to write the sandbox home: `~` keeps naming the host home. A
/// side in a host library, a game folder, a game's own mount or an extra
/// mount of the sandbox (read-only too: the overlay takes writes) syncs.
#[test]
fn test_session_side_must_be_in_the_session() {
    covers!("R-SAV-22", "F-SAV-01");
    let f = fix("");
    let root = f.root();
    let steam = f.w.host_steam().library("lib2");
    let lib = steam.library_path("lib2").join("steamapps/common/Quest");
    for dir in ["srv/extras", "srv/media", "srv/games/quest"] {
        fs::create_dir_all(root.join(dir)).unwrap();
    }
    let srv = root.join("srv");
    let srv = srv.display();
    let games = format!(
        r#"
[[game]]
id = "demo-racer"
name = "Demo Racer"
kind = "native"
target = "/srv/games/racer/racer.sh"
prefix_mode = "none"
[[game.saves]]
host = "~/saves/racer"
sandbox = "~/.local/share/demo-racer"

[[game]]
id = "example-game"
name = "Example Game"
kind = "native"
target = "/srv/games/example/example.sh"
prefix_mode = "none"
[[game.saves]]
host = "/srv/saves/example"

[[game]]
id = "sample-quest"
name = "Sample Quest"
kind = "native"
target = "{srv}/games/quest/quest.sh"
prefix_mode = "none"
mounts = ["{srv}/extras"]
[[game.saves]]
host = "~/saves/q1"
[[game.saves]]
host = "~/saves/q2"
sandbox = "${{SANDBOX_HOME}}/Saves/Quest"
[[game.saves]]
host = "~/saves/q3"
sandbox = "{srv}/games/quest/saves"
[[game.saves]]
host = "~/saves/q4"
sandbox = "{srv}/extras/quest"
[[game.saves]]
host = "~/saves/q5"
sandbox = "{srv}/media/quest"
[[game.saves]]
host = "~/saves/q6"
sandbox = "{}/saves"
"#,
        lib.display()
    );
    f.w.config(&format!(
        "schema = 1\n\n[[sandbox]]\nname = \"stream-a\"\nport_base = 47989\n\
         extra_mounts = [\"{srv}/media\"]\n{games}"
    ));
    let home = host_home(&f);
    let plan = plan_of(&f);
    let want = [
        format!(
            "game 'demo-racer', save folder 1: {}/.local/share/demo-racer is not in the \
             session, which has only the sandbox home and the folders it mounts; ~ is the \
             host home; write ${{SANDBOX_HOME}}/.local/share/demo-racer for the sandbox home; \
             not synced, the sandbox keeps its saves",
            home.display()
        ),
        "game 'example-game', save folder 1: /srv/saves/example is not in the session, which \
         has only the sandbox home and the folders it mounts; write the sandbox home as \
         ${SANDBOX_HOME}; not synced, the sandbox keeps its saves"
            .to_owned(),
    ];
    assert_eq!(plan.pending, want);
    assert_eq!(plan.binds.len(), 6, "{:?}", plan.binds);
    assert!(
        plan.binds
            .iter()
            .all(|b| b.host.parent() == Some(home.join("saves").as_path())),
        "{:?}",
        plan.binds
    );
}

/// The reach is what the start mounts, not what the config lists: a
/// read-only row whose path an overlay cannot carry (`,`) and an extra
/// mount the start leaves out (another sandbox's HOME) hold no save. A
/// game row that is no folder yet counts: the start mounts it once it is
/// there.
#[test]
fn test_a_folder_the_start_leaves_out_is_not_in_the_session() {
    covers!("R-SAV-22");
    let f = fix("");
    let other = f.home("stream-b");
    let comma = f.root().join("srv/a,b");
    fs::create_dir_all(&other).unwrap();
    fs::create_dir_all(&comma).unwrap();
    let toml = format!(
        r#"
[[game]]
id = "demo-racer"
name = "Demo Racer"
kind = "native"
target = "/srv/games/racer/racer.sh"
prefix_mode = "none"
mounts = ["{comma}", "/srv/later"]
[[game.saves]]
host = "/srv/saves/r1"
sandbox = "{comma}/saves"
[[game.saves]]
host = "/srv/saves/r2"
sandbox = "{other}/saves"
[[game.saves]]
host = "/srv/saves/r3"
sandbox = "/srv/later/saves"
"#,
        comma = comma.display(),
        other = other.display()
    );
    f.w.config(&format!(
        "schema = 1\n\n[[sandbox]]\nname = \"stream-a\"\nport_base = 47989\n\
         extra_mounts = [\"{}\"]\n\n[[sandbox]]\nname = \"stream-b\"\nport_base = 48289\n{toml}",
        other.display()
    ));
    let cfg = config::load(&f.ctx()).unwrap();
    let all = games(&f);
    let why = problems_in(&f, &cfg, "stream-a", &all[0]);
    assert_eq!(why.len(), 2, "{why:?}");
    let unreached = |p: &Path| format!("{}/saves is not in the session", p.display());
    assert!(why[0].contains(&unreached(&comma)), "{why:?}");
    assert!(why[1].contains(&unreached(&other)), "{why:?}");
}

/// With save sync off nothing is bound or synced: a pair outside the
/// session is no problem in the plan nor in the status. The rule holds for
/// a game that syncs.
#[test]
fn test_a_game_without_sync_has_no_reach_rule() {
    covers!("R-SAV-22", "F-SAV-04");
    let f = fix(r#"
[[game]]
id = "demo-racer"
name = "Demo Racer"
kind = "native"
target = "/srv/games/racer/racer.sh"
prefix_mode = "none"
save_sync = false
[[game.saves]]
host = "/srv/saves/racer"
"#);
    let ctx = f.ctx();
    let cfg = config::load(&ctx).unwrap();
    let game = &games(&f)[0];
    assert_eq!(
        problems_in(&f, &cfg, "stream-a", game),
        Vec::<String>::new()
    );
    let make = || {
        argv::reach(
            &ctx,
            &cfg,
            &sid("stream-a"),
            game,
            &podstage_core::games::places::KeptLibraries::for_call(),
        )
    };
    let shown = status::of(&ctx, &cfg, game, Some(&sid("stream-a")), &Reach::new(&make));
    assert_ne!(shown.status, VaultStatus::Problem, "{:?}", shown.problems);
    assert!(shown.pairs.iter().all(|p| p.status != VaultStatus::Problem));
}

/// A session side below the sandbox HOME needs nothing the start mounts:
/// the status reads no host library for it (it runs on every poll).
#[test]
fn test_a_side_in_the_sandbox_home_reads_no_mounts() {
    covers!("F-SAV-04");
    let f = fix(r#"
[[game]]
id = "demo-racer"
name = "Demo Racer"
kind = "native"
target = "/srv/games/racer/racer.sh"
prefix_mode = "none"
[[game.saves]]
host = "/srv/saves/r1"
sandbox = "${SANDBOX_HOME}/Saves/Racer"
[[game.saves]]
host = "~/saves/r2"
"#);
    let ctx = f.ctx();
    let cfg = config::load(&ctx).unwrap();
    let game = &games(&f)[0];
    let made = Cell::new(0);
    let make = || {
        made.set(made.get() + 1);
        SessionReach::new(Vec::new(), None)
    };
    let reach = Reach::new(&make);
    let shown = status::of(&ctx, &cfg, game, Some(&sid("stream-a")), &reach);
    assert!(shown.problems.is_empty(), "{:?}", shown.problems);
    assert_eq!(made.get(), 0, "no mounts read");
    // A side outside it asks once, whatever the number of pairs.
    assert!(!reach.has(Path::new("/srv/x")));
    assert!(!reach.has(Path::new("/srv/y")));
    assert_eq!(made.get(), 1);
}
