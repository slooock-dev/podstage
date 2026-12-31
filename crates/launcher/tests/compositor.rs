//! The launcher in the streamer's compositor. A test program of its own: it
//! changes the name of the process.

use std::fs;

use podstage_launcher::compositor::video_driver;

#[test]
fn the_launcher_takes_the_name_its_app_id_needs() {
    podstage_testkit::covers!("F-LCH-01");
    assert_eq!(video_driver(), "wayland,x11");
    let name = fs::read_to_string("/proc/self/comm").expect("comm");
    assert_eq!(name, "reaper\n");
}
