//! What a session can plant in the sandbox HOME, and the host library it
//! writes under `library_rw`: links and fifos where provisioning reads,
//! lists, links or removes. Nothing outside the place is read, written or
//! removed, and a fifo never holds the run.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use podstage_core::error::Result;
use podstage_core::sandbox::provision;
use podstage_testkit::covers;

use super::scene::{HOST_STEAM, Lines, SANDBOX_CFG, STEAMAPPS, Scene, sid};

/// The `fresh` case, configured and idle.
fn fresh() -> Scene {
    let s = Scene::planted(&super::scene::golden("provision").join("fresh"));
    s.config(&[], "");
    s.idle();
    s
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

/// `provision::run` of `s` on a thread; None when it has not returned
/// within 20 s (a fifo holds it).
fn run_bounded(s: &Scene) -> Option<Result<provision::Report>> {
    let ctx = s.ctx();
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let _ = tx.send(provision::run(&ctx, &sid(), &Lines::default()));
    });
    rx.recv_timeout(Duration::from_secs(20)).ok()
}

fn kind(path: &Path) -> &'static str {
    use std::os::unix::fs::FileTypeExt;
    match fs::symlink_metadata(path).map(|m| m.file_type()) {
        Err(_) => "absent",
        Ok(t) if t.is_symlink() => "link",
        Ok(t) if t.is_dir() => "dir",
        Ok(t) if t.is_file() => "file",
        Ok(t) if t.is_fifo() => "fifo",
        Ok(_) => "other",
    }
}

/// A fifo where the sandbox's manifest of a shared game lies is no
/// manifest of its own: the copy replaces it, nothing waits on it.
#[test]
fn test_fifo_at_the_sandbox_manifest_is_replaced_by_the_copy() {
    covers!("F-PRV-03", "R-PRV-02");
    let s = fresh();
    let manifest = s.at(STEAMAPPS).join("appmanifest_1002.acf");
    fifo(&manifest);
    let report = run_bounded(&s).expect("a fifo held the run").unwrap();
    s.fake.finish();
    assert!(
        report.games.contains(&"Demo Racer".to_owned()),
        "{report:?}"
    );
    assert_eq!(kind(&manifest), "file");
    assert_eq!(
        fs::read(&manifest).unwrap(),
        fs::read(s.at("lib-a/steamapps/appmanifest_1002.acf")).unwrap()
    );
}

/// A fifo named like a manifest of an app the desktop lacks: the
/// retraction does not wait on it and keeps it.
#[test]
fn test_fifo_named_like_a_manifest_holds_no_retraction() {
    covers!("F-PRV-05", "R-PRV-04");
    let s = fresh();
    let manifest = s.at(STEAMAPPS).join("appmanifest_999.acf");
    fifo(&manifest);
    let report = run_bounded(&s).expect("a fifo held the run").unwrap();
    s.fake.finish();
    assert!(report.retracted.is_empty(), "{report:?}");
    assert_eq!(kind(&manifest), "fifo");
}

/// A fifo at the manifest of a staged download: the download counts as
/// live, its staging stays, nothing waits.
#[test]
fn test_fifo_at_a_staged_download_manifest_keeps_the_staging() {
    covers!("F-PRV-06", "R-PRV-05");
    let s = fresh();
    let staged = s.at(STEAMAPPS).join("downloading/555");
    fs::create_dir_all(&staged).unwrap();
    fifo(&s.at(STEAMAPPS).join("appmanifest_555.acf"));
    let report = run_bounded(&s).expect("a fifo held the run").unwrap();
    s.fake.finish();
    assert_eq!(report.orphan_downloads_purged, 0);
    assert_eq!(kind(&staged), "dir");
}

/// `downloading` made a link to another folder: the orphan purge never
/// lists or empties the folder it points at; the run refuses.
#[test]
fn test_link_at_downloading_empties_nothing_it_points_at() {
    covers!("F-PRV-06", "R-PRV-05");
    let s = fresh();
    let keep = s.home().join("keep/777");
    fs::create_dir_all(keep.join("chunk")).unwrap();
    fs::write(keep.join("chunk/data"), "data").unwrap();
    symlink(s.home().join("keep"), s.at(STEAMAPPS).join("downloading")).unwrap();
    let got = run_bounded(&s).expect("the run returns");
    assert!(got.is_err(), "{got:?}");
    assert_eq!(fs::read(keep.join("chunk/data")).unwrap(), b"data");
}

/// The sandbox's `compatibilitytools.d` made a link to another folder: no
/// tool link is made in the folder it points at; the run refuses.
#[test]
fn test_link_at_the_tools_folder_links_nothing_into_its_target() {
    covers!("F-PRV-07", "R-PRV-06");
    let s = fresh();
    let elsewhere = s.home().join("elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();
    symlink(
        &elsewhere,
        s.home().join(".local/share/Steam/compatibilitytools.d"),
    )
    .unwrap();
    let got = run_bounded(&s).expect("the run returns");
    assert!(got.is_err(), "{got:?}");
    assert_eq!(fs::read_dir(&elsewhere).unwrap().count(), 0);
}

/// `steamapps/common` made a link to another folder: no game link is made
/// in the folder it points at; the run refuses.
#[test]
fn test_link_at_common_links_nothing_into_its_target() {
    covers!("F-PRV-03", "R-PRV-03");
    let s = fresh();
    let elsewhere = s.home().join("elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();
    symlink(&elsewhere, s.at(STEAMAPPS).join("common")).unwrap();
    let got = run_bounded(&s).expect("the run returns");
    assert!(got.is_err(), "{got:?}");
    assert_eq!(fs::read_dir(&elsewhere).unwrap().count(), 0);
}

/// A fifo at a manifest in the desktop's library (a session writes it
/// under `library_rw`): the desktop's library read does not wait on it.
#[test]
fn test_fifo_in_a_host_library_holds_no_read() {
    covers!("F-PRV-01", "R-PRV-09");
    let s = fresh();
    fifo(&s.at(HOST_STEAM).join("steamapps/appmanifest_4242.acf"));
    let report = run_bounded(&s).expect("a fifo held the run").unwrap();
    s.fake.finish();
    assert!(
        report.games.contains(&"Example Game".to_owned()),
        "{report:?}"
    );
}

/// The sandbox Steam's `config` made a link to a folder holding a
/// `config.vdf`: the compat mirror and default neither rewrite that file
/// nor write beside it.
#[test]
fn test_link_at_the_config_folder_writes_nothing_into_its_target() {
    covers!("F-PRV-08", "F-PRV-09");
    let s = fresh();
    let config = s.at(SANDBOX_CFG);
    let original = fs::read(&config).unwrap();
    let elsewhere = s.home().join("elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();
    fs::write(elsewhere.join("config.vdf"), &original).unwrap();
    let folder = config.parent().unwrap();
    fs::remove_dir_all(folder).unwrap();
    symlink(&elsewhere, folder).unwrap();
    let got = run_bounded(&s).expect("the run returns");
    assert_eq!(
        fs::read(elsewhere.join("config.vdf")).unwrap(),
        original,
        "{got:?}"
    );
    assert_eq!(fs::read_dir(&elsewhere).unwrap().count(), 1);
    assert_eq!(kind(folder), "link");
}

/// A fifo at the sandbox Steam's `config.vdf`: the compat mirror never
/// waits on it and refuses the run.
#[test]
fn test_fifo_at_the_sandbox_config_holds_no_mirror() {
    covers!("F-PRV-08", "F-PRV-09");
    let s = fresh();
    let config = s.at(SANDBOX_CFG);
    let _ = fs::remove_file(&config);
    fifo(&config);
    let got = run_bounded(&s).expect("a fifo held the run");
    assert!(got.is_err(), "{got:?}");
    assert_eq!(kind(&config), "fifo");
}

/// An overlay upper's `common` made a link to another folder: the stale
/// purge removes nothing in the folder it points at.
#[test]
fn test_link_at_an_upper_common_removes_nothing_outside() {
    covers!("F-PRV-02", "F-PRV-04");
    let s = Scene::planted(&super::scene::golden("provision").join("shared-earlier"));
    s.config(&[], "");
    let common = s.place("/fix/data/overlays/fd32c05bbb65/lib-a-f6136cc4af/upper/common");
    let elsewhere = s.home().join("elsewhere");
    fs::rename(&common, &elsewhere).unwrap();
    symlink(&elsewhere, &common).unwrap();
    assert!(elsewhere.join("Demo Racer").exists());
    s.idle();
    let ctx = s.ctx();
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let _ = tx.send(provision::app(&ctx, &sid(), 1002));
    });
    let got = rx
        .recv_timeout(Duration::from_secs(20))
        .expect("the run returns");
    assert!(elsewhere.join("Demo Racer").exists(), "{got:?}");
    assert_eq!(kind(&common), "link");
}
