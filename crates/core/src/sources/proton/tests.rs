use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use super::{mapped_tool, read_build};
use crate::paths::steam_home;

fn config(tool: &str) -> String {
    format!(
        "\"InstallConfigStore\" {{ \"Software\" {{ \"Valve\" {{ \"Steam\" {{ \
         \"CompatToolMapping\" {{ \"480\" {{ \"name\" \"{tool}\" }} }} }} }} }} }}"
    )
}

fn fifo(path: &Path) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    rustix::fs::mkfifoat(
        rustix::fs::CWD,
        path,
        rustix::fs::Mode::from_raw_mode(0o600),
    )
    .unwrap();
}

/// `f` on a thread; None when it has not returned within 20 s.
fn bounded<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let _ = tx.send(f());
    });
    rx.recv_timeout(Duration::from_secs(20)).ok()
}

fn build(base: &Path, rel: &str) -> String {
    read_build(base, Path::new(rel))
}

/// The sandbox's tool mapping and a tool's build, read below the HOME
/// or upper the host computed: a link at the config folder, at a
/// folder on the way or at the `version` file reads nothing outside;
/// a fifo holds nothing.
#[test]
fn test_mapping_and_build_read_nothing_through_a_planted_link() {
    podstage_testkit::covers!("F-PRV-10", "R-GAM-09");
    let dir = tempfile::Builder::new()
        .prefix("proton-")
        .tempdir()
        .unwrap();
    let root = dir.path().canonicalize().unwrap();
    let (home, outside) = (root.join("home"), root.join("outside"));
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("config.vdf"), config("GE-Outside")).unwrap();
    fs::write(outside.join("version"), "outside-build\n").unwrap();
    fs::create_dir_all(outside.join("Game")).unwrap();
    fs::write(outside.join("Game/version"), "outside-build\n").unwrap();

    // The mapping: a real file reads, a link at its folder or a fifo
    // at its name does not.
    let file = home.join(steam_home::CONFIG);
    let folder = file.parent().unwrap().to_path_buf();
    fs::create_dir_all(&folder).unwrap();
    fs::write(&file, config("GE-Own")).unwrap();
    assert_eq!(mapped_tool(&home, 480).unwrap(), "GE-Own");
    fs::remove_dir_all(&folder).unwrap();
    symlink(&outside, &folder).unwrap();
    let got = mapped_tool(&home, 480);
    assert!(!got.as_ref().is_ok_and(|t| t == "GE-Outside"), "{got:?}");
    fs::remove_file(&folder).unwrap();
    fifo(&file);
    let at = home.clone();
    let got = bounded(move || mapped_tool(&at, 480)).expect("a fifo held the read");
    assert!(got.is_err(), "{got:?}");

    // The build: a real file reads; a link on the way, at the file, or
    // a fifo reads as no build.
    let upper = root.join("upper");
    fs::create_dir_all(upper.join("common/Real")).unwrap();
    fs::write(upper.join("common/Real/version"), "1700000000 proton-9\n").unwrap();
    assert_eq!(build(&upper, "common/Real"), "1700000000 proton-9");
    symlink(&outside, upper.join("common/Linked")).unwrap();
    assert_eq!(build(&upper, "common/Linked/Game"), "");
    fs::create_dir_all(upper.join("common/File")).unwrap();
    symlink(outside.join("version"), upper.join("common/File/version")).unwrap();
    assert_eq!(build(&upper, "common/File"), "");
    fifo(&upper.join("common/Fifo/version"));
    let at = upper.clone();
    let got = bounded(move || build(&at, "common/Fifo")).expect("a fifo held the read");
    assert_eq!(got, "");
}

/// The build a sandbox runs of a Proton in the host's own Steam library is
/// its overlay's, with `library_rw` too: that folder is an overlay there.
/// Of a desktop library it is the library's then.
#[test]
fn test_the_build_of_a_shared_proton_is_the_overlays() {
    podstage_testkit::covers!("F-PRV-10", "F-PRV-12");
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let ctx = crate::run::Ctx::system(crate::paths::Paths::under(&root));
    let home = ctx.paths.data_dir.join("homes/stream-a");
    let desktop = ctx
        .paths
        .home
        .as_ref()
        .unwrap()
        .join(".local/share/Steam/steamapps");
    let shared = ctx.paths.default_steam_library();
    crate::steam::shared::ready(&ctx, &shared).unwrap();
    for (steamapps, appid, name) in [
        (&desktop, "3001", "Proton 8.0"),
        (&shared.join("steamapps"), "3002", "Proton 9.0"),
    ] {
        podstage_testkit::put(
            steamapps.join(format!("appmanifest_{appid}.acf")),
            format!(
                "\"AppState\" {{ \"appid\" \"{appid}\" \"name\" \"{name}\" \
                 \"StateFlags\" \"4\" \"installdir\" \"{name}\" }}"
            ),
        );
        podstage_testkit::put(
            steamapps.join("common").join(name).join("version"),
            "1 library\n",
        );
        let upper = crate::sandbox::overlay::dirs(&ctx, &home, steamapps).upper;
        podstage_testkit::put(upper.join("common").join(name).join("version"), "2 upper\n");
    }
    let mut sc = crate::config::SandboxConfig::new(podstage_testkit::sid("stream-a"), 47989);
    let build = |sc: &_, tool| super::tool_build(&ctx, sc, &home, tool).unwrap();
    assert_eq!(build(&sc, "proton_8"), "2 upper");
    assert_eq!(build(&sc, "proton_9"), "2 upper");
    sc.library_rw = true;
    assert_eq!(build(&sc, "proton_8"), "1 library");
    assert_eq!(build(&sc, "proton_9"), "2 upper");
}
