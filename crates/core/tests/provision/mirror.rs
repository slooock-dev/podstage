//! The compat mapping mirror: the sandbox's own choice survives the
//! desktop's, and mappings to tools installed nowhere are handled as the
//! recordings show.

use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::symlink;

use podstage_core::sandbox::{compat, provision};
use podstage_core::steam::vdf::Doc;
use podstage_testkit::{Lines, covers, golden};

use super::scene::{BASELINE, HOST_STEAM, SANDBOX_CFG, STEAMAPPS, Scene, put, sid};

const MAPPING: [&str; 5] = [
    "InstallConfigStore",
    "Software",
    "Valve",
    "Steam",
    "CompatToolMapping",
];

/// A `config.vdf` as Steam writes it with the mapping `entries` (app id,
/// tool); the global entry `0` with priority 75, the others 250.
fn config_vdf(entries: &[(&str, &str)]) -> String {
    let mut block = String::new();
    for (app, tool) in entries {
        let priority = if *app == "0" { "75" } else { "250" };
        block.push_str(&format!(
            "\t\t\t\t\t\"{app}\"\n\t\t\t\t\t{{\n\t\t\t\t\t\t\"name\"\t\t\"{tool}\"\n\
             \t\t\t\t\t\t\"config\"\t\t\"\"\n\t\t\t\t\t\t\"priority\"\t\t\"{priority}\"\n\
             \t\t\t\t\t}}\n"
        ));
    }
    format!(
        "\"InstallConfigStore\"\n{{\n\t\"Software\"\n\t{{\n\t\t\"Valve\"\n\t\t{{\n\
         \t\t\t\"Steam\"\n\t\t\t{{\n\t\t\t\t\"AutoUpdateWindowEnabled\"\t\t\"0\"\n\
         \t\t\t\t\"CompatToolMapping\"\n\t\t\t\t{{\n{block}\t\t\t\t}}\n\t\t\t}}\n\t\t}}\n\t}}\n}}\n"
    )
}

/// The sandbox's mapping as (app id, tool), in file order.
fn mapping(s: &Scene) -> Vec<(String, String)> {
    let doc = Doc::parse(&fs::read(s.at(SANDBOX_CFG)).unwrap()).unwrap();
    doc.keys(&MAPPING)
        .unwrap()
        .into_iter()
        .map(|app| {
            let mut path = MAPPING.to_vec();
            path.extend([app, "name"]);
            (app.to_owned(), doc.get(&path).unwrap().to_owned())
        })
        .collect()
}

fn pairs(entries: &[(&str, &str)]) -> Vec<(String, String)> {
    entries
        .iter()
        .map(|(a, t)| ((*a).to_owned(), (*t).to_owned()))
        .collect()
}

#[test]
fn test_sandbox_choice_survives_the_mirror() {
    covers!("F-PRV-08", "F-PRV-10", "R-PRV-08", "T-PRV-04");
    let s = Scene::new();
    let host_cfg = s.at(HOST_STEAM).join("config/config.vdf");
    let home = s.home();
    fs::create_dir_all(s.at(HOST_STEAM).join("compatibilitytools.d/GE-Proton9-20")).unwrap();
    let tools = home.join(".local/share/Steam/compatibilitytools.d");
    fs::create_dir_all(&tools).unwrap();
    symlink(
        s.at(HOST_STEAM).join("compatibilitytools.d/GE-Proton9-20"),
        tools.join("GE-Proton9-20"),
    )
    .unwrap();
    let host = [
        ("0", "proton_experimental"),
        ("1001", "GE-Proton9-20"),
        ("1002", "proton_8"),
    ];
    put(&host_cfg, config_vdf(&host).as_bytes());
    // A file without Steam's block gets nothing, no baseline either: with
    // one, every desktop entry would read as deleted by the sandbox once
    // Steam writes its block.
    put(s.at(SANDBOX_CFG), b"\"InstallConfigStore\"\n{\n}\n");
    assert!(!compat::mirror(&s.ctx(), &home).unwrap().written);
    assert!(!s.at(BASELINE).exists());
    // Without a baseline every entry of the sandbox is its own choice.
    put(
        s.at(SANDBOX_CFG),
        config_vdf(&[("0", "proton_experimental"), ("1001", "proton_9")]).as_bytes(),
    );
    let first = compat::mirror(&s.ctx(), &home).unwrap();
    assert!(first.written);
    assert_eq!(first.kept, 2);
    assert_eq!(
        mapping(&s),
        pairs(&[
            ("0", "proton_experimental"),
            ("1001", "proton_9"),
            ("1002", "proton_8")
        ])
    );
    assert!(s.at(BASELINE).exists());

    // Nothing changed on either side: nothing is written.
    let cfg_before = fs::read(s.at(SANDBOX_CFG)).unwrap();
    let again = compat::mirror(&s.ctx(), &home).unwrap();
    assert!(!again.written);
    assert_eq!(again.kept, 1);
    assert_eq!(fs::read(s.at(SANDBOX_CFG)).unwrap(), cfg_before);

    // The desktop changes 1001 and 1002; the session cleared 1002 and set
    // 3001. Both sides changed 1001: the session's choice stays. The
    // session's deletion stays a deletion.
    put(
        &host_cfg,
        config_vdf(&[
            ("0", "proton_experimental"),
            ("1001", "proton_experimental"),
            ("1002", "proton_hotfix"),
            ("1003", "GE-Proton9-20"),
        ])
        .as_bytes(),
    );
    put(
        s.at(SANDBOX_CFG),
        config_vdf(&[
            ("0", "proton_experimental"),
            ("1001", "proton_9"),
            ("3001", "GE-Proton9-20"),
        ])
        .as_bytes(),
    );
    let third = compat::mirror(&s.ctx(), &home).unwrap();
    assert!(third.written);
    assert_eq!(
        mapping(&s),
        pairs(&[
            ("0", "proton_experimental"),
            ("1001", "proton_9"),
            ("1003", "GE-Proton9-20"),
            ("3001", "GE-Proton9-20"),
        ])
    );
    assert_eq!(third.kept, 3);
    // The desktop's later change to an entry the session left alone
    // arrives.
    put(
        &host_cfg,
        config_vdf(&[
            ("0", "proton_experimental"),
            ("1001", "proton_experimental"),
            ("1002", "proton_hotfix"),
            ("1003", "proton_9"),
        ])
        .as_bytes(),
    );
    compat::mirror(&s.ctx(), &home).unwrap();
    assert_eq!(mapping(&s)[2], pairs(&[("1003", "proton_9")])[0]);
    assert_eq!(compat::default_tool(&home), "proton_experimental");

    // The mapping API of the games: Steam's own tools and the shared ones.
    let usable = compat::usable_tools(&home).unwrap();
    assert_eq!(usable, BTreeSet::from(["GE-Proton9-20".to_owned()]));
    for (tool, ok) in [
        ("GE-Proton9-20", true),
        ("proton_9", true),
        ("steamlinuxruntime_sniper", true),
        ("GE-Proton7-55", false),
        ("Proton_9", false),
    ] {
        assert_eq!(compat::tool_usable(tool, &usable), ok, "{tool}");
    }
}

#[test]
fn test_tool_uninstalled_on_the_host_is_handled_as_recorded() {
    covers!("F-PRV-05", "F-PRV-07", "R-PRV-04", "R-PRV-08");
    let case = golden::path("provision").join("fresh");
    let s = Scene::planted(&case);
    s.config(&[], "");
    // The session's own choice of a GE build the sandbox never had.
    let cfg = config_vdf(&[("0", "proton_experimental"), ("2001", "GE-Proton7-55")]);
    put(s.at(SANDBOX_CFG), cfg.as_bytes());
    s.idle();
    let report = provision::run(&s.ctx(), &sid(), &Lines::default()).unwrap();
    s.fake.finish();
    // The desktop maps 1002 to GE-Proton8-1, uninstalled there and left as
    // a broken temp folder: the mapping is dropped (the game runs on the
    // global default), the temp folder is linked like any tool folder.
    assert_eq!(
        report.dropped_compat_tools,
        ["GE-Proton7-55", "GE-Proton8-1"]
    );
    assert_eq!(
        report.custom_tools,
        ["GE-Proton8-1-broken.tmp", "GE-Proton9-20"]
    );
    assert_eq!(
        mapping(&s),
        pairs(&[("0", "proton_experimental"), ("1001", "GE-Proton9-20")])
    );

    // Proton Experimental uninstalled on the desktop: the sandbox's link
    // and manifest go, its prefixes stay, and the global mapping to it
    // stays (Steam's own tool, the sandbox's Steam installs it).
    let steamapps = s.at(HOST_STEAM).join("steamapps");
    fs::remove_file(steamapps.join("appmanifest_1493710.acf")).unwrap();
    fs::remove_dir_all(steamapps.join("common/Proton - Experimental")).unwrap();
    s.idle();
    let report = provision::run(&s.ctx(), &sid(), &Lines::default()).unwrap();
    s.fake.finish();
    assert_eq!(report.retracted, ["Proton - Experimental"]);
    assert_eq!(report.steam_tools, 0);
    let sandbox = s.at(STEAMAPPS);
    assert!(fs::symlink_metadata(sandbox.join("common/Proton - Experimental")).is_err());
    assert!(!sandbox.join("appmanifest_1493710.acf").exists());
    assert!(sandbox.join("compatdata/1001").is_dir());
    assert_eq!(mapping(&s)[0], pairs(&[("0", "proton_experimental")])[0]);
}

/// A desktop that names a tool for single games only runs the others for
/// Windows all the same. The sandbox's Steam without one for all takes
/// their files for another system's.
#[test]
fn test_a_desktop_without_a_tool_for_all_leaves_the_sandbox_its_own() {
    covers!("F-PRV-10");
    let s = Scene::new();
    let host_cfg = s.at(HOST_STEAM).join("config/config.vdf");
    let home = s.home();
    put(&host_cfg, config_vdf(&[("1001", "proton_9")]).as_bytes());
    put(s.at(SANDBOX_CFG), config_vdf(&[]).as_bytes());
    assert!(compat::mirror(&s.ctx(), &home).unwrap().written);
    let both = pairs(&[("1001", "proton_9"), ("0", "proton_experimental")]);
    assert_eq!(mapping(&s), both);
    assert!(!compat::mirror(&s.ctx(), &home).unwrap().written);
    assert_eq!(mapping(&s), both);

    // One the desktop names and the sandbox took away stays away.
    let named = [("0", "proton_9"), ("1001", "proton_9")];
    put(&host_cfg, config_vdf(&named).as_bytes());
    fs::remove_file(s.at(SANDBOX_CFG)).unwrap();
    fs::remove_file(s.at(BASELINE)).unwrap();
    put(s.at(SANDBOX_CFG), config_vdf(&[]).as_bytes());
    compat::mirror(&s.ctx(), &home).unwrap();
    assert_eq!(mapping(&s), pairs(&named));
    put(
        s.at(SANDBOX_CFG),
        config_vdf(&[("1001", "proton_9")]).as_bytes(),
    );
    compat::mirror(&s.ctx(), &home).unwrap();
    assert_eq!(mapping(&s), pairs(&[("1001", "proton_9")]));
}
