//! The art copies: decoding, shrinking and the bound of what is kept.

mod common;

use std::cell::RefCell;
use std::fs;
use std::rc::Rc;

use common::{STARTED, Scene};
use podstage_launcher::app::Launcher;
use podstage_launcher::art;
use podstage_sdlui::widgets::Frame;
use podstage_sdlui::{Action, Dir, Next, Router, Screen};

const COLOUR: &[u8] = include_bytes!("fixtures/colour.jpg");
const GRAY: &[u8] = include_bytes!("fixtures/gray.jpg");
const LARGE: &[u8] = include_bytes!("fixtures/large.png");

#[test]
fn a_jpeg_decodes_to_rgba_and_a_broken_one_to_nothing() {
    podstage_testkit::covers!("F-LCH-02");
    let colour = art::decode(COLOUR, art::TILE).expect("jpeg");
    assert_eq!(
        (colour.width, colour.height, colour.rgba.len()),
        (16, 8, 16 * 8 * 4)
    );
    assert!(colour.rgba[0] > 150 && colour.rgba[1] < 90 && colour.rgba[3] == 255);
    let gray = art::decode(GRAY, art::TILE).expect("gray jpeg");
    assert_eq!(gray.rgba.len(), 8 * 8 * 4);
    assert!(art::decode(b"not a picture", art::TILE).is_none());
    assert!(art::decode(&COLOUR[..20], art::TILE).is_none());
}

#[test]
fn a_large_picture_is_shrunk_to_the_drawn_size() {
    podstage_testkit::covers!("F-LCH-02");
    let image = art::decode(LARGE, art::TILE).expect("png");
    assert_eq!((image.width, image.height), (320, 480));
    assert_eq!(image.rgba.len(), 320 * 480 * 4);
    assert_eq!(&image.rgba[..4], &[10, 200, 10, 255]);
}

struct View(Rc<RefCell<Launcher>>);

impl Screen for View {
    fn view(&self, f: &mut Frame) {
        self.0.borrow().view(f);
    }

    fn on(&mut self, _: Action) -> Next {
        Next::Stay
    }
}

#[test]
fn scrolling_many_games_keeps_the_cache_bounded() {
    podstage_testkit::covers!("F-LCH-02");
    let s = Scene::new();
    let ids: Vec<String> = (0..120).map(|i| format!("game-{i:03}")).collect();
    let records: Vec<String> = ids
        .iter()
        .map(|id| {
            format!(
                "{{\"id\":\"{id}\",\"art\":{{\"grid\":\"art/{id}.jpg\",\"hero\":\"art/{id}.jpg\"}}}}"
            )
        })
        .collect();
    s.write(
        ".local/share/podstage/games.json",
        &format!(
            "{{\"started\":{STARTED},\"games\":[{}]}}",
            records.join(",")
        ),
    );
    let art_dir = s.file(".local/share/podstage/art");
    fs::create_dir_all(&art_dir).expect("art");
    for id in &ids {
        fs::write(art_dir.join(format!("{id}.jpg")), COLOUR).expect("art");
    }
    let launcher = Rc::new(RefCell::new(s.launcher()));
    let mut router = Router::new(Box::new(View(launcher.clone())));
    let mut most = 0;
    for step in 0..ids.len() as u64 {
        router.invalidate();
        router.frame(1280.0, step);
        most = most.max(launcher.borrow().art_cached());
        launcher.borrow_mut().on(Action::Move(Dir::Right));
    }
    assert!(most > 1, "art is kept");
    assert!(most <= art::CAP, "{most} pictures kept");
}
