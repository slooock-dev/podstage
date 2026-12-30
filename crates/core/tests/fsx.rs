//! Atomic writes and copies, strict JSON reads, mount points, removals
//! that stop at one.

use std::ffi::OsStr;
use std::fs::{self, File, Permissions};
use std::io;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use podstage_core::fsx::{self, Folder, Opened};
use podstage_proto::Code;
use podstage_testkit::covers;
use serde::Deserialize;

/// Names in `dir` other than `keep`: a leftover temp file shows up here.
fn strays(dir: &Path, keep: &[&str]) -> Vec<String> {
    fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| !keep.contains(&n.as_str()))
        .collect()
}

/// Fails the n-th write step for n = 1, 2, ... until `write` succeeds; after
/// each failure the target holds `old` or `new`, whole, and no temp file is
/// left. Returns the number of steps that failed.
fn each_step(
    dir: &Path,
    target: &Path,
    keep: &[&str],
    reset: &dyn Fn(),
    write: &dyn Fn() -> bool,
) -> u32 {
    for n in 1..100 {
        reset();
        fsx::failpoint::arm(n);
        let ok = write();
        fsx::failpoint::disarm();
        let now = fs::read(target).unwrap();
        assert!(now == b"old" || now == b"new", "step {n}: {now:?}");
        assert_eq!(strays(dir, keep), Vec::<String>::new(), "step {n}");
        if ok {
            assert_eq!(now, b"new", "step {n}");
            return n - 1;
        }
    }
    panic!("the write never succeeded");
}

#[test]
fn test_failpoint_at_each_write_step_leaves_old_or_new() {
    covers!("R-CFG-02");
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    let target = state.join("session.json");

    let failed = each_step(
        &state,
        &target,
        &["session.json"],
        &|| fsx::write_atomic(&target, b"old").unwrap(),
        &|| match fsx::write_atomic(&target, b"new") {
            Ok(()) => true,
            Err(e) => {
                assert_eq!(e.code, Code::Internal);
                assert_eq!(e.extra["path"], target.to_str().unwrap());
                false
            }
        },
    );
    // Create, write, sync the file, rename, sync the folder.
    assert_eq!(failed, 5);

    let src = dir.path().join("vault");
    fs::create_dir(&src).unwrap();
    let src_file = src.join("save.dat");
    fs::write(&src_file, b"new").unwrap();
    let failed = each_step(
        &state,
        &target,
        &["session.json"],
        &|| fsx::write_atomic(&target, b"old").unwrap(),
        &|| fsx::copy_file_atomic(&src_file, &target).is_ok(),
    );
    // Create, copy, set the times, sync the file, rename, sync the folder.
    assert_eq!(failed, 6);

    let failed = each_step(
        &state,
        &target,
        &["session.json"],
        &|| fsx::write_atomic(&target, b"old").unwrap(),
        &|| fsx::write_private(&target, b"new").is_ok(),
    );
    // Create, write, sync the file, rename, sync the folder.
    assert_eq!(failed, 5);
    assert_eq!(mode(&target), 0o600);

    // Without an armed failpoint every write goes through.
    fsx::write_atomic(&target, b"plain").unwrap();
    assert_eq!(fs::read(&target).unwrap(), b"plain");
}

#[test]
fn test_write_atomic_creates_the_folder_and_replaces_the_file() {
    covers!("R-CFG-02");
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("a").join("b").join("state.json");
    fsx::write_atomic(&target, b"one").unwrap();
    fsx::write_atomic(&target, b"two").unwrap();
    assert_eq!(fs::read(&target).unwrap(), b"two");
    assert_eq!(
        strays(target.parent().unwrap(), &["state.json"]),
        Vec::<String>::new()
    );

    // A folder where the file belongs: an error, nothing left behind.
    let blocked = dir.path().join("blocked");
    fs::create_dir_all(blocked.join("inner")).unwrap();
    let err = fsx::write_atomic(&blocked, b"x").unwrap_err();
    assert_eq!(err.code, Code::Internal);
    assert_eq!(strays(dir.path(), &["a", "blocked"]), Vec::<String>::new());
}

fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o7777
}

const PRIVATE_ENV: &str = "PODSTAGE_TEST_PRIVATE_DIR";

/// Not a test of its own: the body of the umask test, run in a child
/// process that inherits the umask its shell set. Without the variable
/// it does nothing.
#[test]
#[ignore = "run by test_private_files_are_0600_under_any_umask"]
fn private_write_helper() {
    let Some(dir) = std::env::var_os(PRIVATE_ENV) else {
        return;
    };
    let dir = Path::new(&dir);
    fsx::write_private(&dir.join("fresh/inner/key"), b"secret").unwrap();
    fsx::write_private(&dir.join("old.key"), b"secret").unwrap();
    fsx::write_atomic(&dir.join("plain.json"), b"{}").unwrap();
}

#[test]
fn test_private_files_are_0600_under_any_umask() {
    let exe = std::env::current_exe().unwrap();
    for (umask, plain) in [("022", 0o644), ("000", 0o666)] {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("old.key");
        fs::write(&old, b"public").unwrap();
        fs::set_permissions(&old, Permissions::from_mode(0o644)).unwrap();
        // The umask is per process: set in a child, it cannot leak into
        // the tests running beside this one.
        let status = Command::new("sh")
            .args(["-c", "umask \"$1\" && shift && exec \"$@\"", "sh", umask])
            .arg(&exe)
            .args(["--exact", "fsx::private_write_helper", "--include-ignored"])
            .args(["--test-threads", "1", "--nocapture"])
            .env(PRIVATE_ENV, dir.path())
            .status()
            .unwrap();
        assert!(status.success(), "umask {umask}: {status}");

        let key = dir.path().join("fresh/inner/key");
        assert_eq!(fs::read(&key).unwrap(), b"secret", "umask {umask}");
        assert_eq!(mode(&key), 0o600, "umask {umask}");
        assert_eq!(mode(&dir.path().join("fresh")), 0o700, "umask {umask}");
        assert_eq!(
            mode(&dir.path().join("fresh/inner")),
            0o700,
            "umask {umask}"
        );
        // A replaced file of a wider mode ends up 0600.
        assert_eq!(fs::read(&old).unwrap(), b"secret", "umask {umask}");
        assert_eq!(mode(&old), 0o600, "umask {umask}");
        // The plain write follows the umask: the helper saw the one set.
        assert_eq!(mode(&dir.path().join("plain.json")), plain, "umask {umask}");
    }
}

#[test]
fn test_copy_keeps_mtime_to_the_nanosecond() {
    covers!("R-SAV-07");
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("save.dat");
    fs::write(&src, b"progress").unwrap();
    let stamp = UNIX_EPOCH + Duration::new(1_700_000_000, 123_456_789);
    File::options()
        .write(true)
        .open(&src)
        .unwrap()
        .set_modified(stamp)
        .unwrap();
    let dst = dir.path().join("vault").join("save.dat");
    fsx::copy_file_atomic(&src, &dst).unwrap();
    assert_eq!(fs::read(&dst).unwrap(), b"progress");
    let copied: SystemTime = fs::metadata(&dst).unwrap().modified().unwrap();
    assert_eq!(copied, stamp);

    let err = fsx::copy_file_atomic(&dir.path().join("missing"), &dst).unwrap_err();
    assert_eq!(err.code, Code::Internal);
    assert_eq!(fs::read(&dst).unwrap(), b"progress");
}

#[derive(Debug, Deserialize, PartialEq)]
struct State {
    started: i64,
    #[serde(default)]
    preview: bool,
}

#[test]
fn test_strict_json_rejects_bool_as_int() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.json");

    assert_eq!(fsx::read_json_strict::<State>(&path).unwrap(), None);

    fs::write(&path, br#"{"started": 1700000000, "preview": true}"#).unwrap();
    assert_eq!(
        fsx::read_json_strict::<State>(&path).unwrap(),
        Some(State {
            started: 1_700_000_000,
            preview: true
        })
    );

    for bad in [
        r#"{"started": true}"#,
        r#"{"started": "5"}"#,
        r#"{"started": 5, "preview": 1}"#,
        r#"{"started": 5, "preview": "false"}"#,
        "not json",
    ] {
        fs::write(&path, bad).unwrap();
        let err = fsx::read_json_strict::<State>(&path).unwrap_err();
        assert_eq!(err.code, Code::StoreInvalid, "{bad}");
        assert_eq!(err.extra["path"], path.to_str().unwrap());
    }

    // Unreadable is not "absent".
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    let err = fsx::read_json_strict::<State>(&path).unwrap_err();
    assert_eq!(err.code, Code::Internal);
}

/// One `mountinfo` line with mount point `point`, escaped as the kernel
/// escapes it.
fn mount_line(point: &Path) -> String {
    let escaped = point
        .to_str()
        .unwrap()
        .replace('\\', "\\134")
        .replace(' ', "\\040");
    format!("36 35 98:0 / {escaped} rw,noatime master:1 - ext4 /dev/sda1 rw\n")
}

#[test]
fn test_a_folder_the_mount_table_names_is_a_mount_point() {
    covers!("R-SBX-06");
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let root = dir.path().canonicalize().unwrap();
    let spaced = root.join("my drive");
    let plain = root.join("drive");
    let literal = root.join("my\\040drive");
    for d in [&spaced, &plain.join("sub"), &literal] {
        fs::create_dir_all(d).unwrap();
    }
    symlink(&plain, root.join("to-drive")).unwrap();
    // All on one device: only the table can tell. A mount point with a
    // space, decoded; its escaped spelling as a folder name is not it.
    fsx::failpoint::mount_table(&mount_line(&spaced));
    assert!(fsx::mount_point(&spaced).unwrap());
    assert!(!fsx::mount_point(&literal).unwrap());
    assert!(!fsx::mount_point(&plain).unwrap());
    // The folder itself, also reached through a link.
    fsx::failpoint::mount_table(&mount_line(&plain));
    assert!(fsx::mount_point(&plain).unwrap());
    assert!(fsx::mount_point(&root.join("to-drive")).unwrap());
    // A mount at its parent or below it is not the folder's; a short line
    // names nothing.
    let table = format!(
        "{}{}36 35\n",
        mount_line(&root),
        mount_line(&plain.join("sub"))
    );
    fsx::failpoint::mount_table(&table);
    assert!(!fsx::mount_point(&plain).unwrap());
    // A table that cannot be read is an error; a missing folder needs none.
    fsx::failpoint::mount_table_fails();
    assert!(fsx::mount_point(&plain).is_err());
    assert!(!fsx::mount_point(&root.join("missing")).unwrap());
    fsx::failpoint::disarm();
    // This process's own table: `/proc` given the device of `/`, so only
    // the table can name it.
    let slash = fs::metadata("/").unwrap().dev();
    fsx::failpoint::device(Path::new("/proc"), slash);
    assert!(fsx::mount_point(Path::new("/proc")).unwrap());
    fsx::failpoint::disarm();
    assert!(!fsx::mount_point(&plain).unwrap());
}

#[test]
fn test_remove_all_stops_at_a_mount_point() {
    covers!("R-SBX-07");
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let root = dir.path().canonicalize().unwrap();
    let home = root.join("home");
    let drive = home.join("Games");
    fs::create_dir_all(drive.join("library/deep")).unwrap();
    fs::write(drive.join("library/deep/save.dat"), "save").unwrap();
    fs::write(drive.join("top.dat"), "top").unwrap();
    let folder = fsx::Folder::open_beneath(&root, &[], false).unwrap();
    let kept = || {
        assert_eq!(
            fs::read_to_string(drive.join("library/deep/save.dat")).unwrap(),
            "save"
        );
        assert_eq!(fs::read_to_string(drive.join("top.dat")).unwrap(), "top");
    };
    // A drive mounted below the tree: the folder reads as another device.
    // The removal stops at it with nothing on it touched.
    fsx::failpoint::device(&drive, u64::MAX);
    let e = folder.remove_all(OsStr::new("home")).unwrap_err();
    assert_eq!(e.kind(), io::ErrorKind::CrossesDevices, "{e}");
    assert!(e.to_string().contains(drive.to_str().unwrap()), "{e}");
    kept();
    // The folder named is itself on another device: refused before its
    // first entry goes.
    fsx::failpoint::disarm();
    fsx::failpoint::device(&home, u64::MAX);
    let e = folder.remove_all(OsStr::new("home")).unwrap_err();
    assert_eq!(e.kind(), io::ErrorKind::CrossesDevices, "{e}");
    kept();
    // Without a mount the same tree goes whole.
    fsx::failpoint::disarm();
    folder.remove_all(OsStr::new("home")).unwrap();
    assert!(!home.exists());
}

/// A temp folder by its real path: the folder tests compare real paths.
fn folder_root() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::Builder::new().prefix("fsx-").tempdir().unwrap();
    let real = dir.path().canonicalize().unwrap();
    (dir, real)
}

#[test]
fn test_folder_real_path_names_what_was_opened_not_the_path() {
    covers!("T-SAV-06");
    let (_dir, root) = folder_root();
    let (first, second) = (root.join("first"), root.join("second"));
    fs::create_dir_all(&first).unwrap();
    fs::create_dir_all(&second).unwrap();
    let folder = Folder::open_beneath(&first, &[], false).unwrap();
    assert_eq!(folder.real_path().unwrap(), first);
    // The path is swapped for a link after the open: the descriptor
    // still holds the folder that moved away.
    let moved = root.join("moved");
    fs::rename(&first, &moved).unwrap();
    symlink(&second, &first).unwrap();
    assert_eq!(folder.real_path().unwrap(), moved);
    assert_eq!(
        Folder::open_beneath(&first, &[], false)
            .unwrap()
            .real_path()
            .unwrap(),
        second
    );
}

#[test]
fn test_folder_open_refuses_a_planted_link() {
    covers!("T-SAV-06");
    let (_dir, root) = folder_root();
    let out = root.join("out");
    fs::create_dir_all(out.join("sub")).unwrap();
    fs::create_dir_all(root.join("own")).unwrap();
    symlink(&out, root.join("own/linked")).unwrap();
    let part = |s: &str| OsStr::new(s).to_owned();
    let (linked, sub) = (part("linked"), part("sub"));
    // At open, with and without making parts.
    for create in [false, true] {
        let e = Folder::open_beneath(&root.join("own"), &[&linked], create).unwrap_err();
        assert!(matches!(e.raw_os_error(), Some(40 | 20)), "{e}");
        let e = Folder::open_beneath(&root.join("own"), &[&linked, &sub], create).unwrap_err();
        assert!(matches!(e.raw_os_error(), Some(40 | 20)), "{e}");
    }
    // At mkdir: a link where a part would be made is not replaced and
    // nothing is made through it.
    assert_eq!(fs::read_dir(&out).unwrap().count(), 1);
    assert!(root.join("own/linked").is_symlink());
    // Names that are not one component never reach a syscall.
    for bad in ["", ".", "..", "a/b"] {
        assert!(Folder::open_beneath(&root, &[OsStr::new(bad)], false).is_err());
    }
}

#[test]
fn test_folder_never_writes_or_removes_through_a_link() {
    covers!("T-SAV-06");
    let (_dir, root) = folder_root();
    let out = root.join("out");
    fs::create_dir_all(&out).unwrap();
    fs::write(out.join("secret"), "secret").unwrap();
    let own = root.join("own");
    fs::create_dir_all(&own).unwrap();
    let folder = Folder::open_beneath(&own, &[], false).unwrap();
    // At the file name: a link there is replaced, its target untouched
    // (the temp file is `O_EXCL|O_NOFOLLOW` in the folder).
    symlink(out.join("secret"), own.join("file")).unwrap();
    folder
        .write_atomic(OsStr::new("file"), 0o600, |f| {
            std::io::Write::write_all(f, b"new")
        })
        .unwrap();
    assert_eq!(fs::read_to_string(own.join("file")).unwrap(), "new");
    assert_eq!(fs::read_to_string(out.join("secret")).unwrap(), "secret");
    assert_eq!(folder.names().unwrap().len(), 1, "no temp file is left");
    // Open: a link is not a regular file and is not read.
    fs::remove_file(own.join("file")).unwrap();
    symlink(out.join("secret"), own.join("file")).unwrap();
    assert!(matches!(
        folder.open_regular(OsStr::new("file")).unwrap(),
        Opened::NotRegular
    ));
    // Remove: the link goes, the target stays; remove_all likewise, also
    // for a link standing for a whole folder.
    assert!(folder.remove(OsStr::new("file")).unwrap());
    assert!(out.join("secret").exists());
    symlink(&out, own.join("dir")).unwrap();
    folder.remove_all(OsStr::new("dir")).unwrap();
    assert!(!own.join("dir").exists() && out.join("secret").exists());
    fs::create_dir(own.join("tree")).unwrap();
    symlink(&out, own.join("tree/inner")).unwrap();
    folder.remove_all(OsStr::new("tree")).unwrap();
    assert!(!own.join("tree").exists() && out.join("secret").exists());
}

/// Reads `bytes` after failing its first read with `first`.
struct FailsOnce<'a> {
    first: Option<io::ErrorKind>,
    bytes: &'a [u8],
}

impl io::Read for FailsOnce<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self.first.take() {
            Some(kind) => Err(kind.into()),
            None => self.bytes.read(buf),
        }
    }
}

#[test]
fn test_sha256_reads_on_after_a_signal_and_hex_is_lowercase() {
    let mut once = FailsOnce {
        first: Some(io::ErrorKind::Interrupted),
        bytes: b"abc",
    };
    let digest = fsx::sha256(&mut once).unwrap();
    assert_eq!(
        fsx::hex(&digest),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_eq!(fsx::hex(&[0x00, 0x0f, 0xa5, 0xff]), "000fa5ff");
    // Any other read error is the answer.
    let mut broken = FailsOnce {
        first: Some(io::ErrorKind::PermissionDenied),
        bytes: b"abc",
    };
    let e = fsx::sha256(&mut broken).unwrap_err();
    assert_eq!(e.kind(), io::ErrorKind::PermissionDenied);
}

#[test]
fn test_read_capped_takes_a_file_of_max_bytes_and_refuses_one_more() {
    const MAX: u64 = 4096;
    let dir = tempfile::tempdir().unwrap();
    let (exact, over) = (dir.path().join("exact"), dir.path().join("over"));
    fs::write(&exact, vec![b'x'; 4096]).unwrap();
    fs::write(&over, vec![b'x'; 4097]).unwrap();
    let got = fsx::read_capped(File::open(&exact).unwrap(), MAX).unwrap();
    assert_eq!(got.map(|b| b.len()), Some(4096));
    // One byte more is no file of MAX bytes: refused, never cut.
    assert_eq!(
        fsx::read_capped(File::open(&over).unwrap(), MAX).unwrap(),
        None
    );
    assert_eq!(fsx::read_capped(&b""[..], 0).unwrap(), Some(Vec::new()));
    assert_eq!(fsx::read_capped(&b"x"[..], 0).unwrap(), None);
    assert_eq!(
        fsx::read_capped(&b"x"[..], u64::MAX).unwrap(),
        Some(b"x".to_vec())
    );
}
