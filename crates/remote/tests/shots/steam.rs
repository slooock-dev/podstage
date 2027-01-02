//! The list with a signed-in Steam: on one PC and on two, with orders and
//! with nothing installed; the page of what is not installed, its questions,
//! and the page of a game.

use podstage_sdlui::input::Button;
use serde_json::Value;

use super::*;

const GB: u64 = 1 << 30;
const BOTH: [&str; 2] = ["stream-a", "stream-b"];

/// Name, size in GB; installed ones first.
const INSTALLED: [(&str, u64); 5] = [
    ("Amber Coast", 6),
    ("Blue Racer", 31),
    ("Castle of Paper", 2),
    ("Deep Signal", 88),
    (
        "Echoes of the Long Winter: Complete Anniversary Edition",
        120,
    ),
];
const OWNED: [(&str, u64); 6] = [
    ("Fern Valley", 12),
    ("Glass Harbour", 0),
    ("Hollow Peaks", 42),
    ("Iron Orchard", 9),
    ("Juniper Lane", 1),
    ("Kite Season", 640),
];

/// What the account of stream-a owns: of the installed ones the second waits
/// for its update, the third has saves, the fourth is the desktop's.
fn games() -> Value {
    let game = |appid: usize, name: &str, size: u64| {
        let mut game = json!({
            "appid": appid, "name": name, "linux": false, "installed": false, "place": null,
            "removable": false, "art": false, "prefix": false, "sandboxes": [],
        });
        if size > 0 {
            game["size_bytes"] = json!(size * GB);
        }
        game
    };
    let installed = INSTALLED.iter().enumerate().map(|(i, (name, size))| {
        let mut game = game(10 + i, name, *size);
        game["installed"] = json!(true);
        game["place"] = json!(if i == 3 { "desktop" } else { "shared" });
        game["removable"] = json!(i != 3);
        game["update"] = json!(if i == 1 { "waiting" } else { "current" });
        game["prefix"] = json!(i == 2);
        game["sandboxes"] = json!(BOTH);
        game
    });
    let owned = OWNED.iter().enumerate();
    let owned = owned.map(|(i, (name, size))| game(30 + i, name, *size));
    json!({
        "sandbox": "stream-a", "sandboxes": ["stream-a"], "place": "shared",
        "free_bytes": 412 * GB, "spare_bytes": 20 * GB, "unnamed": 0,
        "games": installed.chain(owned).collect::<Vec<Value>>(),
    })
}

fn library() -> Value {
    let game = |(i, (name, size)): (usize, &(&str, u64))| {
        let all: Vec<Value> = BOTH
            .iter()
            .map(|s| json!({"name": s, "direct": false}))
            .collect();
        json!({
            "id": format!("steam:{}", 10 + i), "name": name, "source": "steam",
            "size_bytes": size * GB, "sandboxes": all,
            "update": if i == 1 { "waiting" } else { "current" },
        })
    };
    let games: Vec<Value> = INSTALLED.iter().enumerate().map(game).collect();
    json!({ "games": games })
}

fn boxes() -> Value {
    let all = BOTH.map(|name| {
        json!({
            "name": name, "home": "", "home_dir": format!("/srv/homes/{name}"),
            "resolution": "1280x800", "dynamic_resolution": false, "port_base": 52000,
            "apps": if name == "stream-a" { json!([]) } else { json!([11, 13]) },
            "preview_interval_s": 5, "extra_mounts": [], "library_rw": false, "steam": true,
            "surface": "bigpicture", "fec_percent": 20, "keyboard_layout": "us",
            "keyboard_variant": "", "disconnect_grace_min": 0, "autostart_game": null,
            "autostart_app": if name == "stream-a" { json!(13) } else { json!(12) },
            "hidden_games": [], "login": "logged_in", "running": false,
        })
    });
    json!({ "sandboxes": all })
}

/// What the PC works on.
#[derive(Clone, Copy, PartialEq)]
enum Work {
    Nothing,
    Runs,
    Waits,
    Failed,
    /// Nothing, and nothing is installed.
    Empty,
    /// Nothing this device may know of: it only plays.
    Guest,
}

fn work(work: Work) -> Value {
    let order = |appid: usize, name: &str, action: &str, state: &str| {
        json!({"appid": appid, "name": name, "action": action, "sandbox": "stream-a",
            "state": state})
    };
    let mut loads = order(32, "Hollow Peaks", "install", "running");
    (loads["done_bytes"], loads["total_bytes"]) = (json!(18 * GB), json!(42 * GB));
    let (waits, orders) = match work {
        Work::Nothing | Work::Empty | Work::Guest => (json!(null), json!([])),
        Work::Runs => (
            json!(null),
            json!([loads, order(11, "Blue Racer", "update", "waiting")]),
        ),
        Work::Waits => (
            json!("session"),
            json!([
                order(32, "Hollow Peaks", "install", "waiting"),
                order(12, "Castle of Paper", "remove", "waiting")
            ]),
        ),
        Work::Failed => (
            json!(null),
            json!([order(32, "Hollow Peaks", "install", "failed")]),
        ),
    };
    json!({"run": "off", "sandbox": null, "waits": waits, "orders": orders})
}

fn host(name: &'static str, now: Work, lang: &'static str) -> FakeHost {
    FakeHost::start(move |r| match r.path.as_str() {
        "/api/v1/hello" => {
            let mut h = hello();
            (h["host"], h["lang"]) = (json!(name), json!(lang));
            ok(h)
        }
        "/api/v1/library" if now == Work::Empty => ok(json!({"games": []})),
        "/api/v1/library" => ok(library()),
        "/api/v1/steam/games" => {
            let mut all = games();
            if now == Work::Empty {
                let games = all["games"].as_array_mut().expect("the games");
                games.retain(|g| g["installed"] == false);
            }
            ok(all)
        }
        "/api/v1/steam/library" => {
            let apps = INSTALLED.iter().enumerate();
            let apps = apps.map(|(i, (name, _))| json!({"appid": 10 + i, "name": name}));
            ok(json!({"apps": apps.collect::<Vec<Value>>()}))
        }
        "/api/v1/sandboxes" => ok(boxes()),
        "/api/v1/state" => {
            let mut all = BOTH.map(|s| sandbox(s, true, json!([])));
            all[0]["steam_login"] = json!(true);
            let running = if now == Work::Waits {
                let mut session = session("stream-b");
                session["game"] = json!({"name": "Deep Signal", "appid": 13, "game": null});
                vec![session]
            } else {
                vec![]
            };
            let mut state = state(running, all.to_vec());
            state["host"]["library"] = json!(true);
            state["host"]["steam_orders"] = json!(true);
            state["steam"] = work(now);
            if now == Work::Guest {
                state["right"] = json!("play");
            }
            ok(state)
        }
        _ => refuse(404, "not_found", json!({})),
    })
}

impl Scenes {
    fn steam_start(&mut self, hosts: &[(&FakeHost, &str)]) -> App {
        let mut state = ClientState::default();
        let mut before = String::new();
        for (host, name) in hosts.iter().rev() {
            let known = Known {
                host: host.base.clone(),
                token: "test-token".to_owned(),
                device: "tablet".to_owned(),
                name: (*name).to_owned(),
                cert: None,
                wake: None,
            };
            state.use_first(known, Some(&before));
            before = (*name).to_owned();
        }
        let mut app = App::new(self.home.env(), state, StartMode::Tiles, "", "");
        self.settle(&mut app, |app| {
            app.pcs().iter().all(|pc| pc.state.is_some())
        });
        app
    }

    fn settle(&mut self, app: &mut App, ready: impl Fn(&App) -> bool) {
        until("the hosts", || {
            self.now += 100;
            app.tick(self.now);
            ready(app)
        });
    }

    /// The list, its focus on the row called `name`.
    fn steam_list(&mut self, hosts: &[(&FakeHost, &str)], name: &str) -> App {
        let mut app = self.steam_start(hosts);
        app.act(Action::Extra);
        // Once the account of every PC answered.
        let all = hosts.len();
        self.settle(&mut app, |app| {
            matches!(&app.page, Page::Games(page) if page.games.len() == 5
                && page.games.iter().all(|g| g.managed.len() == all))
        });
        Self::focus(&mut app, name);
        app
    }

    /// The page of what is not installed, its focus on the row called `name`.
    fn steam_install(&mut self, hosts: &[(&FakeHost, &str)], name: &str) -> App {
        let mut app = self.steam_list(hosts, "Blue Racer");
        app.act(Action::Press(Button::Y));
        Self::focus(&mut app, name);
        app
    }

    fn focus(app: &mut App, name: &str) {
        for _ in 0..20 {
            app.act(Action::Move(Dir::Up));
        }
        let on = |app: &App| match &app.page {
            Page::Games(page) => page.row().map(|row| row.name().to_owned()),
            _ => None,
        };
        for _ in 0..20 {
            if on(app).as_deref() == Some(name) {
                break;
            }
            app.act(Action::Move(Dir::Down));
        }
    }

    /// The page of the game called `name`, its focus `down` rows below Play.
    fn steam_game(&mut self, host: &FakeHost, name: &str, down: usize) -> App {
        let mut app = self.steam_list(&[(host, "pc-a")], name);
        app.act(Action::Extra);
        self.settle(
            &mut app,
            |app| matches!(&app.page, Page::OneGame(one) if app.one_rows(one).len() > 3),
        );
        for _ in 0..down {
            app.act(Action::Move(Dir::Down));
        }
        app
    }

    pub(super) fn steam(&mut self, lang: &'static str) -> Vec<(String, App)> {
        let idle = host("pc-a", Work::Nothing, lang);
        let runs = host("pc-a", Work::Runs, lang);
        let waits = host("pc-a", Work::Waits, lang);
        let failed = host("pc-a", Work::Failed, lang);
        let second = host("pc-b", Work::Waits, lang);
        let (empty, guest) = (
            host("pc-a", Work::Empty, lang),
            host("pc-a", Work::Guest, lang),
        );
        let confirm = |mut app: App| {
            app.act(Action::Confirm);
            app
        };
        let mut updates = self.steam_list(&[(&idle, "pc-a")], "Amber Coast");
        updates.act(Action::Move(Dir::Up));
        updates.act(Action::Move(Dir::Left));
        let two = [(&idle, "pc-a"), (&second, "pc-b")];
        let mut nothing = self.steam_start(&[(&empty, "pc-a")]);
        nothing.act(Action::Extra);
        self.settle(&mut nothing, |app| {
            matches!(&app.page, Page::Games(page) if page.games.is_empty())
                && app.pcs().iter().all(|pc| !app.reads_games(pc))
        });
        for _ in 0..20 {
            self.now += 100;
            nothing.tick(self.now);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let mut plays = self.steam_start(&[(&guest, "pc-a")]);
        plays.act(Action::Extra);
        self.settle(
            &mut plays,
            |app| matches!(&app.page, Page::Games(page) if page.games.len() == 5),
        );
        let all = [
            ("start", self.steam_start(&[(&idle, "pc-a")])),
            ("list", self.steam_list(&[(&idle, "pc-a")], "Blue Racer")),
            ("nothing", nothing),
            ("plays-only", plays),
            (
                "install",
                self.steam_install(&[(&idle, "pc-a")], "Hollow Peaks"),
            ),
            (
                "install-running",
                self.steam_install(&[(&runs, "pc-a")], "Hollow Peaks"),
            ),
            (
                "install-waiting",
                self.steam_install(&[(&waits, "pc-a")], "Hollow Peaks"),
            ),
            (
                "install-failed",
                self.steam_install(&[(&failed, "pc-a")], "Hollow Peaks"),
            ),
            ("install-two-pcs", self.steam_install(&two, "Hollow Peaks")),
            ("updates", updates),
            (
                "running",
                self.steam_list(&[(&runs, "pc-a")], "Hollow Peaks"),
            ),
            (
                "waiting",
                self.steam_list(&[(&waits, "pc-a")], "Deep Signal"),
            ),
            (
                "failed",
                self.steam_list(&[(&failed, "pc-a")], "Hollow Peaks"),
            ),
            (
                "ask-install",
                confirm(self.steam_install(&[(&waits, "pc-a")], "Fern Valley")),
            ),
            (
                "ask-no-room",
                confirm(self.steam_install(&[(&idle, "pc-a")], "Kite Season")),
            ),
            (
                "ask-cancel",
                confirm(self.steam_list(&[(&runs, "pc-a")], "Hollow Peaks")),
            ),
            (
                "ask-failed",
                confirm(self.steam_list(&[(&failed, "pc-a")], "Hollow Peaks")),
            ),
            ("two-pcs", self.steam_list(&two, "Amber Coast")),
            (
                "ask-which-pc",
                confirm(self.steam_install(&two, "Fern Valley")),
            ),
            ("game", self.steam_game(&idle, "Blue Racer", 2)),
            ("game-desktop", self.steam_game(&idle, "Deep Signal", 0)),
            (
                "ask-start",
                confirm(self.steam_game(&idle, "Deep Signal", 3)),
            ),
            (
                "ask-remove",
                confirm(self.steam_game(&idle, "Castle of Paper", 4)),
            ),
        ];
        let named = |(name, app)| (format!("steam-{name}-{lang}"), app);
        all.into_iter().map(named).collect()
    }
}
