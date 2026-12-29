//! The guards before a vault write, one test each, every refusal with its
//! code and nothing written below the vault (R-SAV-17 to R-SAV-23).

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::sync::mpsc;

use podstage_core::config;
use podstage_core::error::{Error, Result};
use podstage_core::games::model::Game;
use podstage_core::locks;
use podstage_core::ops::saves as ops;
use podstage_core::run::{Caller, Outcome};
use podstage_core::saves::host;
use podstage_core::saves::plan;
use podstage_proto::Code;
use podstage_proto::api::Side;
use podstage_testkit::covers;

use crate::command_rules::{bytes_below, execs};
use crate::plan_rules::games;
use crate::support::*;

const SAVES: &str = r#"
[[game.saves]]
host = "~/saves/example"
sandbox = "${PREFIX}/drive_c/users/steamuser/Saved Games/Example"
"#;

/// A conflict in pair 0; the state as given when `state` is Some.
const CONFLICT: &str = "{\"pairs\": {\"0\": {\"status\": \"conflict\"}}}";

/// Example Game with one pair; its vault in `stream-a` holds a lock,
/// `pairs.json` and `state` as `state.json`.
fn with_vault(state: &str) -> (Fix, PathBuf) {
    let f = fix(&format!("{EXAMPLE}{SAVES}"));
    let vault = f.data().join("saves/stream-a/example-game");
    put(&vault.join("lock"), "");
    put(
        &vault.join("pairs.json"),
        "[{\"host\": \"/x\", \"sandbox\": \"/y\"}]\n",
    );
    put(&vault.join("state.json"), state);
    (f, vault)
}

/// `done` refused with `code` and a detail holding `detail`, nothing
/// written below `vault`.
fn refused<T: std::fmt::Debug>(
    vault: &Path,
    code: Code,
    detail: &str,
    done: impl FnOnce() -> Result<T>,
) {
    let before = bytes_below(vault);
    let e: Error = done().unwrap_err();
    assert_eq!(e.code, code, "{e:?}");
    assert!(e.detail.contains(detail), "{:?}", e.detail);
    assert_eq!(bytes_below(vault), before, "nothing written");
}

/// The session's engine answers every `podman exec` with `outcome`.
fn exec_answers(f: &Fix, outcome: Outcome) {
    f.w.run()
        .on("podman", ["exec"])
        .answer_with(move |_| outcome.clone());
}

fn ran_empty() -> Outcome {
    Outcome::Ran {
        status: 0,
        out: String::new(),
        err: String::new(),
        truncated: false,
    }
}

#[test]
fn test_request_refused_while_the_session_runs() {
    covers!("R-SAV-19");
    let (f, vault) = with_vault(CONFLICT);
    f.session_runs("stream-a");
    let (ctx, a, game) = (f.ctx(), sid("stream-a"), f.game("example-game"));
    refused(&vault, Code::SessionRunning, "stream-a runs", || {
        host::request(&ctx, &a, &game, Side::Host)
    });
    assert_eq!(execs(&f), 0);
}

#[test]
fn test_request_refused_while_an_older_session_runs() {
    covers!("R-SAV-19");
    let (f, vault) = with_vault(CONFLICT);
    f.old_session_runs();
    let (ctx, a, game) = (f.ctx(), sid("stream-a"), gid("example-game"));
    refused(&vault, Code::OtherSession, "older podstage", || {
        ops::resolve(&ctx, Caller::Local, &a, &game, "host")
    });
}

#[test]
fn test_request_refused_while_the_sandbox_starts() {
    covers!("R-SAV-19");
    let (f, vault) = with_vault(CONFLICT);
    let (ctx, a, game) = (f.ctx(), sid("stream-a"), gid("example-game"));
    let (held, release) = (mpsc::channel(), mpsc::channel::<()>());
    let other = ctx.clone();
    let holder = std::thread::spawn(move || {
        let _guard = locks::sandbox(&other, &sid("stream-a"), locks::SESSION_WAIT).unwrap();
        held.0.send(()).unwrap();
        release.1.recv().unwrap();
    });
    held.1.recv().unwrap();
    refused(&vault, Code::Busy, "stream-a", || {
        ops::resolve(&ctx, Caller::Local, &a, &game, "host")
    });
    release.0.send(()).unwrap();
    holder.join().unwrap();
}

#[test]
fn test_request_leaves_an_unreadable_state() {
    covers!("R-SAV-19");
    let (f, vault) = with_vault("{broken");
    let (ctx, a, game) = (f.ctx(), sid("stream-a"), gid("example-game"));
    refused(&vault, Code::StoreInvalid, "state.json", || {
        ops::resolve(&ctx, Caller::Local, &a, &game, "host")
    });
}

#[test]
fn test_resolve_leaves_an_unreadable_state() {
    covers!("R-SAV-18");
    let (f, vault) = with_vault("{broken");
    let (ctx, a, game) = (f.ctx(), sid("stream-a"), gid("example-game"));
    refused(&vault, Code::StoreInvalid, "state.json", || {
        ops::resolve(&ctx, Caller::Local, &a, &game, "host")
    });
}

#[test]
fn test_sync_in_session_leaves_an_unreadable_state() {
    covers!("R-SAV-18");
    let (f, vault) = with_vault("{broken");
    f.session_runs("stream-a");
    exec_answers(&f, ran_empty());
    let (ctx, a, game) = (f.ctx(), sid("stream-a"), gid("example-game"));
    refused(&vault, Code::StoreInvalid, "state.json", || {
        ops::sync(&ctx, Caller::Local, &a, &game)
    });
    assert_eq!(execs(&f), 1, "the reconcile ran, nothing after it");
}

#[test]
fn test_sync_names_a_failed_post() {
    covers!("R-SAV-18");
    let marker = "{\"pairs\": {}, \"running\": {\"game\": \"example-game\", \"pid\": 4242, \
                  \"since\": 1.0, \"ns\": null, \"start\": null, \"failed_at\": 2.0, \
                  \"error\": \"disk full\", \"fingerprint\": \"x\"}}";
    let (f, vault) = with_vault(marker);
    f.session_runs("stream-a");
    exec_answers(&f, ran_empty());
    let (ctx, a, game) = (f.ctx(), sid("stream-a"), gid("example-game"));
    let detail = format!(
        "Example Game: the sync after the game ended failed (disk full); see {}",
        vault.join("log.txt").display()
    );
    refused(&vault, Code::SaveRefused, &detail, || {
        ops::sync(&ctx, Caller::Local, &a, &game)
    });
    assert_eq!(execs(&f), 1, "the engine never ran after the reconcile");
}

#[test]
fn test_sync_without_an_answer_from_the_session() {
    covers!("R-SAV-18");
    let (f, vault) = with_vault(CONFLICT);
    f.session_runs("stream-a");
    exec_answers(&f, Outcome::NoAnswer);
    let (ctx, a, game) = (f.ctx(), sid("stream-a"), gid("example-game"));
    refused(&vault, Code::NoAnswer, "", || {
        ops::sync(&ctx, Caller::Local, &a, &game)
    });
}

#[test]
fn test_a_shared_game_no_sandbox_shows_is_refused() {
    covers!("R-SAV-18");
    let toml = format!("{EXAMPLE}{SAVES}").replace("\"parallel\"", "\"shared\"");
    let f = fix(&toml);
    f.w.config(&format!(
        "schema = 1\n\n[[sandbox]]\nname = \"stream-a\"\nport_base = 47989\n\
         hidden_games = [\"example-game\"]\n\n[[sandbox]]\nname = \"stream-b\"\n\
         port_base = 48289\nhidden_games = [\"example-game\"]\n{toml}"
    ));
    let vault = f.data().join("saves/_shared/example-game");
    put(&vault.join("state.json"), CONFLICT);
    let (ctx, a, game) = (f.ctx(), sid("stream-a"), gid("example-game"));
    refused(
        &vault,
        Code::NotShown,
        "Example Game appears in no sandbox",
        || ops::resolve(&ctx, Caller::Local, &a, &game, "host"),
    );
}

#[test]
fn test_a_game_hidden_in_the_sandbox_is_not_found() {
    covers!("R-SAV-18");
    let (f, vault) = with_vault(CONFLICT);
    let toml = format!("{EXAMPLE}{SAVES}");
    f.w.config(&format!(
        "schema = 1\n\n[[sandbox]]\nname = \"stream-a\"\nport_base = 47989\n\
         hidden_games = [\"example-game\"]\n\n[[sandbox]]\nname = \"stream-b\"\n\
         port_base = 48289\n{toml}"
    ));
    let (ctx, a, game) = (f.ctx(), sid("stream-a"), gid("example-game"));
    let hidden = "Example Game is hidden in stream-a";
    refused(&vault, Code::NotFound, hidden, || {
        ops::status(&ctx, Caller::Local, &a, &game)
    });
    refused(&vault, Code::NotFound, hidden, || {
        ops::resolve(&ctx, Caller::Local, &a, &game, "host")
    });
}

/// Example Game in `mode`, hidden in the sandboxes `hidden`.
fn hidden_in(mode: &str, hidden: &[&str]) -> Fix {
    let toml = format!("{EXAMPLE}{SAVES}").replace("\"parallel\"", &format!("\"{mode}\""));
    let f = fix(&toml);
    let mut config = String::from("schema = 1\n");
    for (name, port) in [("stream-a", 47989), ("stream-b", 48289)] {
        config.push_str(&format!(
            "\n[[sandbox]]\nname = \"{name}\"\nport_base = {port}\n"
        ));
        if hidden.contains(&name) {
            config.push_str("hidden_games = [\"example-game\"]\n");
        }
    }
    f.w.config(&(config + &toml));
    f
}

#[test]
fn test_through_picks_the_vault_a_command_acts_on() {
    covers!("R-SAV-18");
    let through = |mode: &str, hidden: &[&str]| {
        let f = hidden_in(mode, hidden);
        ops::through(&f.ctx(), Caller::Local, &gid("example-game"))
            .map(|t| match t {
                ops::Through::Sandbox(s) => s.to_string(),
                ops::Through::PerSandbox => "per sandbox".to_owned(),
            })
            .map_err(|e| e.code)
    };
    let is = |s: &str| Ok::<_, Code>(s.to_owned());
    // One vault per sandbox: named when two show the game.
    assert_eq!(through("parallel", &[]), is("per sandbox"));
    assert_eq!(through("parallel", &["stream-a"]), is("stream-b"));
    assert_eq!(
        through("parallel", &["stream-a", "stream-b"]),
        Err(Code::NotShown)
    );
    // One shared vault: any sandbox reads it, one that shows it first.
    assert_eq!(through("shared", &[]), is("stream-a"));
    assert_eq!(through("shared", &["stream-a"]), is("stream-b"));
    assert_eq!(through("shared", &["stream-a", "stream-b"]), is("stream-a"));
    let f = hidden_in("shared", &[]);
    let e = ops::through(&f.ctx(), Caller::Local, &gid("demo-racer"));
    assert_eq!(e.err().map(|e| e.code), Some(Code::NotFound));
}

fn plan_of(f: &Fix) -> Result<plan::SavePlan> {
    let ctx = f.ctx();
    let cfg = config::load(&ctx).unwrap();
    let all = games(f);
    let kept: Vec<&Game> = all.iter().collect();
    plan::for_session(&ctx, &cfg, &sid("stream-a"), &kept, &|g| {
        podstage_core::podman::argv::reach(
            &ctx,
            &cfg,
            &sid("stream-a"),
            g,
            &podstage_core::games::places::KeptLibraries::for_call(),
        )
    })
}

#[test]
fn test_a_refused_pair_is_not_bound_and_makes_no_vault() {
    covers!("R-SAV-22");
    let f = fix(&format!("{EXAMPLE}{SAVES}").replace("~/saves/example", "saves/example"));
    let p = plan_of(&f).unwrap();
    assert!(p.binds.is_empty(), "{:?}", p.binds);
    assert!(p.vaults.is_empty() && p.save_locks.is_empty());
    assert_eq!(
        p.pending,
        [
            "game 'example-game', save folder 1: the host folder must be an absolute path \
          (got 'saves/example'); not synced, the sandbox keeps its saves"
        ]
    );
    assert!(!f.data().join("saves/stream-a/example-game").exists());
}

#[test]
fn test_a_link_below_the_saves_folder_is_never_followed() {
    covers!("R-SAV-21");
    let f = fix(&format!("{EXAMPLE}{SAVES}"));
    let outside = f.root().join("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::create_dir_all(f.data().join("saves/stream-a")).unwrap();
    symlink(&outside, f.data().join("saves/stream-a/example-game")).unwrap();
    assert!(plan_of(&f).is_err());
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 0, "nothing made");
}

#[test]
fn test_a_vault_lock_that_is_no_regular_file_refuses() {
    covers!("R-SAV-21");
    for link in [false, true] {
        let f = fix(&format!("{EXAMPLE}{SAVES}"));
        let vault = f.data().join("saves/stream-a/example-game");
        let target = f.root().join("outside-lock");
        put(&target, "kept");
        fs::create_dir_all(&vault).unwrap();
        match link {
            true => symlink(&target, vault.join("lock")).unwrap(),
            false => fs::create_dir(vault.join("lock")).unwrap(),
        }
        let e = plan_of(&f).unwrap_err();
        assert_eq!(e.code, Code::Invalid, "{e:?}");
        assert_eq!(
            e.detail,
            format!(
                "{} is not a regular file; nothing starts",
                vault.join("lock").display()
            )
        );
        assert!(!vault.join("pairs.json").exists());
        assert_eq!(fs::read_to_string(&target).unwrap(), "kept");
    }
}
