//! The sandbox's copy of a game update at the desktop's version: what the
//! desktop has too goes from the overlay upper, everything else stays, and
//! nothing in the desktop's library changes.

use std::ffi::OsStr;
use std::fs::{self, Permissions};
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::time::Duration;

use podstage_core::fsx::failpoint;
use podstage_core::sandbox::provision::{self, Report};
use podstage_testkit::{Lines, covers, golden};
use rustix::fs::{CWD, FileType, Mode, XattrFlags, mknodat, setxattr};

use super::scene::{STEAMAPPS, Scene, put, sid};

const APPID: u32 = 1003;
const GAME: &str = "Sample Quest";

/// `Sample Quest` of the recorded case `shared-earlier`, installed on the
/// desktop and in the sandbox at one version, its folders on both sides
/// empty.
pub struct World {
    pub s: Scene,
    /// The game's folder in the desktop's library.
    pub desktop: PathBuf,
    /// The game's folder in the overlay upper.
    pub upper: PathBuf,
}

impl World {
    pub fn new() -> World {
        let s = Scene::planted(&golden::path("provision").join("shared-earlier"));
        s.config(&[APPID], "");
        let desktop = s.at("lib-a/steamapps/common").join(GAME);
        let upper = s
            .place("/fix/data/overlays/fd32c05bbb65/lib-a-f6136cc4af/upper/common")
            .join(GAME);
        for dir in [&desktop, &upper] {
            fs::remove_dir_all(dir).unwrap();
            fs::create_dir_all(dir).unwrap();
        }
        let w = World { s, desktop, upper };
        fs::copy(w.manifest_of_desktop(), w.manifest()).unwrap();
        w
    }

    pub fn manifest_of_desktop(&self) -> PathBuf {
        let name = format!("lib-a/steamapps/appmanifest_{APPID}.acf");
        self.s.at(&name)
    }

    pub fn manifest(&self) -> PathBuf {
        let name = format!("appmanifest_{APPID}.acf");
        self.s.at(STEAMAPPS).join(name)
    }

    /// File `rel` with `bytes` in the desktop's library.
    fn theirs(&self, rel: &str, bytes: &[u8]) -> PathBuf {
        put(self.desktop.join(rel), bytes);
        self.desktop.join(rel)
    }

    /// File `rel` with `bytes` in the upper.
    fn own(&self, rel: &str, bytes: &[u8]) -> PathBuf {
        put(self.upper.join(rel), bytes);
        self.upper.join(rel)
    }

    /// The same file on both sides; the one in the upper.
    fn both(&self, rel: &str) -> PathBuf {
        self.theirs(rel, rel.as_bytes());
        self.own(rel, rel.as_bytes())
    }

    /// Provisions the sandbox as a start does; the desktop's library is
    /// the same afterwards.
    pub fn run(&self) -> (Report, Vec<String>) {
        let library = self.s.at("lib-a");
        let before = tree(&library);
        let lines = Lines::default();
        self.s.idle();
        let report = provision::run(&self.s.ctx(), &sid(), &lines).unwrap();
        self.s.fake.finish();
        assert_eq!(tree(&library), before, "the desktop's library changed");
        (report, lines.take())
    }

    /// The names left in the upper, below the game's folder.
    fn left(&self) -> Vec<String> {
        let mut out = Vec::new();
        walk(&self.upper, &mut |path| {
            let rel = path.strip_prefix(&self.upper).unwrap();
            out.push(rel.to_str().unwrap().to_owned());
        });
        out
    }
}

/// Everything below `dir` with its bytes, mode, inode and times, sorted.
pub fn tree(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    walk(dir, &mut |path| {
        let m = fs::symlink_metadata(path).unwrap();
        let bytes = m.is_file().then(|| fs::read(path).ok());
        out.push(format!(
            "{} {:o} {} {}.{} {bytes:?}",
            path.display(),
            m.mode(),
            m.ino(),
            m.ctime(),
            m.ctime_nsec()
        ));
    });
    out
}

fn walk(dir: &Path, each: &mut dyn FnMut(&Path)) {
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .map(|e| e.unwrap().path())
        .collect();
    entries.sort();
    for path in entries {
        each(&path);
        if fs::symlink_metadata(&path).unwrap().is_dir() {
            walk(&path, each);
        }
    }
}

pub fn mark(path: &Path, name: &str) {
    setxattr(path, name, b"y", XattrFlags::empty()).unwrap();
}

pub fn whiteout(path: &Path) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mode = Mode::from_raw_mode(0);
    mknodat(CWD, path, FileType::CharacterDevice, mode, 0).unwrap();
}

fn chmod(path: &Path, mode: u32) {
    fs::set_permissions(path, Permissions::from_mode(mode)).unwrap();
}

#[test]
fn test_equal_files_go_and_what_only_the_sandbox_has_stays() {
    covers!("F-PRV-04", "R-PRV-02");
    let w = World::new();
    w.both("data.bin");
    w.both("levels/one.pak");
    w.both("levels/new/two.pak");
    w.both("empty");
    fs::write(w.theirs("empty", b""), b"").unwrap();
    w.own("empty", b"");
    w.own("levels/mod.pak", b"mod");
    w.own("saves/slot1", b"save");
    let taken: u64 = ["data.bin", "levels/one.pak", "levels/new/two.pak"]
        .iter()
        .map(|rel| w.upper.join(rel).metadata().unwrap().blocks() * 512)
        .sum();
    let (report, lines) = w.run();
    assert_eq!(
        w.left(),
        ["levels", "levels/mod.pak", "saves", "saves/slot1"]
    );
    assert_eq!(report.equal_files_dropped, 4);
    assert_eq!(report.equal_bytes_freed, taken);
    assert_eq!(report.stale_uppers_purged, 0);
    let line = "files dropped from the overlay, the desktop has the same: 4, ";
    assert!(lines.iter().any(|l| l.starts_with(line)), "{lines:#?}");

    // Only what the desktop has: the game's folder in the upper goes, the
    // folder of all games stays.
    let w = World::new();
    w.both("levels/one.pak");
    w.run();
    assert!(!w.upper.exists());
    assert!(w.upper.parent().unwrap().join("Demo Racer").exists());
}

#[test]
fn test_a_file_that_differs_in_any_way_stays() {
    covers!("F-PRV-04", "R-PRV-02");
    let w = World::new();
    w.theirs("bytes", b"theirs, long");
    w.own("bytes", b"sandbox long");
    w.theirs("size", b"short");
    w.own("size", b"shorter");
    chmod(&w.both("mode"), 0o755);
    // Two names of one file: a write through one shows in the other.
    fs::hard_link(w.both("name"), w.upper.join("name too")).unwrap();
    w.theirs("name too", b"name");
    mark(&w.both("attribute"), "user.DOSATTRIB");
    w.both("their attribute");
    mark(&w.desktop.join("their attribute"), "user.DOSATTRIB");
    w.own("kind", b"file here");
    fs::create_dir(w.desktop.join("kind")).unwrap();
    // A folder's own mode is part of what a session sees.
    w.both("folder/file");
    chmod(&w.upper.join("folder"), 0o700);
    let (report, _) = w.run();
    assert_eq!(
        w.left(),
        [
            "attribute",
            "bytes",
            "folder",
            "kind",
            "mode",
            "name",
            "name too",
            "size",
            "their attribute"
        ]
    );
    assert_eq!(report.equal_files_dropped, 1);
}

/// A file removed below a folder that does not merge with the desktop's
/// would be gone in the session, not shown from the desktop.
#[test]
fn test_a_folder_that_does_not_merge_stays_whole() {
    covers!("F-PRV-04");
    type Plant = fn(&Path);
    let marks: [(&str, Plant); 9] = [
        ("opaque", |dir| mark(dir, "user.overlay.opaque")),
        ("fuse opaque", |dir| mark(dir, "user.fuseoverlayfs.opaque")),
        ("redirect", |dir| mark(dir, "user.overlay.redirect")),
        ("unknown", |dir| mark(dir, "user.overlay.later")),
        ("opaque name", |dir| put(dir.join(".wh..wh..opq"), b"")),
        ("whiteout name", |dir| put(dir.join(".wh.other"), b"")),
        ("opaque device", |dir| whiteout(&dir.join(".wh..opq"))),
        ("file mark", |dir| {
            put(dir.join("zz"), b"");
            mark(&dir.join("zz"), "user.overlay.whiteout");
        }),
        ("file mode", |dir| {
            put(dir.join("zz"), b"");
            mark(&dir.join("zz"), "user.containers.override_stat");
        }),
    ];
    for (name, plant) in marks {
        // On a folder of the game, on the game's, on the folder of all.
        for up in 0..3 {
            let w = World::new();
            w.both("levels/one.pak");
            w.both("levels/deep/two.pak");
            whiteout(&w.upper.join("levels/deep/pointless"));
            let levels = w.upper.join("levels");
            plant(levels.ancestors().nth(up).unwrap());
            let before = tree(&w.upper);
            let (report, _) = w.run();
            assert_eq!(tree(&w.upper), before, "{name}, {up} up");
            assert_eq!(report.equal_files_dropped, 0, "{name}, {up} up");
        }
    }
    // An empty one too: without it the desktop's files would show.
    let w = World::new();
    w.theirs("levels/one.pak", b"one");
    fs::create_dir(w.upper.join("levels")).unwrap();
    mark(&w.upper.join("levels"), "user.overlay.opaque");
    w.run();
    assert_eq!(w.left(), ["levels"]);
    // What a copy up leaves says nothing about the view.
    let w = World::new();
    let one = w.both("levels/one.pak");
    for path in [&one, &w.upper.join("levels"), &w.upper] {
        mark(path, "user.overlay.origin");
    }
    mark(&w.upper, "user.overlay.impure");
    w.run();
    assert!(!w.upper.exists());
}

#[test]
fn test_a_whiteout_goes_only_when_it_hides_nothing() {
    covers!("F-PRV-04");
    let w = World::new();
    for rel in ["file", "folder/x", "gone/x", "gone too"] {
        w.theirs(rel, b"x");
    }
    symlink("nowhere", w.desktop.join("link")).unwrap();
    for name in ["file", "folder", "link", "gone/x", "gone/y", "gone too"] {
        whiteout(&w.upper.join(name));
    }
    fs::remove_dir_all(w.desktop.join("gone")).unwrap();
    fs::remove_file(w.desktop.join("gone too")).unwrap();
    w.run();
    // `gone` itself is a folder only the sandbox has.
    assert_eq!(w.left(), ["file", "folder", "gone", "link"]);

    // The desktop's game folder is a link: the session sees the upper's
    // folder alone, or the link.
    let w = World::new();
    w.both("data.bin");
    whiteout(&w.upper.join("file"));
    let elsewhere = w.s.at("elsewhere");
    fs::rename(&w.desktop, &elsewhere).unwrap();
    symlink(&elsewhere, &w.desktop).unwrap();
    w.run();
    assert_eq!(w.left(), ["data.bin", "file"]);
}

#[test]
fn test_nothing_goes_unless_both_sides_have_one_installed_version() {
    covers!("F-PRV-04", "R-PRV-02", "T-PRV-01");
    // Whose manifest reads otherwise, and what in it.
    let cases = [
        ("newer here", false, "\"300\"", "\"301\""),
        ("other depot", false, "\"111\"", "\"112\""),
        ("update here", false, "\"4\"", "\"6\""),
        ("not installed", false, "\"4\"", "\"2\""),
        ("cut short", false, "\"buildid\"", "\"build"),
        ("update there", true, "\"4\"", "\"1030\""),
        ("in use there", true, "\"4\"", "\"68\""),
        ("no depots", true, "InstalledDepots", "Other"),
        ("no build", true, "\"300\"", "\"0\""),
    ];
    for (name, desktop, from, to) in cases {
        let w = World::new();
        w.both("data.bin");
        whiteout(&w.upper.join("pointless"));
        let manifest = if desktop {
            w.manifest_of_desktop()
        } else {
            w.manifest()
        };
        let text = fs::read_to_string(&manifest).unwrap();
        assert!(text.contains(from), "{text}");
        fs::write(&manifest, text.replace(from, to)).unwrap();
        // Both sides alike where the desktop's says too little.
        if name.starts_with("no ") {
            fs::copy(w.manifest_of_desktop(), w.manifest()).unwrap();
        }
        // A manifest that does not parse counts as the older one: purged.
        let purged = name == "cut short";
        let (report, _) = w.run();
        assert_eq!(report.stale_uppers_purged, usize::from(purged), "{name}");
        assert_eq!(report.equal_files_dropped, 0, "{name}");
        if !purged {
            assert_eq!(w.left(), ["data.bin", "pointless"], "{name}");
        }
    }
}

#[test]
fn test_no_link_is_followed_on_either_side() {
    covers!("F-PRV-04");
    let w = World::new();
    let outside = w.s.at("outside");
    put(outside.join("one.pak"), b"levels/one.pak");
    // Links in the upper stay, what they point at too.
    w.theirs("linked/one.pak", b"levels/one.pak");
    symlink(&outside, w.upper.join("linked")).unwrap();
    w.theirs("file", b"levels/one.pak");
    symlink(outside.join("one.pak"), w.upper.join("file")).unwrap();
    // A link in the library shows in the session as a link: the folder
    // of the upper hides it.
    w.own("levels/one.pak", b"levels/one.pak");
    symlink(&outside, w.desktop.join("levels")).unwrap();
    whiteout(&w.upper.join("levels/two.pak"));
    w.own("their file", b"levels/one.pak");
    symlink(outside.join("one.pak"), w.desktop.join("their file")).unwrap();
    let before = (tree(&w.upper), tree(&outside));
    let (report, _) = w.run();
    assert_eq!((tree(&w.upper), tree(&outside)), before);
    assert_eq!(report.equal_files_dropped, 0);

    // The upper's folder of all games made a link: the start goes on, as
    // for any version, and what it points at is left alone.
    let w = World::new();
    w.both("data.bin");
    let common = w.upper.parent().unwrap();
    let elsewhere = w.s.home().join("elsewhere");
    fs::rename(common, &elsewhere).unwrap();
    symlink(&elsewhere, common).unwrap();
    // `Old Game` is retracted through the same upper.
    fs::remove_file(w.s.at(STEAMAPPS).join("appmanifest_1005.acf")).unwrap();
    let before = tree(&elsewhere);
    let (report, _) = w.run();
    assert_eq!(tree(&elsewhere), before);
    assert!(report.overlay_links.is_empty());
}

/// An overlay looks below a mount in the library, the host at what is
/// mounted there.
#[test]
fn test_a_mount_in_the_library_or_the_upper_is_left_alone() {
    covers!("F-PRV-04");
    for desktop in [true, false] {
        for rel in ["", "levels", "levels/one.pak"] {
            let w = World::new();
            w.both("levels/one.pak");
            let side = if desktop { &w.desktop } else { &w.upper };
            // A file is not looked at in the upper: no mount is there.
            if !desktop && rel == "levels/one.pak" {
                continue;
            }
            failpoint::device(&side.join(rel).components().collect::<PathBuf>(), 7);
            let (report, _) = w.run();
            failpoint::disarm();
            assert_eq!(report.equal_files_dropped, 0, "{desktop} {rel:?}");
            assert_eq!(w.left(), ["levels", "levels/one.pak"]);
        }
    }
}

#[test]
fn test_the_time_ends_the_run_and_the_next_start_finishes() {
    covers!("F-PRV-04");
    let w = World::new();
    for rel in ["a", "b", "c", "d/e"] {
        w.both(rel);
    }
    w.own("mod", b"mod");
    let late = |lines: &[String]| lines.iter().any(|l| l.contains("at the next start"));
    let clock = w.s.clock.clone();
    failpoint::set_hook(move |name, _| {
        if name == "upper compare" {
            clock.advance(Duration::from_secs(12));
        }
    });
    let (report, lines) = w.run();
    failpoint::clear_hook();
    assert_eq!(report.equal_files_dropped, 2, "{lines:#?}");
    assert_eq!(w.left(), ["c", "d", "d/e", "mod"]);
    assert!(late(&lines), "{lines:#?}");
    let at_most = "with the desktop's, at most 30 s";
    assert!(lines.iter().any(|l| l.ends_with(at_most)), "{lines:#?}");
    let (report, lines) = w.run();
    assert_eq!(report.equal_files_dropped, 2);
    assert_eq!(w.left(), ["mod"]);
    assert!(!late(&lines), "{lines:#?}");
}

/// The desktop's Steam replaces its file while it is compared.
#[test]
fn test_a_file_the_desktop_replaced_meanwhile_stays() {
    covers!("F-PRV-04");
    let w = World::new();
    let own = w.both("data.bin");
    let theirs = w.desktop.join("data.bin");
    failpoint::set_hook(move |name, path| {
        if name == "upper compare" && path == OsStr::new("data.bin") {
            fs::rename(&theirs, theirs.with_extension("old")).unwrap();
            fs::write(&theirs, b"next.bin").unwrap();
        }
    });
    w.s.idle();
    let report = provision::run(&w.s.ctx(), &sid(), &Lines::default()).unwrap();
    failpoint::clear_hook();
    assert_eq!(report.equal_files_dropped, 0);
    assert_eq!(fs::read(own).unwrap(), b"data.bin");
}

#[test]
fn test_a_file_that_cannot_be_read_or_removed_does_not_fail_the_start() {
    covers!("F-PRV-04");
    let w = World::new();
    let locked = w.both("a/locked");
    w.both("fixed/file");
    w.both("z");
    for dir in [&w.desktop, &w.upper] {
        chmod(&dir.join("a/locked"), 0);
        chmod(&dir.join("fixed"), 0o555);
    }
    let (report, lines) = w.run();
    for dir in [&w.desktop, &w.upper] {
        chmod(&dir.join("fixed"), 0o755);
    }
    assert_eq!(report.equal_files_dropped, 1);
    assert_eq!(w.left(), ["a", "a/locked", "fixed", "fixed/file"]);
    let line = lines.iter().find(|l| l.contains("not removed")).unwrap();
    assert!(line.starts_with("2 file(s)"), "{line}");
    assert!(line.contains(locked.to_str().unwrap()), "{line}");
}

/// The uppers of a sandbox that writes the desktop's libraries are not
/// mounted.
#[test]
fn test_a_sandbox_with_library_rw_keeps_its_upper() {
    covers!("F-PRV-04");
    let w = World::new();
    w.both("data.bin");
    let config = w.s.paths.config_file();
    let mut text = fs::read_to_string(&config).unwrap();
    text.push_str("library_rw = true\n");
    fs::write(&config, text).unwrap();
    let (report, _) = w.run();
    assert_eq!(report.equal_files_dropped, 0);
    assert_eq!(w.left(), ["data.bin"]);
}

/// One game shared by the CLI's `provision` follows the same rule.
#[test]
fn test_one_shared_app_drops_its_equal_files() {
    covers!("F-PRV-02", "F-PRV-04");
    let w = World::new();
    w.both("data.bin");
    w.own("mod", b"mod");
    w.s.idle();
    provision::app(&w.s.ctx(), &sid(), APPID).unwrap();
    w.s.fake.finish();
    assert_eq!(w.left(), ["mod"]);
}
