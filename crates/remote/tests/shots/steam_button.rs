//! The *Controller* page in each step, the menu that leads to it and the
//! session page, of a client that knows one host.

use podstage_sdlui::controller::Controller;
use podstage_sdlui::sdl3::gamepad::Button;
use podstage_sdlui::steam::Traits;

use super::*;

const DECK: Traits = Traits {
    vendor: 0x28de,
    product: 0x1205,
    touchpads: 2,
    steam_handle: false,
    accel: true,
    gyro: true,
};
const OVERLAY: [Button; 4] = [
    Button::Back,
    Button::Start,
    Button::LeftShoulder,
    Button::RightShoulder,
];

impl Scenes {
    pub(super) fn steam_button(&mut self, lang: &'static str) -> Vec<(String, App)> {
        let host = |takes: bool| {
            FakeHost::start(move |r: &Req| match r.path.as_str() {
                "/api/v1/hello" => {
                    let mut h = hello();
                    h["lang"] = json!(lang);
                    ok(h)
                }
                "/api/v1/state" => {
                    let read = serde_json::from_slice(&answer(r).body);
                    let mut st: serde_json::Value = read.expect("state");
                    st["host"]["own_guide"] = json!(takes);
                    ok(st)
                }
                _ => answer(r),
            })
        };
        let (new, older) = (host(true), host(false));
        let mut tiles = |host: &FakeHost, choice: Option<&str>| {
            let mut app = self.app(StartMode::Tiles, &host.base.clone());
            until("the state", || {
                self.now += 100;
                app.tick(self.now);
                app.host().state.is_some() && app.host().hello.is_some()
            });
            app.host_mut().previews.insert(sid("stream-a"), preview());
            if let Some(choice) = choice {
                app.state.steam_button = choice.parse().expect("a setting");
            }
            app
        };
        let mut page = |host: &FakeHost, choice, down: usize| {
            let mut app = tiles(host, choice);
            pick(&mut app, Pick::Controller);
            // The first row is what the pads are sent as.
            for _ in 0..=down {
                app.act(Action::Move(Dir::Down));
            }
            app
        };
        let mut heard = |choice, buttons: &[Button]| {
            let mut app = page(&new, choice, 0);
            app.act(Action::Confirm);
            for b in buttons {
                assert!(app.pad(1, *b, true, &DECK));
            }
            app
        };
        let mut all = vec![
            ("listening", heard(None, &[])),
            (
                "held",
                heard(None, &[Button::LeftPaddle1, Button::RightPaddle1]),
            ),
            (
                "held-four",
                heard(
                    None,
                    &[
                        Button::DPadUp,
                        Button::DPadLeft,
                        Button::LeftPaddle1,
                        Button::LeftStick,
                    ],
                ),
            ),
            ("overlay", heard(Some("l4:hold=1000"), &OVERLAY)),
            ("device", heard(None, &[Button::Guide])),
        ];
        let mut deck = page(&new, Some("l4+r4:hold=1500"), 2);
        deck.env.steams_pad = true;
        deck.state.controller = Controller::Xbox;
        let mut every = page(&older, Some("a:press"), 1);
        every.env.steams_pad = true;
        all.extend([
            ("default", page(&new, None, 0)),
            ("hold", page(&new, Some("l4:hold=1000"), 1)),
            ("twice", page(&new, Some("select+l1:twice"), 1)),
            ("press", page(&new, Some("l4:press"), 1)),
            ("press-default", page(&new, Some("l4:press"), 2)),
            ("off", page(&new, Some("off"), 1)),
            ("older", page(&older, Some("select:twice"), 1)),
            ("steams-pad", deck),
            ("every-line", every),
        ]);
        let mut menu = tiles(&new, None);
        menu.act(Action::Menu);
        let mut session = tiles(&new, None);
        session.page = Page::Session(Session::new(session.host().key, sid("stream-a")));
        let mut kind = tiles(&new, None);
        pick(&mut kind, Pick::Controller);
        all.extend([("kind", kind), ("menu", menu), ("session", session)]);
        let named = |(name, app)| (format!("steam-button-{name}-{lang}"), app);
        all.into_iter().map(named).collect()
    }
}
