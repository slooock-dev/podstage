//! The window: SDL's events to the [`Router`], its frames onto the screen.

use std::collections::HashMap;
use std::fmt;
use std::time::Duration;

use sdl3::EventPump;
use sdl3::event::{Event, WindowEvent};
use sdl3::gamepad::{Axis, Button as SdlButton, Gamepad};
use sdl3::hint::Hint;
use sdl3::keyboard::{Keycode, Mod};
use sdl3::mouse::MouseButton;
use sdl3::pixels::PixelFormat;
use sdl3::render::{TextureCreator, WindowCanvas};
use sdl3::surface::Surface;
use sdl3::video::WindowContext;

use crate::input::{Key, PadButton, Raw, StickAxis};
use crate::paint::Cache;
use crate::router::{FRAME_MS, Router, Screen};
use crate::scale::scale;
use crate::steam::{self, Focus, Gate, Traits};

/// An SDL call that failed.
#[derive(Debug)]
pub struct Error(String);

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

pub(crate) fn failed(e: impl fmt::Display) -> Error {
    Error(e.to_string())
}

#[derive(Debug, Clone)]
pub struct Options {
    pub title: String,
    /// Window size in pixels, ignored when fullscreen.
    pub width: u32,
    pub height: u32,
    pub fullscreen: bool,
}

/// Makes SDL draw without a display, for tests. Before [`Ui::new`].
pub fn headless() {
    for (name, value) in [
        ("SDL_VIDEO_DRIVER", "offscreen"),
        ("SDL_RENDER_DRIVER", "software"),
        ("SDL_AUDIO_DRIVER", "dummy"),
    ] {
        sdl3::hint::set_with_priority(name, value, &Hint::Override);
    }
}

/// What an owner of the loop adds to a [`Ui::step_with`]; `()` adds nothing.
pub trait Hook {
    /// After SDL's events, before time passes: input from outside SDL.
    fn input(&mut self, _router: &mut Router, _now: u64) {}

    /// A pad's button before it is input of the router. True: it is not.
    fn pad(&mut self, _pad: u32, _button: SdlButton, _down: bool, _traits: &Traits) -> bool {
        false
    }

    /// The pad is gone, whatever was held on it.
    fn pad_gone(&mut self, _pad: u32) {}

    /// Before the frame is drawn. False draws none, for a hidden window.
    fn ticked(&mut self, _router: &mut Router, _window: &mut sdl3::video::Window) -> bool {
        true
    }
}

impl Hook for () {}

/// The pixels of the window as drawn.
pub struct Shot(Surface<'static>);

/// A window's pixels read as RGBA32; another layout reads wrong colours.
impl From<Surface<'static>> for Shot {
    fn from(rgba: Surface<'static>) -> Shot {
        Shot(rgba)
    }
}

impl Shot {
    /// The pixels as a PNG file's bytes, opaque: the window's alpha is
    /// not part of the picture.
    pub fn png(&self) -> Result<Vec<u8>, Error> {
        let (w, h, pitch) = (self.0.width(), self.0.height(), self.0.pitch() as usize);
        let rows = self.0.with_lock(|p| {
            (0..h as usize)
                .flat_map(|y| {
                    let row = &p[y * pitch..y * pitch + w as usize * 4];
                    row.as_chunks::<4>()
                        .0
                        .iter()
                        .flat_map(|&[r, g, b, _]| [r, g, b])
                })
                .collect::<Vec<u8>>()
        });
        let mut out = Vec::new();
        let mut enc = png::Encoder::new(&mut out, w, h);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        let mut writer = enc.write_header().map_err(failed)?;
        writer.write_image_data(&rows).map_err(failed)?;
        writer.finish().map_err(failed)?;
        Ok(out)
    }

    /// Red, green, blue at `x`, `y`; black outside.
    pub fn pixel(&self, x: u32, y: u32) -> (u8, u8, u8) {
        let at = y as usize * self.0.pitch() as usize + x as usize * 4;
        if x >= self.0.width() || y >= self.0.height() {
            return (0, 0, 0);
        }
        self.0.with_lock(|p| (p[at], p[at + 1], p[at + 2]))
    }
}

/// The window, its pads and the screens on it. Belongs to the thread that
/// made it, one per process.
pub struct Ui {
    canvas: WindowCanvas,
    events: EventPump,
    router: Router,
    pads: HashMap<u32, (Gamepad, Traits)>,
    /// The Deck's Steam menu takes the pads Steam does not hold back itself.
    gate: Gate,
    focus: Focus,
    /// None: SDL's gamepad subsystem is off.
    gamepads: Option<sdl3::GamepadSubsystem>,
    keyboard: sdl3::keyboard::TextInputUtil,
    clipboard: sdl3::clipboard::ClipboardUtil,
    typing: bool,
    /// The renderer lost its textures.
    lost: bool,
    _sdl: sdl3::Sdl,
}

impl Ui {
    pub fn new(options: Options, screen: Box<dyn Screen>) -> Result<Ui, Error> {
        Ui::open(options, screen, true)
    }

    /// Like [`Ui::new`], but SDL reads no gamepad: the owner feeds its own
    /// through a [`Hook`].
    pub fn without_gamepads(options: Options, screen: Box<dyn Screen>) -> Result<Ui, Error> {
        Ui::open(options, screen, false)
    }

    fn open(options: Options, screen: Box<dyn Screen>, gamepads: bool) -> Result<Ui, Error> {
        let sdl = sdl3::init().map_err(failed)?;
        let video = sdl.video().map_err(failed)?;
        let mut window = video.window(&options.title, options.width, options.height);
        window.resizable().high_pixel_density();
        if options.fullscreen {
            window.fullscreen();
        }
        sdl3::hint::set("SDL_RENDER_VSYNC", "1");
        let canvas = window.build().map_err(failed)?.into_canvas();
        Ok(Ui {
            canvas,
            events: sdl.event_pump().map_err(failed)?,
            router: Router::new(screen),
            pads: HashMap::new(),
            gate: Gate::open(),
            focus: Focus::Program,
            gamepads: gamepads
                .then(|| sdl.gamepad().map_err(failed))
                .transpose()?,
            keyboard: video.text_input(),
            clipboard: video.clipboard(),
            typing: false,
            lost: false,
            _sdl: sdl,
        })
    }

    /// The window, to hide, show and raise it.
    pub fn window_mut(&mut self) -> &mut sdl3::video::Window {
        self.canvas.window_mut()
    }

    /// Follows `gate` from here on: Gaming Mode's.
    pub fn follow(&mut self, gate: Gate) {
        self.gate = gate;
    }

    /// [`steam::only_steams`] of the open pads.
    pub fn only_steams_pad(&self) -> bool {
        steam::only_steams(self.pads.values().map(|(_, traits)| traits))
    }

    /// [`steam::heard`] of the pad `which`.
    fn hears(&self, which: u32) -> bool {
        let all = self.pads.values().map(|(_, traits)| traits);
        let pad = self.pads.get(&which);
        pad.is_none_or(|(_, traits)| steam::heard(traits, all, self.focus))
    }

    pub fn router(&mut self) -> &mut Router {
        &mut self.router
    }

    /// What makes this window's textures, for a [`Cache`].
    pub fn textures(&self) -> TextureCreator<WindowContext> {
        self.canvas.texture_creator()
    }

    /// Runs until no screen is left or the window is closed.
    pub fn run(&mut self) -> Result<(), Error> {
        let creator = self.textures();
        let mut cache = Cache::new(&creator)?;
        while self.step(&mut cache)? {}
        Ok(())
    }

    /// Waits a moment for input, passes it on and draws when something
    /// changed. False when the loop is over.
    pub fn step(&mut self, cache: &mut Cache) -> Result<bool, Error> {
        self.step_with(cache, &mut ())
    }

    /// [`Ui::step`] with the owner's part in it.
    pub fn step_with(&mut self, cache: &mut Cache, hook: &mut dyn Hook) -> Result<bool, Error> {
        let mut event = self
            .events
            .wait_event_timeout(Duration::from_millis(FRAME_MS));
        // Before the events: they are for whoever has the input now.
        if self.gate.now() != self.focus {
            self.focus = self.gate.now();
            self.router.reset();
        }
        while let Some(e) = event {
            if !self.event(e, hook) {
                return Ok(false);
            }
            event = self.events.poll_event();
        }
        let now = sdl3::timer::ticks();
        hook.input(&mut self.router, now);
        if !self.router.tick(now) {
            return Ok(false);
        }
        let typing = self.router.takes_text();
        if typing != self.typing {
            self.typing = typing;
            if typing {
                self.keyboard.start(self.canvas.window());
            } else {
                self.keyboard.stop(self.canvas.window());
            }
        }
        if std::mem::take(&mut self.lost) {
            cache.clear();
            self.router.invalidate();
        }
        if hook.ticked(&mut self.router, self.canvas.window_mut()) && self.router.redraw_due(now) {
            self.paint(cache, now)?;
            self.canvas.present();
        }
        Ok(true)
    }

    /// The window as it is drawn now, every motion ended.
    pub fn shot(&mut self, cache: &mut Cache) -> Result<Shot, Error> {
        self.router.settle();
        self.paint(cache, sdl3::timer::ticks())?;
        let shot = self.canvas.read_pixels(None).map_err(failed)?;
        let shot = shot.convert_format(PixelFormat::RGBA32).map_err(failed)?;
        // This picture was not presented.
        self.router.invalidate();
        Ok(Shot(shot))
    }

    fn paint(&mut self, cache: &mut Cache, now: u64) -> Result<(), Error> {
        let (k, width) = self.size()?;
        let frame = self.router.frame(width, now);
        cache.paint(&mut self.canvas, &frame, k)
    }

    /// Window pixels per logical unit, and the logical width.
    fn size(&self) -> Result<(f32, f32), Error> {
        let (w, h) = self.canvas.output_size().map_err(failed)?;
        let k = scale(h.max(1));
        Ok((k, w as f32 / k))
    }

    /// A pointer position in logical units.
    fn point(&self, x: f32, y: f32) -> (f32, f32) {
        // Events count window coordinates, which differ from pixels on a
        // high density display.
        let (_, h) = self.canvas.window().size();
        let k = scale(h.max(1));
        (x / k, y / k)
    }

    fn pad_button(
        &mut self,
        which: u32,
        button: SdlButton,
        down: bool,
        hook: &mut dyn Hook,
    ) -> Option<Raw> {
        let pad = self.pads.get(&which);
        let traits = pad.map(|(_, traits)| *traits).unwrap_or_default();
        if hook.pad(which, button, down, &traits) {
            self.router.invalidate();
            return None;
        }
        pad_raw(which, button, down)
    }

    fn event(&mut self, event: Event, hook: &mut dyn Hook) -> bool {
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
                self.lost = true;
                None
            }
            Event::MouseWheel { y, .. } => Some(Raw::Wheel { y }),
            Event::GamepadAdded { which, .. } => {
                match self.gamepads.as_ref().map(|g| g.open(which)) {
                    Some(Ok(pad)) => {
                        let traits = Traits::of(&pad);
                        self.pads.insert(u32::from(which), (pad, traits));
                    }
                    Some(Err(e)) => log::warn!("gamepad not opened: {e}"),
                    None => {}
                }
                None
            }
            Event::GamepadRemoved { which, .. } => {
                self.pads.remove(&u32::from(which));
                hook.pad_gone(u32::from(which));
                self.router.invalidate();
                Some(Raw::PadGone {
                    pad: u32::from(which),
                })
            }
            Event::GamepadButtonDown { which, .. }
            | Event::GamepadButtonUp { which, .. }
            | Event::GamepadAxisMotion { which, .. }
                if !self.hears(u32::from(which)) =>
            {
                None
            }
            Event::GamepadButtonDown { which, button, .. } => {
                self.pad_button(u32::from(which), button, true, hook)
            }
            Event::GamepadButtonUp { which, button, .. } => {
                self.pad_button(u32::from(which), button, false, hook)
            }
            Event::GamepadAxisMotion {
                which, axis, value, ..
            } => {
                let axis = match axis {
                    Axis::LeftX => Some(StickAxis::X),
                    Axis::LeftY => Some(StickAxis::Y),
                    _ => None,
                };
                axis.map(|axis| Raw::Stick {
                    pad: u32::from(which),
                    axis,
                    value,
                })
            }
            Event::KeyDown {
                keycode: Some(k),
                keymod,
                repeat,
                ..
            } => {
                if k == Keycode::V && keymod.intersects(Mod::LCTRLMOD | Mod::RCTRLMOD) {
                    self.clipboard.clipboard_text().ok().map(|t| {
                        // A pasted line end must not submit the field.
                        Raw::Text(t.replace(['\n', '\r'], ""))
                    })
                } else {
                    key_raw(k, true, repeat)
                }
            }
            Event::KeyUp {
                keycode: Some(k), ..
            } => key_raw(k, false, false),
            Event::TextInput { text, .. } => Some(Raw::Text(text)),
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
        raw.is_none_or(|raw| self.router.input(raw, now))
    }
}

/// The pad buttons a [`Router`] reads.
pub fn pad_raw(pad: u32, button: SdlButton, down: bool) -> Option<Raw> {
    let button = match button {
        SdlButton::South => PadButton::South,
        SdlButton::East => PadButton::East,
        SdlButton::North => PadButton::North,
        SdlButton::West => PadButton::West,
        SdlButton::LeftShoulder => PadButton::LeftShoulder,
        SdlButton::RightShoulder => PadButton::RightShoulder,
        SdlButton::Start => PadButton::Start,
        SdlButton::DPadUp => PadButton::Up,
        SdlButton::DPadDown => PadButton::Down,
        SdlButton::DPadLeft => PadButton::Left,
        SdlButton::DPadRight => PadButton::Right,
        _ => return None,
    };
    Some(Raw::Pad { pad, button, down })
}

/// The keys a [`Router`] reads.
pub fn key_raw(k: Keycode, down: bool, repeat: bool) -> Option<Raw> {
    let key = match k {
        Keycode::Return | Keycode::KpEnter => Key::Enter,
        Keycode::Escape | Keycode::AcBack => Key::Escape,
        Keycode::Backspace => Key::Backspace,
        Keycode::Menu | Keycode::Application | Keycode::F10 => Key::Menu,
        Keycode::Up => Key::Up,
        Keycode::Down => Key::Down,
        Keycode::Left => Key::Left,
        Keycode::Right => Key::Right,
        Keycode::PageUp => Key::PageUp,
        Keycode::PageDown => Key::PageDown,
        Keycode::X => Key::X,
        Keycode::Y => Key::Y,
        _ => return None,
    };
    Some(Raw::Key { key, down, repeat })
}
