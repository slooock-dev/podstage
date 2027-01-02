//! The world's root, its trees and its Steam fixtures.

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use podstage_core::paths::Paths;
use podstage_core::steam::login::{accounts, bootstrapped, logged_in};
use podstage_core::steam::{Fact, acf::Manifest, libraries, vdf::Doc};
use podstage_core::sys::Clock;
use podstage_proto::Sid;
use podstage_testkit::tree::Node;
use podstage_testkit::{ACCOUNTS, FixedClock, Tree, World};

fn walk_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            walk_files(&p, out);
        } else {
            out.push(p);
        }
    }
}

/// The message of the panic `f` ends in; fails when it does not panic.
fn refusal(f: impl FnOnce()) -> String {
    let err = catch_unwind(AssertUnwindSafe(f)).expect_err("the call was not refused");
    err.downcast_ref::<String>().cloned().unwrap_or_default()
}

#[test]
fn test_world_paths_stay_under_its_root() {
    let world = World::new();
    let root = world.root().to_path_buf();
    let ctx = world.ctx();
    // Exhaustive: a field `Paths` gains is a compile error here until it is
    // checked below.
    let Paths {
        config_dir,
        data_dir,
        runtime_dir,
        instance: _,
        gpu_vendor_override: _,
        home,
        exe,
        appimage,
        under_unit,
        lang,
    } = &ctx.paths;
    // No program file of the machine: setup would name it in units and
    // entries. No unit: a start would ask for a scope of the user manager.
    assert_eq!((exe, appimage), (&None, &None));
    assert!(!under_unit);
    assert_eq!(*lang, "en");
    let p = &ctx.paths;
    let sid = Sid::parse("stream-a").unwrap();
    let named = [
        config_dir.clone(),
        data_dir.clone(),
        runtime_dir.clone().unwrap(),
        home.clone().unwrap(),
        p.config_file(),
        p.old_config_file(),
        p.state_dir(),
        p.session_dir(&sid),
        p.share_dir(&sid),
        p.api_socket(),
        p.overlays_dir(),
        p.saves_dir(),
        p.games_dir(),
        p.own_dir(),
        p.locks_dir(),
        p.art_dir(),
        p.expand_home("~").unwrap(),
        p.expand_home("~/games").unwrap(),
    ];
    for path in &named {
        // The root is resolved and nothing below it exists yet, so the
        // lexical check is the resolved one.
        assert!(
            path.starts_with(&root),
            "{} is outside {}",
            path.display(),
            root.display()
        );
        assert!(
            path.components()
                .all(|c| c != std::path::Component::ParentDir)
        );
    }
    // The fixtures land under it too.
    let sandbox = world
        .sandbox("stream-a")
        .logged_in("player_one")
        .app(1000010, "Example Game");
    let host = world.host_steam().library("extra");
    assert!(sandbox.home().starts_with(&root) && host.steam().starts_with(&root));
    let mut files = Vec::new();
    walk_files(&root, &mut files);
    assert!(!files.is_empty());
}

#[test]
fn test_the_root_is_private() {
    let world = World::new();
    let mode = fs::metadata(world.root()).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o700);
}

#[test]
fn test_fixture_names_cannot_leave_the_world() {
    let world = World::new();
    let outside = tempfile::tempdir().unwrap();
    let abs = outside.path().to_str().unwrap().to_owned();
    let bad = [abs.as_str(), "..", "a/b", "../x", "a\0b"];
    for name in bad {
        let msg = refusal(|| drop(world.sandbox(name)));
        assert!(msg.contains("sandbox name"), "{name:?}: {msg}");
    }
    assert!(refusal(|| drop(world.sandbox(""))).contains("sandbox name"));
    for (i, name) in bad.iter().copied().chain([""]).enumerate() {
        // The host Steam is made once per world: a fresh one per name.
        let fresh = World::new();
        let msg = refusal(|| drop(fresh.host_steam().library(name)));
        assert!(
            msg.contains("library name") && msg.contains("single path component"),
            "{name:?}: {msg}"
        );
        let msg = refusal(|| drop(World::new().host_steam().app(1, name)));
        assert!(msg.contains("app name"), "{name:?}: {msg}");
        let msg = refusal(|| drop(world.sandbox(&format!("stream-n{i}")).app(1, name)));
        assert!(msg.contains("app name"), "{name:?}: {msg}");
        let msg = refusal(|| drop(World::new().host_steam().compat_tool(name)));
        assert!(msg.contains("compat tool name"), "{name:?}: {msg}");
    }
    assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
}

#[test]
fn test_a_link_inside_the_root_that_points_out_is_no_way_out() {
    let world = World::new();
    let outside = tempfile::tempdir().unwrap();
    let homes = world.paths().data_dir.join("homes");
    fs::create_dir_all(homes.parent().unwrap()).unwrap();
    symlink(outside.path(), &homes).unwrap();
    let msg = refusal(|| drop(world.sandbox("stream-a")));
    assert!(msg.contains("resolves outside the root"), "{msg}");
    assert_eq!(
        fs::read_dir(outside.path()).unwrap().count(),
        0,
        "nothing was written at the target"
    );

    // A link as the file itself.
    let config = world.paths().config_file();
    fs::create_dir_all(config.parent().unwrap()).unwrap();
    symlink(outside.path().join("target.toml"), &config).unwrap();
    let msg = refusal(|| world.config("x = 1\n"));
    assert!(msg.contains("podstage.toml"), "{msg}");
    assert!(!outside.path().join("target.toml").exists());
}

#[test]
fn test_a_sandbox_is_made_once_per_world() {
    let world = World::new();
    drop(world.sandbox("stream-a"));
    let msg = refusal(|| drop(world.sandbox("stream-a")));
    assert!(msg.contains("twice") && msg.contains("stream-a"), "{msg}");
    drop(world.sandbox("stream-b"));
}

#[test]
fn test_the_host_steam_is_made_once_per_world() {
    let world = World::new();
    drop(world.host_steam());
    let msg = refusal(|| drop(world.host_steam()));
    assert!(msg.contains("host Steam was made twice"), "{msg}");
}

#[test]
fn test_set_run_after_a_context_is_refused() {
    let mut world = World::new();
    world.set_run(podstage_testkit::FakeRun::new());
    let ctx = world.ctx();
    let msg = refusal(|| world.set_run(podstage_testkit::FakeRun::new()));
    assert!(msg.contains("set_run after ctx()"), "{msg}");
    drop(ctx);
    world.set_run(podstage_testkit::FakeRun::new());
}

#[test]
fn test_proton_experimental_twice_keeps_one_app_key() {
    let world = World::new();
    let host = world
        .host_steam()
        .proton_experimental()
        .proton_experimental();
    let libs = fs::read_to_string(host.steam().join("steamapps/libraryfolders.vdf")).unwrap();
    assert_eq!(libs.matches("\"1493710\"").count(), 1, "{libs}");
}

#[test]
fn test_world_removes_its_root_even_with_a_locked_folder() {
    let root;
    {
        let world = World::new();
        root = world.root().to_path_buf();
        let locked = root.join("locked");
        fs::create_dir_all(locked.join("inner")).unwrap();
        fs::write(locked.join("inner/f"), "x").unwrap();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o500)).unwrap();
    }
    assert!(!root.exists());
}

#[test]
fn test_config_is_written_where_the_core_reads_it() {
    let world = World::new();
    world.config("[web]\nport = 47901\n");
    let text = fs::read_to_string(world.ctx().paths.config_file()).unwrap();
    assert_eq!(text, "[web]\nport = 47901\n");
}

#[test]
fn test_tree_lists_links_sizes_modes_and_hashes_in_stable_order() {
    let world = World::new();
    let d = world.root().join("t");
    fs::create_dir_all(d.join("b")).unwrap();
    fs::write(d.join("b/file"), "abc").unwrap();
    fs::write(d.join("a"), "").unwrap();
    symlink("b/file", d.join("link")).unwrap();
    fs::set_permissions(d.join("a"), fs::Permissions::from_mode(0o600)).unwrap();
    let tree = world.tree(Path::new("t"));
    assert_eq!(tree.paths(), ["a", "b", "b/file", "link"]);
    assert_eq!(tree.get("a").unwrap().mode, 0o600);
    assert_eq!(
        tree.get("b/file").unwrap().node,
        Node::File {
            size: 3,
            hash: 0xe71f_a219_0541_574b
        }
    );
    assert_eq!(
        tree.get("link").unwrap().node,
        Node::Link {
            target: PathBuf::from("b/file")
        }
    );
    assert_eq!(tree, Tree::of(&d));
    assert!(world.tree(Path::new("nothing")).missing);
    assert_ne!(world.tree(Path::new("nothing")), Tree::of(&d.join("b")));
}

#[test]
fn test_tree_diff_names_the_lines_that_differ() {
    let world = World::new();
    let (a, b) = (world.root().join("a"), world.root().join("b"));
    for d in [&a, &b] {
        fs::create_dir_all(d).unwrap();
        fs::write(d.join("same"), "1").unwrap();
    }
    Tree::of(&a).assert_same(&Tree::of(&b));
    fs::write(a.join("only-a"), "x").unwrap();
    fs::write(b.join("same"), "22").unwrap();
    let err =
        catch_unwind(AssertUnwindSafe(|| Tree::of(&a).assert_same(&Tree::of(&b)))).unwrap_err();
    let msg = err.downcast_ref::<String>().cloned().unwrap_or_default();
    assert!(msg.contains("- only-a  file"), "{msg}");
    assert!(msg.contains("- same  file 0644 1 bytes"), "{msg}");
    assert!(msg.contains("+ same  file 0644 2 bytes"), "{msg}");
}

#[test]
fn test_fixture_files_parse_with_the_cores_readers() {
    let world = World::new();
    let sandbox = world
        .sandbox("stream-a")
        .logged_in("player_one")
        .logged_in("player_two")
        .app(1000010, "Example Game")
        .compat_mapping(1000010, "proton_experimental");
    let host = world
        .host_steam()
        .logged_in("player_one")
        .library("extra")
        .app(1000010, "Example Game")
        .app(1000030, "Sample Quest")
        .compat_tool("GE-Proton9-20")
        .proton_experimental()
        .compat_mapping(1000020, "GE-Proton9-20")
        .compat_mapping(1000030, "proton_experimental");

    let mut seen = 0;
    for steam in [sandbox.steam(), host.steam()] {
        let mut files = Vec::new();
        walk_files(steam, &mut files);
        for file in files {
            let name = file.file_name().unwrap().to_string_lossy().into_owned();
            let parseable = name.ends_with(".vdf") || name.ends_with(".acf");
            if !parseable {
                continue;
            }
            Doc::parse(&fs::read(&file).unwrap())
                .unwrap_or_else(|e| panic!("{}: {e}", file.display()));
            seen += 1;
        }
    }
    // loginusers, config, libraryfolders and a manifest at least, twice.
    assert!(seen >= 10, "{seen}");

    let users =
        Doc::parse(&fs::read(sandbox.steam().join("config/loginusers.vdf")).unwrap()).unwrap();
    let one = ACCOUNTS[0].steam_id.to_string();
    let two = ACCOUNTS[1].steam_id.to_string();
    assert_eq!(
        users.get(&["users", &one, "AccountName"]),
        Some("player_one")
    );
    assert_eq!(users.get(&["users", &one, "MostRecent"]), Some("0"));
    assert_eq!(users.get(&["users", &two, "MostRecent"]), Some("1"));
    assert!(one.len() == 17 && two.len() == 17);

    let manifest =
        Manifest::parse(&fs::read(host.steam().join("steamapps/appmanifest_1000010.acf")).unwrap())
            .unwrap();
    assert_eq!(
        (
            manifest.appid,
            manifest.name.as_str(),
            manifest.installdir.as_str(),
            manifest.state_flags
        ),
        (Some(1000010), "Example Game", "Example Game", 4)
    );
    let extra = host.library_path("extra");

    let libs =
        Doc::parse(&fs::read(host.steam().join("steamapps/libraryfolders.vdf")).unwrap()).unwrap();
    assert_eq!(
        libs.get(&["libraryfolders", "1", "path"]),
        Some(extra.to_str().unwrap())
    );
    assert_eq!(
        libs.get(&["libraryfolders", "0", "apps", "1000030"]),
        Some("1024")
    );

    let cfg = Doc::parse(&fs::read(host.steam().join("config/config.vdf")).unwrap()).unwrap();
    let map = [
        "InstallConfigStore",
        "Software",
        "Valve",
        "Steam",
        "CompatToolMapping",
    ];
    let name = |app: &str| cfg.get(&[&map[..], &[app, "name"]].concat());
    assert_eq!(name("1000020"), Some("GE-Proton9-20"));
    assert_eq!(name("1000030"), Some("proton_experimental"));
    assert!(
        host.steam()
            .join("compatibilitytools.d/GE-Proton9-20/compatibilitytool.vdf")
            .is_file()
    );

    // The core's own readers hand back what the fixtures declared.
    let list = accounts(sandbox.home()).unwrap();
    let got: Vec<(u64, &str, bool)> = list
        .iter()
        .map(|a| (a.steam_id, a.name.as_str(), a.most_recent))
        .collect();
    assert_eq!(
        got,
        [
            (ACCOUNTS[0].steam_id, "player_one", false),
            (ACCOUNTS[1].steam_id, "player_two", true)
        ]
    );
    assert_eq!(logged_in(sandbox.home()), Fact::Yes);
    assert_eq!(bootstrapped(sandbox.home()), Fact::Yes);
    let bare = world.sandbox("stream-b");
    assert!(accounts(bare.home()).unwrap().is_empty());
    assert_eq!(logged_in(bare.home()), Fact::No);
    assert_eq!(bootstrapped(bare.home()), Fact::Yes);
    assert_eq!(bootstrapped(&world.root().join("nothing")), Fact::No);

    let libs = libraries::host(&world.ctx()).unwrap();
    assert_eq!(
        libs.steam_root.as_deref(),
        Some(host.steam().canonicalize().unwrap().as_path())
    );
    let folders: Vec<Vec<(u32, &str, bool)>> = libs
        .folders
        .iter()
        .map(|l| {
            l.apps
                .iter()
                .map(|a| (a.appid, a.name.as_str(), a.is_tool))
                .collect()
        })
        .collect();
    assert_eq!(folders.len(), 2);
    let mut main = folders[0].clone();
    main.sort();
    assert_eq!(
        main,
        [
            (1000010, "Example Game", false),
            (1000030, "Sample Quest", false),
            (1493710, "Proton Experimental", true)
        ]
    );
    assert!(folders[1].is_empty());
    let names: Vec<String> = libs.games().into_iter().map(|g| g.name).collect();
    assert_eq!(names, ["Example Game", "Sample Quest"]);
    assert!(libs.unreadable.is_empty() && libs.missing.is_empty());
}

#[test]
fn test_unknown_fixture_account_fails_the_test() {
    let world = World::new();
    let err = catch_unwind(AssertUnwindSafe(|| {
        world.sandbox("stream-a").logged_in("someone")
    }))
    .err();
    assert!(err.is_some());
}

#[test]
fn test_a_clock_starts_where_told_and_its_wall_is_set_alone() {
    let secs = |c: &FixedClock| c.now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    let clock = FixedClock::at(1_765_000_000);
    let mono = clock.monotonic();
    assert_eq!(secs(&clock), 1_765_000_000);
    clock.set_wall(1_765_000_300);
    assert_eq!(secs(&clock), 1_765_000_300);
    clock.set_wall(1_764_999_000);
    assert_eq!(secs(&clock), 1_764_999_000);
    assert_eq!(clock.monotonic(), mono);
    // advance and sleep move both clocks.
    clock.advance(Duration::from_secs(5));
    clock.sleep(Duration::from_secs(5));
    assert_eq!(secs(&clock), 1_764_999_010);
    assert_eq!(clock.monotonic(), mono + Duration::from_secs(10));
    assert_eq!(secs(&FixedClock::new()), 1_800_000_000);
}
