//! The games list against the 0.10 recording `manifest/six-games`, and its
//! rewrite only on changed bytes.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use podstage_core::config::{Art, GameKind, Language, PrefixMode, RawGame, SavePair};
use podstage_core::games::model::Reason;
use podstage_core::prefix::lock;
use podstage_testkit::{covers, golden};
use serde_json::Value;

use super::fix::{Fix, STARTED, exists, fix, gid, ino, json, mode, names};
use crate::game_support::{native, raw};

const CASE: &str = "manifest/six-games";

fn case() -> PathBuf {
    golden::path(CASE)
}

/// The recording's `/fix` paths below the test root: the host home, the
/// data folder and the sandbox HOME at the scene's own, every other one
/// below `fix/`.
struct Map {
    pairs: Vec<(String, String)>,
}

impl Map {
    fn of(f: &Fix) -> Map {
        let user = f.ctx().paths.home.clone().unwrap();
        let s = |p: &Path| p.to_str().unwrap().to_owned();
        Map {
            pairs: vec![
                ("/fix/home/player1".to_owned(), s(&user)),
                ("/fix/data".to_owned(), s(&f.data())),
                ("/fix/sessions/stream-a".to_owned(), s(&f.home())),
                ("/fix/".to_owned(), format!("{}/", s(&f.root().join("fix")))),
            ],
        }
    }

    fn text(&self, s: &str) -> String {
        for (from, to) in &self.pairs {
            if let Some(rest) = s.strip_prefix(from.as_str()) {
                return format!("{to}{rest}");
            }
        }
        s.replace("/fix/", &self.pairs[3].1)
    }

    fn value(&self, v: &Value) -> Value {
        match v {
            Value::String(s) => Value::String(self.text(s)),
            Value::Array(a) => Value::Array(a.iter().map(|x| self.value(x)).collect()),
            Value::Object(o) => {
                Value::Object(o.iter().map(|(k, x)| (k.clone(), self.value(x))).collect())
            }
            other => other.clone(),
        }
    }
}

/// Copies the recording's input tree to its mapped place.
fn copy_input(map: &Map) {
    fn walk(from: &Path, rel: &str, map: &Map) {
        for entry in fs::read_dir(from).unwrap() {
            let entry = entry.unwrap();
            let name = entry.file_name().to_string_lossy().into_owned();
            let rel = format!("{rel}/{name}");
            if entry.file_type().unwrap().is_dir() {
                walk(&entry.path(), &rel, map);
            } else {
                let to = PathBuf::from(map.text(&rel));
                fs::create_dir_all(to.parent().unwrap()).unwrap();
                fs::copy(entry.path(), &to).unwrap();
            }
        }
    }
    walk(&case().join("input/tree"), "/fix", map);
}

/// A recorded 0.10 entry in the form of this program: the prefix mode as
/// 0.10 derived it (native none; a take-over or a umu `prefix` desktop;
/// `prefix_per_sandbox` or an env prefix parallel; else shared), a shared
/// proton entry without a tool with `proton_drift_ok`. The save pair of
/// Demo Racer 2 lies outside its shared prefix, which 0.10.5's entry rule
/// refuses; with `save_sync` off it syncs nothing, so it is dropped.
fn entry(e: &Value) -> RawGame {
    let s = |key: &str| e.get(key).and_then(Value::as_str).unwrap_or("").to_owned();
    let on = |key: &str| e.get(key).and_then(Value::as_bool).unwrap_or(false);
    let kind = match e.get("kind").and_then(Value::as_str).unwrap_or("proton") {
        "native" => GameKind::Native,
        "umu" => GameKind::Umu,
        _ => GameKind::Proton,
    };
    let env: BTreeMap<String, String> = e
        .get("env")
        .and_then(Value::as_object)
        .map(|m| {
            m.iter()
                .map(|(k, v)| (k.clone(), v.as_str().unwrap().to_owned()))
                .collect()
        })
        .unwrap_or_default();
    let desktop = if kind == GameKind::Proton {
        s("shared_prefix")
    } else {
        s("prefix")
    };
    let env_key = if kind == GameKind::Proton {
        "STEAM_COMPAT_DATA_PATH"
    } else {
        "WINEPREFIX"
    };
    let mode = if kind == GameKind::Native {
        PrefixMode::None
    } else if !desktop.is_empty() {
        PrefixMode::Desktop
    } else if on("prefix_per_sandbox") || env.get(env_key).is_some_and(|v| !v.is_empty()) {
        PrefixMode::Parallel
    } else {
        PrefixMode::Shared
    };
    let art = e.get("art").cloned().unwrap_or(Value::Null);
    let slot = |k: &str| art.get(k).and_then(Value::as_str).unwrap_or("").to_owned();
    let save_sync = e.get("save_sync").and_then(Value::as_bool).unwrap_or(true);
    let saves = if save_sync {
        e.get("saves")
            .and_then(Value::as_array)
            .map(|pairs| {
                pairs
                    .iter()
                    .map(|p| SavePair {
                        host: p["host"].as_str().unwrap().to_owned(),
                        sandbox: p
                            .get("sandbox")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_owned(),
                    })
                    .collect()
            })
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let compat_tool = s("compat_tool");
    RawGame {
        args: s("args"),
        workdir: s("workdir"),
        env,
        proton_drift_ok: kind == GameKind::Proton
            && mode == PrefixMode::Shared
            && compat_tool.is_empty(),
        compat_tool,
        prefix_path: desktop,
        art: Art {
            grid: slot("grid"),
            wide: slot("wide"),
            hero: slot("hero"),
            logo: slot("logo"),
            icon: slot("icon"),
        },
        saves,
        save_sync,
        own_files: e
            .get("own_files")
            .and_then(Value::as_array)
            .map(|l| l.iter().map(|v| v.as_str().unwrap().to_owned()).collect())
            .unwrap_or_default(),
        desktop_appid: e.get("desktop_appid").and_then(Value::as_u64).unwrap_or(0) as u32,
        source: s("source"),
        ..raw(&s("id"), &s("name"), kind, &s("target"), mode)
    }
}

#[test]
fn test_manifest_matches_the_recording() {
    covers!("F-GAM-09");
    let f = fix();
    let map = Map::of(&f);
    let args = map.value(&json(&case().join("input/args.json")));
    copy_input(&map);
    let mut games: Vec<RawGame> = args["kept"].as_array().unwrap().iter().map(entry).collect();
    games.push(entry(&args["left_out_entry"]));
    f.set(games, |cfg| {
        cfg.app.language = Language::De;
        cfg.host.guide_hold_ms = 3000;
        cfg.sandboxes[0].autostart_game = Some(gid("example-game"));
    });
    let session = f.games(&[("left-game", Reason::OnDesktop)]);

    let lines = f.write(&session);

    let want_lines = map.value(&json(&case().join("expected/result.json")));
    assert_eq!(Value::from(lines), want_lines["lines"]);
    let own = f.own();
    let got = json(&own.join("games.json"));
    let mut want = map.value(&json(
        &case().join("expected/tree/sessions/stream-a/.local/share/podstage/games.json"),
    ));
    // Where 0.10.5 differs from the recording, each case named:
    for rec in want["games"].as_array_mut().unwrap() {
        let id = rec["id"].as_str().unwrap().to_owned();
        // The lock names hash the test root's spelling of each prefix
        // (`test_lock_names_hash_the_recorded_spelling` pins the formula).
        if !rec["lock"].as_str().unwrap().is_empty() {
            let game = session.kept.iter().find(|g| g.id.as_str() == id).unwrap();
            let host = game.prefix().host_folder().unwrap();
            rec["lock"] = Value::from(lock::path(f.ctx(), host.path()).to_str().unwrap());
        }
        // Both folder lists are sorted by path: the recording sorted them
        // in the recorder's spelling of the roots, which orders them
        // otherwise than the test root's.
        for list in ["pv_rw", "pv_ro"] {
            let mut paths: Vec<String> = rec[list]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap().to_owned())
                .collect();
            paths.sort();
            rec[list] = Value::from(paths);
        }
        // A host pair `${PREFIX}/...` is no absolute path: the save plan
        // syncs no such pair, so the game has no vault.
        if id == "sample-quest-2" {
            rec["vault"] = Value::from("");
        }
        // The start names the reason by variant; the recording passed text.
        if id == "left-game" {
            rec["reason"] = Value::from(Reason::OnDesktop.detail());
        }
    }
    let (got_games, want_games) = (&got["games"], &want["games"]);
    assert_eq!(
        got_games.as_array().unwrap().len(),
        want_games.as_array().unwrap().len()
    );
    for (g, w) in got_games
        .as_array()
        .unwrap()
        .iter()
        .zip(want_games.as_array().unwrap())
    {
        for (key, value) in w.as_object().unwrap() {
            assert_eq!(&g[key], value, "{} {key}", w["id"]);
        }
    }
    assert_eq!(got, want);

    // The stubs of the kept games in their new form, nothing else of the
    // recording's launchers but the file that is no stub.
    let launchers = own.join("launchers");
    assert_eq!(
        names(&launchers),
        [
            "demo-racer-2.sh",
            "demo-racer.sh",
            "example-game-2.sh",
            "example-game.sh",
            "notes.txt",
            "sample-quest-2.sh",
            "sample-quest.sh",
        ]
    );
    for id in ["example-game", "sample-quest-2"] {
        let stub = launchers.join(format!("{id}.sh"));
        assert_eq!(mode(&stub), 0o755);
        assert_eq!(
            fs::read_to_string(&stub).unwrap(),
            format!(
                "#!/bin/sh\nexec /home/player/.local/share/podstage/bin/podstage game-run {id} \"$@\"\n"
            )
        );
    }
    // The art copy of the one picture that is there and png or jpg.
    assert_eq!(names(&own.join("art")), ["example-game-grid.png"]);
    assert_eq!(
        fs::read(own.join("art/example-game-grid.png")).unwrap(),
        fs::read(case().join("input/tree/art/example-grid.png")).unwrap()
    );
    assert_eq!(mode(&own.join("games.json")), 0o644);
    // The save plan's pairs.json of the two vaults that sync.
    let saves = f.data().join("saves");
    assert!(exists(&saves.join("_shared/example-game/pairs.json")));
    assert!(exists(&saves.join("stream-a/demo-racer/pairs.json")));
    assert!(!exists(&saves.join("stream-a/sample-quest-2")));
}

#[test]
fn test_lock_names_hash_the_recorded_spelling() {
    covers!("F-GAM-09");
    for (prefix, name) in [
        (
            "/fix/data/games/example-game/prefix",
            "292634db5db1cd75.lock",
        ),
        (
            "/fix/home/player1/.local/share/Steam/steamapps/compatdata/4242",
            "41a0a646bdb5e5ee.lock",
        ),
        (
            "/fix/data/games/demo-racer-2/prefix",
            "65f5b9df1f377f59.lock",
        ),
        ("/fix/prefixes/quest", "c388a10609aba799.lock"),
    ] {
        assert_eq!(lock::name(Path::new(prefix)), name, "{prefix}");
    }
}

#[test]
fn test_manifest_not_rewritten_when_equal() {
    covers!("F-GAM-09");
    let f = fix();
    let racer = f.folder("games/Demo Racer");
    f.set(
        vec![native(
            "demo-racer",
            "Demo Racer",
            racer.join("racer.sh").to_str().unwrap(),
        )],
        |_| {},
    );
    let games = f.games(&[]);
    let file = f.own().join("games.json");
    f.write(&games);
    let first = ino(&file);
    let bytes = fs::read(&file).unwrap();

    f.write(&games);
    assert_eq!(ino(&file), first, "equal bytes: the file stays");
    assert_eq!(fs::read(&file).unwrap(), bytes);

    // Another stamp changes the bytes: written anew, through a rename.
    f.write_at(&games, STARTED + 1);
    assert_ne!(ino(&file), first);
    assert_eq!(json(&file)["started"], STARTED + 1);
    // No temp file is left beside it.
    assert!(
        names(&f.own())
            .iter()
            .all(|n| ["art", "bin", "games.json", "launchers"].contains(&n.as_str())),
        "{:?}",
        names(&f.own())
    );
}

#[test]
fn test_manifest_bytes_are_utf8_with_indent_one() {
    covers!("F-GAM-09");
    let f = fix();
    let racer = f.folder("games/Demo Racer");
    f.set(
        vec![RawGame {
            env: BTreeMap::from([
                ("ZONE".to_owned(), "b".to_owned()),
                ("AREA".to_owned(), "a".to_owned()),
            ]),
            ..native(
                "demo-racer",
                "Demo Racer Ü",
                racer.join("racer.sh").to_str().unwrap(),
            )
        }],
        |_| {},
    );
    f.write(&f.games(&[]));
    let text = fs::read_to_string(f.own().join("games.json")).unwrap();
    assert!(
        text.starts_with("{\n \"version\": 1,\n \"sandbox\": \"stream-a\",\n"),
        "{text}"
    );
    assert!(text.ends_with("}\n") && !text.ends_with("}\n\n"));
    assert!(
        text.contains("\"name\": \"Demo Racer Ü\""),
        "UTF-8, not escaped"
    );
    // env in the entry's order, which the config keeps sorted.
    let area = text.find("\"AREA\"").unwrap();
    assert!(area < text.find("\"ZONE\"").unwrap());
}

/// The launcher in the stream has no environment of the PC: `auto` reaches
/// it as the PC's language, and a language set in the config holds.
#[test]
fn test_an_automatic_language_is_the_pcs() {
    let mut f = fix();
    for (set, pc, want) in [
        (Language::Auto, "de", "de"),
        (Language::Auto, "en", "en"),
        (Language::En, "de", "en"),
    ] {
        f.s.w.ctx.paths.lang = pc;
        f.set(Vec::new(), |cfg| cfg.app.language = set);
        f.write(&f.games(&[]));
        assert_eq!(json(&f.own().join("games.json"))["language"], want);
    }
}
