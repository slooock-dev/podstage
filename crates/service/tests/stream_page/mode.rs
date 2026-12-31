//! The rate and buffers the stream page asks for.

use podstage_testkit::browser::present;
use podstage_testkit::covers;

use super::{data, drive, dump, page_after, ticket};

#[test]
fn the_rate_of_the_display_is_the_streams_within_the_page_modes() {
    if !present() {
        return;
    }
    covers!("F-BRS-08");
    let dom = dump(
        r#"
import("./mode.js").then(({ streamFps, bitrateKbps }) => {
  const rates = ["24", "60", "90", "119.88", "120", "144", "480", null, "", "0", "-60", "nonsense", "Infinity"];
  document.documentElement.dataset.fps = rates.map(streamFps).join(" ");
  document.documentElement.dataset.kbps = [24, 60, 120]
    .map((fps) => bitrateKbps({ width: 1920, height: 1080, fps })).join(" ");
});
"#
        .to_owned(),
    );
    assert_eq!(
        data(&dom, "fps"),
        "24 60 90 120 120 144 240 60 60 60 60 60 60",
        "{dom}"
    );
    // Above 60 fps by the square root, the rule of the host's default bitrate.
    assert_eq!(data(&dom, "kbps"), "8027 20067 28379", "{dom}");
}

#[test]
fn the_page_asks_for_the_rate_the_app_names() {
    if !present() {
        return;
    }
    covers!("F-BRS-08", "F-AND-02");
    let asked = |query: &str| {
        let preset = format!("history.replaceState(null, \"\", \"{query}\");");
        let dom = page_after(&preset, "en", &ticket(), r#"[5, "stop"]"#);
        data(&dom, "start").replace("&quot;", "\"")
    };
    let start = asked("?hz=119.88");
    assert!(start.contains("\"fps\":120,"), "{start}");
    assert!(asked("?").contains("\"fps\":60,"));
}

#[test]
fn the_datagram_buffer_is_set_by_the_name_the_webview_knows() {
    if !present() {
        return;
    }
    covers!("F-BRS-08");
    let buffers = |preset: &str| {
        let dom = page_after(preset, "en", &ticket(), r#"[5, "stop"]"#);
        data(&dom, "buffers").to_owned()
    };
    assert_eq!(buffers("window.newBufferName = true;"), "4096 undefined");
    assert_eq!(buffers(""), "undefined 4096");
}

#[test]
fn a_wait_for_a_key_frame_drops_the_frames_that_stopped_growing() {
    if !present() {
        return;
    }
    covers!("F-BRS-09");
    let body = r#"
  player.requestKeyFrame = () => {};
  player.frames.set(1, { last: performance.now() - 1500 });
  player.frames.set(2, { last: performance.now() });
  player.checkLoss();
  root.dataset.kept = [...player.frames.keys()].join(",");
"#;
    let dom = drive("en", body);
    assert_eq!(data(&dom, "kept"), "2", "{dom}");
}
