//! What the page adds in a desktop browser: the measured rate, fullscreen,
//! the keys a browser keeps, the first hint.

use podstage_testkit::browser::present;
use podstage_testkit::covers;

use super::{data, drive, dump};

#[test]
fn the_rate_is_measured_from_the_animation_frames() {
    if !present() {
        return;
    }
    covers!("F-BRS-13");
    // `frames(gaps)` plays the distances over and over; none: no frame comes.
    let dom = dump(
        r#"
const frames = (gaps) => {
  let now = 1000, n = 0;
  window.requestAnimationFrame = (step) => {
    if (gaps.length) setTimeout(() => step(now += gaps[n++ % gaps.length]), 0);
  };
};
import("./mode.js").then(async ({ measuredRate, streamFps }) => {
  const rates = [];
  for (const gaps of [
    [1000 / 60], [1000 / 144], [1000 / 59.94], [1000 / 240], [1000 / 480],
    // Frames the browser left out, and stamps rounded to a millisecond.
    [1000 / 144, 1000 / 144, 1000 / 144, 2000 / 144], [7, 7, 7, 7, 7, 7, 7, 7, 7, 6],
    [500], [],
  ]) {
    frames(gaps);
    const hz = await measuredRate(200);
    rates.push(`${hz === null ? "null" : Math.round(hz)}/${streamFps(hz)}`);
  }
  document.documentElement.dataset.rates = rates.join(" ");
});
"#
        .to_owned(),
    );
    assert_eq!(
        data(&dom, "rates"),
        "60/60 144/144 60/60 240/240 480/240 144/144 145/145 null/60 null/60",
        "{dom}"
    );
}

const DESK: &str = r#"
  const { desk } = await import("./desk.js");
  let full = null;
  Object.defineProperty(document, "fullscreenElement", { get: () => full });
  const change = (to) => { full = to; document.dispatchEvent(new Event("fullscreenchange")); };
  player.root.requestFullscreen = async () => { change(player.root); };
  document.exitFullscreen = async () => { change(null); };
  const keys = [];
  Object.defineProperty(navigator, "keyboard", { value: window.noLock ? undefined : {
    lock: async () => { keys.push("lock"); }, unlock: () => { keys.push("unlock"); } } });
  desk(player);
  player.bindInput();
  const button = player.bar.querySelector("[data-act=fullscreen]");
  const note = () => player.bar.querySelector(".stream-note").textContent;
  const said = [];
  const look = () => said.push(`${button.textContent}|${note()}`);
"#;

#[test]
fn fullscreen_locks_the_keyboard_and_says_what_the_browser_keeps() {
    if !present() {
        return;
    }
    covers!("F-BRS-13");
    let steps = r#"
  look(); button.click(); await tick(); look();
  document.dispatchEvent(new KeyboardEvent("keydown",
    { code: "KeyX", ctrlKey: true, altKey: true, shiftKey: true }));
  await tick(); look();
  root.dataset.said = said.join('~');
  root.dataset.keys = keys.join(" ");
"#;
    let dom = drive("en", &format!("{DESK}{steps}"));
    let only = "Fullscreen|Esc, Alt+Tab and Ctrl+W go to the stream in fullscreen only.";
    assert_eq!(
        data(&dom, "said"),
        format!("{only}~Leave fullscreen|Hold Esc to leave fullscreen.~{only}"),
        "{dom}"
    );
    assert_eq!(data(&dom, "keys"), "lock unlock");
    // Firefox has no keyboard lock.
    let dom = drive("en", &format!("window.noLock = true;{DESK}{steps}"));
    let kept = "Fullscreen|Esc, Alt+Tab and Ctrl+W stay with the browser.";
    assert_eq!(
        data(&dom, "said"),
        format!("{kept}~Leave fullscreen|Esc leaves fullscreen.~{kept}"),
        "{dom}"
    );
    assert_eq!(data(&dom, "keys"), "");
}

#[test]
fn the_first_click_ends_the_hint_and_a_closed_tab_asks() {
    if !present() {
        return;
    }
    covers!("F-BRS-13");
    let dom = drive(
        "en",
        &format!(
            r#"{DESK}
  const hint = () => player.root.querySelector(".stream-hint");
  const asks = () => {{ const e = new Event("beforeunload", {{ cancelable: true }});
    window.dispatchEvent(e); return e.defaultPrevented; }};
  player.sendInput = () => {{}};
  said.push(hint().textContent.slice(0, 41), asks());
  player.view.dispatchEvent(new PointerEvent("pointerdown", {{ pointerType: "pen" }}));
  said.push(hint().hidden);
  player.disconnect();
  said.push(asks());
  root.dataset.said = said.join('~');
"#
        ),
    );
    assert_eq!(
        data(&dom, "said"),
        "Click the picture for sound and the mouse~true~true~false",
        "{dom}"
    );
}

#[test]
fn a_picture_taller_than_the_window_is_shown_whole() {
    if !present() {
        return;
    }
    covers!("F-BRS-13");
    // The stream has the screen's mode, the tab less height than that.
    let dom = drive(
        "en",
        r#"
  const tall = document.createElement("canvas");
  [tall.width, tall.height] = [200, 1600];
  tall.getContext("2d").fillRect(0, 0, 200, 1600);
  const shown = new Promise((resolve) => player.view.addEventListener("loadedmetadata", resolve));
  player.view.srcObject = tall.captureStream(30);
  await shown;
  await tick();
  const [view, win] = [player.view.getBoundingClientRect(), player.root.getBoundingClientRect()];
  root.dataset.size = `${player.view.videoHeight} ${view.height === win.height} ${view.top}`;
"#,
    );
    assert_eq!(data(&dom, "size"), "1600 true 0", "{dom}");
}
