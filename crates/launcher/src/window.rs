//! The launcher's window on the shared loop ([`Ui`]): pads from
//! [`crate::pads`], keyboard, mouse and touch from SDL. SDL's gamepad
//! subsystem stays off: the pads must reach the launcher while it is hidden
//! and be grabbed, which SDL does neither.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;
use std::time::Duration;

use podstage_core::run::{Cmd, Outcome, Runner};
use podstage_sdlui::input::Raw;
use podstage_sdlui::sdl3::render::TextureCreator;
use podstage_sdlui::sdl3::video::{self, WindowContext, WindowPos};
use podstage_sdlui::widgets::Frame;
use podstage_sdlui::{Action, Cache, Error, Hints, Hook, Next, Options, Router, Screen, Shot, Ui};

use crate::app::Launcher;
use crate::pads::{Backend, PadEvent, Pads};

const SCAN_MS: u64 = 1000;

/// The window ids of `xwininfo -root -children`.
pub fn parse_top_level(text: &str) -> BTreeSet<String> {
    text.lines()
        .filter(|l| l.starts_with([' ', '\t']))
        .filter_map(|l| l.split_whitespace().next())
        .filter(|w| {
            w.strip_prefix("0x")
                .is_some_and(|h| !h.is_empty() && h.bytes().all(|b| b.is_ascii_hexdigit()))
        })
        .map(str::to_owned)
        .collect()
}

/// The root window's children, empty when `xwininfo` fails: then no new
/// window is ever seen and "Starting" stays up to its limit.
pub fn top_level_ids(runner: &dyn Runner) -> BTreeSet<String> {
    let cmd = Cmd::new("xwininfo")
        .args(["-root", "-children"])
        .timeout(Duration::from_secs(3));
    match runner.run(&cmd) {
        Outcome::Ran { status: 0, out, .. } => parse_top_level(&out),
        other => {
            log::warn!("{}: {other:?}", cmd.display());
            BTreeSet::new()
        }
    }
}

/// The router's one screen: the launcher.
struct Front(Rc<RefCell<Launcher>>);

impl Screen for Front {
    fn view(&self, f: &mut Frame) {
        self.0.borrow().view(f);
    }

    fn on(&mut self, a: Action) -> Next {
        self.0.borrow_mut().on(a);
        Next::Redraw
    }

    fn point(&mut self, id: usize) {
        self.0.borrow_mut().point(id);
    }

    fn tick(&mut self, now: u64) -> Next {
        let mut launcher = self.0.borrow_mut();
        launcher.tick(now);
        if launcher.take_dirty() {
            Next::Redraw
        } else {
            Next::Stay
        }
    }

    fn hints(&self) -> Option<Hints> {
        Some(self.0.borrow().hints())
    }
}

/// What the loop keeps of the launcher between rounds.
struct State {
    launcher: Rc<RefCell<Launcher>>,
    shown: bool,
    generation: u64,
    next_scan: u64,
    /// The window covers its display by its own size.
    fill: bool,
    /// The display it was last sized to.
    placed: Option<(i32, i32, u32, u32)>,
}

impl State {
    /// Sizes the window to its display, again when that changes: a resume
    /// brings another mode. ferriscope leaves a fullscreen window of a
    /// program that is not Steam at its own size and scales it, so black
    /// bars show.
    fn cover(&mut self, window: &mut video::Window) {
        if !self.fill {
            return;
        }
        let Ok(b) = window.get_display().and_then(|d| d.get_bounds()) else {
            return;
        };
        let at = (b.x(), b.y(), b.width(), b.height());
        if self.placed != Some(at) {
            self.placed = Some(at);
            window.set_position(WindowPos::Positioned(at.0), WindowPos::Positioned(at.1));
            if let Err(e) = window.set_size(at.2, at.3) {
                log::warn!("the window does not cover the display: {e}");
            }
        }
    }
}

/// The launcher's part of a round, with the pads of that round.
struct Round<'a, B: Backend> {
    state: &'a mut State,
    pads: &'a mut Pads<B>,
}

impl<B: Backend> Hook for Round<'_, B> {
    fn input(&mut self, router: &mut Router, now: u64) {
        if now >= self.state.next_scan {
            self.state.next_scan = now + SCAN_MS;
            self.pads.scan();
        }
        for event in self.pads.poll() {
            match event {
                PadEvent::Guide => self.state.launcher.borrow_mut().guide(),
                // Hidden, the game owns the pad.
                PadEvent::Raw(raw) => {
                    if self.state.shown || matches!(raw, Raw::PadGone { .. }) {
                        router.input(raw, now);
                    }
                }
            }
        }
    }

    fn ticked(&mut self, router: &mut Router, window: &mut video::Window) -> bool {
        self.state
            .launcher
            .borrow_mut()
            .flow
            .focus(window.has_input_focus());
        let (visible, grab, generation) = {
            let l = self.state.launcher.borrow();
            (l.visible(), l.grabbed(), l.generation())
        };
        if generation != self.state.generation {
            self.state.generation = generation;
            router.reset();
        }
        self.pads.grab(grab);
        if visible != self.state.shown {
            self.state.shown = visible;
            if visible {
                window.show();
                window.raise();
            } else {
                window.hide();
            }
            router.reset();
            router.invalidate();
        }
        self.state.cover(window);
        self.state.shown
    }
}

pub struct Window {
    ui: Ui,
    state: State,
}

impl Window {
    /// `fullscreen`: the window covers its display, else it is `width` x
    /// `height`. A Wayland compositor is asked for that; under X11 the
    /// window sizes itself.
    pub fn new(
        launcher: Rc<RefCell<Launcher>>,
        width: u32,
        height: u32,
        fullscreen: bool,
    ) -> Result<Window, Error> {
        let options = Options {
            title: "podstage".to_owned(),
            width,
            height,
            fullscreen: false,
        };
        let generation = launcher.borrow().generation();
        let mut ui = Ui::without_gamepads(options, Box::new(Front(launcher.clone())))?;
        let window = ui.window_mut();
        let wayland = window.subsystem().current_video_driver() == "wayland";
        if fullscreen
            && wayland
            && let Err(e) = window.set_fullscreen(true)
        {
            log::warn!("no fullscreen: {e}");
        }
        let fill = fullscreen && !wayland;
        if fill {
            window.set_bordered(false);
        }
        let mut state = State {
            launcher,
            shown: true,
            generation,
            next_scan: 0,
            fill,
            placed: None,
        };
        state.cover(window);
        Ok(Window { ui, state })
    }

    /// What makes this window's textures, for a [`Cache`].
    pub fn textures(&self) -> TextureCreator<WindowContext> {
        self.ui.textures()
    }

    /// The window as it is drawn now, every motion ended.
    pub fn shot(&mut self) -> Result<Shot, Error> {
        let creator = self.textures();
        let mut cache = Cache::new(&creator)?;
        self.ui.shot(&mut cache)
    }

    /// The window has the size of its display.
    pub fn covers_display(&mut self) -> bool {
        let window = self.ui.window_mut();
        let display = window.get_display().and_then(|d| d.get_bounds());
        display.is_ok_and(|b| window.size() == (b.width(), b.height()))
    }

    /// Runs until the window is closed.
    pub fn run<B: Backend>(&mut self, mut pads: Pads<B>) -> Result<(), Error> {
        let creator = self.textures();
        let mut cache = Cache::new(&creator)?;
        while self.step(&mut pads, &mut cache)? {}
        Ok(())
    }

    /// One round of the loop; false when the window is closed.
    pub fn step<B: Backend>(
        &mut self,
        pads: &mut Pads<B>,
        cache: &mut Cache,
    ) -> Result<bool, Error> {
        let mut round = Round {
            state: &mut self.state,
            pads,
        };
        self.ui.step_with(cache, &mut round)
    }
}
