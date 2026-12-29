//! What a session can plant where a sandbox operation reads: a rename's
//! records and an adoption check's folders. Nothing outside is read or
//! rewritten, and a fifo never holds the run.

use std::fs;
use std::os::unix::fs::{FileTypeExt, symlink};

use podstage_core::sandbox::{self, adopt};
use podstage_proto::api::LoginState;
use podstage_testkit::covers;
use serde_json::json;

use super::sandbox_world::{put, world};
use super::sid;
use super::steam_fixture::{ID_A, loginusers, user};

/// What a session can plant in `DATA_DIR/games/<id>` (bound writable for
/// a shared prefix): a record that is a link to a file elsewhere, a
/// record that is a fifo, a journals folder that is a link. A rename
/// neither reads nor rewrites what they point at, never copies it into
/// the game folder, and no fifo holds it.
#[test]
fn test_rename_rebases_no_record_through_a_planted_link() {
    covers!("R-SBX-02", "R-SBX-03");
    let w = world();
    w.sandboxes(&[("stream-a", 47989, "")]);
    let old = w.homes().join("stream-a");
    put(&old.join(".local/share/Steam/steamapps/x.acf"), "manifest");
    let in_home = old.join(".local/share/Steam/steamapps/compatdata/480");
    let text =
        json!({ in_home.to_str().unwrap(): {"path": in_home.to_str().unwrap()} }).to_string();
    let outside = w.root.join("outside");
    put(&outside.join("backups.json"), &text);
    put(&outside.join("journals/1.json"), &text);
    let games = w.data().join("games");
    let linked = games.join("example-game/backups.json");
    fs::create_dir_all(linked.parent().unwrap()).unwrap();
    symlink(outside.join("backups.json"), &linked).unwrap();
    symlink(
        outside.join("journals"),
        games.join("example-game/journals"),
    )
    .unwrap();
    let piped = games.join("other-game/switch.json");
    fs::create_dir_all(piped.parent().unwrap()).unwrap();
    rustix::fs::mkfifoat(
        rustix::fs::CWD,
        &piped,
        rustix::fs::Mode::from_raw_mode(0o600),
    )
    .unwrap();

    w.idle();
    let ctx = w.ctx.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(sandbox::rename(&ctx, &sid("stream-a"), &sid("stream-c")));
    });
    let got = rx
        .recv_timeout(std::time::Duration::from_secs(20))
        .expect("a fifo held the rename");
    assert!(got.is_ok(), "{got:?}");
    assert_eq!(
        fs::read_to_string(outside.join("backups.json")).unwrap(),
        text
    );
    assert_eq!(
        fs::read_to_string(outside.join("journals/1.json")).unwrap(),
        text
    );
    assert!(fs::symlink_metadata(&linked).unwrap().is_symlink());
    assert!(fs::symlink_metadata(&piped).unwrap().file_type().is_fifo());
}

/// A folder offered for adoption whose `compatdata` and Steam `config`
/// are links to folders elsewhere: the check counts no prefix and reads
/// no login there.
#[test]
fn test_adoption_check_reads_nothing_through_a_planted_link() {
    covers!("F-SBX-01");
    let w = world();
    w.sandboxes(&[("stream-a", 47989, "")]);
    let old = w.root.join("srv/steam-old");
    let steam = old.join(".local/share/Steam");
    let outside = w.root.join("outside");
    for appid in ["480", "220"] {
        put(
            &outside.join(format!("{appid}/pfx/user.reg")),
            "WINE REGISTRY",
        );
    }
    put(
        &outside.join("loginusers.vdf"),
        &String::from_utf8(loginusers(&[user(ID_A, "player", true)])).unwrap(),
    );
    fs::create_dir_all(steam.join("steamapps")).unwrap();
    symlink(&outside, steam.join("steamapps/compatdata")).unwrap();
    symlink(&outside, steam.join("config")).unwrap();

    let found = adopt::check(&w.ctx, &old).unwrap();
    assert_eq!(found.prefixes, 0);
    assert_ne!(found.login, LoginState::LoggedIn);
    w.fake.finish();
}
