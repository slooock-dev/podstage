//! A name that is a link on either side is outside the sync on both sides
//! while it is there: not compared, not copied and not deleted on either
//! side, and not in the agreed state. Read as missing, the next run would
//! mirror the absence and delete the other side's only copy, silently.

use std::fs;

use podstage_core::saves::engine::Ending;
use podstage_core::saves::mirror::{self, Held};
use podstage_testkit::covers;

use super::bench::{Bench, files, kind, link, put, said, synced, tree};

const SKIPPED_D: &str = "pair 0: skipped symlink or special file d";

#[test]
fn test_a_link_on_the_target_side_never_deletes_the_source_side() {
    covers!("R-SAV-02", "R-SAV-03", "R-SAV-07", "T-SAV-06");
    // The recording behind-symlink, then its post: the sandbox's `d` is a
    // link, the host's `d/x.dat` lies behind it.
    let b = Bench::new(1);
    let outside = b.root.join("outside");
    fs::create_dir_all(&outside).unwrap();
    synced(&b, &[("save.dat", "1")]);
    put(&b.host(0), "d/x.dat", "host only");
    link(&b.sandbox(0), "d", &outside);
    assert_eq!(said(&b.pre()), [SKIPPED_D, "pair 0: unchanged"]);
    assert_eq!(
        said(&b.post(Ending::Returned)),
        [SKIPPED_D, "pair 0: sandbox unchanged"]
    );
    assert_eq!(said(&b.pre()), [SKIPPED_D, "pair 0: unchanged"]);
    assert_eq!(
        files(&b.host(0)).unwrap(),
        tree(&[("d/x.dat", "host only"), ("save.dat", "1")])
    );
    assert_eq!(files(&outside).unwrap(), tree(&[]));

    // The host's `d` is a link, the sandbox's `d/x.dat` lies behind it.
    let b = Bench::new(1);
    fs::create_dir_all(&outside).unwrap();
    synced(&b, &[("save.dat", "1")]);
    link(&b.host(0), "d", &outside);
    put(&b.sandbox(0), "d/x.dat", "sandbox only");
    assert_eq!(
        said(&b.post(Ending::Returned)),
        [SKIPPED_D, "pair 0: sandbox unchanged"]
    );
    assert_eq!(said(&b.pre()), [SKIPPED_D, "pair 0: unchanged"]);
    assert_eq!(
        files(&b.sandbox(0)).unwrap(),
        tree(&[("d/x.dat", "sandbox only"), ("save.dat", "1")])
    );
    assert_eq!(files(&outside).unwrap(), tree(&[]));
}

#[test]
fn test_a_link_on_the_source_side_never_deletes_the_target_side() {
    covers!("R-SAV-02", "R-SAV-03", "R-SAV-07");
    // post: the sandbox (source) has the link `d`, the host (target) the
    // folder `d`; another file changed, so the push runs.
    let b = Bench::new(1);
    let outside = b.root.join("outside");
    fs::create_dir_all(&outside).unwrap();
    synced(&b, &[("save.dat", "1")]);
    put(&b.host(0), "d/x.dat", "host only");
    link(&b.sandbox(0), "d", &outside);
    b.pre();
    put(&b.sandbox(0), "save.dat", "2");
    assert_eq!(
        said(&b.post(Ending::Returned)),
        [SKIPPED_D, "pair 0: sandbox -> host"]
    );
    assert_eq!(
        files(&b.host(0)).unwrap(),
        tree(&[("d/x.dat", "host only"), ("save.dat", "2")])
    );
    assert_eq!(said(&b.pre()), [SKIPPED_D, "pair 0: unchanged"]);

    // pre: the host (source) has the link `d`, the sandbox (target) the
    // folder `d`.
    let b = Bench::new(1);
    fs::create_dir_all(&outside).unwrap();
    synced(&b, &[("save.dat", "1")]);
    link(&b.host(0), "d", &outside);
    put(&b.sandbox(0), "d/x.dat", "sandbox only");
    b.post(Ending::Returned);
    put(&b.host(0), "save.dat", "2");
    assert_eq!(
        said(&b.pre()),
        [SKIPPED_D, "pair 0: host changed, host -> sandbox"]
    );
    assert_eq!(
        files(&b.sandbox(0)).unwrap(),
        tree(&[("d/x.dat", "sandbox only"), ("save.dat", "2")])
    );
    assert_eq!(
        said(&b.post(Ending::Returned)),
        [SKIPPED_D, "pair 0: sandbox unchanged"]
    );

    // A link at a file's name: the sandbox's `x.sav` became a link, the
    // host keeps its file and the agreed state forgets it.
    let b = Bench::new(1);
    synced(&b, &[("save.dat", "1"), ("x.sav", "host file")]);
    fs::remove_file(b.sandbox(0).join("x.sav")).unwrap();
    link(&b.sandbox(0), "x.sav", &b.sandbox(0).join("save.dat"));
    put(&b.sandbox(0), "save.dat", "2");
    assert_eq!(
        said(&b.post(Ending::Returned)),
        [
            "pair 0: skipped symlink or special file x.sav",
            "pair 0: forgot the agreed files at or below x.sav",
            "pair 0: sandbox -> host"
        ]
    );
    assert_eq!(
        files(&b.host(0)).unwrap(),
        tree(&[("save.dat", "2"), ("x.sav", "host file")])
    );
    assert_eq!(b.agreed(0), ["save.dat"]);
}

#[test]
fn test_mirror_never_writes_through_a_link() {
    covers!("R-SAV-07", "T-SAV-06");
    let b = Bench::new(1);
    let (from, to) = (b.host(0), b.sandbox(0));
    let outside = b.root.join("outside");
    put(&outside, "x.dat", "outside");
    put(&to, "inside/y.dat", "inside");
    put(&from, "out/x.dat", "1");
    put(&from, "in/y.dat", "2");
    put(&from, "keep.dat", "3");
    put(&from, "swap.dat", "4");
    put(&from, "p", "5");
    put(&from, "tmp.dat.podstage-tmp", "half");
    link(&from, "link.dat", &from.join("keep.dat"));
    // In the target: a link out of the root, a link to a folder inside it,
    // a link to a file the source does not have, a link at the name of a
    // source file, a folder where the source has a file, the same holding
    // a link, and a file where the source has a link.
    link(&to, "out", &outside);
    link(&to, "in", &to.join("inside"));
    link(&to, "extra.dat", &outside.join("x.dat"));
    link(&to, "swap.dat", &outside.join("x.dat"));
    put(&to, "keep.dat/old.dat", "old");
    put(&to, "p/z.dat", "kept");
    link(&to, "p/l", &outside);
    put(&to, "link.dat", "target file");
    let out = mirror::mirror(&from, &to).unwrap();
    assert_eq!(
        out.not_written,
        [
            ("in/y.dat".to_owned(), Held::Behind),
            ("out/x.dat".to_owned(), Held::Behind),
            ("p".to_owned(), Held::Kept),
            ("swap.dat".to_owned(), Held::At),
        ]
    );
    assert_eq!(files(&outside).unwrap(), tree(&[("x.dat", "outside")]));
    // `inside` is a folder of the target: its file is an extra and goes.
    // `p` holds a link: neither replaced nor emptied.
    assert_eq!(
        files(&to).unwrap(),
        tree(&[
            ("keep.dat", "3"),
            ("link.dat", "target file"),
            ("p/z.dat", "kept")
        ])
    );
    for name in ["out", "in", "extra.dat", "swap.dat", "p/l"] {
        assert_eq!(kind(&to.join(name)), "link", "{name} stays a link");
    }
}
