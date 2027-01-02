//! Every widget drawn by SDL on its offscreen driver. One test: SDL belongs
//! to the thread that started it.

use podstage_sdlui::chrome::{Dialog, Header, Link};
use podstage_sdlui::widgets::{self, Align, Frame, Image, Part, Progress, Text, TextField, color};
use podstage_sdlui::{
    Action, Art, Bind, CODE_ROWS, Cache, Grid, Hints, List, Next, Options, Picker, Pill, Rect,
    Screen, Status, Tile, Ui,
};

struct All(Image);

impl Screen for All {
    fn view(&self, f: &mut Frame) {
        f.text(
            Rect::new(0.0, 0.0, 600.0, 48.0),
            &Text::title("A title that is far too long for its box, so it is cut off here"),
        );
        f.text(
            Rect::new(0.0, 48.0, 300.0, 100.0),
            &Text::new("Wrapped text of two lines at this width").wrapped(),
        );
        f.button(
            Rect::new(700.0, 0.0, 200.0, 64.0),
            0,
            &widgets::Button::new("Start").focused(true),
        );
        f.hold_button(Rect::new(700.0, 80.0, 200.0, 64.0), "Stop");
        let field = TextField::new("Host address", "192.0.2.10").focused(true);
        assert!(f.text_field(Rect::new(920.0, 0.0, 340.0, 0.0), Some(70), &field) > 56.0);
        let typing = TextField::new("", "")
            .placeholder("Type an address")
            .caret();
        assert_eq!(
            f.text_field(Rect::new(1020.0, 200.0, 240.0, 0.0), None, &typing),
            56.0
        );
        let tiles = [
            Tile::new("example-game").image(self.0.clone()),
            Tile::new("stream-b")
                .pill(Pill::new("starting", Status::Starting))
                .dimmed(true),
            Tile::new("New sandbox").add(),
        ];
        f.grid(
            Rect::new(0.0, 160.0, 600.0, 200.0),
            &[10, 11, 12],
            &Grid::new(3, 4),
            &tiles,
        );
        f.list(
            Rect::new(700.0, 160.0, 300.0, 200.0),
            20,
            &List::new(2),
            &["One".to_owned(), "Two".to_owned()],
        );
        f.picker(
            Rect::new(0.0, 400.0, 900.0, 220.0),
            30,
            &Picker::new(CODE_ROWS),
        );
        f.progress(Rect::new(0.0, 700.0, 400.0, 16.0), &Progress::Done(0.5));
        f.progress(Rect::new(0.0, 730.0, 400.0, 16.0), &Progress::Busy);
        f.image(Rect::new(1100.0, 600.0, 100.0, 100.0), &self.0);
        f.image_round(Rect::new(1100.0, 480.0, 100.0, 100.0), 12.0, &self.0);
        f.triangle(
            [(1000.0, 600.0), (1060.0, 600.0), (1030.0, 650.0)],
            color::SUCCESS,
        );
        f.circle(980.0, 700.0, 20.0, color::WARNING.alpha(0.5));
        f.spinner(1040.0, 700.0, 20.0);
        assert!(f.step_dots(700.0, 380.0, 4, 1) > 0.0);
        f.notice(700.0, 400.0, 300.0, "Something went wrong.", color::DANGER);
        f.placeholder(Rect::new(450.0, 640.0, 160.0, 90.0), 12.0, "stream-a");
        let art = Art {
            name: "Example Game".into(),
            dot: Some(color::SUCCESS),
            ..Art::default()
        };
        f.art_tile(Rect::new(620.0, 560.0, 120.0, 180.0), 40, true, &art);
        let parts = vec![
            Part::Flex(Text::new("A name far too long for the row it sits in")),
            Part::Gap(8.0),
            Part::Pill {
                text: Text::caption("ready"),
                tint: color::SURFACE,
                dot: Some(color::ACCENT.into()),
            },
        ];
        f.inline(Rect::new(700.0, 470.0, 260.0, 40.0), Align::Left, parts);
        f.header(&Header {
            title: "podstage",
            host: Some(("podstage", Link::Up)),
            menu: Some((50, "Menu", false)),
            to: Some((51, "Games", false)),
            act: Some((52, "Update all (12)", false)),
            also: Some((53, "Install a game", false)),
        });
        let hints = Hints::new("en")
            .on(Bind::Confirm, "Open")
            .on(Bind::Hold, "End session")
            .note("A note");
        f.hint_bar(&hints);
        f.scrim();
        let lines = [("A sentence.".to_owned(), color::TEXT)];
        let buttons = [widgets::Button::new("Go").primary().focused(true)];
        f.dialog(&Dialog {
            title: "stream-a",
            caption: "60 fps",
            lines: &lines,
            picture: Some(&self.0),
            buttons: &buttons,
            first: 60,
            hold: Some("End session"),
            hints: Some(&hints),
            log: &["podstage: a log row".to_owned()],
            wide: false,
            whole: false,
        });
    }

    fn on(&mut self, _: Action) -> Next {
        Next::Stay
    }
}

/// A 2x2 red PNG.
fn red_png() -> Vec<u8> {
    let mut out = Vec::new();
    let mut enc = png::Encoder::new(&mut out, 2, 2);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    let mut w = enc.write_header().unwrap();
    w.write_image_data(&[255, 0, 0].repeat(4)).unwrap();
    w.finish().unwrap();
    out
}

#[test]
fn draws_every_widget_offscreen() {
    podstage_sdlui::headless();
    let image = Image::from_png(&red_png()).unwrap();
    assert!(Image::from_png(b"no png").is_err());
    let options = Options {
        title: "test".into(),
        width: 640,
        height: 400,
        fullscreen: false,
    };
    let mut ui = Ui::new(options.clone(), Box::new(All(image))).unwrap();
    let creator = ui.textures();
    let mut cache = Cache::new(&creator).unwrap();
    assert!(ui.step(&mut cache).unwrap());
    // Pictures and texts are made once and used again.
    let made = cache.made();
    assert!(made > 0);
    let shot = ui.shot(&mut cache).unwrap();
    assert_eq!(cache.made(), made);
    // 640x400 is scale 0.5: the picture at (1100, 600) sits at (550, 300),
    // under the scrim; the corner of the window too.
    let dim = |c: (u8, u8, u8)| c.0 < 255 && c.0 > c.1 + 30 && c.0 > c.2 + 30;
    assert!(dim(shot.pixel(575, 325)), "{:?}", shot.pixel(575, 325));
    assert!(shot.pixel(639, 0).0 <= color::BACKGROUND.0);

    // A picture that cannot become a texture shows the fallback; the loop
    // goes on.
    let broken = Image {
        width: 100_000,
        height: 100_000,
        rgba: vec![0; 4].into(),
    };
    drop(cache);
    drop(ui);
    let mut ui = Ui::new(options.clone(), Box::new(All(broken))).unwrap();
    let creator = ui.textures();
    let mut cache = Cache::new(&creator).unwrap();
    assert!(ui.step(&mut cache).unwrap());
    let shot = ui.shot(&mut cache).unwrap();
    assert!(!dim(shot.pixel(575, 325)), "the fallback, not the picture");

    // A name too long for its box ends in an ellipsis inside it.
    drop(cache);
    drop(ui);
    let options = Options {
        width: 1280,
        height: 800,
        ..options
    };
    let mut ui = Ui::new(options.clone(), Box::new(Long)).unwrap();
    let creator = ui.textures();
    let mut cache = Cache::new(&creator).unwrap();
    let shot = ui.shot(&mut cache).unwrap();
    let ink = |xs: std::ops::Range<u32>| {
        xs.flat_map(|x| (0..40).map(move |y| (x, y)))
            .any(|(x, y)| shot.pixel(x, y) != color::BACKGROUND)
    };
    assert!(ink(270..300), "the text reaches the end of its box");
    assert!(!ink(300..420), "and stops there");

    // Half faded, fills, shapes, texts and pills are half there; the same
    // text after it is not.
    drop(cache);
    drop(ui);
    let mut ui = Ui::new(options, Box::new(Half)).unwrap();
    let creator = ui.textures();
    let mut cache = Cache::new(&creator).unwrap();
    let shot = ui.shot(&mut cache).unwrap();
    let half = |v: u8| (125..=145).contains(&v);
    for (what, x, y) in [("fill", 50, 50), ("shape", 170, 50), ("pill", 8, 220)] {
        assert!(half(shot.pixel(x, y).0), "{what}: {:?}", shot.pixel(x, y));
    }
    let brightest = |ys: std::ops::Range<u32>| {
        ys.flat_map(|y| (0..200).map(move |x| (x, y)))
            .map(|(x, y)| shot.pixel(x, y).0)
            .max()
            .unwrap()
    };
    assert!(half(brightest(120..180)), "{}", brightest(120..180));
    assert!(brightest(300..360) > 240, "{}", brightest(300..360));
}

struct Half;

impl Screen for Half {
    fn view(&self, f: &mut Frame) {
        let text = Text::new("HHH").size(40.0).semibold().color(color::WHITE);
        f.faded(0.5, |f| {
            f.fill(Rect::new(0.0, 0.0, 100.0, 100.0), color::WHITE);
            f.round_rect(Rect::new(120.0, 0.0, 100.0, 100.0), 12.0, color::WHITE);
            f.text(Rect::new(0.0, 120.0, 200.0, 60.0), &text);
            let pill = Part::Pill {
                text: Text::caption("ready"),
                tint: color::WHITE,
                dot: None,
            };
            f.inline(Rect::new(0.0, 200.0, 300.0, 40.0), Align::Left, vec![pill]);
        });
        f.text(Rect::new(0.0, 300.0, 200.0, 60.0), &text);
    }

    fn on(&mut self, _: Action) -> Next {
        Next::Stay
    }
}

struct Long;

impl Screen for Long {
    fn view(&self, f: &mut Frame) {
        let name = "stream-a-with-a-name-far-longer-than-any-box".repeat(4);
        f.text(
            Rect::new(0.0, 0.0, 300.0, 40.0),
            &Text::new(name).semibold(),
        );
    }

    fn on(&mut self, _: Action) -> Next {
        Next::Stay
    }
}
