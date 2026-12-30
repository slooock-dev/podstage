//! The shortcut identity, ids from names and the folders a game brings
//! into the session, replayed against the recordings under `tests/golden`
//! (`appids`, `slugs`, `game_mounts`) as they are; `host_lock` syntax.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use podstage_core::config::{self, GameKind, PrefixMode, RawGame};
use podstage_core::games::model::{self, Game, Kind, Roots};
use podstage_core::games::mounts::{self, HomeLink, MountRow, Origin};
use podstage_testkit::{covers, ctx};
use serde_json::{Value, json};

use crate::game_support::*;

/// A recorded 0.10 entry in the form of this program. The prefix mode is
/// derived as 0.10 did (native none; a take-over or a umu `prefix`
/// desktop; `prefix_per_sandbox` or an env prefix parallel; else shared).
/// A shared proton entry without a pinned tool gets `proton_drift_ok`: the
/// global rule refuses it otherwise, and no folder depends on it.
fn from_recording(e: &Value) -> RawGame {
    let s = |key: &str| e.get(key).and_then(Value::as_str).unwrap_or("").to_owned();
    let on = |key: &str| e.get(key).and_then(Value::as_bool).unwrap_or(false);
    let kind = match e.get("kind").and_then(Value::as_str).unwrap_or("proton") {
        "proton" => GameKind::Proton,
        "native" => GameKind::Native,
        "umu" => GameKind::Umu,
        other => panic!("kind {other}"),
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
    let env_key = match kind {
        GameKind::Proton => "STEAM_COMPAT_DATA_PATH",
        GameKind::Umu => "WINEPREFIX",
        GameKind::Native => "",
    };
    let env_prefix = env.get(env_key).is_some_and(|v| !v.trim().is_empty());
    let desktop = match kind {
        GameKind::Proton => s("shared_prefix"),
        _ => s("prefix"),
    };
    let (mode, path) = if kind == GameKind::Native {
        (PrefixMode::None, String::new())
    } else if !desktop.trim().is_empty() {
        (PrefixMode::Desktop, desktop)
    } else if on("prefix_per_sandbox") || env_prefix {
        (PrefixMode::Parallel, String::new())
    } else {
        (PrefixMode::Shared, String::new())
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
        prefix_path: path,
        mounts: e
            .get("mounts")
            .and_then(Value::as_array)
            .map(|m| m.iter().map(|v| v.as_str().unwrap().to_owned()).collect())
            .unwrap_or_default(),
        desktop_appid: e.get("desktop_appid").and_then(Value::as_u64).unwrap_or(0) as u32,
        ..raw(&s("id"), &s("name"), kind, &s("target"), mode)
    }
}

fn check_mount_case(case: &str) {
    let args = golden(&format!("game_mounts/{case}/input/args.json"));
    let expected = golden(&format!("game_mounts/{case}/expected/result.json"));
    let link = args["home_link"].as_array().map(|l| HomeLink {
        user: l[0].as_str().unwrap().to_owned(),
        home: PathBuf::from(l[1].as_str().unwrap()),
    });
    let entries = args["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 21, "{case}");
    assert_eq!(expected.as_array().unwrap().len(), 21, "{case}");
    for (i, (e, want)) in entries.iter().zip(expected.as_array().unwrap()).enumerate() {
        let raw = from_recording(e);
        if want["rows"].get("error").is_some() {
            // An own mount that is relative or a system path: a global
            // problem, refused before any session (R-GAM-03, R-GAM-13).
            let e = Game::parse(&raw, &fix_roots()).unwrap_err();
            assert_eq!(keys(&e), ["mounts[0]"], "{case}[{i}]");
            continue;
        }
        let game = Game::parse(&raw, &fix_roots()).unwrap_or_else(|e| panic!("{case}[{i}]: {e}"));
        let rows = mounts::rows(&game);
        let pv = mounts::pv_lists(&rows, link.as_ref());
        let mut want = want.clone();
        // Not carried (design 6.13): `umu_legacy_prefix` and the 0.9 root
        // of an env prefix. The recording's 0.10 value and this program's
        // value are both pinned here.
        if e.get("umu_legacy_prefix").is_some() {
            assert_eq!(want["compat_dir"], "/home/player/Games/umu/umu-default");
            want["compat_dir"] = json!("/home/player/Games/umu/podstage-sample-quest");
            want["prefix_root"] = json!("/home/player/Games/umu/podstage-sample-quest");
        }
        if e.get("env").is_some() {
            assert_eq!(
                want["prefix_root"],
                "/home/player/.local/share/Steam/steamapps/compatdata/2512678696/pfx"
            );
            want["prefix_root"] = json!("/fix/prefixes/example/pfx");
        }
        // The recorded 0.10 editor list: the rows without podstage's own
        // folders (the lock folder, the folder of an owned prefix).
        let owned = mounts::owned_prefix(&game);
        let entry_rows: Vec<MountRow> = rows
            .iter()
            .filter(|r| r.origin != Origin::Lock && !(owned && r.origin == Origin::Prefix))
            .cloned()
            .collect();
        let mode = match game.prefix().mode() {
            PrefixMode::None => "none",
            PrefixMode::Desktop => "desktop",
            PrefixMode::Parallel => "parallel",
            PrefixMode::Shared => "shared",
        };
        let got = json!({
            "compat_dir": game.prefix().compat_dir().unwrap_or_default(),
            "entry_rows": rows_json(&entry_rows),
            "outside_prefix_dir": game.prefix().host_folder().map(|h| h.path().to_str().unwrap()),
            "prefix_mode": mode,
            "prefix_root": game.prefix().root().unwrap_or_default(),
            "pv_ro": paths_json(&pv.ro),
            "pv_rw": paths_json(&pv.rw),
            "rows": rows_json(&rows),
        });
        assert_eq!(got, want, "{case}[{i}]");
    }
}

#[test]
fn test_appids_slugs_and_mounts_match_the_recordings() {
    covers!(
        "F-GAM-02", "F-GAM-03", "F-GAM-04", "F-GAM-05", "F-GAM-16", "R-GAM-02", "R-GAM-13"
    );
    // Steam's shortcut id over the Exe field as Steam stores it.
    let args = golden("appids/shortcut-id/input/args.json");
    let want = golden("appids/shortcut-id/expected/result.json");
    assert_eq!(args.as_array().unwrap().len(), 6);
    assert_eq!(want.as_array().unwrap().len(), 6);
    for (a, w) in args
        .as_array()
        .unwrap()
        .iter()
        .zip(want.as_array().unwrap())
    {
        let appid = model::shortcut_appid(a["exe"].as_str().unwrap(), a["name"].as_str().unwrap());
        assert_eq!(u64::from(appid), w["appid"].as_u64().unwrap(), "{a}");
    }

    // Entries: the quoted Exe, the appid, the rungameid id and the stub.
    let args = golden("appids/entries/input/args.json");
    let want = golden("appids/entries/expected/result.json");
    let roots = fix_roots();
    assert_eq!(args["entries"].as_array().unwrap().len(), 24);
    assert_eq!(want.as_array().unwrap().len(), 24);
    let mut refused_at = Vec::new();
    for (i, (e, w)) in args["entries"]
        .as_array()
        .unwrap()
        .iter()
        .zip(want.as_array().unwrap())
        .enumerate()
    {
        let s = |k: &str| e[k].as_str().unwrap();
        let kind = match s("kind") {
            "proton" => Kind::Proton,
            "native" => Kind::Native,
            _ => Kind::Umu,
        };
        let gid = id(s("id"));
        let target = model::resolve_target(s("target"), &roots).unwrap();
        let exe = model::shortcut_exe(kind, &target, &gid);
        let appid = model::shortcut_appid(&exe, s("name"));
        let got = json!({
            "appid": appid,
            "exe": exe,
            "game_id64": model::game_id64(appid),
            "stub": model::stub_path(&gid).to_str().unwrap(),
        });
        assert_eq!(&got, w, "{e}");
        // The typed game gives the same identity wherever it parses.
        let mode = if kind == Kind::Native {
            PrefixMode::None
        } else {
            PrefixMode::Parallel
        };
        match Game::parse(&raw(s("id"), s("name"), kind, s("target"), mode), &roots) {
            Ok(game) => assert_eq!(
                (game.exe(), game.appid(), game.id64()),
                (exe, appid, model::game_id64(appid))
            ),
            Err(e) => refused_at.push((i, keys(&e))),
        }
    }
    // Refused by the entry rules: a blank target (16), a blank name (17),
    // a tab in the name (23).
    assert_eq!(
        refused_at,
        [
            (16, vec!["target".to_owned()]),
            (17, vec!["name".to_owned()]),
            (23, vec!["name".to_owned()]),
        ]
    );

    // Ids from names.
    let args = golden("slugs/table/input/args.json");
    let want = golden("slugs/table/expected/result.json");
    assert_eq!(args.as_array().unwrap().len(), 30);
    assert_eq!(want.as_array().unwrap().len(), 30);
    for (a, w) in args
        .as_array()
        .unwrap()
        .iter()
        .zip(want.as_array().unwrap())
    {
        let taken: BTreeSet<String> = a["taken"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t.as_str().unwrap().to_owned())
            .collect();
        let slug = model::slug(a["name"].as_str().unwrap(), &taken);
        assert_eq!(slug.as_str(), w.as_str().unwrap(), "{a}");
    }

    // Folders per entry, with and without the /home link; the merge.
    check_mount_case("entries");
    check_mount_case("entries-home-link");
    let args = golden("game_mounts/merge/input/args.json");
    let want = golden("game_mounts/merge/expected/result.json");
    assert_eq!(args.as_array().unwrap().len(), 8);
    assert_eq!(want.as_array().unwrap().len(), 8);
    for (a, w) in args
        .as_array()
        .unwrap()
        .iter()
        .zip(want.as_array().unwrap())
    {
        let rows: Vec<MountRow> = a
            .as_array()
            .unwrap()
            .iter()
            .map(|v| extra(v.as_str().unwrap()))
            .collect();
        let merged: Vec<String> = mounts::merge(rows)
            .iter()
            .map(|r| {
                let p = r.path.to_str().unwrap();
                if r.writable {
                    format!("{p}:rw")
                } else {
                    p.to_owned()
                }
            })
            .collect();
        assert_eq!(json!(merged), *w, "{a}");
    }
}

#[test]
fn test_host_lock_must_compile() {
    covers!("R-GAM-04");
    let game = |pattern: &str| RawGame {
        host_lock: pattern.to_owned(),
        ..native("demo-racer", "Demo Racer", "/srv/games/racer/run.sh")
    };
    for good in [
        "Example\\.exe",
        "(?i)demo racer",
        "racer|quest",
        "\\bquest\\b",
        "(?P<n>a)b",
        "(?<n>a)b",
        "a{2,3}",
    ] {
        let g = Game::parse(&game(good), &roots()).unwrap_or_else(|e| panic!("{good}: {e}"));
        assert!(g.host_lock.is_some());
    }
    assert!(
        Game::parse(&game(""), &roots())
            .unwrap()
            .host_lock
            .is_none()
    );
    // Python `re` accepted these; Rust's regex syntax has no lookaround,
    // no backreferences, no conditionals, no atomic groups, no `\Z`, no
    // comment groups, no `(?a)`, `(?L)` flags, no `\N{...}`, and no literal
    // `{` after an atom.
    for bad in [
        "a(?=b)",
        "a(?!b)",
        "(?<=a)b",
        "(?<!a)b",
        "(a)\\1",
        "(?P<n>a)(?P=n)",
        "(a)?(?(1)b|c)",
        "(?>a)b",
        "a\\Z",
        "(?#note)a",
        "(?a)\\w",
        "(?L)a",
        "\\0",
        "\\N{DIGIT ONE}",
        "a{,3}",
        "a{x}",
        "a{",
        "[",
        "(",
    ] {
        assert_eq!(refused(&game(bad)), ["host_lock"], "{bad}");
    }
    // Compile limits: an escaped exe path of 4000 characters compiles; a
    // large bounded repeat of a Unicode class and a nesting deeper than 32
    // do not.
    let long = format!("^/srv/games/{}/Game\\.exe$", "x".repeat(4000));
    assert!(Game::parse(&game(&long), &roots()).is_ok());
    assert_eq!(refused(&game("\\w{100}")), ["host_lock"]);
    let nest = |n: usize| format!("{}a{}", "(".repeat(n), ")".repeat(n));
    assert!(Game::parse(&game(&nest(31)), &roots()).is_ok());
    assert_eq!(refused(&game(&nest(33))), ["host_lock"]);
    // Accepted with another meaning than in Python: a migration rewrites
    // them (`*+` possessive there, nested repetition here).
    for changed in ["a*+", "a++", "a?+", "[a&&b]", "[[:alpha:]]", "\\<a\\>"] {
        assert!(Game::parse(&game(changed), &roots()).is_ok(), "{changed}");
    }
    // The detail names the key, never the pattern.
    let e = Game::parse(&game("example-secret(?=x)"), &roots()).unwrap_err();
    assert!(!format!("{e}{}", Value::Object(e.extra.clone())).contains("example-secret"));
    // At load too.
    let dir = tempfile::tempdir().unwrap();
    let ctx = ctx(dir.path());
    let e = config::update(&ctx, |c| {
        c.games.push(game("(?=x)"));
        Ok(())
    })
    .unwrap_err();
    assert_eq!(keys(&e), ["game[0].host_lock"]);
}

#[test]
fn test_stub_path_is_fixed() {
    covers!("F-GAM-03", "R-GAM-02");
    let gid = id("sample-quest");
    assert_eq!(
        model::stub_path(&gid),
        Path::new("/home/player/.local/share/podstage/launchers/sample-quest.sh")
    );
    // Native and umu run the stub as Exe; proton the target, quoted.
    assert_eq!(
        model::shortcut_exe(Kind::Native, "/srv/x.sh", &gid),
        "\"/home/player/.local/share/podstage/launchers/sample-quest.sh\""
    );
    assert_eq!(
        model::shortcut_exe(Kind::Umu, "/srv/x.exe", &gid),
        model::shortcut_exe(Kind::Native, "", &gid)
    );
    assert_eq!(
        model::shortcut_exe(Kind::Proton, "/srv/x.exe", &gid),
        "\"/srv/x.exe\""
    );
    // The formula: crc32 over Exe and name, top bit set; the rungameid id.
    let appid = model::shortcut_appid("\"/games/SomeGame/game.exe\"", "Some Game");
    assert_eq!(appid, 0xED45_443C);
    assert_eq!(model::game_id64(appid), 0xED45_443C_0200_0000);
    assert_eq!(model::shortcut_appid("", ""), 0x8000_0000);
    let g = Game::parse(
        &native("sample-quest", "Sample Quest", "/srv/games/quest/run.sh"),
        &roots(),
    )
    .unwrap();
    assert_eq!(
        g.exe(),
        "\"/home/player/.local/share/podstage/launchers/sample-quest.sh\""
    );
    assert_eq!(g.appid(), 3_395_179_326);

    // The written target is stripped of exactly what Python's
    // `str.strip()` removes, U+001C to U+001F included (Rust's `trim` keeps
    // those), then resolved: such a target hashes like the one without
    // them, whoever validated it.
    let roots = roots();
    let exe_of = |written: &str| {
        let target = model::resolve_target(written, &roots).unwrap();
        model::shortcut_exe(Kind::Proton, &target, &gid)
    };
    let plain = model::shortcut_exe(Kind::Proton, "/srv/x.exe", &gid);
    assert_ne!("/srv/x.exe\u{1f}".trim(), "/srv/x.exe");
    for c in [
        '\t', '\n', '\u{b}', '\u{c}', '\r', '\u{1c}', '\u{1d}', '\u{1e}', '\u{1f}', ' ', '\u{85}',
        '\u{a0}', '\u{1680}', '\u{2000}', '\u{2005}', '\u{200a}', '\u{2028}', '\u{2029}',
        '\u{202f}', '\u{205f}', '\u{3000}',
    ] {
        for target in [format!("/srv/x.exe{c}"), format!("{c}/srv/x.exe{c}{c}")] {
            let exe = exe_of(&target);
            assert_eq!(exe, plain, "{c:?}");
            assert_eq!(
                model::shortcut_appid(&exe, "Sample Quest"),
                model::shortcut_appid(&plain, "Sample Quest")
            );
        }
    }
    // Not stripped by Python either: kept, another appid.
    for c in ['\u{200b}', '\u{180e}', '\u{feff}'] {
        assert_ne!(exe_of(&format!("/srv/x.exe{c}")), plain, "{c:?}");
    }
    // Strip first, then resolve: a host home that ends in a stripped
    // character keeps it, the shortcut sees the home as it is.
    let spaced = Roots {
        host_home: Some(PathBuf::from("/srv/home/user1 ")),
        ..roots.clone()
    };
    let target = model::resolve_target(" ~ ", &spaced).unwrap();
    assert_eq!(target, "/srv/home/user1 ");
    assert_eq!(
        model::shortcut_exe(Kind::Proton, &target, &gid),
        "\"/srv/home/user1 \""
    );

    // Names and targets: no code point of general category C (control,
    // format, private use, unassigned); other scripts and spaces pass.
    let entry = |name: &str, target: &str| RawGame {
        name: name.to_owned(),
        ..proton("sample-quest", "x", target, PrefixMode::Parallel)
    };
    for name in [
        "Sample\u{7}Quest",
        "Sample\u{200b}Quest",
        "Sample\u{e000}Quest",
        "Sample\u{378}Quest",
        "Sample Quest\u{10fffd}",
    ] {
        assert_eq!(refused(&entry(name, "/srv/x.exe")), ["name"], "{name:?}");
    }
    for name in ["Sample Quest \u{e9}\u{3000}\u{6e2c}", " Sample Quest "] {
        Game::parse(&entry(name, "/srv/x.exe"), &roots).unwrap_or_else(|e| panic!("{e}"));
    }
    for target in [
        "/srv/x.exe\u{1f}",
        "/srv/x\u{200e}.exe",
        "/srv/\u{f8ff}x.exe",
    ] {
        assert_eq!(
            refused(&entry("Sample Quest", target)),
            ["target"],
            "{target:?}"
        );
    }
}

/// `/run/media` holds the drives the desktop mounts for the user (udisks):
/// like `/mnt`, only the folder itself is a system path. The rest of `/run`
/// stays the system's, the session's own folders there included.
#[test]
fn test_drive_below_run_media_is_no_system_path() {
    covers!("R-GAM-13", "F-GAM-05");
    let game = |mount: &str| {
        let mut g = native("demo-racer", "Demo Racer", "/srv/games/racer/run.sh");
        g.mounts = vec![mount.to_owned()];
        g
    };
    for mount in [
        "/run/media/player_one/disk",
        "/run/media/player_one/disk/Games:rw",
    ] {
        Game::parse(&game(mount), &roots()).unwrap_or_else(|e| panic!("{mount}: {e}"));
        let path = Path::new(mount.trim_end_matches(":rw"));
        assert!(!config::is_system_path(path), "{mount}");
    }
    for system in [
        "/run/media",
        "/run/media/",
        "/run/media:rw",
        "/run/user/1000/x",
        "/run/podstage/x",
        "/run/podstage-saves/x",
        "/run/udev/x",
        "/run/mediax/disk",
        "/run/media/../user/1000",
        "/var/run/media/player_one/disk",
    ] {
        assert_eq!(refused(&game(system)), ["mounts[0]"], "{system}");
        let path = Path::new(system.trim_end_matches(":rw"));
        assert!(config::is_system_path(path), "{system}");
    }
}
