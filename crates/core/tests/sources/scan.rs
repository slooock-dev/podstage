use super::*;

// ------------------------------------------------------------------ Scan

pub(crate) fn scan_config(w: &World, extra: &str) {
    w.config(&format!(
        "schema = 1\n[app]\ngame_dirs = [\"~/Games\"]\n{extra}"
    ));
}

#[test]
fn test_scan_rows() {
    covers!("F-SRC-01", "F-SRC-05");
    let w = World::new();
    let games = home(&w).join("Games");
    // A Windows game with an installer and a redistributable beside it.
    write(games.join("Example_Game/Example.exe"), "MZ");
    write(games.join("Example_Game/setup.exe"), "MZ");
    write(games.join("Example_Game/vcredist_x64.exe"), "MZ");
    write(games.join("Example_Game/cover.png"), "png");
    // A Linux game with a start script one level down and an ELF.
    script(&games.join("Demo Racer/start.sh"));
    elf(&games.join("Demo Racer/bin/racer.x86_64"));
    // A game whose exe sits in a subfolder.
    write(games.join("Sample Quest/game/quest.exe"), "MZ");
    // Only an installer.
    write(games.join("Only Installer/setup.exe"), "MZ");
    // Nothing startable.
    write(games.join("Empty Folder/readme.txt"), "x");
    // Too deep (depth 4 below the game folder), and a skipped folder.
    write(games.join("Deep/a/b/c/d/deep.exe"), "MZ");
    write(games.join("Skipped/drive_c/windows/skip.exe"), "MZ");
    // A link out of the scanned folder is not followed, a link to a file is no file.
    let outside = home(&w).join("Outside");
    write(outside.join("outside.exe"), "MZ");
    symlink(&outside, games.join("Linked Out")).unwrap();
    write(games.join("Link File/real.txt"), "x");
    symlink(
        outside.join("outside.exe"),
        games.join("Link File/linked.exe"),
    )
    .unwrap();
    // A sandbox HOME inside the scanned folder is fenced.
    let fenced = games.join("Sandbox Home");
    write(fenced.join("steam.exe"), "MZ");
    scan_config(
        &w,
        &format!(
            "[[sandbox]]\nname = \"stream-a\"\nport_base = 47989\nhome = {:?}\n",
            fenced
        ),
    );
    let ctx = w.ctx();
    let rows = sources::rows(&ctx, "scan").unwrap();
    let names: Vec<&str> = rows.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "Demo Racer",
            "Example Game",
            "Only Installer",
            "Sample Quest"
        ],
        "{names:?}"
    );
    assert!(rows.iter().all(|r| r.source == GameSource::Scan));

    let ex = by_name(&rows, "Example Game");
    assert_eq!(ex.blocked, "");
    assert_eq!(ex.entry.target, "~/Games/Example_Game/Example.exe");
    assert_eq!(ex.r#ref.folder.as_deref(), Some("~/Games/Example_Game"));
    assert_eq!(
        ex.r#ref.target.as_deref(),
        Some("~/Games/Example_Game/Example.exe")
    );
    assert_eq!(ex.r#ref.key, None);
    assert_eq!(ex.runs_with, "proton_experimental");
    assert!(ex.default_pick);
    assert!(ex.entry.art.as_ref().unwrap()["grid"].ends_with("Example_Game/cover.png"));
    assert_eq!(ex.entry.mounts, None, "the exe is in the game folder");

    // The start script beside the game wins over the ELF below it.
    let racer = by_name(&rows, "Demo Racer");
    assert_eq!(racer.entry.target, "~/Games/Demo Racer/start.sh");
    assert_eq!(racer.kind, podstage_proto::api::GameKind::Native);
    assert_eq!(racer.runs_with, "Linux");

    // The exe below the folder needs the folder mounted.
    let quest = by_name(&rows, "Sample Quest");
    assert_eq!(
        quest.entry.mounts.as_deref(),
        Some(&["~/Games/Sample Quest".to_owned()][..])
    );

    // An installer is listed, unpicked.
    let inst = by_name(&rows, "Only Installer");
    assert!(!inst.default_pick);
    assert!(inst.note.contains("looks like an installer"));
    assert!(
        inst.notes
            .iter()
            .any(|n| n.key == "looks like an installer")
    );
    assert_eq!(inst.blocked_note, None);
}

#[test]
fn test_scan_bounds_and_dirs() {
    covers!("F-SRC-05");
    let w = World::new();
    let games = home(&w).join("Games");
    scan_config(&w, "");
    write(games.join("Example Game/a.exe"), "MZ");
    let ctx = w.ctx();
    // The folders can be passed; a source that reads none refuses them.
    let one = sources::rows_in(&ctx, "scan", Some(std::slice::from_ref(&games))).unwrap();
    assert_eq!(one.len(), 1);
    assert_eq!(
        sources::rows_in(&ctx, "heroic", Some(std::slice::from_ref(&games)))
            .unwrap_err()
            .code,
        Code::Invalid
    );
    assert_eq!(
        sources::rows(&ctx, "nothing").unwrap_err().code,
        Code::NotFound
    );
    // A folder that does not exist is no games.
    assert!(
        sources::rows_in(&ctx, "scan", Some(&[home(&w).join("Missing")]))
            .unwrap()
            .is_empty()
    );
    // A path that is a file names no games.
    let file = home(&w).join("Games2");
    write(&file, "a file, not a folder");
    assert!(
        sources::rows_in(&ctx, "scan", Some(&[file]))
            .unwrap()
            .is_empty()
    );
    // More game folders than the bound is unreadable, not a cut list.
    for n in 0..2001 {
        fs::create_dir_all(games.join(format!("g{n:04}"))).unwrap();
    }
    let e = sources::rows(&ctx, "scan").unwrap_err();
    assert_eq!(e.code, Code::SourceUnreadable);
    assert!(
        !e.detail.contains(home(&w).to_str().unwrap()),
        "{}",
        e.detail
    );
}

#[test]
fn test_scan_unreadable_game_folder() {
    covers!("F-SRC-05", "F-SRC-01");
    let w = World::new();
    let games = home(&w).join("Games");
    scan_config(&w, "");
    write(games.join("Example Game/a.exe"), "MZ");
    write(games.join("Demo Racer/b.exe"), "MZ");
    write(games.join("Demo Racer/data/x.bin"), "x");
    write(games.join("Sample Quest/c.exe"), "MZ");
    let ctx = w.ctx();
    let rows = sources::rows(&ctx, "scan").unwrap();
    assert_eq!(rows.len(), 3);
    let quest_ref = by_name(&rows, "Sample Quest").r#ref.clone();
    let racer_ref = by_name(&rows, "Demo Racer").r#ref.clone();

    // A folder below a game folder: its files are left out and the row says so.
    let closed = Chmod::set(&games.join("Demo Racer/data"), 0);
    let rows = sources::rows(&ctx, "scan").unwrap();
    assert!(
        by_name(&rows, "Demo Racer")
            .note
            .contains("could not be read")
    );
    drop(closed);

    // A game folder itself: left out, the rest is listed, no row names a path.
    let closed = Chmod::set(&games.join("Sample Quest"), 0);
    let rows = sources::rows(&ctx, "scan").unwrap();
    let names: Vec<_> = rows.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, ["Demo Racer", "Example Game"]);
    // find of a row whose own folder cannot be read is unreadable, not gone.
    let e = sources::find(&ctx, "scan", &quest_ref).unwrap_err();
    assert_eq!(e.code, Code::SourceUnreadable);
    no_host_path(&ctx, &e);
    drop(closed);
    assert!(sources::find(&ctx, "scan", &quest_ref).unwrap().is_some());
    assert!(sources::find(&ctx, "scan", &racer_ref).unwrap().is_some());

    // The scanned folder itself stays unreadable.
    let closed = Chmod::set(&games, 0);
    let e = sources::rows(&ctx, "scan").unwrap_err();
    assert_eq!(e.code, Code::SourceUnreadable);
    no_host_path(&ctx, &e);
    drop(closed);

    // A folder that is gone is gone.
    fs::remove_dir_all(games.join("Sample Quest")).unwrap();
    assert!(sources::find(&ctx, "scan", &quest_ref).unwrap().is_none());
}

#[test]
fn test_scan_names_and_desktop_targets() {
    covers!("F-SRC-05");
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    let w = World::new();
    let games = home(&w).join("Games");
    scan_config(&w, "");
    let ctx = w.ctx();
    write(games.join("Example Game/a.exe"), "MZ");
    // Names that are not UTF-8: a game folder and a file.
    let odd = games.join(OsStr::from_bytes(b"Demo \xff Racer"));
    fs::create_dir_all(&odd).unwrap();
    File::create(odd.join("b.exe")).unwrap();
    File::create(
        games
            .join("Example Game")
            .join(OsStr::from_bytes(b"c\xfe.exe")),
    )
    .unwrap();
    let rows = sources::rows(&ctx, "scan").unwrap();
    assert_eq!(rows.len(), 1);
    let json = serde_json::to_string(&rows).unwrap();
    assert!(
        !json.contains('\u{fffd}'),
        "no replacement character: {json}"
    );
    assert!(rows[0].entry.target.ends_with("a.exe"));

    // A `.desktop` file whose target resolves out of the folder is no start.
    let outside = home(&w).join("outside/run");
    script(&outside);
    let folder = games.join("Sample_Quest");
    fs::create_dir_all(&folder).unwrap();
    symlink(home(&w).join("outside"), folder.join("link")).unwrap();
    write(
        folder.join("go.desktop"),
        format!("[Desktop Entry]\nExec={}/link/run\n", folder.display()),
    );
    let rows = sources::rows(&ctx, "scan").unwrap();
    assert!(rows.iter().all(|r| r.name != "Sample Quest"), "{rows:?}");
    // Inside the folder it is one.
    script(&folder.join("bin/run"));
    write(
        folder.join("go.desktop"),
        format!("[Desktop Entry]\nExec={}/bin/run\n", folder.display()),
    );
    let rows = sources::rows(&ctx, "scan").unwrap();
    assert!(
        by_name(&rows, "Sample Quest")
            .entry
            .target
            .ends_with("bin/run")
    );
}

#[test]
fn test_scan_survives_an_unreadable_steam_config() {
    covers!("F-SRC-05", "F-SRC-06");
    let w = World::new();
    scan_config(&w, "");
    write(home(&w).join("Games/Example Game/a.exe"), "MZ");
    let cfg = home(&w).join(".local/share/Steam/config/config.vdf");
    fs::create_dir_all(&cfg).unwrap();
    let ctx = w.ctx();
    let rows = sources::rows(&ctx, "scan").unwrap();
    assert_eq!(rows.len(), 1, "an unreadable mapping is the default pin");
}

#[test]
fn test_scan_find_walks_as_rows_does() {
    covers!("F-SRC-05", "F-SRC-01");
    let w = World::new();
    let games = home(&w).join("Games");
    scan_config(&w, "");
    write(games.join("Demo Racer/b.exe"), "MZ");
    write(games.join("Demo Racer/data/x.bin"), "x");
    let ctx = w.ctx();
    let rows = sources::rows(&ctx, "scan").unwrap();
    let racer = by_name(&rows, "Demo Racer").r#ref.clone();
    let closed = Chmod::set(&games.join("Demo Racer/data"), 0);
    // The start file is readable: the row is there, with the partial note.
    let rows = sources::rows(&ctx, "scan").unwrap();
    assert!(
        by_name(&rows, "Demo Racer")
            .note
            .contains("could not be read")
    );
    let found = sources::find(&ctx, "scan", &racer).unwrap().unwrap();
    assert!(found.row.note.contains("could not be read"));
    // Not found while a part was left out: unreadable. Not found in a
    // complete walk: gone.
    let mut other = racer.clone();
    other.target = Some("~/Games/Demo Racer/c.exe".to_owned());
    let e = sources::find(&ctx, "scan", &other).unwrap_err();
    assert_eq!(e.code, Code::SourceUnreadable);
    no_host_path(&ctx, &e);
    drop(closed);
    assert!(sources::find(&ctx, "scan", &other).unwrap().is_none());

    // A reference that is not absolute is invalid, not gone, and nothing is
    // resolved against the working directory.
    for (folder, target) in [
        ("Games/Demo Racer", "~/Games/Demo Racer/b.exe"),
        ("~/Games/Demo Racer", "b.exe"),
    ] {
        let r = SourceRef {
            key: None,
            folder: Some(folder.to_owned()),
            target: Some(target.to_owned()),
        };
        assert_eq!(
            sources::find(&ctx, "scan", &r).unwrap_err().code,
            Code::Invalid,
            "{folder} {target}"
        );
    }
}

#[test]
fn test_scan_desktop_target_as_written_and_unreadable_files() {
    covers!("F-SRC-05");
    let w = World::new();
    let games = home(&w).join("Games");
    scan_config(&w, "");
    let ctx = w.ctx();
    let folder = games.join("Sample_Quest");
    script(&folder.join("bin/run"));
    // The target reaches the folder through a link elsewhere: inside when
    // resolved, outside as written, so no start.
    symlink(&folder, home(&w).join("alias")).unwrap();
    write(
        folder.join("go.desktop"),
        format!(
            "[Desktop Entry]\nExec={}/alias/bin/run\n",
            home(&w).display()
        ),
    );
    let rows = sources::rows(&ctx, "scan").unwrap();
    assert!(rows.iter().all(|r| r.name != "Sample Quest"), "{rows:?}");

    // A `.desktop` file that cannot be read leaves the row partial.
    write(folder.join("a.exe"), "MZ");
    write(
        folder.join("other.desktop"),
        format!("[Desktop Entry]\nExec={}/bin/run\n", folder.display()),
    );
    let closed = Chmod::set(&folder.join("other.desktop"), 0);
    let rows = sources::rows(&ctx, "scan").unwrap();
    assert!(
        by_name(&rows, "Sample Quest")
            .note
            .contains("could not be read")
    );
    drop(closed);
}

#[test]
fn test_a_reference_into_a_sandbox_home_answers_no_row_whether_it_reads_or_not() {
    covers!("F-SRC-05");
    let w = World::new();
    let home_dir = home(&w).join("Games/Sandbox Home");
    write(home_dir.join("locked/game/a.exe"), "MZ");
    scan_config(
        &w,
        &format!("[[sandbox]]\nname = \"stream-a\"\nport_base = 47989\nhome = {home_dir:?}\n"),
    );
    let ctx = w.ctx();
    let at = |rel: &str| SourceRef {
        key: None,
        folder: Some(home_dir.join(rel).to_string_lossy().into_owned()),
        target: Some(
            home_dir
                .join(rel)
                .join("a.exe")
                .to_string_lossy()
                .into_owned(),
        ),
    };
    let locked = home_dir.join("locked");
    let closed = Chmod::set(&locked, 0o000);
    let got = [at("locked/game"), at("missing")].map(|r| sources::find(&ctx, "scan", &r));
    drop(closed);
    for got in got {
        assert!(got.unwrap().is_none());
    }
}

#[test]
fn test_scan_art_comes_from_the_folder_or_a_picture_folder() {
    covers!("F-SRC-05");
    let w = World::new();
    let game = home(&w).join("Games/Example Game");
    scan_config(&w, "");
    write(game.join("a.exe"), "MZ");
    write(game.join("mods/Some Mod/icon.png"), "png");
    write(game.join("mods/icon.png"), "png");
    write(game.join("data/banner.png"), "png");
    write(game.join("Images/cover.png"), "png");
    write(game.join("art/deeper/hero.png"), "png");
    write(game.join("logo.png"), "png");
    let ctx = w.ctx();
    let rows = sources::rows(&ctx, "scan").unwrap();
    let art = by_name(&rows, "Example Game").entry.art.clone().unwrap();
    let at = |rel: &str| format!("~/Games/Example Game/{rel}");
    assert_eq!(
        art,
        [
            ("grid".to_owned(), at("Images/cover.png")),
            ("logo".to_owned(), at("logo.png")),
        ]
        .into_iter()
        .collect()
    );
}
