//! The SDL window and the loop: pads from [`crate::pads`], keyboard, mouse
//! and touch from SDL, both through the widget router. SDL's gamepad
//! subsystem stays off: the pads must reach the launcher while it is hidden
//! and be grabbed, which SDL does neither.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;
use std::time::Duration;

use podstage_core::run::{Cmd, Outcome, Runner};
use podstage_sdlui::input::Raw;
use podstage_sdlui::sdl3;
use podstage_sdlui::sdl3::event::{Event, WindowEvent};
use podstage_sdlui::sdl3::mouse::MouseButton;
use podstage_sdlui::sdl3::pixels::{Color, PixelFormat};
use podstage_sdlui::sdl3::render::{TextureCreator, WindowCanvas};
use podstage_sdlui::sdl3::video::WindowContext;
use podstage_sdlui::ui::{Shot, key_raw};
use podstage_sdlui::widgets::{Frame, color};
use podstage_sdlui::{Action, Cache, Hints, Next, Router, Screen, scale};

use crate::app::Launcher;
use crate::pads::{Backend, PadEvent, Pads};

const FRAME_MS: u64 = 33;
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

    fn hints(&self) -> Option<Hints> {
        Some(self.0.borrow().hints())
    }
}

/// An SDL call that failed.
#[derive(Debug)]
pub struct Error(String);

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

fn failed(e: impl std::fmt::Display) -> Error {
    Error(e.to_string())
}

pub struct Window {
    canvas: WindowCanvas,
    events: sdl3::EventPump,
    router: Router,
    launcher: Rc<RefCell<Launcher>>,
    shown: bool,
    generation: u64,
    _sdl: sdl3::Sdl,
}

impl Window {
    pub fn new(
        launcher: Rc<RefCell<Launcher>>,
        width: u32,
        height: u32,
        fullscreen: bool,
    ) -> Result<Window, Error> {
        let sdl = sdl3::init().map_err(failed)?;
        let video = sdl.video().map_err(failed)?;
        let mut window = video.window("podstage", width, height);
        window.resizable().high_pixel_density();
        if fullscreen {
            window.fullscreen();
        }
        sdl3::hint::set("SDL_RENDER_VSYNC", "1");
        let canvas = window.build().map_err(failed)?.into_canvas();
        let generation = launcher.borrow().generation();
        Ok(Window {
            canvas,
            events: sdl.event_pump().map_err(failed)?,
            router: Router::new(Box::new(Front(launcher.clone()))),
            launcher,
            shown: true,
            generation,
            _sdl: sdl,
        })
    }

    fn size(&self) -> Result<(f32, f32), Error> {
        let (w, h) = self.canvas.output_size().map_err(failed)?;
        let k = scale(h.max(1));
        Ok((k, w as f32 / k))
    }

    fn paint(&mut self, cache: &mut Cache, now: u64) -> Result<(), Error> {
        let (k, width) = self.size()?;
        let frame = self.router.frame(width, now);
        let ink = color::BACKGROUND;
        self.canvas.set_draw_color(Color::RGB(ink.0, ink.1, ink.2));
        self.canvas.clear();
        cache
            .paint_over(&mut self.canvas, &frame, k)
            .map_err(failed)
    }

    /// The window as it is drawn now, every motion ended.
    pub fn shot(&mut self) -> Result<Shot, Error> {
        let creator: TextureCreator<WindowContext> = self.canvas.texture_creator();
        let mut cache = Cache::new(&creator).map_err(failed)?;
        self.router.settle();
        self.paint(&mut cache, sdl3::timer::ticks())?;
        let shot = self.canvas.read_pixels(None).map_err(failed)?;
        let shot = shot.convert_format(PixelFormat::RGBA32).map_err(failed)?;
        self.router.invalidate();
        Ok(Shot::from(shot))
    }

    /// A pointer position in logical units.
    fn point(&self, x: f32, y: f32) -> (f32, f32) {
        let (_, h) = self.canvas.window().size();
        let k = scale(h.max(1));
        (x / k, y / k)
    }

    /// One SDL event to the router; false to quit.
    fn event(&mut self, event: Event, cache: &mut Cache) -> bool {
        let now = sdl3::timer::ticks();
        let raw = match event {
            Event::Quit { .. } => return false,
            Event::Window {
                win_event: WindowEvent::FocusLost | WindowEvent::Hidden,
                ..
            } => {
                self.router.reset();
                None
            }
            Event::Window {
                win_event:
                    WindowEvent::Exposed | WindowEvent::Shown | WindowEvent::PixelSizeChanged(..),
                ..
            } => {
                self.router.invalidate();
                None
            }
            Event::RenderTargetsReset { .. } | Event::RenderDeviceReset { .. } => {
                cache.clear();
                self.router.invalidate();
                None
            }
            Event::MouseWheel { y, .. } => Some(Raw::Wheel { y }),
            Event::KeyDown {
                keycode: Some(k),
                repeat,
                ..
            } => key_raw(k, true, repeat),
            Event::KeyUp {
                keycode: Some(k), ..
            } => key_raw(k, false, false),
            Event::MouseButtonDown {
                mouse_btn: MouseButton::Left,
                x,
                y,
                ..
            } => {
                let (x, y) = self.point(x, y);
                Some(Raw::PointerDown { x, y })
            }
            Event::MouseButtonUp {
                mouse_btn: MouseButton::Left,
                x,
                y,
                ..
            } => {
                let (x, y) = self.point(x, y);
                Some(Raw::PointerUp { x, y })
            }
            Event::MouseMotion { x, y, .. } => {
                let (x, y) = self.point(x, y);
                Some(Raw::PointerMove { x, y })
            }
            _ => None,
        };
        if let Some(raw) = raw {
            self.router.input(raw, now);
        }
        true
    }

    /// Runs until the window is closed.
    pub fn run<B: Backend>(&mut self, mut pads: Pads<B>) -> Result<(), Error> {
        let creator: TextureCreator<WindowContext> = self.canvas.texture_creator();
        let mut cache = Cache::new(&creator).map_err(failed)?;
        let mut next_scan = 0;
        loop {
            let mut event = self
                .events
                .wait_event_timeout(Duration::from_millis(FRAME_MS));
            while let Some(e) = event {
                if !self.event(e, &mut cache) {
                    return Ok(());
                }
                event = self.events.poll_event();
            }
            let now = sdl3::timer::ticks();
            if now >= next_scan {
                next_scan = now + SCAN_MS;
                pads.scan();
            }
            for event in pads.poll() {
                match event {
                    PadEvent::Guide => self.launcher.borrow_mut().guide(),
                    // Hidden, the game owns the pad.
                    PadEvent::Raw(raw) => {
                        if self.shown || matches!(raw, Raw::PadGone { .. }) {
                            self.router.input(raw, now);
                        }
                    }
                }
            }
            self.router.tick(now);
            self.launcher.borrow_mut().tick(now);
            let (visible, grab, generation, dirty) = {
                let mut l = self.launcher.borrow_mut();
                (l.visible(), l.grabbed(), l.generation(), l.take_dirty())
            };
            if generation != self.generation {
                self.generation = generation;
                self.router.reset();
            }
            if dirty {
                self.router.invalidate();
            }
            pads.grab(grab);
            if visible != self.shown {
                self.shown = visible;
                let window = self.canvas.window_mut();
                if visible {
                    window.show();
                    window.raise();
                } else {
                    window.hide();
                }
                self.router.reset();
                self.router.invalidate();
            }
            if self.shown && self.router.redraw_due(now) {
                self.paint(&mut cache, now)?;
                self.canvas.present();
            }
        }
    }
}
