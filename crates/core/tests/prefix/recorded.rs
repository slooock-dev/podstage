//! The journals 0.10 wrote, as recorded: every operation stopped at every
//! step is finished from its own bytes by the same switch run again,
//! never begun again; a finished carry is history that proves a deletion
//! and is never run; a set-aside writes the carry journal 0.10 wrote.

use std::fs;
use std::path::{Path, PathBuf};

use podstage_core::config::PrefixMode;
use podstage_core::prefix::backups;
use podstage_proto::Code;
use podstage_testkit::covers;
use serde_json::{Value, json};

use crate::support::*;

use crate::backups::recordings;

/// The recorded stamp and time, and the fixture clock's.
const STAMP: &str = "20010203T040506Z";
const AT: &str = "2001-02-03T04:05:06+00:00";

/// The world's config: the recording's five games, each in the mode its
/// switch starts from (example-game shared for a to_parallel), `game` in
/// the mode its switch ends in when `committed`.
fn config(f: &Fix, game: &str, to_parallel: bool, committed: bool) -> String {
    let flip = |id: &str| id == game && committed;
    let example = match (to_parallel, flip("example-game")) {
        (true, false) | (false, true) => "shared",
        (true, true) | (false, false) => "parallel",
    };
    let per_sandbox = |id: &str| if flip(id) { "shared" } else { "parallel" };
    let racer = if flip("demo-racer") {
        "prefix_mode = \"shared\"".to_owned()
    } else {
        format!(
            "prefix_mode = \"desktop\"\nprefix_path = \"{}\"",
            desktop(f).display()
        )
    };
    let tool = |id: &str| {
        if flip(id) {
            "compat_tool = \"GE-Proton9-20\"\n"
        } else {
            ""
        }
    };
    format!(
        r#"
[[game]]
id = "example-game"
name = "Example Game"
kind = "proton"
target = "/srv/games/example/Example.exe"
compat_tool = "GE-Proton9-20"
prefix_mode = "{example}"

[[game]]
id = "demo-racer"
name = "Demo Racer"
kind = "proton"
target = "/srv/games/racer/racer.exe"
compat_tool = "GE-Proton9-20"
{racer}
desktop_appid = 4242
source = "desktop-steam"
own_files = ["{root}/games/Demo Racer/settings.ini"]

[[game]]
id = "sample-quest"
name = "Sample Quest"
kind = "proton"
target = "/srv/games/quest/Quest.exe"
compat_tool = "proton_experimental"
prefix_mode = "{quest}"

[[game]]
id = "umu-a"
name = "Example Game Umu"
kind = "umu"
target = "/srv/games/umu-a/a.exe"
{tool_a}prefix_mode = "{umu_a}"

[[game]]
id = "umu-b"
name = "Demo Racer Umu"
kind = "umu"
target = "/srv/games/umu-b/b.exe"
{tool_b}prefix_mode = "{umu_b}"
"#,
        root = f.root().display(),
        quest = per_sandbox("sample-quest"),
        umu_a = per_sandbox("umu-a"),
        umu_b = per_sandbox("umu-b"),
        tool_a = tool("umu-a"),
        tool_b = tool("umu-b"),
    )
}

/// D: demo-racer's folder in the desktop's Steam.
fn desktop(f: &Fix) -> PathBuf {
    f.root()
        .join("home/.local/share/Steam/steamapps/compatdata/4242")
}

/// The recording's text with its fixture paths and shortcut ids moved into
/// `f`. The game set is fixed by `config`, so the ids are known.
fn respell(f: &Fix, text: &str) -> String {
    text.replace("/fix/data", f.data().to_str().unwrap())
        .replace(
            "/fix/sessions/stream-a",
            f.home("stream-a").to_str().unwrap(),
        )
        .replace(
            "/fix/sessions/stream-b",
            f.home("stream-b").to_str().unwrap(),
        )
        .replace("/fix/home/player1", f.root().join("home").to_str().unwrap())
        .replace("/fix/games", f.root().join("games").to_str().unwrap())
        .replace("2512678696", &f.game("example-game").appid().to_string())
        .replace("3785318065", &f.game("sample-quest").appid().to_string())
}

fn text(p: &Path) -> String {
    p.to_str().unwrap().to_owned()
}

fn aside(p: &Path, stamp: &str) -> PathBuf {
    PathBuf::from(format!("{}.backup-{stamp}", p.display()))
}

/// umu-run's default folder of a sandbox, as the recordings name it.
fn umu_default(f: &Fix, sid: &str) -> PathBuf {
    f.home(sid).join("Games/umu/umu-default")
}

fn list(f: &Fix, game: &str, entries: &[(PathBuf, String, String)]) {
    let rows: Vec<Value> = entries
        .iter()
        .map(|(p, sid, why)| {
            json!({"path": text(p), "sandbox": sid, "why": why, "size": 65, "measured": AT})
        })
        .collect();
    put(
        &f.game_dir(game).join("backups.json"),
        &serde_json::to_string_pretty(&rows).unwrap(),
    );
}

const STEPS: [&str; 7] = ["move", "vault", "pin", "backups", "own", "commit", "done"];

/// One recording `journal-<op>-NN-<step>`: the world as its step finds the
/// disk, then the same switch run again, then the state every step leaves.
fn finish_recording(case: &Path) {
    let name = case.file_name().unwrap().to_str().unwrap().to_owned();
    let rest = name.strip_prefix("journal-").unwrap();
    let (head, step) = rest.rsplit_once('-').unwrap();
    let op = head.rsplit_once('-').unwrap().0;
    let at = STEPS.iter().position(|s| *s == step).unwrap();
    let after_move = at > 0;
    let after_backups = at > 3;
    let done = step == "done";
    let game = match op {
        "to_shared" | "to_parallel" => "example-game",
        "to_shared-copy" => "sample-quest",
        "to_shared-umu-a" => "umu-a",
        "to_shared-umu-b" => "umu-b",
        "detach" => "demo-racer",
        other => panic!("{name}: no case for {other}"),
    };
    let f = fix("");
    f.write_config(&config(&f, game, op == "to_parallel", done));
    let planted_text = respell(
        &f,
        &String::from_utf8(recordings::read(&case.join("expected/switch.json"))).unwrap(),
    );
    let planted: Value = serde_json::from_str(&planted_text).unwrap();
    let copier = planted
        .get("copier")
        .and_then(|c| c["dest"].as_str())
        .map(PathBuf::from);
    let s = f.s(game);
    let p = |sid: &str| f.p(sid, game);
    // The disk as the step finds it, and the backups the change lists.
    let row = |p: PathBuf, sid: &str, why: &str| (p, sid.to_owned(), why.to_owned());
    let expected: Vec<(PathBuf, String, String)> = match op {
        "to_shared" => {
            let replaced = f.game_dir(game).join(format!("prefix.replaced-{STAMP}"));
            make_prefix(&p("stream-b"), "from stream-b");
            if after_move {
                make_prefix(&s, "from stream-a");
                make_prefix(&replaced, "old shared");
            } else {
                make_prefix(&p("stream-a"), "from stream-a");
                make_prefix(&s, "old shared");
            }
            vec![
                row(p("stream-b"), "stream-b", "not chosen"),
                row(replaced, "", "replaced"),
            ]
        }
        "to_shared-copy" => {
            make_prefix(&p("stream-a"), "from stream-a");
            make_prefix(&p("stream-b"), "from stream-b");
            if after_move {
                make_prefix(&s, "from stream-a");
            } else if let Some(partial) = &copier {
                // A copy killed half way; its copier is long gone.
                put(&partial.join("pfx/system.reg"), "half");
            }
            vec![
                row(p("stream-b"), "stream-b", "not chosen"),
                row(p("stream-a"), "stream-a", "copied source"),
            ]
        }
        "to_shared-umu-a" | "to_shared-umu-b" => {
            let why = planted["kept_why"]["stream-a"].as_str().unwrap();
            for sid in ["stream-a", "stream-b"] {
                put(
                    &umu_default(&f, sid).join("drive_c/marker.txt"),
                    &format!("umu-run's of {sid}"),
                );
            }
            vec![
                row(umu_default(&f, "stream-a"), "stream-a", why),
                row(umu_default(&f, "stream-b"), "stream-b", why),
            ]
        }
        "detach" => {
            make_prefix(&desktop(&f), "the desktop's");
            if after_move {
                make_prefix(&s, "the desktop's");
            } else if let Some(partial) = &copier {
                put(&partial.join("pfx/system.reg"), "half");
            }
            Vec::new()
        }
        _ => {
            make_prefix(&s, "shared");
            let b = p("stream-b");
            if after_move {
                make_prefix(&aside(&b, STAMP), "from stream-b");
            } else {
                make_prefix(&b, "from stream-b");
            }
            let listed = if after_backups {
                aside(&b, STAMP)
            } else {
                b.clone()
            };
            list(&f, game, &[row(listed, "stream-b", "not chosen")]);
            vec![row(aside(&b, STAMP), "stream-b", "not chosen")]
        }
    };
    if after_backups && op != "to_parallel" && !expected.is_empty() {
        list(&f, game, &expected);
    }
    f.plant(game, &planted);
    let journal = f.game_dir(game).join("switch.json");
    let planted_bytes = fs::read(&journal).unwrap();

    if done {
        // Nothing runs a finished change again.
        assert_eq!(fs::read(&journal).unwrap(), planted_bytes, "{name}");
    } else {
        // The same switch, run again through the entry every surface calls.
        let again = match planted["op"].as_str().unwrap() {
            "to_shared" => to_shared_of(&f, game),
            "detach" => detach_of(&f, game),
            _ => to_parallel_of(&f, game, true),
        };
        again.unwrap_or_else(|e| panic!("{name}: {e:?}"));
        // Finished as recorded: only its step moved on.
        let mut want = planted.clone();
        want["step"] = json!("done");
        assert_eq!(f.switch_json(game), want, "{name}");
    }
    assert!(f.journals(game).is_empty(), "{name}: begun again");
    assert_eq!(
        podstage_core::prefix::left_out(&f.ctx(), &f.game(game)),
        None,
        "{name}"
    );
    let listed: Vec<(String, String, String)> = f
        .backups(game)
        .iter()
        .map(|e| {
            (
                e["path"].as_str().unwrap().to_owned(),
                e["sandbox"].as_str().unwrap().to_owned(),
                e["why"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    let want: Vec<(String, String, String)> = expected
        .iter()
        .map(|(p, sid, why)| (text(p), sid.clone(), why.clone()))
        .collect();
    assert_eq!(listed, want, "{name}");
    let partials = fs::read_dir(f.game_dir(game))
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().contains(".partial"))
        .count();
    assert_eq!(partials, 0, "{name}: a partial copy stayed");
    // The prefixes where the finished change leaves them.
    match op {
        "to_shared" => {
            assert_eq!(marker(&s).as_deref(), Some("from stream-a"), "{name}");
            assert!(!exists(&p("stream-a")), "{name}");
            assert_eq!(marker(&p("stream-b")).as_deref(), Some("from stream-b"));
        }
        "to_shared-copy" => {
            assert_eq!(marker(&s).as_deref(), Some("from stream-a"), "{name}");
            assert_eq!(marker(&p("stream-a")).as_deref(), Some("from stream-a"));
        }
        "detach" => {
            assert_eq!(marker(&s).as_deref(), Some("the desktop's"), "{name}");
            assert_eq!(marker(&desktop(&f)).as_deref(), Some("the desktop's"));
        }
        "to_parallel" => {
            let b = p("stream-b");
            assert_eq!(
                marker(&aside(&b, STAMP)).as_deref(),
                Some("from stream-b"),
                "{name}"
            );
            assert!(!exists(&b), "{name}");
            assert_eq!(marker(&s).as_deref(), Some("shared"));
        }
        _ => {
            for sid in ["stream-a", "stream-b"] {
                let kept = umu_default(&f, sid).join("drive_c/marker.txt");
                assert_eq!(
                    fs::read_to_string(kept).unwrap(),
                    format!("umu-run's of {sid}")
                );
            }
        }
    }
    let mode = f.mode(game);
    if op == "to_parallel" {
        assert_eq!(mode, PrefixMode::Parallel, "{name}");
    } else {
        assert_eq!(mode, PrefixMode::Shared, "{name}");
    }
    assert_eq!(
        podstage_core::prefix::left_out(&f.ctx(), &f.game(game)),
        None,
        "{name}"
    );
}

#[test]
fn test_recorded_journals_of_0_10_are_finished_not_restarted() {
    covers!("R-PFX-02", "F-SAV-10", "R-PFX-07", "T-SAV-26");
    let cases: Vec<PathBuf> = recordings::dirs(&recordings::golden().join("data_files"))
        .into_iter()
        .filter(|d| {
            d.file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("journal-")
        })
        .collect();
    assert_eq!(
        cases.len(),
        44,
        "the recordings of every operation and step"
    );
    for case in &cases {
        finish_recording(case);
    }
}

/// The recorded finished carry of example-game: stream-a's listed backup
/// set aside at its own prefix.
fn carry(f: &Fix) -> String {
    respell(
        f,
        &String::from_utf8(recordings::read(
            &recordings::golden()
                .join("data_files/history-carry_prefixes-carry/expected")
                .join(format!("0000-{STAMP}-carry.json")),
        ))
        .unwrap(),
    )
}

#[test]
fn test_recorded_carry_is_history_and_proves_a_deletion() {
    covers!("R-PFX-02", "R-PFX-05", "F-SAV-10");
    let f = fix("");
    f.write_config(&config(&f, "", false, false));
    let set = aside(&f.p("stream-a", "example-game"), STAMP);
    make_prefix(&set, "carried aside");
    let recorded = respell(
        &f,
        &String::from_utf8(recordings::read(
            &recordings::golden().join("data_files/backups-carry-not-chosen/expected/backups.json"),
        ))
        .unwrap(),
    );
    put(&f.game_dir("example-game").join("backups.json"), &recorded);
    let g = gid("example-game");
    // No finished change names the folder yet: it is kept.
    let e = backups::delete(&f.ctx(), &g, 0, &text(&set)).unwrap_err();
    assert_eq!(e.code, Code::BackupKept, "{e:?}");
    assert!(exists(&set));
    // The recorded carry in the history: never run, nobody left out, and
    // its aside proves the folder.
    let history = f
        .game_dir("example-game")
        .join(format!("journals/0000-{STAMP}-carry.json"));
    put(&history, &carry(&f));
    let before = fs::read(&history).unwrap();
    assert_eq!(
        podstage_core::prefix::left_out(&f.ctx(), &f.game("example-game")),
        None
    );
    assert_eq!(fs::read(&history).unwrap(), before);
    let gone = backups::delete(&f.ctx(), &g, 0, &text(&set)).unwrap();
    assert_eq!(gone.path, text(&set));
    assert!(!exists(&set));
    assert!(f.backups("example-game").is_empty());
    // A carry as switch.json is history as well: never run.
    let f = fix("");
    f.write_config(&config(&f, "", false, false));
    let planted: Value = serde_json::from_str(&carry(&f)).unwrap();
    f.plant("example-game", &planted);
    assert_eq!(f.switch_json("example-game"), planted);
    assert_eq!(
        podstage_core::prefix::left_out(&f.ctx(), &f.game("example-game")),
        None
    );
}

#[test]
fn test_set_aside_writes_the_carry_journal_0_10_wrote() {
    covers!("R-PFX-05", "F-SAV-10");
    let f = fix("");
    f.write_config(&config(&f, "", false, false));
    let own = f.p("stream-a", "example-game");
    make_prefix(&own, "listed");
    let fixture_stamp = "20270115T080000Z";
    let fixture_at = "2027-01-15T08:00:00+00:00";
    put(
        &f.game_dir("example-game").join("backups.json"),
        &json!([{"path": text(&own), "sandbox": "stream-a", "why": "not chosen",
                 "size": 30, "measured": AT}])
        .to_string(),
    );
    let new = backups::set_aside(&f.ctx(), &f.game("example-game"), &sid("stream-a"))
        .unwrap()
        .unwrap();
    let set = aside(&own, fixture_stamp);
    assert_eq!(new, text(&set));
    assert_eq!(marker(&set).as_deref(), Some("listed"));
    assert!(!exists(&own));
    // The list as 0.10 left it, with this run's stamp.
    let recorded_list: Value = serde_json::from_str(
        &respell(
            &f,
            &String::from_utf8(recordings::read(
                &recordings::golden()
                    .join("data_files/backups-carry-not-chosen/expected/backups.json"),
            ))
            .unwrap(),
        )
        .replace(STAMP, fixture_stamp),
    )
    .unwrap();
    assert_eq!(Value::Array(f.backups("example-game")), recorded_list);
    // One carry journal in the history, the recorded one with this run's
    // stamp and time.
    let name = format!("0000-{fixture_stamp}-carry.json");
    assert_eq!(f.journals("example-game"), vec![name.clone()]);
    let written: Value = serde_json::from_str(
        &fs::read_to_string(f.game_dir("example-game").join("journals").join(&name)).unwrap(),
    )
    .unwrap();
    let recorded: Value = serde_json::from_str(
        &carry(&f)
            .replace(STAMP, fixture_stamp)
            .replace(AT, fixture_at),
    )
    .unwrap();
    assert_eq!(written, recorded);
}
