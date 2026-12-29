//! Own files: a path a row or a device names answers by where it lies, never
//! by what is on the disk inside a fenced place.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use podstage_core::error::Error;
use podstage_core::games::own;
use podstage_proto::Code;
use podstage_testkit::{Chmod, covers};

use crate::fix::*;

/// What stands at the name a case is about.
#[derive(Debug, Clone, Copy)]
pub enum Disk {
    Dir,
    File,
    Missing,
    /// A link to a name that does not exist, in the same place.
    Dangling,
    /// A link to a folder of another fenced place (`stream-a`'s HOME).
    ToFence,
    /// A link to a folder outside every fence.
    Out,
    /// The name behind a folder this user cannot search.
    Locked,
}

pub const INSIDE: [Disk; 7] = [
    Disk::Dir,
    Disk::File,
    Disk::Missing,
    Disk::Dangling,
    Disk::ToFence,
    Disk::Out,
    Disk::Locked,
];

/// The fenced places of the fixture: `stream-b`'s HOME, a folder of the
/// data folder other than `games`, the config folder, and below the
/// runtime folder the share folders and the API socket's folder.
pub fn places(f: &Fix) -> Vec<PathBuf> {
    let p = &f.ctx.paths;
    let out = vec![
        p.data_dir.join("homes/stream-b"),
        p.data_dir.join("saves"),
        p.config_dir.clone(),
        p.shares_dir(),
        p.api_socket().parent().unwrap().to_path_buf(),
    ];
    for dir in &out {
        fs::create_dir_all(dir).unwrap();
    }
    out
}

/// Builds `disk` at `place/entry` and returns that path; the folder behind
/// a link holds `y.ini` as well.
pub fn build(f: &Fix, place: &Path, disk: Disk) -> PathBuf {
    let entry = place.join("entry");
    let with_file = |dir: &Path| {
        fs::create_dir_all(dir).unwrap();
        fs::write(dir.join("y.ini"), "secret").unwrap();
    };
    match disk {
        Disk::Dir => with_file(&entry),
        Disk::File => fs::write(&entry, "secret").unwrap(),
        Disk::Missing => {}
        Disk::Dangling => symlink(place.join("nothing"), &entry).unwrap(),
        Disk::ToFence => {
            let other = f.ctx.paths.data_dir.join("homes/stream-a/inner");
            with_file(&other);
            symlink(&other, &entry).unwrap();
        }
        Disk::Out => {
            let out = f.world.root().join("elsewhere-out");
            with_file(&out);
            symlink(&out, &entry).unwrap();
        }
        Disk::Locked => {
            let locked = place.join("locked");
            with_file(&locked.join("entry"));
            *f.closed.borrow_mut() = Some(Chmod::set(&locked, 0o000));
            return locked.join("entry");
        }
    }
    entry
}

/// Removes what [`build`] and the starts of a case made.
pub fn clear(f: &Fix, place: &Path) {
    let root = f.world.root();
    let locked = place.join("locked");
    f.closed.borrow_mut().take();
    for p in [
        place.join("entry"),
        locked,
        place.join("target"),
        root.join("elsewhere-out"),
        root.join("hop"),
        f.folder.join("start"),
        f.ctx.paths.data_dir.join("homes/stream-a/inner"),
    ] {
        if p.is_symlink() || p.is_file() {
            fs::remove_file(&p).unwrap();
        } else if p.is_dir() {
            fs::remove_dir_all(&p).unwrap();
        }
    }
}

/// A start outside every fence (`<game folder>/start`) that is a link to
/// `place/target`, the target built as `disk` (a folder, a file or
/// missing); with `chain` through a second link outside every fence.
pub fn start(f: &Fix, place: &Path, disk: Disk, chain: bool) -> PathBuf {
    let target = place.join("target");
    match disk {
        Disk::Dir => {
            fs::create_dir_all(&target).unwrap();
            fs::write(target.join("y.ini"), "secret").unwrap();
        }
        Disk::File => fs::write(&target, "secret").unwrap(),
        _ => {}
    }
    let start = f.folder.join("start");
    if chain {
        let hop = f.world.root().join("hop");
        symlink(&target, &hop).unwrap();
        symlink(&hop, &start).unwrap();
    } else {
        symlink(&target, &start).unwrap();
    }
    start
}

fn text<T>(r: Result<T, Error>, ok: impl FnOnce(T) -> String) -> String {
    match r {
        Ok(v) => ok(v),
        Err(e) => format!("{:?} {} {:?}", e.code, e.detail, e.extra),
    }
}

/// Every own file function on `row/y.ini`, `row` the game's one writable
/// row: each answer and the log lines it wrote, in order. `add` adds the
/// same file to the entry without it.
pub fn answers(f: &Fix, row: &Path) -> Vec<String> {
    let own_file = row.join("y.ini");
    let name = own_file.to_str().unwrap();
    let mounts = [format!("{}:rw", row.display())];
    let (scope, game) = with_game(f, &mounts, &[name]);
    let (_, bare) = with_game(f, &mounts, &[]);
    thread_log();
    let mut out = Vec::new();
    let mut note = |what: &str, answer: String| {
        out.push(format!("{what}: {answer}"));
        out.push(format!("{what} log: {:?}", thread_log()));
    };
    note(
        "add",
        text(own::add(&f.ctx, &scope, &bare, name), |_| "ok".into()),
    );
    let st = own::state(&f.ctx, &scope, &game).remove(0);
    note(
        "state",
        format!(
            "problem {:?} missing {} not regular {} copied {}",
            st.problem, st.desktop_missing, st.not_regular, st.copied
        ),
    );
    note(
        "read",
        text(own::read(&f.ctx, &scope, &game, name), |t| {
            format!("ok {}", t.text)
        }),
    );
    note(
        "ensure_copy",
        text(own::ensure_copy(&f.ctx, &scope, &game, &own_file), |_| {
            "ok".into()
        }),
    );
    note(
        "reset",
        text(own::reset(&f.ctx, &scope, &game, &own_file), |_| {
            "ok".into()
        }),
    );
    note(
        "binds",
        text(
            own::binds(&f.ctx, &scope, std::slice::from_ref(&game)),
            |(b, m)| format!("{} binds, {m:?}", b.len()),
        ),
    );
    let root = f.world.root().to_str().unwrap();
    for line in &out {
        assert!(!line.contains(root), "{line}");
    }
    out
}

/// The answers without their log lines: what the caller sees.
fn seen(answers: &[String]) -> Vec<String> {
    answers
        .iter()
        .filter(|l| !l.contains(" log: "))
        .cloned()
        .collect()
}

#[test]
fn test_a_name_in_a_fenced_place_answers_one_refusal_whatever_it_is() {
    covers!("F-GAC-09", "R-GAM-17");
    let f = fix();
    let mut first: Option<Vec<String>> = None;
    for place in places(&f) {
        let mut cases: Vec<(String, Vec<String>)> = Vec::new();
        for disk in INSIDE {
            let row = build(&f, &place, disk);
            cases.push((format!("{disk:?}"), answers(&f, &row)));
            clear(&f, &place);
        }
        for (disk, chain) in [
            (Disk::Dir, false),
            (Disk::File, false),
            (Disk::Missing, false),
            (Disk::Dir, true),
            (Disk::Missing, true),
        ] {
            let row = start(&f, &place, disk, chain);
            cases.push((format!("start {disk:?} chain {chain}"), answers(&f, &row)));
            clear(&f, &place);
        }
        let (_, want) = &cases[0];
        for (case, got) in &cases {
            assert_eq!(got, want, "{}: {case}", place.display());
        }
        match &first {
            None => first = Some(seen(want)),
            Some(first) => assert_eq!(&seen(want), first, "{}", place.display()),
        }
    }
    // The one answer is the refusal; the log names the reason, no path.
    let first = first.unwrap();
    assert!(first[0].starts_with("add: Invalid path: the file may not be used"));
    assert!(first[1].contains("problem Some(\"the file may not be used"));
    for line in &first[2..5] {
        assert!(
            line.contains("Forbidden the file may not be used"),
            "{line}"
        );
    }
    assert!(first[5].starts_with("binds: 0 binds"), "{}", first[5]);
}

#[test]
fn test_a_refusal_in_a_fenced_place_logs_one_reason_and_state_none() {
    covers!("F-GAC-09", "R-GAM-17");
    let f = fix();
    let places = places(&f);
    for (place, reason) in [(&places[0], "sandbox HOME"), (&places[1], "program folder")] {
        for disk in [Disk::Out, Disk::Missing] {
            let row = build(&f, place, disk);
            let got = answers(&f, &row);
            clear(&f, place);
            let logs: Vec<&String> = got.iter().filter(|l| l.contains(" log: ")).collect();
            assert_eq!(logs[1], "state log: []", "state is polled and logs nothing");
            for log in [logs[0], logs[2], logs[3], logs[4], logs[5]] {
                assert!(log.contains(reason) && log.contains("stream-a"), "{log}");
            }
        }
    }
}

#[test]
fn test_a_link_loop_is_the_refusal() {
    covers!("F-GAC-09", "R-GAM-17");
    let f = fix();
    let fenced = answers(&f, &f.ctx.paths.data_dir.join("homes/stream-b/x"));
    let (one, two) = (f.folder.join("start"), f.world.root().join("hop"));
    symlink(&two, &one).unwrap();
    symlink(&one, &two).unwrap();
    assert_eq!(seen(&answers(&f, &one)), seen(&fenced));
}

#[test]
fn test_the_ways_to_an_own_file_outside_every_fence_stay_open() {
    covers!("F-GAC-09", "R-GAM-17", "R-GAM-16");
    let f = fix();
    let read = |row: &Path| answers(&f, row);
    // A user's own link in front of the row.
    let alias = f.world.root().join("alias");
    symlink(&f.folder, &alias).unwrap();
    fs::create_dir_all(f.folder.join("sub")).unwrap();
    fs::write(f.folder.join("sub/y.ini"), "mine").unwrap();
    // A shared prefix below the data folder.
    let prefix = f.ctx.paths.data_dir.join("games/demo-racer/prefix");
    fs::create_dir_all(&prefix).unwrap();
    fs::write(prefix.join("y.ini"), "mine").unwrap();
    // A start that is a link ending outside every fence.
    let out = f.world.root().join("outside-dir");
    fs::create_dir_all(&out).unwrap();
    fs::write(out.join("y.ini"), "mine").unwrap();
    symlink(&out, f.folder.join("start")).unwrap();
    // A game folder on a gvfs mount: the runtime folder is not fenced, only
    // this program's folders in it.
    let gvfs = f.ctx.paths.runtime_dir.clone().unwrap().join("gvfs/share");
    fs::create_dir_all(&gvfs).unwrap();
    fs::write(gvfs.join("y.ini"), "mine").unwrap();
    for row in [alias.join("sub"), prefix, f.folder.join("start"), gvfs] {
        let got = read(&row);
        assert_eq!(got[0], "add: ok", "{row:?}");
        assert!(got[2].contains("problem None missing false"), "{got:?}");
        assert_eq!(got[4], "read: ok mine", "{row:?}");
        assert_eq!(got[6], "ensure_copy: ok");
        assert_eq!(got[8], "reset: ok");
        assert_eq!(got[10], "binds: 1 binds, []");
        own::drop_all(&f.ctx, &f.a, &f.game.id).unwrap();
    }
    // A missing name outside every fence is missing.
    let gone = read(&f.folder.join("nothing-here"));
    assert!(gone[2].contains("problem None missing true"), "{gone:?}");
    let e = own::read(&f.ctx, &f.scope, &f.game, f.host().to_str().unwrap()).unwrap_err();
    assert_eq!(e.code, Code::OwnRefused, "{e}");
}
