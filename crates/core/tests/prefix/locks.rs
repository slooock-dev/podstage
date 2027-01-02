//! The prefix lock: one file per resolved folder, probes that create
//! nothing, the runner's hold with its holder record.

use std::fs;
use std::os::unix::fs::symlink;
use std::time::{Duration, Instant};

use podstage_core::prefix::lock::{self, Holder, Probe};
use podstage_proto::Code;
use podstage_testkit::covers;

use super::support::*;

#[test]
fn test_one_lock_per_resolved_prefix_across_spellings() {
    covers!("R-PLK-01", "R-GAM-14", "T-GAM-24", "T-PLK-06", "F-GAM-12");
    let f = fix("");
    let ctx = f.ctx();
    let real = f.root().join("desktop/compatdata/4242");
    fs::create_dir_all(&real).unwrap();
    let other = f.root().join("desktop/link");
    symlink(f.root().join("desktop/compatdata"), &other).unwrap();
    let spellings = [
        real.clone(),
        other.join("4242"),
        f.root().join("desktop/compatdata/./4242"),
        f.root().join("desktop/compatdata/../compatdata/4242"),
    ];
    let first = lock::path(&ctx, &spellings[0]);
    for s in &spellings {
        assert_eq!(lock::path(&ctx, s), first, "{}", s.display());
    }
    let name = first.file_name().unwrap().to_str().unwrap();
    assert_eq!(name.len(), 16 + ".lock".len(), "{name}");
    assert!(name[..16].bytes().all(|b| b.is_ascii_hexdigit()), "{name}");
    assert_eq!(first.parent().unwrap(), f.data().join("locks"));
    assert_ne!(
        lock::path(&ctx, &f.root().join("desktop/compatdata/4243")),
        first
    );
    // Held through one spelling is held through every other.
    let held = lock::take(&ctx, &spellings[1]).unwrap();
    assert!(lock::probe(&ctx, &real).held());
    let e = lock::take(&ctx, &spellings[2]).unwrap_err();
    assert_eq!(e.code, Code::LockBusy);
    drop(held);
    assert_eq!(lock::probe(&ctx, &real), Probe::Free);
    // The file stays: a new inode beside a held one would be the lock too.
    assert!(exists(&first));
}

#[test]
fn test_probe_never_creates_the_file() {
    covers!(
        "R-PLK-05", "T-PLK-05", "T-GAM-24", "R-GAM-14", "F-SAV-09", "R-PLK-03"
    );
    let f = fix("");
    let ctx = f.ctx();
    let prefix = f.s("example-game");
    assert_eq!(lock::probe(&ctx, &prefix), Probe::Free);
    assert!(
        !exists(&f.data().join("locks")),
        "the probe made the locks folder"
    );
    fs::create_dir_all(f.data().join("locks")).unwrap();
    assert_eq!(lock::probe(&ctx, &prefix), Probe::Free);
    assert!(
        !exists(&lock::path(&ctx, &prefix)),
        "the probe made the lock file"
    );
    // A taken lock reads held; released, free; the file is never removed.
    let held = lock::take(&ctx, &prefix).unwrap();
    assert!(lock::probe(&ctx, &prefix).held());
    drop(held);
    assert_eq!(lock::probe(&ctx, &prefix), Probe::Free);
    assert!(exists(&lock::path(&ctx, &prefix)));
    // Something that cannot be opened as a lock file counts as held.
    let path = lock::path(&ctx, &prefix);
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    assert!(
        lock::probe(&ctx, &prefix).held(),
        "a folder at the lock reads free"
    );
    fs::remove_dir(&path).unwrap();
    symlink(f.root().join("elsewhere.lock"), &path).unwrap();
    assert!(
        lock::probe(&ctx, &prefix).held(),
        "a link at the lock reads free"
    );
    assert!(!exists(&f.root().join("elsewhere.lock")));
}

#[test]
fn test_holder_record_after_the_lock() {
    covers!("R-PLK-02", "R-PLK-04");
    let f = fix("");
    let ctx = f.ctx();
    let prefix = f.s("example-game");
    let file = lock::path(&ctx, &prefix);
    let records = ctx.paths.share_dir(&sid("stream-a")).join("app/locks");
    let holder = Holder {
        game: "example-game".into(),
        session: "stream-a".into(),
        records: records.clone(),
        since: "2027-01-15T08:00:00+00:00".into(),
    };
    // The contract's name: `.json` replaces the lock file's `.lock`.
    let hex = file.file_stem().unwrap().to_str().unwrap();
    assert_eq!(file.extension().unwrap(), "lock");
    let record = records.join(format!("{hex}.json"));
    // No lock file: the runner never makes one and never runs unlocked.
    let e = lock::hold(&ctx, &file, &holder, Duration::from_millis(100)).unwrap_err();
    assert_eq!(e.code, Code::NotFound);
    assert!(!exists(&file) && !exists(&record));
    drop(lock::take(&ctx, &prefix).unwrap());
    // Held by another: busy after the wait, no record written.
    let other = lock::take(&ctx, &prefix).unwrap();
    let e = lock::hold(&ctx, &file, &holder, Duration::from_millis(120)).unwrap_err();
    assert_eq!(e.code, Code::LockBusy);
    assert!(!exists(&record), "a record was written without the lock");
    drop(other);
    let held = lock::hold(&ctx, &file, &holder, Duration::from_millis(100)).unwrap();
    let text = fs::read_to_string(&record).unwrap();
    let value: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(value["game"], "example-game");
    assert_eq!(value["session"], "stream-a");
    assert_eq!(value["since"], "2027-01-15T08:00:00+00:00");
    assert!(value["pid"].as_u64().is_some());
    assert!(text.ends_with('\n'));
    assert!(lock::probe(&ctx, &prefix).held());
    // The reader finds what the writer wrote.
    let (who, read) = lock::holder(&ctx, &prefix).expect("no holder found");
    assert_eq!(
        (who.as_str(), read.game.as_str()),
        ("stream-a", "example-game")
    );
    let left: Vec<_> = fs::read_dir(&records)
        .unwrap()
        .flatten()
        .map(|e| e.file_name())
        .collect();
    assert_eq!(left.len(), 1, "a temp file stayed: {left:?}");
    // stream-a's record is left from an ended session; stream-b took the
    // lock later: the newest record names the holder.
    let later = ctx.paths.share_dir(&sid("stream-b")).join("app/locks");
    put(
        later.join(format!("{hex}.json")),
        "{\"game\": \"example-game\", \"session\": \"stream-b\", \
         \"since\": \"2027-01-15T09:00:00+00:00\", \"pid\": 7}\n",
    );
    let (who, _) = lock::holder(&ctx, &prefix).expect("no holder found");
    assert_eq!(who.as_str(), "stream-b");
    drop(held);
    // A test beside this one that starts a program has a copy of every
    // descriptor until its exec: the lock is free once that is closed too.
    let until = Instant::now() + Duration::from_secs(5);
    while lock::probe(&ctx, &prefix).held() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(lock::probe(&ctx, &prefix), Probe::Free);
}
