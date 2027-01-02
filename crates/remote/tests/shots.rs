//! Every page and overlay drawn offscreen at the reference size and at
//! 1920x1080, with neutral data. With `PODSTAGE_UI_SHOTS` set to a folder,
//! each picture is written there as PNG for a look. One test: SDL belongs
//! to the thread that started it.

#[path = "shots/beside.rs"]
mod beside;
mod support;
// The view of all hosts' games.
#[path = "shots/games.rs"]
mod games;
// The Stream screen with its HDR row.
#[path = "shots/hdr.rs"]
mod hdr;
#[path = "shots/hostupdate.rs"]
mod hostupdate;
#[path = "shots/offer.rs"]
mod offer;
#[path = "shots/restart.rs"]
mod restart;
// The list with a signed-in Steam.
#[path = "shots/steam.rs"]
mod steam;
#[path = "shots/steam_button.rs"]
mod steam_button;
#[path = "shots/wake.rs"]
mod wake;

use std::cell::RefCell;
use std::net::Ipv4Addr;
use std::rc::Rc;
use std::sync::{Arc, mpsc};

use podstage_client::Fingerprint;
use podstage_proto::Code;
use podstage_remote::args::{Missing, StartMode};
use podstage_remote::discover::Found;
use podstage_remote::flow::Question;
use podstage_remote::screens::{
    Access, App, Ask, Overlay, Page, Pick, Session, SetupButton, SetupStep, Shell, UpdatePhase,
    UpdatePrompt,
};
use podstage_remote::state::{ClientState, Known};
use podstage_sdlui::widgets::{Frame, Image};
use podstage_sdlui::{Action, Cache, Dir, Hints, Next, Options, Screen, Ui, tr};
use podstage_testkit::sid;
use podstage_testkit::tls::Identity;
use serde_json::json;
use support::*;

/// A made-up picture for a preview: sky, ground and a sun.
fn preview() -> Image {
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

/// `stream-a` runs `example-game`, `stream-b` is ready, `stream-c` needs
/// its Steam login.
fn answer(r: &Req) -> Answer {
    let mut running = session("stream-a");
    running["game"] = json!({"name": "example-game", "appid": null, "game": null});
    running["quality"] = json!({
        "fps": 60.0, "bitrate_kbps": 24000.0, "encode_ms": 3.0,
        "round_trip_ms": 4.0, "loss_percent": 0.0, "hint": null,
    });
    let blocked = json!([{"code": "no_login", "detail": "", "answers": []}]);
    let sandboxes = vec![
        sandbox("stream-a", true, json!([])),
        sandbox("stream-b", true, json!([])),
        sandbox("stream-c", true, blocked),
    ];
    match r.path.as_str() {
        "/api/v1/hello" => ok(hello()),
        "/api/v1/state" => ok(state(vec![running], sandboxes)),
        _ => refuse(404, "not_found", json!({})),
    }
}

/// Opens the menu of `app` and presses `pick`.
fn pick(app: &mut App, pick: Pick) {
    app.act(Action::Menu);
    let Some(Overlay::Menu(menu)) = &app.overlay else {
        panic!("the menu");
    };
    let at = menu.picks.iter().position(|p| *p == pick).expect("pick");
    for _ in 0..at {
        app.act(Action::Move(Dir::Down));
    }
    app.act(Action::Confirm);
}

/// The screen on top, swapped between pictures.
struct Stage(Rc<RefCell<Box<dyn Screen>>>);

impl Screen for Stage {
    fn view(&self, f: &mut Frame) {
        self.0.borrow().view(f);
    }

    fn on(&mut self, _: Action) -> Next {
        Next::Stay
    }

    fn hints(&self) -> Option<Hints> {
        self.0.borrow().hints()
    }
}

struct Scenes {
    host: FakeHost,
    down: FakeHost,
    home: Home,
    now: u64,
}

impl Scenes {
    fn app(&self, mode: StartMode, base: &str) -> App {
        let state = ClientState {
            host: base.to_owned(),
            token: "test-token".to_owned(),
            device: "tablet".to_owned(),
            ..ClientState::default()
        };
        let state = if base.is_empty() {
            ClientState::default()
        } else {
            state
        };
        App::new(self.home.env(), state, mode, "", "")
    }

    /// The tiles once the host's state arrived; the running sandbox's
    /// preview in place.
    fn tiles(&mut self) -> App {
        let mut app = self.app(StartMode::Tiles, &self.host.base.clone());
        until("the state", || {
            self.now += 100;
            app.tick(self.now);
            app.host().state.is_some() && app.host().hello.is_some()
        });
        app.host_mut().previews.insert(sid("stream-a"), preview());
        app
    }

    /// The pages of a client that knows two hosts, in `lang`: the second is
    /// silent, or answers too.
    fn several(&mut self, lang: &'static str) -> Vec<(String, App)> {
        let host = |name: &'static str| {
            FakeHost::start(move |r| {
                let mut h = hello();
                h["host"] = json!(name);
                h["lang"] = json!(lang);
                if r.path == "/api/v1/hello" {
                    ok(h)
                } else {
                    answer(r)
                }
            })
        };
        let (a, b) = (host("pc-a"), host("pc-b"));
        let down = self.down.base.clone();
        b.show(Some(&Arc::new(Identity::new())));
        let mut app = |second: &str, cert: Option<Fingerprint>| {
            let mut state = ClientState::default();
            for (base, name, cert) in [(second, "pc-b", cert), (&a.base, "pc-a", None)] {
                let known = Known {
                    host: base.to_owned(),
                    token: "test-token".to_owned(),
                    device: "tablet".to_owned(),
                    name: name.to_owned(),
                    cert,
                    wake: None,
                };
                state.use_first(known, Some("pc-b"));
            }
            let mut app = App::new(self.home.env(), state, StartMode::Tiles, "", "");
            until("the hosts", || {
                self.now += 100;
                app.tick(self.now);
                let waits = tr(lang, "Connecting ...", &[]);
                let line = |pc| app.pc_line(pc).map(|(text, _)| text);
                let done = app.pcs().iter().all(|pc| line(pc).as_ref() != Some(&waits));
                done && app.lang() == lang
            });
            app.host_mut().previews.insert(sid("stream-a"), preview());
            app
        };
        let tiles = app(&down, None);
        let both = app(&b.base, None);
        // The second shows another certificate than the known one.
        let other = Some(Fingerprint::of(b"another"));
        let changed = app(&b.base, other);
        let mut trust = app(&b.base, other);
        for _ in 0..2 {
            trust.act(Action::Move(Dir::Down));
        }
        trust.act(Action::Confirm);
        assert!(matches!(trust.overlay, Some(Overlay::Trust(_))));
        let mut menu = app(&down, None);
        menu.act(Action::Menu);
        let pcs = |mut app: App| {
            pick(&mut app, Pick::Pcs);
            let Page::Pcs(page) = &mut app.page else {
                panic!("the PCs");
            };
            page.found = vec![Found {
                name: "pc-c".to_owned(),
                address: Ipv4Addr::new(192, 0, 2, 10),
                port: 47800,
            }];
            app
        };
        let list = pcs(app(&down, None));
        let changed_list = pcs(app(&b.base, other));
        let mut remove = pcs(app(&down, None));
        remove.act(Action::Confirm);
        let mut session = app(&down, None);
        session.act(Action::Move(Dir::Right));
        session.act(Action::Confirm);
        let all = [
            ("tiles", tiles),
            ("both", both),
            ("changed", changed),
            ("changed-pcs", changed_list),
            ("changed-trust", trust),
            ("menu", menu),
            ("pcs", list),
            ("remove", remove),
            ("session", session),
        ];
        let named = |(name, app)| (format!("several-{name}-{lang}"), app);
        let mut all: Vec<_> = all.into_iter().map(named).collect();
        all.extend(self.unlike(lang));
        all.extend(self.games(lang));
        all.extend(self.steam(lang));
        all.extend(self.offered(lang));
        all
    }

    /// The only host with another certificate, and without the API over TLS.
    fn unlike(&mut self, lang: &str) -> Vec<(String, App)> {
        let host = FakeHost::start(answer);
        let mut app = |ready: fn(&App) -> bool| {
            let state = ClientState {
                host: host.base.clone(),
                token: "test-token".to_owned(),
                cert: Some(Fingerprint::of(b"another")),
                ..ClientState::default()
            };
            let mut env = self.home.env();
            env.lang = lang.to_owned();
            let mut app = App::new(env, state, StartMode::Tiles, "", "");
            until("the overlay", || {
                self.now += 100;
                app.tick(self.now);
                ready(&app)
            });
            app
        };
        let no_tls = app(|a| matches!(a.overlay, Some(Overlay::Unreachable(_))));
        host.show(Some(&Arc::new(Identity::new())));
        let mut cancelled = app(|a| matches!(a.overlay, Some(Overlay::Trust(_))));
        let trust = app(|a| matches!(a.overlay, Some(Overlay::Trust(_))));
        cancelled.act(Action::Confirm);
        let all = [
            ("no-tls", no_tls),
            ("trust", trust),
            ("trust-cancelled", cancelled),
        ];
        let named = |(name, app)| (format!("{name}-{lang}"), app);
        all.into_iter().map(named).collect()
    }

    fn session(&mut self, name: &str) -> App {
        let mut app = self.tiles();
        let mut page = Session::new(app.host().key, sid(name));
        if name == "stream-a" {
            page.preview = Some(preview());
        }
        app.page = Page::Session(page);
        app
    }

    fn assistant(&self, step: SetupStep, failed: bool, buttons: Vec<SetupButton>) -> App {
        let mut app = self.app(StartMode::Assistant, "");
        if let Page::Assistant(a) = &mut app.page {
            a.step = step;
            a.failed = failed;
            a.buttons = buttons;
            a.text = match (step, failed) {
                (SetupStep::Done, _) => String::new(),
                (_, true) => "Steam did not answer. Start it and try again.".to_owned(),
                _ => "Adds podstage to Steam's library.".to_owned(),
            };
            if step == SetupStep::Done {
                a.lines = vec![
                    (SetupStep::Place, "The client is in place.".to_owned()),
                    (SetupStep::Host, "Signed in to podstage.".to_owned()),
                    (SetupStep::Shortcut, "The Steam shortcut exists.".to_owned()),
                ];
            }
        }
        app
    }

    fn sign_in(&self, found: bool) -> App {
        let mut app = self.app(StartMode::SignIn, "");
        if let Page::Host(page) = &mut app.page
            && found
        {
            page.hosts = vec![Found {
                name: "podstage".to_owned(),
                address: Ipv4Addr::new(192, 0, 2, 10),
                port: 47800,
            }];
            page.focus = 0;
        }
        app
    }

    fn all(&mut self) -> Vec<(&'static str, App)> {
        let missing = StartMode::Missing(vec![Missing::SignIn, Missing::Player]);
        let mut keys = self.sign_in(false);
        keys.act(Action::Confirm);
        let mut menu = self.tiles();
        menu.act(Action::Menu);
        let mut stream = self.tiles();
        pick(&mut stream, Pick::Stream);
        for _ in 0..2 {
            stream.act(Action::Move(Dir::Down));
        }
        assert!(matches!(stream.page, Page::Stream(_)));
        let mut new = self.tiles();
        for _ in 0..3 {
            new.act(Action::Move(Dir::Right));
        }
        new.act(Action::Confirm);
        let mut ask = self.tiles();
        let (reply, _) = mpsc::channel();
        ask.overlay = Some(Overlay::Ask(Ask::Blocker {
            question: Question {
                code: Code::DesktopSteam,
                yes: true,
                always: true,
                leave_out: false,
            },
            reply,
            focus: 0,
        }));
        let mut update = self.tiles();
        update.overlay = Some(Overlay::Update(UpdatePrompt {
            host: update.host().key,
            version: "0.12.0".to_owned(),
            required: false,
            phase: UpdatePhase::Ask,
            focus: 0,
        }));
        let mut access = self.sign_in(false);
        let mut request = Access::default();
        request.address = "192.0.2.10".to_owned();
        request.check = Some(4821);
        access.page = Page::Access(request);
        let mut unreachable = self.app(StartMode::Tiles, &self.down.base.clone());
        until("the unreachable overlay", || {
            self.now += 1000;
            unreachable.tick(self.now);
            matches!(unreachable.overlay, Some(Overlay::Unreachable(_)))
        });
        vec![
            ("missing", self.app(missing, "")),
            ("assistant-working", self.app(StartMode::Assistant, "")),
            (
                "assistant-step",
                self.assistant(
                    SetupStep::Shortcut,
                    false,
                    vec![SetupButton::Create, SetupButton::Skip],
                ),
            ),
            (
                "assistant-failed",
                self.assistant(
                    SetupStep::Shortcut,
                    true,
                    vec![SetupButton::Retry, SetupButton::Skip],
                ),
            ),
            (
                "assistant-done",
                self.assistant(SetupStep::Done, false, vec![SetupButton::Continue]),
            ),
            ("sign-in", self.sign_in(true)),
            ("sign-in-empty", self.sign_in(false)),
            ("sign-in-keys", keys),
            ("access", access),
            ("tiles", self.tiles()),
            ("tiles-menu", menu),
            ("stream", stream),
            ("tiles-new-sandbox", new),
            ("session-running", self.session("stream-a")),
            ("session-ready", self.session("stream-b")),
            ("session-blocked", self.session("stream-c")),
            ("ask", ask),
            ("update", update),
            ("unreachable", unreachable),
        ]
    }
}

#[test]
fn every_screen_draws_at_both_sizes() {
    podstage_sdlui::headless();
    let mut scenes = Scenes {
        host: FakeHost::start(answer),
        down: FakeHost::start(|_| Answer {
            status: 0,
            headers: String::new(),
            body: Vec::new(),
        }),
        home: Home::new(""),
        now: 0,
    };
    let out = std::env::var_os("PODSTAGE_UI_SHOTS").map(std::path::PathBuf::from);
    let one = scenes.all().into_iter();
    let mut all: Vec<(String, App)> = one.map(|(name, app)| (name.to_owned(), app)).collect();
    all.extend(scenes.several("en"));
    all.extend(scenes.sleeping("en"));
    all.extend(scenes.host_update("en"));
    all.extend(scenes.restarts("en"));
    all.extend(scenes.hdr("en"));
    all.extend(scenes.beside("en"));
    // Every step only for a look: one with all its lines stands for them.
    let steps = scenes.steam_button("en");
    let every = |name: &str| out.is_some() || name.contains("every-line");
    all.extend(steps.into_iter().filter(|(name, _)| every(name)));
    // The same pages in German.
    if out.is_some() {
        all.extend(scenes.several("de"));
        all.extend(scenes.sleeping("de"));
        all.extend(scenes.host_update("de"));
        all.extend(scenes.restarts("de"));
        all.extend(scenes.hdr("de"));
        all.extend(scenes.beside("de"));
        all.extend(scenes.steam_button("de"));
    }
    if let Some(dir) = &out {
        std::fs::create_dir_all(dir).expect("shot folder");
    }
    let apps: Vec<(String, Rc<RefCell<App>>)> = all
        .into_iter()
        .map(|(name, app)| (name, Rc::new(RefCell::new(app))))
        .collect();
    let first: Box<dyn Screen> = Box::new(Shell::new(apps[0].1.clone()));
    let shown = Rc::new(RefCell::new(first));
    for (width, height) in [(1280, 800), (1920, 1080)] {
        let options = Options {
            title: "shots".into(),
            width,
            height,
            fullscreen: false,
        };
        // SDL forgets its hints when the last window of a size went.
        podstage_sdlui::headless();
        let mut ui = Ui::new(options, Box::new(Stage(shown.clone()))).expect("window");
        let creator = ui.textures();
        let mut cache = Cache::new(&creator).expect("cache");
        for (name, app) in &apps {
            *shown.borrow_mut() = Box::new(Shell::new(app.clone()));
            let shot = ui.shot(&mut cache).expect("shot");
            // The hint bar's strip differs from the page above it.
            let bar = shot.pixel(4, height - 4);
            let page = shot.pixel(4, height / 2);
            assert_ne!(bar, page, "{name}: no hint bar");
            if let Some(dir) = &out {
                let file = dir.join(format!("remote-{name}-{width}x{height}.png"));
                std::fs::write(file, shot.png().expect("png")).expect("write");
            }
        }
    }
}
