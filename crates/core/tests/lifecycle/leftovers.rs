//! A start after a crashed run: its leftovers (state, share folder, the
//! save lock's holder record) block neither the start nor the save lock.

use std::fs;
use std::time::Duration;

use podstage_testkit::covers;

use crate::scene::*;
use crate::start::native;

#[test]
fn test_leftovers_of_a_crashed_session_block_neither_the_next_start_nor_its_save_lock() {
    covers!("R-RUN-01", "R-RUN-06", "F-GAM-09", "R-PLK-03");
    use std::os::unix::fs::MetadataExt;
    use std::os::unix::net::UnixListener;

    let s = scene(54700);
    let root = s.root();
    let games = format!(
        "{}[[game.saves]]\nhost = \"{}\"\nsandbox = \"${{SANDBOX_HOME}}/saves/example\"\n",
        native(&root, "example-game", "Example Game", "example"),
        root.join("hostsaves/example").display()
    );
    s.config_with("", "", &games);
    let game = podstage_proto::GameId::parse("example-game").unwrap();

    // The crashed run: its state, older than the reap delay, names a dead
    // container; its share folder keeps what a run leaves until reboot (the
    // share folder outlives a run by the session-files contract), and the
    // runner's holder record of the save lock; the lock file stays, as lock
    // files always do.
    let dead = container_id(9);
    let name = s.ctx.paths.container_name(&sid("stream-a"));
    s.pod
        .container(&name)
        .id(&dead)
        .state("exited")
        .image(IMAGE)
        .session("stream-a")
        .add();
    s.plant_kept(
        "stream-a",
        "crashed-owner",
        100,
        Some(&dead),
        &["example-game"],
    );
    s.age("stream-a", Duration::from_secs(60));
    let share = s.ctx.paths.share_dir(&sid("stream-a"));
    put(
        &share.join("session.json"),
        br#"{"session": "stream-a", "started": 100}"#,
    );
    put(
        &share.join("stream.json"),
        br#"{"state": "streaming", "since": 100}"#,
    );
    put(
        &share.join("app/locks/save-example-game.json"),
        br#"{"game": "example-game", "session": "stream-a", "since": "2027-01-15T08:00:00+0100", "pid": 77}"#,
    );
    drop(UnixListener::bind(share.join("host.sock")).unwrap());
    let lock = s.ctx.paths.locks_dir().join("save-example-game.lock");
    put(&lock, b"");
    let lock_ino = fs::metadata(&lock).unwrap().ino();

    // The runner's flock went with its process: the record holds nothing.
    assert!(podstage_core::saves::status::save_lock(&s.ctx, &game).is_none());

    s.runs();
    s.start("stream-a").unwrap();
    let record = s.record("stream-a").unwrap();
    assert_ne!(record.owner, "crashed-owner");
    assert_eq!(record.kept, ["example-game"]);
    let mut left: Vec<String> = fs::read_dir(&share)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    left.sort();
    // The new streamer's socket, its idle state and an empty app folder;
    // nothing of the crashed run: no record, no state of its stream.
    assert_eq!(left, ["app", "host.sock", "session.json", "stream.json"]);
    assert_eq!(fs::read_dir(share.join("app")).unwrap().count(), 0);
    let read = |name: &str| -> serde_json::Value {
        serde_json::from_slice(&fs::read(share.join(name)).unwrap()).unwrap()
    };
    assert_eq!(read("session.json")["started"], record.started);
    assert_ne!(record.started, 100);
    assert_eq!(read("stream.json")["state"], "idle");
    // The save lock is the same file and free for the new run's runner.
    assert_eq!(fs::metadata(&lock).unwrap().ino(), lock_ino);
    assert!(podstage_core::saves::status::save_lock(&s.ctx, &game).is_none());
}
