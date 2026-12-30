//! Properties of the save engine: a mirror makes its target equal to its
//! source, and a run interrupted at any write step never loses the only
//! copy of a save (R-SAV-05, R-SAV-07).

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::os::unix::fs::{MetadataExt, symlink};
use std::path::Path;

use podstage_core::error::Error;
use podstage_core::fsx::failpoint;
use podstage_core::saves::engine::{self, Ending, Outcome};
use podstage_core::saves::mirror;
use podstage_proto::api::Side;
use podstage_testkit::covers;
use proptest::prelude::*;
use proptest::test_runner::RngSeed;

use crate::save_engine::bench;
use crate::save_engine::bench::Bench;

/// `cases` cases from a fixed seed, so a failure in the gate replays from
/// the run itself; proptest's own variables (`PROPTEST_CASES`,
/// `PROPTEST_RNG_SEED`) override both for a stress run.
fn config(cases: u32) -> ProptestConfig {
    let env = ProptestConfig::default();
    ProptestConfig {
        cases: if std::env::var_os("PROPTEST_CASES").is_some() {
            env.cases
        } else {
            cases
        },
        rng_seed: match env.rng_seed {
            RngSeed::Random => RngSeed::Fixed(1),
            seed => seed,
        },
        failure_persistence: None,
        ..env
    }
}

/// Relative paths below a side: up to two folders deep, names that collide
/// between a file and a folder on purpose (`a` is both).
fn rel() -> impl Strategy<Value = String> {
    prop::collection::vec(prop::sample::select(vec!["a", "b", "x.sav"]), 1..=3)
        .prop_map(|parts| parts.join("/"))
}

fn files() -> impl Strategy<Value = Vec<(String, Vec<u8>, u64)>> {
    prop::collection::vec(
        (
            rel(),
            prop::collection::vec(any::<u8>(), 0..4),
            1_000_000_000u64..1_000_000_100,
        ),
        0..6,
    )
}

/// Writes `entries` below `dir`; an entry that collides with one written
/// before (a file where a folder is, or the reverse) is left out.
fn build(dir: &Path, entries: &[(String, Vec<u8>, u64)]) {
    fs::create_dir_all(dir).unwrap();
    for (rel, bytes, secs) in entries {
        let path = dir.join(rel);
        let parent_ok = path
            .parent()
            .unwrap()
            .ancestors()
            .take_while(|p| *p != dir)
            .all(|p| !p.is_file());
        if !parent_ok || path.is_dir() || fs::create_dir_all(path.parent().unwrap()).is_err() {
            continue;
        }
        fs::write(&path, bytes).unwrap();
        let f = fs::File::options().write(true).open(&path).unwrap();
        f.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(*secs))
            .unwrap();
    }
}

/// Regular files below `dir` with content and mtime.
fn listing(dir: &Path) -> BTreeMap<String, (Vec<u8>, i64)> {
    let mut out = BTreeMap::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        let Ok(rd) = fs::read_dir(&d) else { continue };
        for entry in rd {
            let path = entry.unwrap().path();
            let meta = fs::symlink_metadata(&path).unwrap();
            if meta.is_dir() {
                todo.push(path);
            } else if meta.is_file() {
                let rel = path
                    .strip_prefix(dir)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned();
                let mtime = meta.mtime() * 1_000_000_000 + meta.mtime_nsec();
                out.insert(rel, (fs::read(&path).unwrap(), mtime));
            }
        }
    }
    out
}

/// Every file content below `dirs`.
fn contents(dirs: &[&Path]) -> BTreeSet<Vec<u8>> {
    dirs.iter()
        .flat_map(|d| listing(d).into_values().map(|(bytes, _)| bytes))
        .collect()
}

proptest! {
    #![proptest_config(config(96))]

    #[test]
    fn prop_mirror_result_equals_source(src in files(), dst in files()) {
        covers!("R-SAV-07");
        let dir = tempfile::tempdir().unwrap();
        let (from, to) = (dir.path().join("from"), dir.path().join("to"));
        build(&from, &src);
        build(&to, &dst);
        let before = listing(&from);
        let out = mirror::mirror(&from, &to).unwrap();
        prop_assert!(out.not_written.is_empty());
        prop_assert_eq!(listing(&to), before.clone(), "the target holds what the source holds, mtimes included");
        prop_assert_eq!(listing(&from), before, "the source is not changed");
        // A second mirror copies nothing and changes nothing.
        let again = listing(&to);
        mirror::mirror(&from, &to).unwrap();
        prop_assert_eq!(listing(&to), again);
    }
}

#[derive(Debug, Clone)]
enum Op {
    Pre,
    Post,
    Resolve(bool),
    Restore(usize),
    Edit(bool, String, Vec<u8>),
}

fn op() -> impl Strategy<Value = (Op, u32)> {
    let op = prop_oneof![
        3 => Just(Op::Pre),
        3 => Just(Op::Post),
        1 => any::<bool>().prop_map(Op::Resolve),
        1 => (0usize..8).prop_map(Op::Restore),
        4 => (any::<bool>(), rel(), prop::collection::vec(any::<u8>(), 1..4))
            .prop_map(|(host, rel, bytes)| Op::Edit(host, rel, bytes)),
    ];
    (op, 0u32..48)
}

/// Runs `op` on the bench; None for a restore without its snapshot and for
/// an edit, which are no runs.
fn run(b: &Bench, op: &Op) -> Result<Option<Outcome>, Error> {
    let vault = b.vault();
    match op {
        Op::Pre => engine::pre(&b.ctx, &vault, bench::GAME, bench::RUNNER).map(Some),
        Op::Post => engine::post(&b.ctx, &vault, Ending::Returned).map(Some),
        Op::Resolve(host) => {
            let keep = if *host { Side::Host } else { Side::Sandbox };
            engine::resolve(&b.ctx, &vault, keep).map(Some)
        }
        Op::Restore(k) => match b.snapshots().get(*k) {
            Some(name) => engine::restore(&b.ctx, &vault, name).map(Some),
            None => Ok(None),
        },
        Op::Edit(..) => Ok(None),
    }
}

/// The sides a run's lines say it wrote.
fn written(out: &Outcome) -> Vec<Side> {
    out.lines
        .iter()
        .filter_map(|l| {
            let m = bench::message(l);
            if m.ends_with("host -> sandbox") || m.ends_with("kept host") {
                Some(Side::Sandbox)
            } else if m.ends_with("sandbox -> host") || m.ends_with("kept sandbox") {
                Some(Side::Host)
            } else {
                None
            }
        })
        .collect()
}

/// Copies the tree below `from` to `to`: folders, files with content and
/// mtime, links as links.
fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let (src, dst) = (entry.path(), to.join(entry.file_name()));
        let meta = fs::symlink_metadata(&src).unwrap();
        if meta.is_symlink() {
            symlink(fs::read_link(&src).unwrap(), &dst).unwrap();
        } else if meta.is_dir() {
            copy_tree(&src, &dst);
        } else {
            fs::copy(&src, &dst).unwrap();
            fs::File::options()
                .write(true)
                .open(&dst)
                .unwrap()
                .set_modified(meta.modified().unwrap())
                .unwrap();
        }
    }
}

/// Makes `root` hold exactly what `saved` holds.
fn put_back(saved: &Path, root: &Path) {
    for entry in fs::read_dir(root).unwrap() {
        let path = entry.unwrap().path();
        if fs::symlink_metadata(&path).unwrap().is_dir() {
            fs::remove_dir_all(&path).unwrap();
        } else {
            fs::remove_file(&path).unwrap();
        }
    }
    copy_tree(saved, root);
}

proptest! {
    #![proptest_config(config(128))]

    /// Afterwards every file content that existed before is on a side or
    /// in a snapshot, and the next clean pre (or post, after a post) logs a
    /// conflict, agrees, finds nothing changed, or writes the side the
    /// failed run was writing: never the other one, whose copy may be the
    /// newer. A failure at the folder sync after the state's rename leaves
    /// the new state in place, so "nothing changed" is a valid answer.
    #[test]
    fn prop_interrupted_at_any_write_never_loses_the_only_copy(
        host in files(),
        sandbox in files(),
        ops in prop::collection::vec(op(), 1..8),
    ) {
        covers!("R-SAV-05");
        let b = Bench::new(1);
        b.runner_gone(); // the game is over: resolve and restore may write
        build(&b.host(0), &host);
        build(&b.sandbox(0), &sandbox);
        let snaps = b.vault_dir().join("snapshots");
        let saved = tempfile::tempdir().unwrap();
        for (op, fail_at) in ops {
            if let Op::Edit(on_host, rel, bytes) = &op {
                let side = if *on_host { b.host(0) } else { b.sandbox(0) };
                build(&side, &[(rel.clone(), bytes.clone(), 1_000_000_200)]);
                continue;
            }
            // The clean run from the same state, then the state put back.
            let copy = saved.path().join("root");
            copy_tree(&b.root, &copy);
            let clean = run(&b, &op).ok().flatten().map(|o| written(&o)).unwrap_or_default();
            put_back(&copy, &b.root);
            fs::remove_dir_all(&copy).unwrap();
            let before = contents(&[&b.host(0), &b.sandbox(0)]);
            failpoint::arm(fail_at);
            let failed = run(&b, &op).is_err();
            failpoint::disarm();
            let after = contents(&[&b.host(0), &b.sandbox(0), &snaps]);
            for bytes in &before {
                prop_assert!(after.contains(bytes), "{op:?} failing at step {fail_at} lost {bytes:?}");
            }
            let checked = match op {
                Op::Pre | Op::Post => true,
                Op::Resolve(_) => !clean.is_empty(),
                _ => false,
            };
            if failed && checked {
                let next = match op {
                    Op::Post => b.post(Ending::Returned),
                    _ => b.pre(),
                };
                for side in written(&next) {
                    prop_assert!(
                        clean.contains(&side),
                        "{op:?} failing at step {fail_at}: the clean run wrote {clean:?}, the next wrote {side:?}: {:?}",
                        next.lines
                    );
                }
            }
        }
    }
}

/// An entry a history puts on a side: outside the sync while it is there.
#[derive(Debug, Clone, Copy)]
enum Odd {
    /// A link to a folder outside both sides.
    Link,
    /// A link to nothing.
    Dangling,
    Fifo,
    Socket,
}

#[derive(Debug, Clone)]
enum Step {
    Run(Op),
    /// A regular file at the name; left out when a link or special file is
    /// on its way or at it, which the write would follow.
    Write(bool, String, Vec<u8>),
    /// A link or special file at the name, whatever was there before.
    Put(bool, String, Odd),
    /// Whatever is at the name goes.
    Remove(bool, String),
}

fn step() -> impl Strategy<Value = Step> {
    let odd = prop_oneof![
        Just(Odd::Link),
        Just(Odd::Dangling),
        Just(Odd::Fifo),
        Just(Odd::Socket)
    ];
    prop_oneof![
        3 => Just(Step::Run(Op::Pre)),
        3 => Just(Step::Run(Op::Post)),
        1 => any::<bool>().prop_map(|h| Step::Run(Op::Resolve(h))),
        1 => (0usize..8).prop_map(|k| Step::Run(Op::Restore(k))),
        3 => (any::<bool>(), rel(), prop::collection::vec(any::<u8>(), 1..4))
            .prop_map(|(h, rel, bytes)| Step::Write(h, rel, bytes)),
        3 => (any::<bool>(), rel(), odd).prop_map(|(h, rel, odd)| Step::Put(h, rel, odd)),
        2 => (any::<bool>(), rel()).prop_map(|(h, rel)| Step::Remove(h, rel)),
    ]
}

/// The entries at and between `dir` and `dir/rel`, not following links.
fn on_the_way(dir: &Path, rel: &str) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    let mut at = dir.to_path_buf();
    for part in rel.split('/') {
        at.push(part);
        out.push(at.clone());
    }
    out
}

fn remove_any(path: &Path) {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => fs::remove_dir_all(path).unwrap(),
        Ok(_) => fs::remove_file(path).unwrap(),
        Err(_) => {}
    }
}

/// Applies an edit `step` below `dir`; `outside` is the link target.
fn edit(dir: &Path, outside: &Path, step: &Step) {
    let rel = match step {
        Step::Write(_, rel, _) | Step::Put(_, rel, _) | Step::Remove(_, rel) => rel,
        Step::Run(_) => return,
    };
    let way = on_the_way(dir, rel);
    let (path, parents) = way.split_last().unwrap();
    let blocked = parents
        .iter()
        .any(|p| fs::symlink_metadata(p).is_ok_and(|m| !m.is_dir()));
    if blocked {
        return;
    }
    match step {
        Step::Write(_, _, bytes) => {
            if fs::symlink_metadata(path).is_ok_and(|m| !m.is_file()) {
                return;
            }
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, bytes).unwrap();
        }
        Step::Put(_, _, odd) => {
            remove_any(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            match odd {
                Odd::Link => symlink(outside, path).unwrap(),
                Odd::Dangling => symlink(outside.join("nothing"), path).unwrap(),
                Odd::Fifo => bench::special(dir, rel, bench::Special::Fifo),
                Odd::Socket => bench::special(dir, rel, bench::Special::Socket),
            }
        }
        Step::Remove(..) => remove_any(path),
        Step::Run(_) => {}
    }
}

/// The names below `dir` that are neither a regular file nor a folder.
fn outside_names(dir: &Path) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        let Ok(rd) = fs::read_dir(&d) else { continue };
        for entry in rd {
            let path = entry.unwrap().path();
            let meta = fs::symlink_metadata(&path).unwrap();
            if meta.is_dir() {
                todo.push(path);
            } else if !meta.is_file() {
                out.insert(
                    path.strip_prefix(dir)
                        .unwrap()
                        .to_string_lossy()
                        .into_owned(),
                );
            }
        }
    }
    out
}

fn at_or_below(rel: &str, names: &BTreeSet<String>) -> bool {
    names.iter().any(|n| {
        rel.strip_prefix(n.as_str())
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    })
}

proptest! {
    #![proptest_config(config(128))]

    /// Links and special files appear and go between runs. No pre or post
    /// deletes or overwrites a regular file at or below a name that was
    /// outside the sync in that run or in the run before, and no run one
    /// at or below a name outside in that run: a resolve and a restore
    /// write the side they are asked to. Nothing outside the sides changes.
    #[test]
    fn prop_a_name_outside_the_sync_is_never_written(
        host in files(),
        sandbox in files(),
        steps in prop::collection::vec(step(), 1..14),
    ) {
        covers!("R-SAV-02", "R-SAV-03", "R-SAV-07");
        let b = Bench::new(1);
        b.runner_gone();
        build(&b.host(0), &host);
        build(&b.sandbox(0), &sandbox);
        let outside = b.root.join("outside");
        bench::put(&outside, "keep.dat", "outside");
        let sides = [b.host(0), b.sandbox(0)];
        let mut before_names = BTreeSet::new();
        for step in steps {
            let Step::Run(op) = &step else {
                let on_host = matches!(step, Step::Write(true, ..) | Step::Put(true, ..) | Step::Remove(true, ..));
                edit(if on_host { &sides[0] } else { &sides[1] }, &outside, &step);
                continue;
            };
            let now: BTreeSet<String> = sides.iter().flat_map(|s| outside_names(s)).collect();
            let mut kept = now.clone();
            if matches!(op, Op::Pre | Op::Post) {
                kept.extend(before_names.iter().cloned());
            }
            let held: Vec<_> = sides.iter().map(|s| listing(s)).collect();
            let out = run(&b, op);
            for (side, files) in sides.iter().zip(&held) {
                let after = listing(side);
                for (rel, (bytes, _)) in files {
                    if at_or_below(rel, &kept) {
                        prop_assert_eq!(
                            after.get(rel).map(|(b, _)| b), Some(bytes),
                            "{:?} changed {} below {:?}: {:?}", op, side.join(rel).display(), kept, out
                        );
                    }
                }
            }
            prop_assert_eq!(bench::files(&outside).unwrap(), bench::tree(&[("keep.dat", "outside")]));
            before_names = now;
        }
    }
}

/// A push whose mirror takes every kind of write step: a changed file, a
/// new folder, a file where a folder goes, a removed file and folder, and a
/// stale temp file in the target.
fn push_bench() -> Bench {
    let b = Bench::new(1);
    b.runner_gone();
    for (rel, text) in [("a.sav", "1"), ("b", "file"), ("d/e/gone.sav", "gone")] {
        bench::put(&b.host(0), rel, text);
    }
    b.pre();
    b.post(Ending::Returned);
    bench::put(&b.host(0), "a.sav", "2");
    fs::remove_file(b.host(0).join("b")).unwrap();
    bench::put(&b.host(0), "b/new.sav", "new");
    bench::put(&b.host(0), "c/new.sav", "new");
    fs::remove_dir_all(b.host(0).join("d")).unwrap();
    bench::put(&b.sandbox(0), "a.sav.podstage-tmp", "half");
    b
}

#[test]
fn test_each_write_step_of_a_push_fails_safely() {
    covers!("R-SAV-05", "R-SAV-07");
    let mut seen = BTreeSet::new();
    for n in 1u32.. {
        let b = push_bench();
        let before = contents(&[&b.host(0), &b.sandbox(0)]);
        failpoint::arm(n);
        let got = b.try_pre();
        failpoint::disarm();
        let Err(e) = got else {
            break;
        };
        let Some((_, step)) = e.detail.rsplit_once("failpoint at ") else {
            panic!("step {n} failed without its failpoint: {e}");
        };
        let step = step.to_owned();
        let snaps = b.vault_dir().join("snapshots");
        let after = contents(&[&b.host(0), &b.sandbox(0), &snaps]);
        for bytes in &before {
            assert!(after.contains(bytes), "failing at {step} lost {bytes:?}");
        }
        let next = b.pre();
        assert!(
            !written(&next).contains(&Side::Host),
            "failing at {step}: {:?}",
            next.lines
        );
        seen.insert(step);
    }
    for step in [
        "snapshot folder",
        "snapshot",
        "create",
        "write",
        "sync file",
        "rename",
        "sync folder",
        "mkdir",
        "replace",
        "clear",
        "copy",
        "delete",
        "rmdir",
    ] {
        assert!(seen.contains(step), "{step} never failed: {seen:?}");
    }
}
