//! What a session can plant where the facts are read: the sandbox HOME
//! (loginusers.vdf) and, under `library_rw`, the desktop's libraries
//! (manifests, the library list). A link there reads nothing outside, a
//! fifo never holds the read.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use podstage_core::steam::libraries;
use podstage_core::steam::login;
use podstage_testkit::covers;

use super::steam_fixture::{Fixture, ID_A, login_file, loginusers, user, write};
use super::{install, library_folders, manifest, names};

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

/// The sandbox Steam's `config` made a link to a folder with another
/// Steam's accounts: none of them is read as the sandbox's.
#[test]
fn test_link_at_the_login_folder_reads_no_account() {
    covers!("F-SBX-12");
    let fx = Fixture::new();
    let home = fx.home();
    let elsewhere = fx.root().join("elsewhere");
    write(
        &elsewhere.join("loginusers.vdf"),
        &loginusers(&[user(ID_A, "alice_example", true)]),
    );
    let folder = login_file(&home).parent().unwrap().to_path_buf();
    fs::create_dir_all(folder.parent().unwrap()).unwrap();
    symlink(&elsewhere, &folder).unwrap();
    let got = login::accounts(&home);
    assert!(!got.as_ref().is_ok_and(|a| !a.is_empty()), "{got:?}");
}

/// A fifo at `loginusers.vdf`: the read does not wait on it.
#[test]
fn test_fifo_at_loginusers_holds_no_read() {
    covers!("F-SBX-12");
    let fx = Fixture::new();
    let home = fx.home();
    fifo(&login_file(&home));
    let got = bounded(move || login::accounts(&home)).expect("a fifo held the read");
    assert!(got.is_err(), "{got:?}");
}

/// A manifest of a desktop library made a link to a manifest elsewhere,
/// and one made a fifo: neither is read as an installed app, the fifo
/// holds nothing, both are named unreadable.
#[test]
fn test_links_and_fifos_at_library_manifests_read_nothing() {
    covers!("F-PRV-11", "F-SBX-08");
    let fx = Fixture::new();
    let steam = fx.steam();
    install(&steam, "10", "Example Game", "ExampleGame");
    let elsewhere = fx.root().join("elsewhere");
    write(
        &elsewhere.join("appmanifest_20.acf"),
        &manifest("20", "Demo Racer", "DemoRacer"),
    );
    fs::create_dir_all(steam.join("steamapps/common/DemoRacer")).unwrap();
    let linked = steam.join("steamapps/appmanifest_20.acf");
    symlink(elsewhere.join("appmanifest_20.acf"), &linked).unwrap();
    let piped = steam.join("steamapps/appmanifest_30.acf");
    fifo(&piped);
    let ctx = fx.ctx();
    let libs = bounded(move || libraries::host(&ctx).unwrap()).expect("a fifo held the read");
    assert_eq!(names(&libs), ["Example Game"]);
    let mut bad: Vec<&Path> = libs.unreadable.iter().map(|u| u.path.as_path()).collect();
    bad.sort();
    assert_eq!(bad, [linked.as_path(), piped.as_path()]);
}

/// The library list made a link to a list elsewhere that names another
/// library: that library is not read.
#[test]
fn test_link_at_the_library_list_adds_no_library() {
    covers!("F-PRV-11", "F-SBX-08");
    let fx = Fixture::new();
    let steam = fx.steam();
    install(&steam, "10", "Example Game", "ExampleGame");
    let other = fx.root().join("games-disk");
    install(&other, "20", "Demo Racer", "DemoRacer");
    let elsewhere = fx.root().join("elsewhere/libraryfolders.vdf");
    write(&elsewhere, &library_folders(&[&other]));
    symlink(&elsewhere, steam.join("steamapps/libraryfolders.vdf")).unwrap();
    let libs = libraries::host(&fx.ctx()).unwrap();
    assert_eq!(names(&libs), ["Example Game"]);
}
