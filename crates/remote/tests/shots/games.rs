//! The view of all hosts' games: a long list with an update and a silent
//! host, every reason a host is missing, the question and a game in no
//! sandbox.

use podstage_remote::flow::Status;
use serde_json::Value;

use super::*;

/// Name, sandboxes on the first and on the second host; none: not there.
type Row = (
    &'static str,
    Option<&'static [&'static str]>,
    Option<&'static [&'static str]>,
);

const GAMES: [Row; 14] = [
    ("Amber Coast", Some(&["stream-a"]), None),
    ("Blue Racer", Some(&["stream-a"]), Some(&["stream-b"])),
    ("Castle of Paper", None, Some(&["stream-b"])),
    ("Deep Signal", Some(&["stream-a", "stream-b"]), None),
    (
        "Echoes of the Long Winter: Complete Anniversary Edition",
        Some(&["stream-a"]),
        Some(&["stream-b"]),
    ),
    ("Fern Valley", Some(&[]), None),
    ("Glass Harbour", Some(&["stream-a"]), None),
    ("Hollow Peaks", Some(&["stream-a"]), Some(&["stream-b"])),
    ("Iron Orchard", None, Some(&["stream-b"])),
    ("Juniper Lane", Some(&["stream-a"]), None),
    ("Kite Season", Some(&["stream-a"]), Some(&["stream-b"])),
    ("Lantern Road", Some(&["stream-a"]), None),
    ("Moonlit Rails", Some(&["stream-a"]), Some(&["stream-b"])),
    ("North of Nowhere", Some(&["stream-a"]), None),
];

/// The library of host `side`, 0 or 1.
fn library(side: usize) -> Value {
    let held = |row: &Row| if side == 0 { row.1 } else { row.2 };
    let game = |(i, row): (usize, &Row)| {
        let sandboxes = held(row)?.iter();
        let sandboxes: Vec<Value> = sandboxes
            .map(|s| json!({"name": s, "direct": false}))
            .collect();
        let update = match (row.0, side) {
            ("Blue Racer", 1) => "waiting",
            ("Glass Harbour", _) => "running",
            _ => "current",
        };
        let origin = match row.0 {
            "Juniper Lane" => "heroic",
            "Kite Season" => "lutris",
            "Lantern Road" => "scan",
            _ => {
                return Some(json!({
                    "id": format!("steam:{i}"), "name": row.0, "source": "steam",
                    "size_bytes": 1000, "update": update, "sandboxes": sandboxes,
                }));
            }
        };
        Some(json!({
            "id": format!("game-{i}"), "name": row.0, "source": "own",
            "origin": origin, "sandboxes": sandboxes,
        }))
    };
    let games: Vec<Value> = GAMES.iter().enumerate().filter_map(game).collect();
    json!({ "games": games })
}

/// A host of the library query, or an older one without it.
fn host(name: &'static str, side: Option<usize>, lang: &'static str) -> FakeHost {
    FakeHost::start(move |r| match (r.path.as_str(), side) {
        ("/api/v1/hello", _) => {
            let mut h = hello();
            h["host"] = json!(name);
            h["lang"] = json!(lang);
            ok(h)
        }
        ("/api/v1/library", Some(side)) => ok(library(side)),
        ("/api/v1/state", _) => {
            let all = ["stream-a", "stream-b"].map(|s| sandbox(s, true, json!([])));
            let mut state = state(vec![], all.to_vec());
            state["host"]["library"] = json!(side.is_some());
            ok(state)
        }
        (CHECK, _) => ok(check(true)),
        ("/api/v1/session/start", _) => reply(202, json!({"job": "j1"})),
        // The start goes on for as long as the picture takes.
        ("/api/v1/jobs/j1", _) => {
            let mut job = done_job();
            job["state"] = json!("running");
            job["finished"] = Value::Null;
            ok(job)
        }
        _ => refuse(404, "not_found", json!({})),
    })
}

impl Scenes {
    /// The view over `hosts`, its focus `down` rows below the first.
    fn view(&mut self, hosts: &[(&str, &str)], down: usize) -> App {
        let mut state = ClientState::default();
        let mut before = String::new();
        for (base, name) in hosts.iter().rev() {
            let known = Known {
                host: (*base).to_owned(),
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
        let mut settle = |app: &mut App, ready: &dyn Fn(&App) -> bool| {
            until("the hosts", || {
                self.now += 100;
                app.tick(self.now);
                ready(app)
            });
        };
        settle(&mut app, &|app| {
            let mut pcs = app.pcs().iter();
            pcs.all(|pc| {
                pc.state.is_some() || app.pc_line(pc).is_some_and(|l| !l.0.ends_with("..."))
            })
        });
        app.act(Action::Move(Dir::Up));
        app.act(Action::Confirm);
        let all = if hosts.len() > 2 && hosts[1].1 == "pc-b" {
            GAMES.len()
        } else {
            GAMES.iter().filter(|row| row.1.is_some()).count()
        };
        settle(
            &mut app,
            &|app| matches!(&app.page, Page::Games(page) if page.games.len() == all),
        );
        for _ in 0..down {
            app.act(Action::Move(Dir::Down));
        }
        app
    }

    pub(super) fn games(&mut self, lang: &'static str) -> Vec<(String, App)> {
        let (a, b) = (host("pc-a", Some(0), lang), host("pc-b", Some(1), lang));
        let old = host("pc-c", None, lang);
        let down = self.down.base.clone();
        let three = [(&*a.base, "pc-a"), (&*b.base, "pc-b"), (&*down, "pc-d")];
        let mut way = self.view(&three, 0);
        way.act(Action::Back);
        way.act(Action::Move(Dir::Up));
        let list = self.view(&three, 1);
        let scrolled = self.view(&three, 10);
        let mut back = self.view(&three, 0);
        back.act(Action::Move(Dir::Up));
        let mut asked = self.view(&three, 1);
        asked.act(Action::Confirm);
        let mut none = self.view(&three, 5);
        none.act(Action::Confirm);
        let missing = [(&*a.base, "pc-a"), (&*old.base, "pc-c"), (&*down, "pc-d")];
        let missing = self.view(&missing, 2);
        let mut session = self.view(&three, 0);
        session.act(Action::Confirm);
        until("the start", || {
            self.now += 100;
            session.tick(self.now);
            let local = session.host().local.get(&sid("stream-a"));
            local.is_some_and(|l| l.status == Some(Status::Starting))
        });
        let all = [
            ("button", way),
            ("list", list),
            ("scrolled", scrolled),
            ("back", back),
            ("question", asked),
            ("no-sandbox", none),
            ("missing", missing),
            ("session", session),
        ];
        let named = |(name, app)| (format!("games-{name}-{lang}"), app);
        all.into_iter().map(named).collect()
    }
}
