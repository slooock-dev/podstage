//! A name that is anything but a regular file or a folder on either side (a
//! link of any kind, a fifo, a socket, a device) is outside the sync on both
//! sides and outside the stored agreed state, with everything at or below
//! it. A run that sees one drops the agreed entries there: kept, they would
//! read as deleted once the name goes, and the next push would delete the
//! other side's real files, silently.

use std::fs;

use podstage_core::saves::engine::Ending;
use podstage_testkit::covers;

use super::bench::{Bench, Special, files, kind, link, put, said, special, synced, tree};

const SKIPPED_D: &str = "pair 0: skipped symlink or special file d";
const FORGOT_D: &str = "pair 0: forgot the agreed files at or below d";

/// A bench with a folder outside both sides for links to point at.
fn bench() -> (Bench, std::path::PathBuf) {
    let b = Bench::new(1);
    let outside = b.root.join("outside");
    fs::create_dir_all(&outside).unwrap();
    (b, outside)
}

#[test]
fn test_removing_a_link_on_the_source_side_deletes_nothing() {
    covers!("R-SAV-02", "R-SAV-03", "R-SAV-07");
    // The sandbox's `d` is a link while the host has `d/x.dat`; post pushes
    // from the link side; then the link goes.
    let (b, outside) = bench();
    synced(&b, &[("save.dat", "1")]);
    put(&b.host(0), "d/x.dat", "host only");
    link(&b.sandbox(0), "d", &outside);
    let pre = b.pre();
    put(&b.sandbox(0), "save.dat", "2");
    let post = b.post(Ending::Returned);
    assert_eq!(b.agreed(0), ["save.dat"]);
    fs::remove_file(b.sandbox(0).join("d")).unwrap();
    let next = b.pre();
    let both = tree(&[("d/x.dat", "host only"), ("save.dat", "2")]);
    assert_eq!(files(&b.host(0)).unwrap(), both, "{:?}", next.lines);
    assert_eq!(
        files(&b.sandbox(0)).unwrap(),
        both,
        "carried to the sandbox"
    );
    assert_eq!(said(&pre), [SKIPPED_D, "pair 0: unchanged"]);
    assert_eq!(said(&post), [SKIPPED_D, "pair 0: sandbox -> host"]);
    assert_eq!(said(&next), ["pair 0: host changed, host -> sandbox"]);
    assert_eq!(files(&outside).unwrap(), tree(&[]));
}

#[test]
fn test_removing_a_link_on_the_target_side_deletes_nothing() {
    covers!("R-SAV-02", "R-SAV-03", "R-SAV-07");
    // The recording behind-symlink: the sandbox's `d` is a link, the host
    // has `d/x.dat`. The link goes during the session.
    let (b, outside) = bench();
    synced(&b, &[("save.dat", "1")]);
    put(&b.host(0), "d/x.dat", "host only");
    link(&b.sandbox(0), "d", &outside);
    let pre = b.pre();
    assert_eq!(b.agreed(0), ["save.dat"]);
    fs::remove_file(b.sandbox(0).join("d")).unwrap();
    let post = b.post(Ending::Returned);
    let host = tree(&[("d/x.dat", "host only"), ("save.dat", "1")]);
    assert_eq!(files(&b.host(0)).unwrap(), host, "{:?}", post.lines);
    assert_eq!(said(&pre), [SKIPPED_D, "pair 0: unchanged"]);
    assert_eq!(said(&post), ["pair 0: sandbox unchanged, host changed"]);
    assert_eq!(said(&b.pre()), ["pair 0: host changed, host -> sandbox"]);
    assert_eq!(files(&b.sandbox(0)).unwrap(), host);
}

#[test]
fn test_a_link_replaced_by_a_folder_with_other_content_is_a_conflict() {
    covers!("R-SAV-02", "R-SAV-03", "R-SAV-04");
    // The sandbox's link becomes a folder: post finds both sides new there.
    let (b, outside) = bench();
    synced(&b, &[("save.dat", "1")]);
    put(&b.host(0), "d/x.dat", "host copy");
    link(&b.sandbox(0), "d", &outside);
    b.pre();
    fs::remove_file(b.sandbox(0).join("d")).unwrap();
    put(&b.sandbox(0), "d/x.dat", "sandbox copy");
    let post = b.post(Ending::Returned);
    assert_eq!(
        files(&b.host(0)).unwrap()["d/x.dat"],
        "host copy",
        "{:?}",
        post.lines
    );
    assert_eq!(files(&b.sandbox(0)).unwrap()["d/x.dat"], "sandbox copy");
    assert_eq!(
        said(&post),
        [
            "pair 0: conflict, both sides changed",
            "pair 0: parallel play"
        ]
    );

    // The host's link becomes a folder: pre finds both sides new there.
    let (b, outside) = bench();
    synced(&b, &[("save.dat", "1")]);
    link(&b.host(0), "d", &outside);
    put(&b.sandbox(0), "d/x.dat", "sandbox copy");
    b.post(Ending::Returned);
    fs::remove_file(b.host(0).join("d")).unwrap();
    put(&b.host(0), "d/x.dat", "host copy");
    let pre = b.pre();
    assert_eq!(
        files(&b.sandbox(0)).unwrap()["d/x.dat"],
        "sandbox copy",
        "{:?}",
        pre.lines
    );
    assert_eq!(files(&b.host(0)).unwrap()["d/x.dat"], "host copy");
    assert_eq!(said(&pre), ["pair 0: conflict, both sides changed"]);
}

#[test]
fn test_a_run_that_sees_a_link_forgets_the_agreed_files_below_it() {
    covers!("R-SAV-02", "R-SAV-03", "R-SAV-05");
    // pre: the sandbox's synced folder `d` became a link.
    let (b, outside) = bench();
    synced(&b, &[("save.dat", "1"), ("d/x.dat", "1")]);
    fs::remove_dir_all(b.sandbox(0).join("d")).unwrap();
    link(&b.sandbox(0), "d", &outside);
    let snapshots = b.snapshots();
    let pre = b.pre();
    assert_eq!(b.agreed(0), ["save.dat"], "{:?}", pre.lines);
    assert_eq!(b.snapshots(), snapshots, "no snapshot");
    assert_eq!(said(&pre), [SKIPPED_D, FORGOT_D, "pair 0: unchanged"]);
    assert_eq!(files(&b.host(0)).unwrap()["d/x.dat"], "1");

    // post: the host's synced folder `d` became a link.
    let (b, outside) = bench();
    synced(&b, &[("save.dat", "1"), ("d/x.dat", "1")]);
    b.pre();
    fs::remove_dir_all(b.host(0).join("d")).unwrap();
    link(&b.host(0), "d", &outside);
    let snapshots = b.snapshots();
    let post = b.post(Ending::Returned);
    assert_eq!(b.agreed(0), ["save.dat"], "{:?}", post.lines);
    assert_eq!(b.snapshots(), snapshots, "no snapshot");
    assert_eq!(
        said(&post),
        [SKIPPED_D, FORGOT_D, "pair 0: sandbox unchanged"]
    );
}

#[test]
fn test_a_first_sync_leaves_a_linked_name_out() {
    covers!("R-SAV-02", "R-SAV-03");
    // pre: the host's `d/x.dat` against the sandbox's link `d`.
    let (b, outside) = bench();
    put(&b.host(0), "d/x.dat", "host only");
    link(&b.sandbox(0), "d", &outside);
    put(&b.sandbox(0), "a.sav", "1");
    let pre = b.pre();
    assert_eq!(
        said(&pre),
        [SKIPPED_D, "pair 0: first sync, sandbox -> host"]
    );
    assert_eq!(
        files(&b.host(0)).unwrap(),
        tree(&[("a.sav", "1"), ("d/x.dat", "host only")])
    );
    assert_eq!(b.agreed(0), ["a.sav"]);

    // post: the host's link `d` against the sandbox's `d/x.dat`.
    let (b, outside) = bench();
    link(&b.host(0), "d", &outside);
    put(&b.host(0), "a.sav", "1");
    put(&b.sandbox(0), "d/x.dat", "sandbox only");
    let post = b.post(Ending::Returned);
    assert_eq!(
        said(&post),
        [SKIPPED_D, "pair 0: first sync, host -> sandbox"]
    );
    assert_eq!(
        files(&b.sandbox(0)).unwrap(),
        tree(&[("a.sav", "1"), ("d/x.dat", "sandbox only")])
    );
    assert_eq!(files(&outside).unwrap(), tree(&[]));
}

#[test]
fn test_a_fifo_or_socket_in_place_of_a_save_is_outside() {
    covers!("R-SAV-02", "R-SAV-03", "R-SAV-07");
    const SKIPPED: &str = "pair 0: skipped symlink or special file x.sav";
    const FORGOT: &str = "pair 0: forgot the agreed files at or below x.sav";
    for what in [Special::Fifo, Special::Socket] {
        let name = format!("{what:?}").to_lowercase();
        // On the source side: post from the sandbox, pre from the host.
        let b = Bench::new(1);
        synced(&b, &[("save.dat", "1"), ("x.sav", "1")]);
        fs::remove_file(b.sandbox(0).join("x.sav")).unwrap();
        special(&b.sandbox(0), "x.sav", what);
        put(&b.sandbox(0), "save.dat", "2");
        let post = b.post(Ending::Returned);
        assert_eq!(
            files(&b.host(0)).unwrap(),
            tree(&[("save.dat", "2"), ("x.sav", "1")])
        );
        assert_eq!(
            said(&post),
            [SKIPPED, FORGOT, "pair 0: sandbox -> host"],
            "{name}"
        );
        let b = Bench::new(1);
        synced(&b, &[("save.dat", "1"), ("x.sav", "1")]);
        fs::remove_file(b.host(0).join("x.sav")).unwrap();
        special(&b.host(0), "x.sav", what);
        put(&b.host(0), "save.dat", "2");
        let pre = b.pre();
        assert_eq!(
            files(&b.sandbox(0)).unwrap(),
            tree(&[("save.dat", "2"), ("x.sav", "1")])
        );
        assert_eq!(
            said(&pre),
            [SKIPPED, FORGOT, "pair 0: host changed, host -> sandbox"]
        );

        // On the target side, with a special file the source lacks: pre
        // into the sandbox, post into the host.
        let b = Bench::new(1);
        synced(&b, &[("save.dat", "1"), ("x.sav", "1")]);
        fs::remove_file(b.sandbox(0).join("x.sav")).unwrap();
        special(&b.sandbox(0), "x.sav", what);
        special(&b.sandbox(0), "pipe", what);
        put(&b.host(0), "save.dat", "2");
        put(&b.host(0), "x.sav", "2");
        let pre = b.pre();
        assert_eq!(kind(&b.sandbox(0).join("x.sav")), name, "{:?}", pre.lines);
        assert_eq!(kind(&b.sandbox(0).join("pipe")), name);
        assert_eq!(files(&b.sandbox(0)).unwrap(), tree(&[("save.dat", "2")]));
        let b = Bench::new(1);
        synced(&b, &[("save.dat", "1"), ("x.sav", "1")]);
        b.pre();
        fs::remove_file(b.host(0).join("x.sav")).unwrap();
        special(&b.host(0), "x.sav", what);
        special(&b.host(0), "pipe", what);
        put(&b.sandbox(0), "save.dat", "2");
        put(&b.sandbox(0), "x.sav", "2");
        let post = b.post(Ending::Returned);
        assert_eq!(kind(&b.host(0).join("x.sav")), name, "{:?}", post.lines);
        assert_eq!(kind(&b.host(0).join("pipe")), name);
        assert_eq!(files(&b.host(0)).unwrap(), tree(&[("save.dat", "2")]));
    }
}

#[test]
fn test_a_folder_holding_a_link_is_not_replaced_by_a_file() {
    covers!("R-SAV-02", "R-SAV-07");
    // The host's folder `p` became a file while the sandbox's `p` gained a
    // link below it: replacing the folder would delete the link.
    let (b, outside) = bench();
    synced(&b, &[("save.dat", "1"), ("p/y.dat", "1")]);
    link(&b.sandbox(0), "p/l", &outside);
    fs::remove_dir_all(b.host(0).join("p")).unwrap();
    put(&b.host(0), "p", "host file");
    let pre = b.pre();
    assert_eq!(kind(&b.sandbox(0).join("p/l")), "link", "{:?}", pre.lines);
    assert_eq!(files(&b.sandbox(0)).unwrap()["p/y.dat"], "1");
    assert_eq!(
        said(&pre),
        [
            "pair 0: skipped symlink or special file p/l",
            "pair 0: skipped p: a file on one side, a folder holding a symlink or special file on the other",
            "pair 0: forgot the agreed files at or below p",
            "pair 0: unchanged"
        ]
    );
}

#[test]
fn test_a_link_with_the_temp_suffix_is_outside() {
    covers!("R-SAV-03", "R-SAV-07");
    // A folder named like a temp file is synced; as a link it is outside
    // like any link.
    let (b, outside) = bench();
    synced(&b, &[("save.dat", "1"), ("d.podstage-tmp/x.dat", "1")]);
    b.pre();
    fs::remove_dir_all(b.sandbox(0).join("d.podstage-tmp")).unwrap();
    link(&b.sandbox(0), "d.podstage-tmp", &outside);
    put(&b.sandbox(0), "save.dat", "2");
    let post = b.post(Ending::Returned);
    assert_eq!(
        files(&b.host(0)).unwrap(),
        tree(&[("d.podstage-tmp/x.dat", "1"), ("save.dat", "2")]),
        "{:?}",
        post.lines
    );
    assert_eq!(
        said(&post),
        [
            "pair 0: skipped symlink or special file d.podstage-tmp",
            "pair 0: forgot the agreed files at or below d.podstage-tmp",
            "pair 0: sandbox -> host"
        ]
    );
}

#[test]
fn test_pre_pushes_from_the_sandbox_around_a_link() {
    covers!("R-SAV-02");
    // The row "sandbox changed, sandbox -> host" with a link on the target
    // side (the host) and on the source side (the sandbox).
    let (b, outside) = bench();
    synced(&b, &[("save.dat", "1")]);
    link(&b.host(0), "d", &outside);
    put(&b.sandbox(0), "d/x.dat", "sandbox only");
    put(&b.sandbox(0), "save.dat", "2");
    let pre = b.pre();
    assert_eq!(
        said(&pre),
        [SKIPPED_D, "pair 0: sandbox changed, sandbox -> host"]
    );
    assert_eq!(kind(&b.host(0).join("d")), "link");
    assert_eq!(files(&b.host(0)).unwrap(), tree(&[("save.dat", "2")]));
    assert_eq!(b.agreed(0), ["save.dat"]);
    assert_eq!(files(&outside).unwrap(), tree(&[]));

    let (b, outside) = bench();
    synced(&b, &[("save.dat", "1")]);
    put(&b.host(0), "d/x.dat", "host only");
    link(&b.sandbox(0), "d", &outside);
    put(&b.sandbox(0), "save.dat", "2");
    let pre = b.pre();
    assert_eq!(
        said(&pre),
        [SKIPPED_D, "pair 0: sandbox changed, sandbox -> host"]
    );
    assert_eq!(
        files(&b.host(0)).unwrap(),
        tree(&[("d/x.dat", "host only"), ("save.dat", "2")])
    );
    assert_eq!(b.agreed(0), ["save.dat"]);
}
