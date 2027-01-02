//! The overlay drawn offscreen over a made-up picture at the reference size
//! and at 1920x1080: the open menu, also with what holds the stream up, the
//! stats chip, the way back over the first pictures, and another device that
//! asks or is there. With `PODSTAGE_UI_SHOTS` set to a folder, each picture
//! is written there as PNG for a look. One test: SDL belongs to the thread
//! that started it.

use podstage_play::events::Event;
use podstage_play::overlay::Hud;
use podstage_play::slow::Cause;
use podstage_play::stats;
use podstage_proto::host::beside::{Beside, Sends, ToClient};
use podstage_sdlui::sdl3;
use podstage_sdlui::widgets::{Frame, Image, color};
use podstage_sdlui::{Action, Cache, Hints, Next, Options, Rect, Screen, Ui};

/// A made-up picture: sky, ground and a sun.
fn picture() -> Image {
    let (w, h) = (320u32, 180u32);
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let (dx, dy) = (x as f32 - 230.0, y as f32 - 70.0);
            let px = if dx.hypot(dy) < 22.0 {
                [250, 210, 120]
            } else if y > 120 {
                [40, 70 + (y - 120) as u8, 60]
            } else {
                [60 + (y / 3) as u8, 90 + (y / 2) as u8, 160]
            };
            rgba.extend([px[0], px[1], px[2], 255]);
        }
    }
    Image {
        width: w,
        height: h,
        rgba: rgba.into(),
    }
}

/// The overlay over the picture, as the stream client draws it.
struct OverPicture(Box<dyn Screen>, Image);

impl Screen for OverPicture {
    fn view(&self, f: &mut Frame) {
        let all = Rect::new(0.0, 0.0, f.width(), f.height());
        f.image(all, &self.1);
        self.0.view(f);
    }

    fn on(&mut self, a: Action) -> Next {
        self.0.on(a)
    }

    fn hints(&self) -> Option<Hints> {
        self.0.hints()
    }
}

/// What the host said about another device before the picture.
#[derive(Clone, Copy, PartialEq)]
enum Other {
    Nobody,
    Asks,
    There,
    /// There to watch, and asks for the pads.
    Both,
}

fn hud(lang: &str, open: bool, other: Other) -> Hud {
    let hud = Hud::new(lang, "stream-a", true);
    let figures = Event::Stats {
        fps: 60.0,
        decode_ms: 2.4,
        rtt_ms: 4,
        loss_pct: 0.0,
    };
    hud.set_line(stats::line(lang, &figures, None));
    // As long as a name is shown.
    let (name, sends) = (
        "The tablet by the window in the kitchen".to_owned(),
        Sends::Pads,
    );
    match other {
        Other::Nobody => {}
        Other::Asks => {
            hud.hears(ToClient::Ask { id: 1, name, sends }, 0);
        }
        Other::There => {
            hud.hears(ToClient::Beside(Some(Beside { name, sends })), 0);
        }
        Other::Both => {
            let watches = Beside {
                name: name.clone(),
                sends: Sends::Watch,
            };
            hud.hears(ToClient::Beside(Some(watches)), 0);
            hud.hears(ToClient::Ask { id: 1, name, sends }, 0);
        }
    }
    if open {
        hud.open();
    }
    hud
}

#[test]
fn the_overlay_draws_at_both_sizes() {
    let out = std::env::var_os("PODSTAGE_UI_SHOTS").map(std::path::PathBuf::from);
    if let Some(dir) = &out {
        std::fs::create_dir_all(dir).expect("shot folder");
    }
    for (width, height) in [(1280, 800), (1920, 1080)] {
        let steam = Some("l4+r4:hold=1500");
        for (name, lang, open, tip, steam, other) in [
            ("overlay-menu", "en", true, false, None, Other::Nobody),
            ("overlay-slow", "en", true, false, None, Other::Nobody),
            ("overlay-stats", "en", false, false, None, Other::Nobody),
            ("overlay-tip", "en", false, true, None, Other::Nobody),
            ("overlay-tip-steam", "en", false, true, steam, Other::Nobody),
            ("overlay-ask", "en", false, false, None, Other::Asks),
            ("overlay-ask-de", "de", false, false, None, Other::Asks),
            ("overlay-ask-menu", "en", true, false, None, Other::Asks),
            ("overlay-ask-menu-de", "de", true, false, None, Other::Asks),
            ("overlay-there", "en", false, false, None, Other::There),
            ("overlay-there-de", "de", false, false, None, Other::There),
            ("overlay-there-menu", "en", true, false, None, Other::There),
            (
                "overlay-there-menu-de",
                "de",
                true,
                false,
                None,
                Other::There,
            ),
            ("overlay-slow-both", "en", true, false, None, Other::Both),
            ("overlay-slow-both-de", "de", true, false, None, Other::Both),
        ] {
            podstage_sdlui::headless();
            let options = Options {
                title: "shots".into(),
                width,
                height,
                fullscreen: false,
            };
            let steam = steam.map(|s| s.parse().expect("a choice"));
            let hud = hud(lang, open, other).with_steam(steam);
            hud.set_slow(name.contains("slow").then_some(Cause::Pc));
            let screen = OverPicture(hud.screen(), picture());
            let mut ui = Ui::new(options, Box::new(screen)).expect("window");
            let creator = ui.textures();
            let mut cache = Cache::new(&creator).expect("cache");
            if tip {
                assert!(hud.pictured(true, sdl3::timer::ticks()));
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
            let shot = ui.shot(&mut cache).expect("shot");
            // The capsule's end left of the text, in the middle of the foot.
            let foot = (0..width).any(|x| shot.pixel(x, height * 736 / 800) == color::SURFACE);
            assert_eq!(foot, tip, "{name}");
            // The mark at the right end of the first line.
            let y = height * 32 / 800;
            let marked = (width * 3 / 4..width).any(|x| shot.pixel(x, y) == color::SURFACE);
            assert_eq!(marked, other == Other::There && !open, "{name}");
            // Open, the scrim darkens the picture's sky in the corner.
            let corner = shot.pixel(width - 4, 4);
            assert_eq!(corner.2 < 100, open, "{name}: {corner:?}");
            if let Some(dir) = &out {
                let file = dir.join(format!("play-{name}-{width}x{height}.png"));
                std::fs::write(file, shot.png().expect("png")).expect("write");
            }
        }
    }
}
