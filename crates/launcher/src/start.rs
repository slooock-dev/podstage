//! The game cycle: one game at a time, started through its stub. The window
//! hides once the game's window maps and shows again when the game is gone.
//!
//! The compositor focuses the newest mapped window and falls back to the
//! other on unmap, so only one of launcher and game is mapped while a game
//! shows. An X11 window is seen in the display's list of windows; no list
//! holds a Wayland window, which takes the keyboard focus of the launcher.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;

use podstage_core::run::Runner;
use podstage_core::sys::Procs;
use podstage_proto::GameId;
use podstage_proto::session_files::PlayingFile;
use podstage_sdlui::tr;

use crate::app::Setup;
use crate::games::{self, Game, Library};
use crate::procs::{self, Proc, Reaper, Times};

/// Past this a start without a window offers Show podstage and End game: a
/// first umu start fetches its runtime for a minute.
pub const SLOW_MS: u64 = 30_000;

/// The top-level X windows of the session display.
pub type Windows = Box<dyn Fn() -> BTreeSet<String>>;

pub struct Run {
    pub id: GameId,
    pub name: String,
    pub proc: Proc,
    /// Of the clock of [`Flow::tick`]; negative for a game adopted long after
    /// its start.
    since: i64,
    before: BTreeSet<String>,
    /// The game's window mapped.
    pub window: bool,
    pub slow: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    None,
    /// The game is gone; [`Flow::line`] holds its exit line.
    Ended(GameId),
    /// The game's window mapped, or took the launcher's keyboard focus.
    Window,
    /// The start passed [`SLOW_MS`] without a window.
    Slow,
}

/// The keyboard focus of the launcher's window.
#[derive(Debug, Default, Clone, Copy)]
struct Focus {
    /// Had it since the start of the game, or since the running overlay
    /// opened over it: a window that maps has none yet.
    had: bool,
    has: bool,
}

impl Focus {
    /// Another window took it.
    fn lost(self) -> bool {
        self.had && !self.has
    }
}

pub struct Flow {
    pub lib: Library,
    pub home: PathBuf,
    pub share: PathBuf,
    pub runner: Arc<dyn Runner>,
    pub procs: Arc<dyn Procs>,
    pub times: Times,
    pub lang: String,
    windows: Windows,
    pub run: Option<Run>,
    /// What the last start or end has to say.
    pub line: String,
    /// The log lines of the game that ended last.
    pub said: Vec<String>,
    /// The windows when the running overlay opened: a new one is the game
    /// taking the focus back.
    watch: Option<BTreeSet<String>>,
    focus: Focus,
    reaper: Reaper,
}

impl Flow {
    pub fn new(setup: Setup) -> Flow {
        let lib = games::load(&setup.home);
        let lang = setup.lang.unwrap_or_else(|| match lib.language.as_str() {
            "de" => "de".to_owned(),
            _ => "en".to_owned(),
        });
        Flow {
            lib,
            lang,
            home: setup.home,
            share: setup.share,
            runner: setup.runner,
            procs: setup.procs,
            times: setup.times,
            windows: setup.windows,
            run: None,
            line: String::new(),
            said: Vec::new(),
            watch: None,
            focus: Focus::default(),
            reaper: Reaper::default(),
        }
    }

    /// Whether another one than the game this launcher runs holds `g`'s
    /// prefix lock.
    pub fn elsewhere(&self, g: &Game) -> bool {
        self.run.as_ref().is_none_or(|r| r.id != g.id) && games::lock_held(g)
    }

    /// Starts the game `id`; Err is the line saying why not.
    pub fn play(&mut self, id: &GameId, now: u64) -> Result<(), String> {
        let lang = self.lang.clone();
        if let Some(run) = &self.run {
            return Err(tr(&lang, "{name} is running.", &[("name", &run.name)]));
        }
        let Some(g) = self.lib.game(id) else {
            return Err(String::new());
        };
        let failed = || tr(&lang, "{name} could not start", &[("name", &g.name)]);
        if !g.startable {
            let why = games::reason_text(&lang, g);
            return Err(if why.is_empty() { failed() } else { why });
        }
        if self.elsewhere(g) {
            return Err(tr(&lang, "{name} runs elsewhere", &[("name", &g.name)]));
        }
        if games::launch_held(&self.share, self.lib.started) {
            return Err(tr(
                &lang,
                "Steam holds a game launch. Answer it before starting a game.",
                &[],
            ));
        }
        let before = (self.windows)();
        let proc = procs::start(self.runner.clone(), &self.home, &g.id, &g.stub).map_err(|e| {
            log::warn!("{}: {e}", g.stub.display());
            failed()
        })?;
        self.run = Some(Run {
            id: g.id.clone(),
            name: g.name.clone(),
            proc,
            since: now as i64,
            before,
            window: false,
            slow: false,
        });
        self.focus = Focus::default();
        self.line.clear();
        Ok(())
    }

    /// Takes over the running game of an earlier launcher of this session.
    /// Its window counts as shown.
    pub fn adopt(&mut self, now: u64) -> bool {
        let Some((record, proc)) = procs::adopt(&self.lib, &self.home, self.procs.as_ref()) else {
            return false;
        };
        let PlayingFile {
            id, name, since, ..
        } = record;
        let name = self.lib.game(&id).map_or(name, |g| g.name.clone());
        // An unreadable start time counts as a long run: no exit line.
        let ran = age_seconds(&since).unwrap_or(i64::MAX / 2000);
        self.run = Some(Run {
            id,
            name,
            proc,
            since: (now as i64).saturating_sub(ran.saturating_mul(1000)),
            before: BTreeSet::new(),
            window: true,
            slow: false,
        });
        true
    }

    /// Starts the autostart game the first time a launcher of this session
    /// asks; true when started.
    pub fn autostart(&mut self, now: u64) -> bool {
        let Some(id) = games::autostart_due(&self.lib, &self.home) else {
            return false;
        };
        match self.play(&id, now) {
            Ok(()) => true,
            Err(line) => {
                self.line = line;
                false
            }
        }
    }

    /// Whether the launcher's window has the keyboard focus now, told in
    /// each round of its loop. A focus lost while a game starts, or under
    /// the running overlay, is the game's window, seen at the next
    /// [`Flow::tick`]; at any other time it means nothing.
    pub fn focus(&mut self, has: bool) {
        self.focus.has = has;
        self.focus.had |= has;
    }

    pub fn tick(&mut self, now: u64) -> Event {
        self.reaper.sweep(self.procs.as_ref());
        let Some(run) = &mut self.run else {
            return Event::None;
        };
        if !procs::running(self.procs.as_ref(), &run.id, &run.proc) {
            let status = run.proc.poll(self.procs.as_ref()).unwrap_or(0);
            let seconds = (now as i64).saturating_sub(run.since) as f64 / 1000.0;
            let id = run.id.clone();
            self.said = run.proc.said();
            self.line = procs::exit_line(&self.lang, status, seconds, &run.name, &self.said);
            self.run = None;
            self.watch = None;
            return Event::Ended(id);
        }
        if let Some(watch) = &self.watch {
            if self.focus.lost() || (self.windows)().difference(watch).next().is_some() {
                self.watch = None;
                run.window = true;
                return Event::Window;
            }
            return Event::None;
        }
        if run.window {
            return Event::None;
        }
        if self.focus.lost() || (self.windows)().difference(&run.before).next().is_some() {
            run.window = true;
            return Event::Window;
        }
        if !run.slow && (now as i64).saturating_sub(run.since) >= SLOW_MS as i64 {
            run.slow = true;
            return Event::Slow;
        }
        Event::None
    }

    /// The running overlay opened: [`Flow::tick`] reports a window that maps
    /// under it. Left up, the overlay's pad grab would leave the game deaf.
    pub fn watch_windows(&mut self) {
        self.watch = Some((self.windows)());
        self.focus.had = false;
    }

    pub fn unwatch_windows(&mut self) {
        self.watch = None;
    }

    /// [`procs::end`] of the running game, on this thread.
    pub fn end_game_blocking(&self) -> bool {
        self.run
            .as_ref()
            .is_none_or(|r| procs::end(self.procs.as_ref(), &self.home, &r.id, &r.proc, self.times))
    }
}

/// Seconds since the ISO stamp `since` (UTC, as the runner writes it).
fn age_seconds(since: &str) -> Option<i64> {
    let day = games::day_of(since)?;
    let clock = since.get(11..19)?;
    let mut parts = clock.split(':').map(|p| p.parse::<i64>().ok());
    let (h, m, s) = (parts.next()??, parts.next()??, parts.next()??);
    let then = day * 86_400 + h * 3600 + m * 60 + s;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs();
    Some((now as i64 - then).max(0))
}
