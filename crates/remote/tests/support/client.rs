//! A signed-in client whose screens are ticked as the window loop ticks them.

use podstage_remote::args::StartMode;
use podstage_remote::flow::Status;
use podstage_remote::screens::{App, Page};
use podstage_remote::state::ClientState;
use podstage_sdlui::{Action, Dir};

use super::*;

pub use podstage_testkit::sid;

pub fn signed_in(base: &str) -> ClientState {
    ClientState {
        host: base.to_owned(),
        token: "test-token".to_owned(),
        device: "tablet".to_owned(),
        ..ClientState::default()
    }
}

pub struct Client {
    pub app: App,
    pub now: u64,
}

impl Client {
    pub fn new(host: &FakeHost, home: &Home) -> Client {
        let app = App::new(home.env(), signed_in(&host.base), StartMode::Tiles, "", "");
        Client { app, now: 0 }
    }

    /// A client that knows several hosts, the first used last.
    pub fn of(state: ClientState, home: &Home) -> Client {
        let app = App::new(home.env(), state, StartMode::Tiles, "", "");
        Client { app, now: 0 }
    }

    /// Ticks like the window loop until `ready`.
    pub fn until(&mut self, what: &str, ready: impl Fn(&App) -> bool) {
        until(what, || {
            self.now += 100;
            self.app.tick(self.now);
            ready(&self.app)
        });
    }

    pub fn open_first_tile(&mut self) {
        self.until("the tiles", |a| !a.shown().is_empty());
        self.app.act(Action::Confirm);
        assert!(matches!(self.app.page, Page::Session(_)));
    }

    pub fn status(&self) -> Option<Status> {
        self.app
            .host()
            .local
            .get(&sid("stream-a"))
            .and_then(|l| l.status.clone())
    }

    pub fn text(&self) -> String {
        let lines = self.app.session_lines(&sid("stream-a"));
        lines
            .into_iter()
            .map(|(l, _)| l)
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// Moves to the top and presses the row `down` steps below it.
pub fn press(app: &mut App, down: usize) {
    for _ in 0..12 {
        app.act(Action::Move(Dir::Up));
    }
    for _ in 0..down {
        app.act(Action::Move(Dir::Down));
    }
    app.act(Action::Confirm);
}
