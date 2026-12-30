//! The launcher: the home screen, the overlay stack, and what the pad, the
//! game cycle and the service's answers do to them. No SDL: [`crate::window`]
//! drives it, tests call it.

mod end;
mod input;
#[cfg(test)]
mod pointer_tests;
mod view;

use end::{Ending, Waiting};

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::thread;
use std::time::SystemTime;

use podstage_core::run::Runner;
use podstage_core::sys::Procs;
use podstage_proto::GameId;
use podstage_proto::api::Side;
use podstage_proto::session_files::{RequestFile, RequestOp};
use podstage_sdlui::input::Button;
use podstage_sdlui::widgets::{Frame, Image, color};
use podstage_sdlui::{Action, Bind, Dir, Hints, tr};

use crate::art::ArtCache;
use crate::details::{self, Facts};
use crate::games::{self, Game, HERO_ART, Save, TILE_ART};
use crate::home::{self, Mark, Rows, Tile};
use crate::menu;
use crate::overlay::{self, Choice, FIRST_ID, Kind, Panel};
use crate::procs::{self, Times};
use crate::requests;
use crate::start::{Event, Flow, Windows};
use crate::volume;

const FLOW_MS: u64 = 500;
const MARKS_MS: u64 = 5000;
/// What [`Launcher::new`] needs from outside.
pub struct Setup {
    pub home: PathBuf,
    /// The share dir's app folder, where `launch.json` lies.
    pub share: PathBuf,
    pub runner: Arc<dyn Runner>,
    pub procs: Arc<dyn Procs>,
    pub windows: Windows,
    /// None: the games list's language.
    pub lang: Option<String>,
    pub times: Times,
}

#[derive(Debug, Default, Clone, Copy)]
struct Seen {
    mark: Mark,
    save: Option<Save>,
}

pub struct Launcher {
    pub flow: Flow,
    rows: Rows,
    overlays: Vec<Panel>,
    visible: bool,
    grab: bool,
    /// The pointer was last on a button or a game that is listed no more:
    /// the confirm of that click does nothing.
    missed: bool,
    note: String,
    volume: u8,
    /// Counts changes of the overlay stack: the window ends a running hold on
    /// one, so no hold acts on a box that did not show it.
    generation: u64,
    ending: Option<(Ending, Receiver<bool>)>,
    waiting: Option<Waiting>,
    failures: HashMap<GameId, Vec<String>>,
    seen: BTreeMap<GameId, Seen>,
    played: BTreeMap<String, String>,
    images: RefCell<ArtCache>,
    now: u64,
    next_flow: u64,
    next_marks: u64,
    dirty: bool,
}

impl Launcher {
    pub fn new(setup: Setup) -> Launcher {
        let mut l = Launcher {
            flow: Flow::new(setup),
            rows: Rows::default(),
            overlays: Vec::new(),
            visible: true,
            grab: false,
            missed: false,
            note: String::new(),
            volume: volume::START,
            generation: 0,
            ending: None,
            waiting: None,
            failures: HashMap::new(),
            seen: BTreeMap::new(),
            played: BTreeMap::new(),
            images: RefCell::new(ArtCache::default()),
            now: 0,
            next_flow: 0,
            next_marks: 0,
            dirty: true,
        };
        l.refresh();
        l
    }

    /// Takes over a running game of an earlier launcher, else starts the
    /// session's autostart game.
    pub fn start(&mut self) {
        if self.flow.adopt(self.now) {
            self.visible = false;
        } else if self.flow.autostart(self.now) {
            self.open(self.starting_panel(false));
        } else {
            self.note = self.flow.line.clone();
        }
        self.update_marks();
    }

    pub fn top(&self) -> Option<&Panel> {
        self.overlays.last()
    }

    pub fn note(&self) -> &str {
        &self.note
    }

    pub fn visible(&self) -> bool {
        self.visible
    }

    pub fn grabbed(&self) -> bool {
        self.grab
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Whether the picture changed since this was last asked.
    pub fn take_dirty(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }

    fn lang(&self) -> &str {
        &self.flow.lang
    }

    fn open(&mut self, panel: Panel) {
        self.overlays.push(panel);
        self.changed();
    }

    fn changed(&mut self) {
        // A release missed on the view before this one confirms nothing here,
        // and its confirm may have been dropped unbound.
        self.missed = false;
        self.generation += 1;
        self.dirty = true;
    }

    /// Closes the top overlay; the running one releases the pads.
    fn close(&mut self) {
        if let Some(panel) = self.overlays.pop() {
            if panel.kind == Kind::Running {
                self.grab = false;
                self.flow.unwatch_windows();
            }
            self.changed();
        }
    }

    fn close_where(&mut self, gone: impl Fn(Kind) -> bool) {
        let kept = self.overlays.len();
        let running = self
            .overlays
            .iter()
            .any(|p| p.kind == Kind::Running && gone(p.kind));
        self.overlays.retain(|p| !gone(p.kind));
        if running {
            self.grab = false;
            self.flow.unwatch_windows();
        }
        if kept != self.overlays.len() {
            self.changed();
        }
    }

    fn close_all(&mut self) {
        self.close_where(|_| true);
    }

    fn run_name(&self) -> String {
        self.flow
            .run
            .as_ref()
            .map(|r| r.name.clone())
            .unwrap_or_default()
    }

    fn starting_panel(&self, slow: bool) -> Panel {
        overlay::starting(self.lang(), &self.run_name(), slow)
    }

    /// Rebuilds the rows (played.json may have changed) and the marks.
    fn refresh(&mut self) {
        self.played = games::read_played(&self.flow.home);
        let ids = |list: Vec<&Game>| list.iter().map(|g| g.id.clone()).collect();
        let recent = ids(games::recent(&self.flow.lib, &self.played));
        let all = ids(games::all_games(&self.flow.lib));
        self.rows.set(recent, all);
        self.update_marks();
    }

    /// How many decoded pictures are kept, at most [`art::CAP`].
    pub fn art_cached(&self) -> usize {
        self.images.borrow().len()
    }

    fn update_marks(&mut self) {
        let running = self.flow.run.as_ref().map(|r| r.id.clone());
        let unsynced = games::unsynced(&self.flow.home, self.flow.lib.started);
        let seen = self
            .flow
            .lib
            .games
            .iter()
            .map(|g| {
                let mut save = games::save_state(g);
                let held = running.as_ref() != Some(&g.id) && games::lock_held(g);
                // A conflict stays one; a game without save sync has none
                // to miss; "in sync" is not said of saves that sync in
                // another session or not at all in this one.
                if !matches!(save, Save::Conflict | Save::None)
                    && (unsynced.contains(&g.id) || (held && save == Save::InSync))
                {
                    save = Save::Elsewhere;
                }
                let mark = if running.as_ref() == Some(&g.id) {
                    Mark::Running
                } else if self.flow.elsewhere(g) {
                    Mark::Elsewhere
                } else if save == Save::Conflict {
                    Mark::Conflict
                } else if !g.startable {
                    Mark::Off
                } else {
                    Mark::None
                };
                let seen = Seen {
                    mark,
                    save: Some(save),
                };
                (g.id.clone(), seen)
            })
            .collect();
        self.seen = seen;
        self.dirty = true;
    }

    fn save_of(&self, id: &GameId) -> Save {
        self.seen.get(id).and_then(|s| s.save).unwrap_or(Save::None)
    }

    fn conflicts(&self) -> Vec<&Game> {
        self.flow
            .lib
            .games
            .iter()
            .filter(|g| games::save_state(g) == Save::Conflict)
            .collect()
    }

    /// Starts the game `id`, or opens the running overlay while one runs.
    pub fn play(&mut self, id: &GameId) {
        if self.flow.run.is_some() {
            self.guide();
            return;
        }
        match self.flow.play(id, self.now) {
            Ok(()) => {
                self.note.clear();
                self.failures.remove(id);
                self.open(self.starting_panel(false));
                self.update_marks();
            }
            Err(line) => {
                self.note = line;
                self.dirty = true;
            }
        }
    }

    /// Guide: over the running game, the overlay, the pads grabbed.
    pub fn guide(&mut self) {
        if self.flow.run.is_none()
            || self
                .top()
                .is_some_and(|p| matches!(p.kind, Kind::Running | Kind::Busy))
        {
            return;
        }
        self.close_all();
        self.visible = true;
        self.update_marks();
        let mut panel = match self.ending {
            Some((Ending::Game, _)) => {
                overlay::ending(self.lang(), Kind::Running, &self.run_name())
            }
            _ => overlay::running(self.lang(), &self.run_name()),
        };
        if let Some(run) = &self.flow.run
            && self.save_of(&run.id) == Save::Elsewhere
        {
            let line = games::save_text(self.lang(), Save::Elsewhere, &run.name);
            panel = panel.line(line, color::SECONDARY);
        }
        self.open(panel);
        // Last, once the overlay that releases both on close is up.
        self.flow.watch_windows();
        self.grab = true;
    }

    fn back_to_game(&mut self) {
        self.close_all();
        let Some(run) = &self.flow.run else {
            return;
        };
        if run.window {
            self.visible = false;
        } else {
            let slow = run.slow;
            self.open(self.starting_panel(slow));
        }
    }

    /// Time passes: the game cycle, the end of a game, the service's answer.
    pub fn tick(&mut self, now: u64) {
        self.now = now;
        self.tick_ending();
        self.tick_answer();
        if now >= self.next_flow {
            self.next_flow = now + FLOW_MS;
            self.tick_flow();
        }
        if self.visible && now >= self.next_marks {
            self.next_marks = now + MARKS_MS;
            self.update_marks();
        }
    }

    fn tick_flow(&mut self) {
        match self.flow.tick(self.now) {
            Event::None => {}
            Event::Window => {
                if !self.top().is_some_and(|p| p.kind == Kind::Busy) {
                    self.close_all();
                    self.visible = false;
                }
            }
            Event::Slow => {
                if self.ending.is_none() {
                    let panel = self.starting_panel(true);
                    for p in &mut self.overlays {
                        if p.kind == Kind::Starting {
                            *p = panel.clone();
                        }
                    }
                    self.changed();
                }
            }
            Event::Ended(id) => {
                if !matches!(self.ending, Some((Ending::Session, _))) {
                    self.ending = None;
                }
                if !self.flow.line.is_empty() {
                    let tail = procs::tail(&self.flow.said, 5);
                    self.failures.insert(id.clone(), tail);
                }
                self.close_where(|k| k != Kind::Busy);
                self.visible = true;
                self.refresh();
                self.note = self.flow.line.clone();
                self.rows.focus_game(&id);
            }
        }
    }
}
