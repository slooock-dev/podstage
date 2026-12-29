//! The source-side walk on trees no session start reaches: a part that is
//! gone while the walk passes it is not proven safe, like every other
//! failure of the walk.

use std::os::unix::fs::symlink;

use podstage_testkit::covers;

use super::{Hazard, planted};

#[test]
fn test_gone_part_is_not_proven_safe() {
    covers!("R-RUN-20");
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    // A link whose target is gone, as a container leaves one when it
    // removes a folder after the start's checks saw it.
    symlink(root.join("nowhere"), root.join("dangling")).unwrap();
    let gone = |p: &str| match planted(&root.join(p), &[]) {
        Some(Hazard::Unresolved(part, _)) => part,
        other => panic!("{p}: {other:?}"),
    };
    assert_eq!(gone("dangling/x"), root.join("nowhere"));
    // A path below a file.
    std::fs::write(root.join("file"), b"").unwrap();
    assert_eq!(gone("file/x"), root.join("file/x"));
    // An existing path with no link is safe.
    std::fs::create_dir(root.join("real")).unwrap();
    assert!(planted(&root.join("real"), &[]).is_none());
}
