use super::*;

// ---------------------------------------------------------------- Heroic

/// A Heroic root with a GOG Windows game (Proton, prefix present), a GOG
/// Linux game, a DLC, sideloaded Windows and browser games, one Epic and
/// one Amazon game.
pub(crate) fn heroic_tree(w: &World) -> PathBuf {
    let home = home(w);
    let root = home.join(".config/heroic");
    let games = home.join("games");
    let tool = home.join(".local/share/Steam/compatibilitytools.d/GE-Proton9-20");
    script(&tool.join("proton"));
    let prefix = games.join("prefix-a");
    fs::create_dir_all(prefix.join("pfx")).unwrap();
    // GOG, Windows: the info file names the start task.
    let install = games.join("Example Game");
    write(install.join("Bin/Game.EXE"), "x");
    write(
        install.join("goggame-1001.info"),
        json!({"name": "Example Game (info)", "playTasks": [
            {"type": "FileTask", "path": "bin\\game.exe", "workingDir": "BIN",
             "arguments": "-windowed", "isPrimary": true}
        ]})
        .to_string(),
    );
    // GOG, Linux.
    let linux = games.join("Demo Racer");
    script(&linux.join("start.sh"));
    write(
        root.join("gog_store/installed.json"),
        json!({"installed": [
            {"appName": "1001", "platform": "windows", "install_path": install, "is_dlc": false},
            {"appName": "1002", "platform": "linux", "install_path": linux},
            {"appName": "1003", "platform": "windows", "install_path": install, "is_dlc": true},
        ]})
        .to_string(),
    );
    write(
        root.join("store_cache/gog_library.json"),
        json!({"games": [{"app_name": "1001", "title": "Example Game"},
                           {"app_name": "1002", "title": "Demo Racer"}]})
        .to_string(),
    );
    write(
        root.join("GamesConfig/1001.json"),
        json!({"1001": {
            "winePrefix": prefix,
            "wineVersion": {"bin": tool.join("proton"), "name": "GE-Proton9-20", "type": "proton"},
            "launcherArgs": "-skipintro",
            "enviromentOptions": [{"key": "DEMO_FLAG", "value": "1"},
                                  {"key": "WINEPREFIX", "value": "/elsewhere"}],
        }})
        .to_string(),
    );
    write(
        root.join("config.json"),
        json!({"defaultSettings": {}}).to_string(),
    );
    // Sideload: a Windows game on a Wine build, a browser game.
    let quest = games.join("Sample Quest");
    write(quest.join("quest.exe"), "x");
    let wineprefix = games.join("prefix-b");
    fs::create_dir_all(wineprefix.join("drive_c")).unwrap();
    write(
        root.join("sideload_apps/library.json"),
        json!({"games": [
            {"app_name": "side1", "title": "Sample Quest",
             "install": {"executable": quest.join("quest.exe"), "platform": "Windows"}},
            {"app_name": "side2", "title": "Web Example",
             "install": {"executable": "", "platform": "browser"}},
        ]})
        .to_string(),
    );
    write(
        root.join("GamesConfig/side1.json"),
        json!({"side1": {"winePrefix": wineprefix,
                          "wineVersion": {"bin": "/opt/wine/bin/wine", "type": "wine"}}})
        .to_string(),
    );
    // Epic and Amazon.
    write(
        root.join("legendaryConfig/legendary/installed.json"),
        json!({"epic1": {"title": "Epic Example", "install_path": games.join("Epic Example"),
                          "executable": "e.exe", "platform": "Windows"}})
        .to_string(),
    );
    write(
        root.join("nile_config/nile/installed.json"),
        json!([{"id": "amz1", "path": games.join("Amazon Example")}]).to_string(),
    );
    root
}

#[test]
fn test_heroic_rows() {
    covers!("F-SRC-01", "F-SRC-02");
    let w = World::new();
    heroic_tree(&w);
    let ctx = w.ctx();
    let rows = sources::rows(&ctx, "heroic").unwrap();
    let names: Vec<&str> = rows.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "Amazon Example",
            "Demo Racer",
            "Epic Example",
            "Example Game",
            "Sample Quest",
            "Web Example"
        ]
    );
    assert!(rows.iter().all(|r| r.source == GameSource::Heroic));

    // GOG Windows on a Proton: startable, in place, the Proton is the tool folder.
    let gog = by_name(&rows, "Example Game");
    assert_eq!(gog.blocked, "", "{gog:?}");
    assert_eq!(gog.r#ref.key.as_deref(), Some("heroic:gog:1001"));
    assert_eq!(gog.entry.kind, Some(podstage_proto::api::GameKind::Umu));
    assert_eq!(gog.runs_with, "GE-Proton9-20");
    assert_eq!(gog.prefix_choices, [ApiMode::Desktop, ApiMode::Shared]);
    assert_eq!(gog.prefix, Some(ApiMode::Desktop));
    assert!(
        gog.entry.target.ends_with("/Example Game/Bin/Game.EXE"),
        "{}",
        gog.entry.target
    );
    assert!(
        gog.entry
            .workdir
            .as_deref()
            .unwrap()
            .ends_with("/Example Game/BIN")
            || gog
                .entry
                .workdir
                .as_deref()
                .unwrap()
                .ends_with("/Example Game/Bin")
    );
    assert_eq!(gog.entry.args.as_deref(), Some("-windowed -skipintro"));
    // A prefix-picking key of the launcher is dropped: the entry's fields pick it.
    assert_eq!(
        gog.entry.env.as_ref().unwrap().keys().collect::<Vec<_>>(),
        ["DEMO_FLAG"]
    );
    assert!(
        gog.entry
            .compat_tool
            .as_deref()
            .unwrap()
            .ends_with("/GE-Proton9-20")
    );
    assert!(
        gog.entry
            .prefix_path
            .as_deref()
            .unwrap()
            .ends_with("/games/prefix-a")
    );
    assert_eq!(gog.entry.source_ref.as_deref(), Some("heroic:gog:1001"));

    // GOG Linux: native, no prefix.
    let linux = by_name(&rows, "Demo Racer");
    assert_eq!(linux.blocked, "");
    assert_eq!(linux.kind, podstage_proto::api::GameKind::Native);
    assert_eq!(linux.runs_with, "Linux");
    assert!(linux.prefix_choices.is_empty());
    assert_eq!(linux.prefix, None);

    // Sideloaded Windows on a Wine build: startable, but only as a copy.
    let side = by_name(&rows, "Sample Quest");
    assert_eq!(side.blocked, "");
    assert_eq!(side.prefix_choices, [ApiMode::Shared]);
    assert_eq!(side.prefix, Some(ApiMode::Shared));
    assert_eq!(side.runs_with, "UMU-Proton");
    assert!(side.note.contains("Runs with UMU-Proton in the stream"));
    assert_eq!(
        side.entry.prefix_path, None,
        "a copy row names no in-place prefix"
    );
    let found = sources::find(&ctx, "heroic", &side.r#ref).unwrap().unwrap();
    assert!(
        found
            .desktop_prefix
            .as_deref()
            .unwrap()
            .ends_with("/games/prefix-b")
    );

    // Epic, Amazon and the browser game start only through Heroic (decision D8).
    for name in ["Epic Example", "Amazon Example", "Web Example"] {
        let row = by_name(&rows, name);
        assert_eq!(row.blocked, "starts only through Heroic", "{name}");
        assert!(row.prefix_choices.is_empty());
        assert!(!row.default_pick);
    }
}

#[test]
fn test_heroic_missing_file_and_flatpak_root() {
    covers!("F-SRC-02");
    let w = World::new();
    let ctx = w.ctx();
    // Not installed: an empty source, not an error.
    assert!(sources::rows(&ctx, "heroic").unwrap().is_empty());
    // A target that is not on disk: listed, blocked.
    let root = home(&w).join(".var/app/com.heroicgameslauncher.hgl/config/heroic");
    write(
        root.join("sideload_apps/library.json"),
        json!({"games": [{"app_name": "s", "title": "Demo Racer",
            "install": {"executable": "/home/player/none/run.sh", "platform": "linux"}}]})
        .to_string(),
    );
    let rows = sources::rows(&ctx, "heroic").unwrap();
    assert_eq!(by_name(&rows, "Demo Racer").blocked, "not found on disk");
    // A settings file of one game that is broken blocks that row only.
    write(root.join("GamesConfig/s.json"), "{not json");
    let rows = sources::rows(&ctx, "heroic").unwrap();
    assert_eq!(by_name(&rows, "Demo Racer").blocked, "config not readable");
}

#[test]
fn test_a_play_task_outside_the_install_folder_blocks_the_row() {
    covers!("F-SRC-01");
    let w = World::new();
    let root = heroic_tree(&w);
    let games = home(&w).join("games");
    let install = games.join("Example Game");
    let ctx = w.ctx();
    let row = || {
        let rows = sources::rows(&ctx, "heroic").unwrap();
        by_name(&rows, "Example Game").blocked.clone()
    };
    let info = |path: &str| {
        write(
            install.join("goggame-1001.info"),
            json!({"playTasks": [{"type": "FileTask", "path": path, "isPrimary": true}]})
                .to_string(),
        );
    };
    assert_eq!(row(), "");
    write(games.join("x.exe"), "x");
    info("../x.exe");
    assert_eq!(row(), "its play task points outside the game folder");
    // A link out of the folder.
    symlink(&games, install.join("out")).unwrap();
    info("out/x.exe");
    assert_eq!(row(), "its play task points outside the game folder");
    // An info file that does not read is not "not found".
    write(install.join("goggame-1001.info"), "{broken");
    assert_eq!(row(), "could not be read");
    assert!(root.is_dir());
}

/// Heroic's image cache names a picture by the SHA-256 of its address,
/// without an extension.
fn cached(root: &Path, url: &str, data: &[u8]) -> PathBuf {
    let digest = fsx::sha256(&mut url.as_bytes()).unwrap();
    let file = root.join("images-cache").join(fsx::hex(&digest));
    write(&file, data);
    file
}

const PNG: &[u8] = b"\x89PNG\r\n\x1a\nfixture";
const SQUARE: &str = "https://images.example.com/square.jpg";
const COVER: &str = "https://images.example.com/cover.jpg";

/// The rows bring the pictures Heroic has on disk, from either install; one
/// that is missing, no picture or unreadable leaves its slot empty.
#[test]
fn test_heroic_rows_bring_the_cached_covers() {
    covers!("F-SRC-02");
    for rel in [
        ".config/heroic",
        ".var/app/com.heroicgameslauncher.hgl/config/heroic",
    ] {
        let w = World::new();
        let root = home(&w).join(rel);
        let run = home(&w).join("games/run.sh");
        script(&run);
        let install = home(&w).join("games/Example Game");
        script(&install.join("start.sh"));
        write(
            root.join("gog_store/installed.json"),
            json!({"installed": [
                {"appName": "1001", "platform": "linux", "install_path": install}]})
            .to_string(),
        );
        write(
            root.join("store_cache/gog_library.json"),
            json!({"games": [{"app_name": "1001", "title": "Example Game",
                "art_square": SQUARE, "art_cover": COVER}]})
            .to_string(),
        );
        write(
            root.join("sideload_apps/library.json"),
            json!({"games": [{"app_name": "side1", "title": "Sample Quest",
                "art_square": "https://images.example.com/other.jpg", "art_cover": "",
                "install": {"executable": run, "platform": "linux"}}]})
            .to_string(),
        );
        let ctx = w.ctx();
        let art = |name: &str| {
            let rows = sources::rows(&ctx, "heroic").unwrap();
            let row = by_name(&rows, name);
            assert_eq!(row.blocked, "", "{row:?}");
            row.entry.art.clone().unwrap_or_default()
        };
        assert!(art("Example Game").is_empty(), "nothing is on disk yet");

        let square = cached(&root, SQUARE, PNG);
        let cover = cached(&root, COVER, b"\xff\xd8\xff fixture");
        let shown = |p: &Path| format!("~/{}", p.strip_prefix(home(&w)).unwrap().display());
        let got = art("Example Game");
        assert_eq!(got["grid"], shown(&square), "{got:?}");
        assert_eq!(got["wide"], shown(&cover), "{got:?}");
        assert_eq!(got.len(), 2, "{got:?}");
        assert!(art("Sample Quest").is_empty(), "no picture of another game");

        // The icon Heroic saves for a shortcut stands in for the portrait
        // picture only.
        let icon = root.join("icons/1001.png");
        write(&icon, PNG);
        write(root.join("icons/side1.jpg"), b"\xff\xd8\xff fixture");
        assert_eq!(art("Example Game")["grid"], shown(&square));
        assert_eq!(
            art("Sample Quest")["grid"],
            shown(&root.join("icons/side1.jpg"))
        );
        write(&square, "<html>not a picture</html>");
        assert_eq!(art("Example Game")["grid"], shown(&icon));
        let closed = Chmod::set(&cover, 0);
        assert!(!art("Example Game").contains_key("wide"));
        drop(closed);
        fs::remove_file(&icon).unwrap();
        assert!(!art("Example Game").contains_key("grid"));
    }
}
