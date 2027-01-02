//! Provisioning of a sandbox HOME from the desktop Steam: the recorded
//! trees, one path for the host login and the container start, the stale
//! overlay purge, the compat mapping mirror, uninstalled tools, missing
//! libraries and the guards that keep every write away from a running
//! Steam or session.
//!
//! podman never runs and `/proc` is never read here: a scripted runner
//! and a scripted process table (`support/`) answer in their place.

#[path = "provision/desktop.rs"]
mod desktop;
#[path = "provision/equal.rs"]
mod equal;
#[path = "provision/equal_view.rs"]
mod equal_view;
#[path = "provision/guards.rs"]
mod guards;
#[path = "provision/login.rs"]
mod login;
#[path = "provision/mirror.rs"]
mod mirror;
#[path = "provision/planted.rs"]
mod planted;
#[path = "provision/retraction.rs"]
mod retraction;
#[path = "provision/scene.rs"]
pub(crate) mod scene;
#[path = "provision/shared.rs"]
mod shared;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;

use podstage_core::locks;
use podstage_core::sandbox::{compat, provision};
use podstage_proto::Code;
use podstage_testkit::{Lines, covers, golden};
use serde_json::{Value as Json, json};

use scene::{BASELINE, HOST_STEAM, SANDBOX_CFG, STEAMAPPS, Scene, recorded, sid};

/// The report as the recording's `result.json` spells it.
fn report_json(r: &provision::Report) -> Json {
    json!({
        "compat_default_set": r.compat_default_set,
        "custom_tools": r.custom_tools,
        "dropped_compat_tools": r.dropped_compat_tools,
        "games": r.games,
        "kept_compat_mappings": r.kept_compat_mappings,
        "orphan_downloads_purged": r.orphan_downloads_purged,
        "retracted": r.retracted,
        "stale_uppers_purged": r.stale_uppers_purged,
        "steam_tools": r.steam_tools,
    })
}

/// A recorded `provision` case through `provision::run`.
fn provision_case(case: &Path) {
    let name = case.file_name().unwrap().to_string_lossy().into_owned();
    let args = golden::json(case.join("input/args.json"));
    let apps: Vec<u32> = args["app_ids"]
        .as_array()
        .map(|a| a.iter().map(|v| v.as_u64().unwrap() as u32).collect())
        .unwrap_or_default();
    let s = Scene::planted(case);
    s.config(&apps, "");
    s.idle();
    let got = provision::run(&s.ctx(), &sid(), &Lines::default());
    s.fake.finish();
    let want = golden::json(case.join("expected/result.json"));
    match got {
        Ok(report) => assert_eq!(report_json(&report), want, "{name}"),
        Err(e) => {
            let detail = String::from_utf8(golden::replace(
                e.detail.as_bytes(),
                s.root.to_str().unwrap().as_bytes(),
                b"/fix",
            ))
            .unwrap();
            assert_eq!(e.code, Code::NotSetUp, "{name}");
            assert_eq!(json!({ "error": detail }), want, "{name}");
        }
    }
    let rels = ["sessions", "data"];
    assert_eq!(s.listing(&rels), recorded(case, &rels), "{name}");
}

/// The bytes of `rel` below the root; the `crlf` case folded to LF (its
/// recording was written in text mode, a splice keeps the file's CRLF).
fn text_at(s: &Scene, rel: &str, fold: bool) -> Option<String> {
    let text = String::from_utf8(fs::read(s.at(rel)).ok()?).unwrap();
    Some(if fold {
        text.replace("\r\n", "\n")
    } else {
        text
    })
}

/// A recorded `vdf_splice` case: the mirror with the compat default after
/// it, or `set_mappings`.
fn splice_case(case: &Path) {
    let name = case.file_name().unwrap().to_string_lossy().into_owned();
    let args = golden::json(case.join("input/args.json"));
    let s = Scene::planted(case);
    let home = s.home();
    let got = if name.starts_with("set-") {
        let wanted: BTreeMap<u32, String> = args["wanted"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.parse().unwrap(), v.as_str().unwrap().to_owned()))
            .collect();
        let drop: BTreeSet<u32> = args["drop"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().parse().unwrap())
            .collect();
        json!({ "changed": compat::set_mappings(&home, &wanted, &drop).unwrap() })
    } else {
        let mirror = compat::mirror(&s.ctx(), &home).unwrap();
        let default_set = compat::ensure_default(&home).unwrap();
        json!({
            "compat_default_set": default_set,
            "default_compat_tool": compat::default_tool(&home),
            "mirror": {
                "changed": mirror.written,
                "dropped": mirror.dropped,
                "kept_from_session": mirror.kept,
            },
        })
    };
    assert_eq!(
        got,
        golden::json(case.join("expected/result.json")),
        "{name}"
    );
    let fold = name == "crlf";
    let expected = case.join("expected/tree");
    for rel in [SANDBOX_CFG, BASELINE] {
        let want = fs::read_to_string(expected.join(rel)).ok();
        assert_eq!(text_at(&s, rel, fold), want, "{name}: {rel}");
    }
    if fold {
        let out = fs::read(s.at(SANDBOX_CFG)).unwrap();
        let lf = out.iter().filter(|b| **b == b'\n').count();
        let crlf = out.windows(2).filter(|w| w == b"\r\n").count();
        assert_eq!(lf, crlf, "{name}: the splice keeps CRLF");
    }
}

#[test]
fn test_trees_match_the_recordings() {
    covers!(
        "F-PRV-01", "F-PRV-03", "F-PRV-04", "F-PRV-05", "F-PRV-06", "F-PRV-07", "F-PRV-08",
        "F-PRV-09", "F-PRV-10", "R-PRV-02", "R-PRV-03", "R-PRV-04", "R-PRV-05", "R-PRV-06",
        "R-PRV-07", "R-PRV-08", "T-PRV-01", "T-PRV-02"
    );
    let provision = golden::cases("provision");
    assert_eq!(provision.len(), 4);
    for case in &provision {
        provision_case(case);
    }
    let splices = golden::cases("vdf_splice");
    assert_eq!(splices.len(), 10);
    for case in &splices {
        splice_case(case);
    }
}

#[test]
fn test_stale_upper_purged_once_the_host_manifest_overtakes() {
    covers!(
        "F-PRV-02", "F-PRV-04", "R-PRV-02", "R-PRV-05", "T-PRV-01", "T-PRV-02", "T-PRV-03"
    );
    let case = golden::path("provision").join("shared-earlier");
    let s = Scene::planted(&case);
    s.config(&[], "");
    let lib_a = s.place("/fix/data/overlays/fd32c05bbb65/lib-a-f6136cc4af/upper/common");
    let root_upper = s.place("/fix/data/overlays/fd32c05bbb65/Steam-c789136dac/upper/common");
    let manifest = |id: u32| s.at(STEAMAPPS).join(format!("appmanifest_{id}.acf"));
    let host_1002 = fs::read(s.at("lib-a/steamapps/appmanifest_1002.acf")).unwrap();

    // One app: the host's buildid 200 overtook the sandbox's 190.
    s.idle();
    let shared = provision::app(&s.ctx(), &sid(), 1002).unwrap();
    s.fake.finish();
    assert_eq!(shared.installdir, "Demo Racer");
    assert!(shared.stale_upper_purged);
    assert_eq!(shared.steam_tools, ["Proton - Experimental"]);
    assert!(!lib_a.join("Demo Racer").exists());
    assert_eq!(fs::read(manifest(1002)).unwrap(), host_1002);
    assert!(
        lib_a.join("Sample Quest/patched.bin").exists(),
        "only the app asked for"
    );
    assert!(
        lib_a.join("Old Game/patched.bin").exists(),
        "one app never retracts"
    );

    // A depot difference alone, without an update pending in the sandbox,
    // keeps the sandbox's manifest and upper.
    let flags_4 = fs::read_to_string(manifest(1003))
        .unwrap()
        .replace("\"1026\"", "\"4\"");
    fs::write(manifest(1003), &flags_4).unwrap();
    // A first install of its own in flight: its staging stays.
    let own = fs::read_to_string(manifest(1006))
        .unwrap()
        .replace("\"StateFlags\"\t\t\"4\"", "\"StateFlags\"\t\t\"1026\"");
    fs::write(manifest(1006), own).unwrap();
    scene::put(s.at(STEAMAPPS).join("downloading/1006/chunk.bin"), b"x");
    // A manifest that does not parse counts as a live download.
    scene::put(
        manifest(1008),
        b"\"AppState\"\n{\n\t\"StateFlags\"\t\t\"4\"\n",
    );
    scene::put(s.at(STEAMAPPS).join("downloading/1008/chunk.bin"), b"x");
    // Steam's record of the pieces goes with them, also where they are gone
    // already: with the record alone Steam refuses the game for good.
    let record = |name: &str| s.at(STEAMAPPS).join("downloading").join(name);
    for name in [
        "state_1006_7.patch",
        "state_1001_7.patch",
        "state_77_7.patch",
        "depot_7.delta",
    ] {
        scene::put(record(name), b"x");
    }

    s.idle();
    let report = provision::run(&s.ctx(), &sid(), &Lines::default()).unwrap();
    s.fake.finish();
    assert_eq!(report.stale_uppers_purged, 0);
    assert_eq!(fs::read_to_string(manifest(1003)).unwrap(), flags_4);
    assert!(lib_a.join("Sample Quest/patched.bin").exists());
    // The sandbox updated past the host: its buildid 105 and upper stay.
    assert!(
        fs::read_to_string(manifest(1001))
            .unwrap()
            .contains("\"105\"")
    );
    assert!(root_upper.join("Example Game/patched.bin").exists());
    assert!(s.at(STEAMAPPS).join("downloading/1006/chunk.bin").exists());
    assert!(s.at(STEAMAPPS).join("downloading/1008/chunk.bin").exists());
    assert!(record("state_1006_7.patch").exists());
    assert!(record("depot_7.delta").exists());
    assert!(!record("state_1001_7.patch").exists());
    assert!(!record("state_77_7.patch").exists());
    assert_eq!(report.orphan_downloads_purged, 4);

    // The host Steam updates the depot and is fully installed, the sandbox
    // has an update pending: now the host is ahead.
    let pending = flags_4.replace("\"StateFlags\"\t\t\"4\"", "\"StateFlags\"\t\t\"1026\"");
    fs::write(manifest(1003), pending).unwrap();
    s.idle();
    let report = provision::run(&s.ctx(), &sid(), &Lines::default()).unwrap();
    s.fake.finish();
    assert_eq!(report.stale_uppers_purged, 1);
    assert!(!lib_a.join("Sample Quest").exists());
    let host_1003 = fs::read(s.at("lib-a/steamapps/appmanifest_1003.acf")).unwrap();
    assert_eq!(fs::read(manifest(1003)).unwrap(), host_1003);
}

#[test]
fn test_host_login_and_start_run_the_same_steps() {
    covers!("F-SBX-09", "F-SBX-12", "R-SBX-12", "R-PRV-07");
    let case = golden::path("provision").join("shared-earlier");
    // A sandbox with listed apps: every step runs on both paths.
    let start = Scene::planted(&case);
    start.config(&[1001, 1003], "");
    let login = Scene::planted(&case);
    login.config(&[1001, 1003], "");
    // A launcher link inside the HOME stays; the one into the desktop
    // install goes, or the desktop's Steam would open.
    for s in [&start, &login] {
        fs::create_dir_all(s.home().join(".steam")).unwrap();
        symlink(
            s.home().join(".local/share/Steam"),
            s.home().join(".steam/root"),
        )
        .unwrap();
    }
    symlink(login.at(HOST_STEAM), login.home().join(".steam/steam")).unwrap();

    // The container start: the start holds the session lock and has
    // admitted itself; provisioning runs inside.
    let at_start = Lines::default();
    let report = {
        let _lock = locks::sandbox(&start.ctx(), &sid(), locks::SESSION_WAIT).unwrap();
        start.idle();
        provision::run(&start.ctx(), &sid(), &at_start).unwrap()
    };
    start.fake.finish();
    assert_eq!(report.games, ["Example Game", "Sample Quest"]);
    assert_eq!(report.retracted, ["Old Game"]);
    assert_eq!(report.orphan_downloads_purged, 3);

    let at_login = Lines::default();
    let launch = login::prepare(&login, &at_login);
    let steps = at_start.take();
    let lines = at_login.take();
    assert!(!steps.is_empty());
    assert!(
        lines.windows(steps.len()).any(|w| w == steps.as_slice()),
        "{lines:#?}\n{steps:#?}"
    );
    let rels = ["sessions", "data"];
    assert_eq!(login.listing(&rels), start.listing(&rels));

    // The finish ends the waiting lease and runs the same steps again.
    let done = login::finish(&login, &launch.lease, &at_login);
    assert!(done.provisioned);
    let again = Lines::default();
    {
        let _lock = locks::sandbox(&start.ctx(), &sid(), locks::SESSION_WAIT).unwrap();
        start.idle();
        provision::run(&start.ctx(), &sid(), &again).unwrap();
    }
    start.fake.finish();
    assert_eq!(at_login.take(), again.take());
    assert_eq!(login.listing(&rels), start.listing(&rels));
}

/// A custom tool link of the sandbox that names the desktop root through
/// an alias (`~/.steam/steam`) is rewritten to the resolved root: only that
/// spelling exists inside the container.
#[test]
fn test_alias_tool_link_is_rewritten() {
    covers!("R-PRV-06", "T-PRV-05");
    let case = golden::path("provision").join("fresh");
    let s = Scene::planted(&case);
    s.config(&[], "");
    let alias = s.at("home/player1/.steam/steam");
    fs::create_dir_all(alias.parent().unwrap()).unwrap();
    symlink(s.at(HOST_STEAM), &alias).unwrap();
    let tools = s.home().join(".local/share/Steam/compatibilitytools.d");
    fs::create_dir_all(&tools).unwrap();
    let link = tools.join("GE-Proton9-20");
    let through_alias = alias.join("compatibilitytools.d/GE-Proton9-20");
    symlink(&through_alias, &link).unwrap();
    let resolved = fs::canonicalize(s.at(HOST_STEAM))
        .unwrap()
        .join("compatibilitytools.d/GE-Proton9-20");
    // Both spellings name the same folder on the host.
    assert_eq!(fs::canonicalize(&link).unwrap(), resolved);
    assert_ne!(through_alias, resolved);
    s.idle();
    let report = provision::run(&s.ctx(), &sid(), &Lines::default()).unwrap();
    s.fake.finish();
    assert!(report.custom_tools.contains(&"GE-Proton9-20".to_owned()));
    assert_eq!(fs::read_link(&link).unwrap(), resolved);
}
