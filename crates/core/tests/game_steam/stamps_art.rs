//! The own-prefix stamps of a sync (F-GAM-11) and the grid art it copies:
//! only pictures, never through a link into a fenced folder.

use std::fs;
use std::path::Path;

use podstage_core::games::shortcuts;
use podstage_testkit::{covers, golden};
use serde_json::json;

use super::shortcuts::{STAMPS, USER, fresh, refs};

#[test]
fn test_own_prefix_left_from_before_the_takeover() {
    covers!("T-GAM-20", "F-GAM-11", "F-SAV-12");
    let (s, games) = fresh();
    let example = &games[0];
    let own = s
        .home()
        .join(".local/share/Steam/steamapps/compatdata")
        .join(example.appid().to_string());
    let ctx = s.ctx();
    // No own prefix: nothing to judge.
    assert_eq!(shortcuts::own_prefix_used(&ctx, &s.home(), example), None);
    // A parallel game runs in its own prefix: never judged.
    assert_eq!(shortcuts::own_prefix_used(&ctx, &s.home(), &games[2]), None);

    // A `pfx` from before the first start with the shared prefix.
    fs::create_dir_all(own.join("pfx")).unwrap();
    let reg = own.join("pfx/system.reg");
    fs::write(&reg, "before").unwrap();
    touch(&reg, 1_000);
    assert_eq!(
        shortcuts::own_prefix_used(&ctx, &s.home(), example),
        Some(false)
    );
    shortcuts::sync(&ctx, &s.home(), &refs(&games), &Default::default()).unwrap();
    assert_eq!(
        shortcuts::own_prefix_used(&ctx, &s.home(), example),
        Some(false)
    );
    // A second start keeps the first stamp; a run there since is the
    // failure.
    touch(&reg, 2_000);
    shortcuts::sync(&ctx, &s.home(), &refs(&games), &Default::default()).unwrap();
    assert_eq!(
        shortcuts::own_prefix_used(&ctx, &s.home(), example),
        Some(true)
    );
    let stamps = golden::json(s.at(STAMPS));
    assert_eq!(stamps["example-game"]["stamp"], json!(1_000_000_000_000u64));
    assert!(stamps.get("sample-quest").is_none());

    // Stamped with no own prefix, one there now was made since.
    let s2 = fresh();
    shortcuts::sync(&s2.0.ctx(), &s2.0.home(), &refs(&s2.1), &Default::default()).unwrap();
    let own2 =
        s2.0.home()
            .join(".local/share/Steam/steamapps/compatdata")
            .join(s2.1[0].appid().to_string());
    fs::create_dir_all(own2.join("pfx")).unwrap();
    assert_eq!(
        shortcuts::own_prefix_used(&s2.0.ctx(), &s2.0.home(), &s2.1[0]),
        Some(true)
    );
    let raw_stamps = fs::read(s2.0.at(STAMPS)).unwrap();
    let root = s2.0.root.to_str().unwrap();
    assert_eq!(
        String::from_utf8(golden::replace(&raw_stamps, root.as_bytes(), b"/fix")).unwrap(),
        "{\n \"example-game\": {\n  \"prefix\": \"/fix/data/games/example-game/prefix\",\n  \
         \"stamp\": null\n }\n}\n"
    );
}

fn touch(path: &Path, secs: u64) {
    fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs))
        .unwrap();
}

#[test]
fn test_grid_art_takes_only_pictures() {
    covers!("F-GAM-08");
    let (s, mut games) = fresh();
    // The config names the sandbox HOME: the art reader never looks there.
    s.config(&[], "");
    // A folder the session writes: a game puts a link, a fifo or any bytes
    // under the name an art value holds.
    let folder = s.at("games/Example Game");
    fs::create_dir_all(&folder).unwrap();
    let secret = s.at("keys/id_key");
    fs::create_dir_all(secret.parent().unwrap()).unwrap();
    fs::write(&secret, "PRIVATE KEY").unwrap();
    std::os::unix::fs::symlink(&secret, folder.join("grid.png")).unwrap();
    let fifo = folder.join("wide.png");
    let made = std::process::Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .unwrap();
    assert!(made.success());
    fs::write(folder.join("hero.png"), "not a picture").unwrap();
    let in_home = s.home().join("Pictures/logo.png");
    fs::create_dir_all(in_home.parent().unwrap()).unwrap();
    fs::copy(s.at("art/example-grid.png"), &in_home).unwrap();
    // A link to a picture outside every fence is followed.
    std::os::unix::fs::symlink(s.at("art/example-grid.png"), folder.join("icon.png")).unwrap();
    let path = |p: &Path| p.to_str().unwrap().to_owned();
    let art = &mut games[0].art;
    art.grid = path(&folder.join("grid.png"));
    art.wide = path(&fifo);
    art.hero = path(&folder.join("hero.png"));
    art.logo = path(&in_home);
    art.icon = path(&folder.join("icon.png"));

    let got = shortcuts::sync(&s.ctx(), &s.home(), &refs(&games), &Default::default()).unwrap();
    let appid = games[0].appid();
    let mut names: Vec<String> = fs::read_dir(s.at(USER).join("grid"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(names, [format!("{appid}_icon.png")]);
    assert_eq!(
        fs::read(s.at(USER).join(format!("grid/{appid}_icon.png"))).unwrap(),
        fs::read(s.at("art/example-grid.png")).unwrap()
    );
    let wanted = [
        ("grid", folder.join("grid.png")),
        ("wide", fifo.clone()),
        ("hero", folder.join("hero.png")),
        ("logo", in_home.clone()),
    ];
    assert_eq!(got.problems.len(), wanted.len(), "{:?}", got.problems);
    for (line, (slot, src)) in got.problems.iter().zip(&wanted) {
        let head = format!("example-game: {slot} art not copied ({}): ", src.display());
        assert!(line.starts_with(&head), "{line}");
    }
    assert_eq!(fs::read(&secret).unwrap(), b"PRIVATE KEY");
}
