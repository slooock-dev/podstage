//! A host of the list "Games": what its library and, with a Steam signed in,
//! its accounts hold, and what the orders sent to it were.

use std::sync::Mutex;

use podstage_remote::screens::Games;
use serde_json::Value;

use super::*;

pub const LIBRARY: &str = "/api/v1/library";
pub const START: &str = "/api/v1/session/start";
pub const STEAM_GAMES: &str = "/api/v1/steam/games";
pub const ORDERS: &str = "/api/v1/steam/orders";
const BOXES: &str = "/api/v1/sandboxes";
const STEAM_LIBRARY: &str = "/api/v1/steam/library";
pub const GB: u64 = 1 << 30;

/// What a host has now.
pub struct Stock {
    pub games: Vec<Value>,
    pub sandboxes: Vec<Value>,
    pub running: Vec<&'static str>,
    /// It has the library query.
    pub query: bool,
    /// Answers the query at all.
    pub lists: bool,
    pub right: &'static str,
    /// The start's job goes on.
    pub starting: bool,
    pub steam: Steam,
}

/// The Steam side of a host; an older one, or one nobody signed in on, has
/// no accounts.
#[derive(Default)]
pub struct Steam {
    /// What the account of a signed-in sandbox owns.
    pub accounts: Vec<(&'static str, Vec<Value>)>,
    pub free: Option<u64>,
    pub orders: Vec<Value>,
    pub waits: Option<&'static str>,
    /// The answer to every order instead of the list.
    pub refuses: Option<(u16, &'static str, Value)>,
    /// The sandboxes as their own route lists them.
    pub boxes: Vec<Value>,
}

impl Steam {
    fn work(&self) -> Value {
        let runs = self.orders.iter().find(|o| o["state"] == "running");
        json!({
            "run": if runs.is_some() { "running" } else { "off" },
            "sandbox": runs.map(|o| o["sandbox"].clone()),
            "waits": self.waits, "orders": self.orders,
        })
    }

    /// The answer of a route of Steam or of the sandboxes' own one.
    fn answer(&mut self, r: &Req) -> Option<Answer> {
        if r.path == STEAM_GAMES {
            let sandbox = r.query.strip_prefix("sandbox=").unwrap_or_default();
            let (_, games) = self.accounts.iter().find(|a| a.0 == sandbox)?;
            let all: Vec<&str> = self.accounts.iter().map(|a| a.0).collect();
            return Some(ok(json!({
                "sandbox": sandbox, "sandboxes": all, "place": "shared",
                "free_bytes": self.free, "spare_bytes": 20 * GB, "games": games, "unnamed": 0,
            })));
        }
        if r.path.starts_with(ORDERS) {
            if let Some((status, code, extra)) = &self.refuses {
                return Some(refuse(*status, code, extra.clone()));
            }
            if r.method == "DELETE" {
                let appid = r.path.rsplit('/').next().unwrap_or_default();
                let appid: u32 = appid.parse().expect("the app");
                self.orders.retain(|o| o["appid"] != appid);
            } else if let Some(appid) = r.body["appid"].as_u64() {
                let mut games = self.accounts.iter().flat_map(|a| &a.1);
                let name = games.find(|g| g["appid"] == appid)?["name"].clone();
                self.orders.retain(|o| o["appid"] != appid);
                self.orders
                    .push(order(appid as u32, &name, &r.body["action"], "waiting"));
            }
            return Some(ok(self.work()));
        }
        if self.boxes.is_empty() {
            return None;
        }
        if r.path == STEAM_LIBRARY {
            let games = self.accounts.iter().flat_map(|a| &a.1);
            let games = games.filter(|g| g["installed"] == true && g["place"] != "sandbox");
            let apps = games.map(|g| json!({"appid": g["appid"], "name": g["name"]}));
            return Some(ok(json!({"apps": apps.collect::<Vec<Value>>()})));
        }
        if r.path == BOXES {
            return Some(ok(json!({"sandboxes": self.boxes})));
        }
        let name = r.path.strip_prefix(BOXES)?.strip_prefix('/')?;
        let changed = self.boxes.iter_mut().find(|b| b["name"] == name)?;
        for (key, value) in r.body.as_object()? {
            changed[key] = value.clone();
        }
        // Off is a field that is not there.
        if changed["autostart_app"].is_null() {
            changed.as_object_mut()?.remove("autostart_app");
        }
        Some(ok(changed.clone()))
    }
}

/// An order of `stream-a`.
pub fn order(appid: u32, name: &Value, action: &Value, state: &str) -> Value {
    json!({"appid": appid, "name": name, "action": action, "sandbox": "stream-a", "state": state})
}

/// A game an account owns and has not installed.
pub fn owned(appid: u32, name: &str, size: Option<u64>) -> Value {
    let mut game = json!({
        "appid": appid, "name": name, "linux": false, "installed": false, "place": null,
        "removable": false, "art": false, "prefix": false, "sandboxes": [],
    });
    if let Some(size) = size {
        (game["size_bytes"], game["size_estimated"]) = (json!(size), json!(true));
    }
    game
}

/// One podstage installed in its own folder; `sandboxes` show it.
pub fn installed(appid: u32, name: &str, update: &str, sandboxes: &[&str]) -> Value {
    let mut game = owned(appid, name, Some(6 * GB));
    game["installed"] = json!(true);
    game["removable"] = json!(true);
    game["place"] = json!("shared");
    game["update"] = json!(update);
    game["sandboxes"] = json!(sandboxes);
    game
}

/// Sandbox `name` as its own route lists it; no `apps` shows every game.
pub fn sandbox_box(name: &str, apps: &[u32]) -> Value {
    json!({
        "name": name, "home": "", "home_dir": format!("/srv/homes/{name}"),
        "resolution": "1280x800", "dynamic_resolution": false, "port_base": 52000, "apps": apps,
        "preview_interval_s": 5, "extra_mounts": [], "library_rw": false, "steam": true,
        "surface": "bigpicture", "fec_percent": 20, "keyboard_layout": "us",
        "keyboard_variant": "", "disconnect_grace_min": 0, "autostart_game": null,
        "hidden_games": [], "login": "logged_in", "running": false,
    })
}

/// A host whose library is asked.
pub struct Pc {
    pub side: Side,
    pub stock: Arc<Mutex<Stock>>,
}

impl Pc {
    pub fn new(name: &'static str, sandboxes: &[&str], games: Vec<Value>) -> Pc {
        let sandboxes = sandboxes.iter().map(|s| sandbox(s, true, json!([])));
        let stock = Arc::new(Mutex::new(Stock {
            games,
            sandboxes: sandboxes.collect(),
            running: Vec::new(),
            query: true,
            lists: true,
            right: "manage",
            starting: false,
            steam: Steam::default(),
        }));
        let now = stock.clone();
        let side = Side::with(name, &[], move |r| {
            if r.path == LIBRARY {
                until("the library", || now.lock().expect("stock").lists);
            }
            let mut stock = now.lock().expect("stock");
            if let Some(answer) = stock.steam.answer(r) {
                return Some(answer);
            }
            match r.path.as_str() {
                LIBRARY => Some(ok(json!({"games": stock.games}))),
                "/api/v1/state" => {
                    let running = stock.running.iter().map(|s| session(s)).collect();
                    let mut state = state(running, stock.sandboxes.clone());
                    state["host"]["library"] = json!(stock.query);
                    state["right"] = json!(stock.right);
                    let accounts = &stock.steam.accounts;
                    for (sandbox, _) in accounts {
                        let mut all = state["sandboxes"].as_array_mut().into_iter().flatten();
                        let signed_in = all.find(|s| s["name"] == *sandbox);
                        signed_in.expect("the sandbox")["steam_login"] = json!(true);
                    }
                    state["host"]["steam_orders"] = json!(!accounts.is_empty());
                    if !accounts.is_empty() {
                        state["steam"] = stock.steam.work();
                    }
                    Some(ok(state))
                }
                "/api/v1/jobs/j1" if stock.starting => {
                    let mut job = done_job();
                    job["state"] = json!("running");
                    job["finished"] = Value::Null;
                    Some(ok(job))
                }
                _ => None,
            }
        });
        Pc { side, stock }
    }

    pub fn change(&self, change: impl FnOnce(&mut Stock)) {
        change(&mut self.stock.lock().expect("stock"));
    }

    pub fn count(&self, path: &str) -> usize {
        self.side.host.count(path)
    }

    /// The bodies of what was sent with `method` below `path`.
    pub fn sent(&self, method: &str, path: &str) -> Vec<Value> {
        let all = self.side.host.requests().into_iter();
        let all = all.filter(|r| r.method == method && r.path.starts_with(path));
        all.map(|r| r.body).collect()
    }
}

/// A Steam game in `sandboxes`: no start goes straight into it.
pub fn steam(appid: u32, name: &str, sandboxes: &[&str]) -> Value {
    let held = sandboxes.iter();
    let held: Vec<Value> = held.map(|s| json!({"name": s, "direct": false})).collect();
    json!({
        "id": format!("steam:{appid}"), "name": name, "source": "steam",
        "size_bytes": 6 * GB, "update": "current", "sandboxes": held,
    })
}

/// An own game a start of any of `sandboxes` goes straight into.
pub fn own(id: &str, name: &str, sandboxes: &[&str]) -> Value {
    let held = sandboxes.iter();
    let held: Vec<Value> = held.map(|s| json!({"name": s, "direct": true})).collect();
    json!({"id": id, "name": name, "source": "own", "sandboxes": held})
}

pub fn known(pcs: &[&Pc], home: &Home) -> ClientState {
    let sides: Vec<&Side> = pcs.iter().map(|pc| &pc.side).collect();
    state_of(&sides, home)
}

pub fn page(app: &App) -> &Games {
    match &app.page {
        Page::Games(page) => page,
        _ => panic!("the games"),
    }
}

pub fn listed(app: &App) -> Vec<String> {
    let games = page(app).games.iter();
    games.map(|g| g.name.clone()).collect()
}

pub fn on(app: &App) -> Option<String> {
    page(app).selected().map(|g| g.name.clone())
}

impl Client {
    /// Opens the view with the button of the start page.
    pub fn open_games(&mut self) {
        assert!(matches!(self.app.page, Page::Tiles(_)));
        for _ in 0..3 {
            self.app.act(Action::Move(Dir::Up));
        }
        self.app.act(Action::Move(Dir::Left));
        self.app.act(Action::Confirm);
        assert!(matches!(self.app.page, Page::Games(_)));
    }

    /// Moves the focus to `game`.
    pub fn select(&mut self, game: &str) {
        for _ in 0..page(&self.app).games.len() + 1 {
            self.app.act(Action::Move(Dir::Up));
        }
        self.app.act(Action::Move(Dir::Down));
        while on(&self.app).as_deref() != Some(game) {
            let before = on(&self.app);
            self.app.act(Action::Move(Dir::Down));
            assert_ne!(on(&self.app), before, "{game} is listed");
        }
    }
}

/// A client on the open view, once it lists `games` and every host that
/// answers has: one of them alone may list them all.
pub fn viewing(pcs: &[&Pc], home: &Home, games: &[&str]) -> Client {
    let mut c = Client::of(known(pcs, home), home);
    c.until("the hosts", |a| lines(a).iter().all(String::is_empty));
    c.open_games();
    let held = |pc: &&&Pc| !pc.stock.lock().expect("stock").lists;
    let held = pcs.iter().filter(held).count();
    c.until("the games", |a| {
        let reading = a.pcs().iter().filter(|pc| a.reads_games(pc)).count();
        reading == held && listed(a) == games
    });
    c
}
