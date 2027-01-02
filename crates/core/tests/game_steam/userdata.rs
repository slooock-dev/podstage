//! The sync beside its recordings: an account folder that cannot be listed
//! (R-GAM-20) and the launch options of a shortcut.

use std::fs;

use podstage_core::games::shortcuts;
use podstage_testkit::{Chmod, covers};

use super::shortcuts::{USER, fresh, refs};

#[test]
fn test_a_userdata_folder_that_does_not_list_is_not_no_login() {
    covers!("R-GAM-20");
    let (s, games) = fresh();
    let userdata = s.at("sessions/stream-a/.local/share/Steam/userdata");
    let shortcuts_file = s.at(USER).join("shortcuts.vdf");
    let before = fs::read(&shortcuts_file).ok();
    let closed = Chmod::set(&userdata, 0o000);
    let got = shortcuts::sync(&s.ctx(), &s.home(), &refs(&games), &Default::default());
    drop(closed);
    let got = got.unwrap();
    assert!(got.skipped.starts_with("cannot read "), "{}", got.skipped);
    assert_eq!(fs::read(&shortcuts_file).ok(), before);
}

#[test]
fn test_launch_options_call_the_stub() {
    covers!("T-GAM-03");
    let (_s, games) = fresh();
    assert_eq!(
        shortcuts::launch_options(&games[0]),
        "'/home/player/.local/share/podstage/launchers/example-game.sh' -- %command% -windowed"
    );
    assert_eq!(shortcuts::launch_options(&games[1]), "");
    assert_eq!(shortcuts::launch_options(&games[2]), "");
}
