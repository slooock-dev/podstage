use super::*;

// ----------------------------------------------------- unreadable, not gone

#[test]
fn test_unreadable_is_not_gone() {
    covers!("F-SRC-01", "F-SRC-02", "F-SRC-03");
    let w = World::new();
    let root = heroic_tree(&w);
    lutris_tree(&w);
    let ctx = w.ctx();
    let host = home(&w);
    let host = host.to_str().unwrap();

    // A record that is not there is gone: found nowhere, the source readable.
    assert!(
        sources::find(&ctx, "heroic", &key("heroic:gog:1001"))
            .unwrap()
            .is_some()
    );
    assert!(
        sources::find(&ctx, "heroic", &key("heroic:gog:9999"))
            .unwrap()
            .is_none()
    );
    assert!(
        sources::find(&ctx, "lutris", &key("lutris:2"))
            .unwrap()
            .is_some()
    );
    assert!(
        sources::find(&ctx, "lutris", &key("lutris:99"))
            .unwrap()
            .is_none()
    );
    assert_eq!(
        sources::find(&ctx, "scan", &key("x")).unwrap_err().code,
        Code::Invalid
    );

    // Heroic: a record file that is no JSON, in the wrong shape, a settings
    // file that is a folder, a file over the bound, more records than the bound.
    let installed = root.join("gog_store/installed.json");
    let good = fs::read(&installed).unwrap();
    for bad in [&b"{broken"[..], b"[]", b"\xff\xfe"] {
        fs::write(&installed, bad).unwrap();
        let e = err_of(&ctx, "heroic");
        assert_eq!(e.code, Code::SourceUnreadable, "{bad:?}");
        assert!(e.detail.starts_with("heroic: GOG library:"), "{}", e.detail);
        assert!(
            !e.detail.contains(host),
            "an error names no host path: {}",
            e.detail
        );
        let found = sources::find(&ctx, "heroic", &key("heroic:gog:1001")).unwrap_err();
        assert_eq!(found.code, Code::SourceUnreadable, "never Ok(None)");
    }
    fs::write(&installed, &good).unwrap();
    assert!(sources::rows(&ctx, "heroic").is_ok());
    fs::remove_file(root.join("config.json")).unwrap();
    fs::create_dir(root.join("config.json")).unwrap();
    let e = err_of(&ctx, "heroic");
    assert!(e.detail.starts_with("heroic: settings:"), "{}", e.detail);
    fs::remove_dir(root.join("config.json")).unwrap();
    File::create(root.join("config.json"))
        .unwrap()
        .set_len(2 << 20)
        .unwrap();
    assert_eq!(err_of(&ctx, "heroic").code, Code::SourceUnreadable);
    fs::write(root.join("config.json"), "{}").unwrap();
    let many: Vec<_> = (0..=MAX_RECORDS)
        .map(|n| json!({"appName": format!("a{n}"), "platform": "linux", "install_path": ""}))
        .collect();
    fs::write(&installed, json!({"installed": many}).to_string()).unwrap();
    assert!(err_of(&ctx, "heroic").detail.contains("more than"));
    fs::write(&installed, &good).unwrap();

    // Lutris: not a database, a settings file that does not parse, pending
    // writes (a `-wal` file with content), a missing column.
    let data = home(&w).join(".local/share/lutris");
    let db = data.join("pga.db");
    let good_db = fs::read(&db).unwrap();
    fs::write(&db, b"this is not a database at all, not at all, no").unwrap();
    let e = err_of(&ctx, "lutris");
    assert!(e.detail.starts_with("lutris: database:"), "{}", e.detail);
    assert!(!e.detail.contains(host), "{}", e.detail);
    assert_eq!(
        sources::find(&ctx, "lutris", &key("lutris:2"))
            .unwrap_err()
            .code,
        Code::SourceUnreadable
    );
    fs::write(&db, &good_db).unwrap();
    write(&data.join("pga.db-wal"), "pending frames");
    assert!(err_of(&ctx, "lutris").detail.contains("pending writes"));
    fs::remove_file(data.join("pga.db-wal")).unwrap();
    write(&data.join("pga.db-journal"), "hot journal");
    assert!(err_of(&ctx, "lutris").detail.contains("pending writes"));
    fs::remove_file(data.join("pga.db-journal")).unwrap();
    write(
        &home(&w).join(".config/lutris/lutris.conf"),
        "pga_path = /x\n",
    );
    assert!(
        err_of(&ctx, "lutris")
            .detail
            .starts_with("lutris: settings:")
    );
    fs::remove_file(home(&w).join(".config/lutris/lutris.conf")).unwrap();
    fs::remove_file(&db).unwrap();
    let con = Connection::open(&db).unwrap();
    con.execute_batch("CREATE TABLE games (id INTEGER PRIMARY KEY, name TEXT);")
        .unwrap();
    drop(con);
    assert!(err_of(&ctx, "lutris").detail.contains("missing"));
    fs::write(&db, &good_db).unwrap();
    assert!(sources::rows(&ctx, "lutris").is_ok());

    // A program that is not installed is an empty source.
    let other = World::new();
    assert!(sources::rows(&other.ctx(), "lutris").unwrap().is_empty());
    assert!(
        sources::find(&other.ctx(), "lutris", &key("lutris:2"))
            .unwrap()
            .is_none()
    );
}

// ------------------------------------------------------------- read only

pub(crate) fn mtime(path: &Path) -> SystemTime {
    fs::metadata(path).unwrap().modified().unwrap()
}

#[test]
fn test_source_files_are_opened_read_only() {
    covers!("F-SRC-03", "F-SRC-01");
    let w = World::new();
    let data = lutris_tree(&w);
    heroic_tree(&w);
    let db = data.join("pga.db");
    // A WAL-mode database (header says WAL, no -wal file beside it): an
    // ordinary read would create `-shm` and `-wal` beside it.
    fs::remove_file(&db).unwrap();
    lutris_db(
        &db,
        &[LutrisGame {
            id: 1,
            name: "Demo Racer",
            slug: "d",
            runner: "linux",
            directory: "",
            installed: 1,
            configpath: "demo-racer-1",
        }],
        true,
    );
    assert!(!data.join("pga.db-wal").exists() && !data.join("pga.db-shm").exists());
    // A known old time: a write would move it.
    let old = SystemTime::UNIX_EPOCH + Duration::from_secs(1_600_000_000);
    File::options()
        .write(true)
        .open(&db)
        .unwrap()
        .set_modified(old)
        .unwrap();
    let bytes = fs::read(&db).unwrap();

    let lutris_before = w.tree(&data);
    let heroic_before = w.tree(&home(&w).join(".config/heroic"));
    let conf_before = w.tree(&home(&w).join(".config/lutris"));
    // The folder is read-only too: the reader must not need to write there.
    let closed = Chmod::set(&data, 0o555);
    let ctx = w.ctx();
    let rows = sources::rows(&ctx, "lutris").unwrap();
    drop(closed);
    assert_eq!(rows.len(), 1);
    sources::rows(&ctx, "heroic").unwrap();

    assert_eq!(
        fs::read(&db).unwrap(),
        bytes,
        "the database's bytes are unchanged"
    );
    assert_eq!(mtime(&db), old, "its modification time is unchanged");
    let names: Vec<String> = fs::read_dir(&data)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        !names
            .iter()
            .any(|n| n.ends_with("-wal") || n.ends_with("-shm") || n.ends_with("-journal")),
        "no journal or wal file appears beside the database: {names:?}"
    );
    lutris_before.assert_same(&w.tree(&data));
    heroic_before.assert_same(&w.tree(&home(&w).join(".config/heroic")));
    conf_before.assert_same(&w.tree(&home(&w).join(".config/lutris")));
}

#[test]
fn test_a_prefix_that_cannot_be_looked_at_blocks_the_row() {
    covers!("F-SRC-01", "F-SRC-02");
    let w = World::new();
    heroic_tree(&w);
    lutris_tree(&w);
    let games = home(&w).join("games");
    let ctx = w.ctx();
    let blocked = |source: &str, name: &str| {
        by_name(&sources::rows(&ctx, source).unwrap(), name)
            .blocked
            .clone()
    };
    assert_eq!(blocked("heroic", "Example Game"), "");
    let prefix = games.join("prefix-a");
    let closed = Chmod::set(&prefix, 0o000);
    let got = blocked("heroic", "Example Game");
    drop(closed);
    assert_eq!(got, "could not be read");
    // A prefix Lutris finds above the start file.
    let found = games.join("Own Prefix/pfx");
    let closed = Chmod::set(&found, 0o000);
    let got = blocked("lutris", "Own Prefix");
    drop(closed);
    assert_eq!(got, "could not be read");
}
