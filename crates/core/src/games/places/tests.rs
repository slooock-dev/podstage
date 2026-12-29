use std::path::Path;

use super::session_path;
use crate::games::mounts::HomeLink;

/// A session mounts a host folder at its folded spelling, `/home/<user>`
/// unaliased: the path umu-run resolves a prefix to inside it.
#[test]
fn test_session_path_is_the_mount_spelling() {
    podstage_testkit::covers!("F-GAM-06");
    let link = HomeLink {
        user: "user1".into(),
        home: "/var/home/user1".into(),
    };
    assert_eq!(
        session_path(
            Path::new("/home/user1/prefixes/../prefixes/demo"),
            Some(&link)
        ),
        Path::new("/var/home/user1/prefixes/demo")
    );
    assert_eq!(
        session_path(Path::new("/srv/prefixes/demo"), Some(&link)),
        Path::new("/srv/prefixes/demo")
    );
    assert_eq!(
        session_path(Path::new("/home/user1/prefixes/demo"), None),
        Path::new("/home/user1/prefixes/demo")
    );
}

/// The doctor's look at a take-over prefix (`has_pfx` with the folder's
/// session spelling): umu-run links `pfx` to the folder as the session
/// resolves it. With a host home `/home/user1` that resolves to
/// `/var/home/user1` and the prefix reached through another link of the
/// user, that spelling is neither the written path nor the real one; it
/// counts as a prefix, and the same link judged without it does not.
#[test]
fn test_a_pfx_link_to_the_session_spelling_is_a_prefix() {
    podstage_testkit::covers!("F-DOC-09", "F-GAM-06");
    let dir = tempfile::Builder::new()
        .prefix("places-")
        .tempdir()
        .unwrap();
    let data = dir.path().join("disk/prefixes/demo");
    std::fs::create_dir_all(&data).unwrap();
    let link = HomeLink {
        user: "user1".into(),
        home: "/var/home/user1".into(),
    };
    let session = session_path(Path::new("/home/user1/prefixes/demo"), Some(&link));
    std::os::unix::fs::symlink(&session, data.join("pfx")).unwrap();
    assert!(crate::prefix::has_pfx(&data, &session).unwrap());
    assert!(!crate::prefix::has_pfx(&data, &data).unwrap());
}
