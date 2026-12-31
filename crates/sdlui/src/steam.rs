//! Pads and Steam. Steam Input puts a virtual pad beside a controller and
//! hides the real one from the programs it starts. On a Deck it does so with
//! Steam Input off for a program too: [`show_deck`] takes the Deck's
//! controller off the list of hidden ones then. [`Traits`] tells the two
//! apart, so that one controller never counts twice. [`Gate`] says when the
//! Deck's Steam menu or keyboard has the input: gamescope tells the program
//! nothing, and a pad read without Steam goes on into the game behind it.

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::thread;
use std::time::Duration;

use sdl3::gamepad::Gamepad;
use sdl3::hint::{self, Hint};
use sdl3::sensor::SensorType;
use sdl3::sys::gamepad::SDL_GetGamepadSteamHandle;
use x11rb::connection::Connection;
use x11rb::errors::ReplyError;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ChangeWindowAttributesAux, ConnectionExt, EventMask, Window,
};
use x11rb::rust_connection::RustConnection;

const VALVE: u16 = 0x28de;
/// The controller built into a Steam Deck.
const DECK: u16 = 0x1205;
/// Steam's virtual pad under its own name.
const VIRTUAL: u16 = 0x11ff;

/// Gaming Mode: gamescope is the desktop. `var` reads the environment.
pub fn gaming(var: impl Fn(&str) -> Option<String>) -> bool {
    var("XDG_CURRENT_DESKTOP").is_some_and(|d| d.eq_ignore_ascii_case("gamescope"))
}

/// SDL's list of controllers a program leaves out, which Steam fills.
const HIDDEN: &str = "SDL_GAMECONTROLLER_IGNORE_DEVICES";
/// The bits of `EnableConfiguratorSupport` that name the kinds of controller
/// Steam Input takes: all set with it on, none with it off.
const TAKEN: u32 = 0xf;

/// Steam Input is off for this program, which Steam started. `var` reads the
/// environment. In doubt it is on.
fn input_off(var: impl Fn(&str) -> Option<String>) -> bool {
    var("EnableConfiguratorSupport")
        .and_then(|v| v.parse::<u32>().ok())
        .is_some_and(|v| v & TAKEN == 0)
}

/// `hidden` without the Deck's own controller.
fn without_deck(hidden: &str) -> String {
    let deck = format!("{VALVE:#06x}/{DECK:#06x}");
    let others = hidden.split(',').filter(|p| !p.eq_ignore_ascii_case(&deck));
    others.collect::<Vec<_>>().join(",")
}

/// With Steam Input off, makes SDL show the Deck's own controller, which
/// Steam hides all the same. Before SDL starts. Returns whether it is off.
pub fn show_deck(var: impl Fn(&str) -> Option<String>) -> bool {
    let off = input_off(&var);
    if let Some(hidden) = var(HIDDEN).filter(|_| off) {
        // The environment wins over any lower priority.
        hint::set_with_priority(HIDDEN, &without_deck(&hidden), &Hint::Override);
    }
    off
}

/// Who makes a pad.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// A Steam controller with two trackpads, read without Steam Input.
    RawSteam,
    /// Steam Input's stand-in for a controller.
    Virtual,
    Other,
}

/// What a pad has beyond buttons, sticks and triggers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Traits {
    pub vendor: u16,
    pub product: u16,
    pub touchpads: u16,
    /// Steam names a handle for it.
    pub steam_handle: bool,
    pub accel: bool,
    pub gyro: bool,
}

impl Traits {
    pub fn of(pad: &Gamepad) -> Traits {
        // SAFETY: `pad` is open for all three calls, which only read it.
        let (accel, gyro, steam_handle) = unsafe {
            (
                pad.has_sensor(SensorType::Accelerometer),
                pad.has_sensor(SensorType::Gyroscope),
                SDL_GetGamepadSteamHandle(pad.raw()) != 0,
            )
        };
        Traits {
            vendor: pad.vendor_id().unwrap_or(0),
            product: pad.product_id().unwrap_or(0),
            touchpads: pad.touchpads_count(),
            steam_handle,
            accel,
            gyro,
        }
    }

    /// SDL gives a virtual pad the ids of the controller behind it where it
    /// knows them: they alone do not mean the controller itself.
    pub fn origin(&self) -> Origin {
        if self.steam_handle || (self.vendor, self.product) == (VALVE, VIRTUAL) {
            Origin::Virtual
        } else if self.vendor == VALVE && self.touchpads >= 2 {
            Origin::RawSteam
        } else {
            Origin::Other
        }
    }

    /// The Deck's own controller.
    pub fn deck(&self) -> bool {
        (self.vendor, self.product) == (VALVE, DECK)
    }

    /// Steam's pad of the controller `raw` is: one that names the same ids,
    /// or none to tell by.
    pub fn stands_for(&self, raw: &Traits) -> bool {
        self.origin() == Origin::Virtual
            && raw.origin() == Origin::RawSteam
            && ((self.vendor, self.product) == (raw.vendor, raw.product)
                || (self.vendor, self.product) == (VALVE, VIRTUAL))
    }
}

/// Whether `pads` show a Steam controller only through Steam's pad: its
/// trackpads, back buttons and motion do not reach the program.
pub fn only_steams<'a>(pads: impl IntoIterator<Item = &'a Traits>) -> bool {
    let (mut steams, mut raw) = (false, false);
    for pad in pads {
        steams |= pad.origin() == Origin::Virtual && pad.vendor == VALVE;
        raw |= pad.origin() == Origin::RawSteam;
    }
    steams && !raw
}

/// Whether a program's own screens hear `pad`, one of the open `all`: not
/// while Steam has the input, except Steam's pad, which Steam holds back
/// itself, and not that one beside its controller.
pub fn heard<'a>(pad: &Traits, all: impl IntoIterator<Item = &'a Traits>, focus: Focus) -> bool {
    match pad.origin() {
        Origin::Virtual => !all.into_iter().any(|raw| pad.stands_for(raw)),
        Origin::RawSteam | Origin::Other => focus != Focus::Steam,
    }
}

/// Who has the input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    /// The shown program.
    Program,
    /// The Deck's Steam menu, Quick Access or keyboard.
    Steam,
    /// gamescope has not said.
    Unknown,
}

const FOCUS: [Focus; 3] = [Focus::Program, Focus::Steam, Focus::Unknown];

/// The app whose window takes the input, and the app whose window shows, as
/// root properties of Steam's X display. Both hold no number for none.
const INPUT: &[u8] = b"GAMESCOPE_FOCUSED_APP";
const SHOWN: &[u8] = b"GAMESCOPE_FOCUSED_APP_GFX";
/// How often and in what steps a display without them is looked at again.
const TRIES: u32 = 10;
const RETRY: Duration = Duration::from_secs(1);

/// Says who has the input, without waiting: a thread of its own talks to
/// the X server, so a slow or missing one holds up nothing.
#[derive(Clone)]
pub struct Gate(Arc<AtomicU8>);

impl Gate {
    fn with(focus: Focus) -> Gate {
        let gate = Gate(Arc::default());
        gate.set(focus);
        gate
    }

    /// Outside Gaming Mode: the desktop moves the focus with the input.
    pub fn open() -> Gate {
        Gate::with(Focus::Program)
    }

    /// In Gaming Mode: follows gamescope on the first of `displays` that
    /// carries its properties; until then, and after a lost connection,
    /// [`Focus::Unknown`]. `changed` runs on the thread after each change
    /// with what is known, in English.
    pub fn watch(displays: Vec<String>, changed: impl Fn(Focus, &str) + Send + 'static) -> Gate {
        let gate = Gate::with(Focus::Unknown);
        let own = gate.clone();
        let spawned = thread::Builder::new()
            .name("steam-focus".to_owned())
            .spawn(move || {
                let mut last = String::new();
                for _ in 0..TRIES {
                    for display in &displays {
                        match Roots::open(display) {
                            Ok(roots) => {
                                last = follow(&roots, &own, &changed).to_string();
                                own.set(Focus::Unknown);
                            }
                            Err(e) => last = e.to_string(),
                        }
                    }
                    thread::sleep(RETRY);
                }
                changed(Focus::Unknown, &last);
            });
        if let Err(e) = spawned {
            log::warn!("the Steam menu is not watched: {e}");
        }
        gate
    }

    fn set(&self, focus: Focus) {
        let at = FOCUS.iter().position(|f| *f == focus).unwrap_or(0);
        self.0.store(at as u8, Ordering::Release);
    }

    pub fn now(&self) -> Focus {
        FOCUS[usize::from(self.0.load(Ordering::Acquire)) % FOCUS.len()]
    }
}

/// Why gamescope's properties are not followed.
#[derive(Debug)]
enum Lost {
    NoProperties,
    X(String),
}

impl fmt::Display for Lost {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Lost::NoProperties => f.write_str("no display names the focused app"),
            Lost::X(e) => f.write_str(e),
        }
    }
}

impl<E: std::error::Error> From<E> for Lost {
    fn from(e: E) -> Lost {
        Lost::X(e.to_string())
    }
}

/// The two properties on one X server. They are read and nothing is written:
/// the server gets asked for atoms that exist, for these two properties and
/// for news of properties.
struct Roots<C: Connection> {
    conn: C,
    root: Window,
    input: Atom,
    shown: Atom,
}

impl Roots<RustConnection> {
    fn open(display: &str) -> Result<Self, Lost> {
        let (conn, screen) = RustConnection::connect(Some(display))?;
        Roots::on(conn, screen)
    }
}

impl<C: Connection> Roots<C> {
    fn on(conn: C, screen: usize) -> Result<Self, Lost> {
        let root = conn.setup().roots.get(screen).ok_or(Lost::NoProperties)?;
        let root = root.root;
        let atom = |name| Ok::<_, Lost>(conn.intern_atom(true, name)?.reply()?.atom);
        let (input, shown) = (atom(INPUT)?, atom(SHOWN)?);
        let roots = Roots {
            conn,
            root,
            input,
            shown,
        };
        // Every X server of gamescope knows the names; only Steam's has the
        // properties on its root.
        if input == 0 || shown == 0 || roots.app(shown)?.is_none() {
            return Err(Lost::NoProperties);
        }
        let news = ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE);
        // Refused, it comes back as an error in place of the first event.
        roots.conn.change_window_attributes(root, &news)?;
        Ok(roots)
    }

    /// The app a property names, 0 for none; `None` without the property.
    fn app(&self, property: Atom) -> Result<Option<u32>, ReplyError> {
        let reply = self
            .conn
            .get_property(false, self.root, property, AtomEnum::ANY, 0, 1)?
            .reply()?;
        let app = reply.value32().and_then(|mut v| v.next()).unwrap_or(0);
        Ok((reply.type_ != 0).then_some(app))
    }

    /// Waits until one of the two properties changed.
    fn wait(&self) -> Result<(), Lost> {
        loop {
            match self.conn.wait_for_event()? {
                Event::PropertyNotify(e) if [self.input, self.shown].contains(&e.atom) => {
                    return Ok(());
                }
                Event::Error(e) => return Err(Lost::X(format!("X error {}", e.error_code))),
                _ => {}
            }
        }
    }
}

/// Follows the properties until the connection is lost.
fn follow<C: Connection>(roots: &Roots<C>, gate: &Gate, changed: &impl Fn(Focus, &str)) -> Lost {
    let step = || -> Result<(), Lost> {
        let input = roots.app(roots.input)?.unwrap_or(0);
        let shown = roots.app(roots.shown)?.unwrap_or(0);
        // An overlay over the shown window takes the input: Steam's menu,
        // Quick Access, the keyboard.
        let focus = if input == shown {
            Focus::Program
        } else {
            Focus::Steam
        };
        if gate.now() != focus {
            gate.set(focus);
            changed(focus, &format!("input {input}, shown {shown}"));
        }
        roots.wait()
    };
    loop {
        if let Err(e) = step() {
            return e;
        }
    }
}

#[cfg(test)]
mod tests;
