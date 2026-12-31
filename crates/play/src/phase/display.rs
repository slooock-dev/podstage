//! When a frame reached the display, without V-Sync. SDL's present call
//! returns at once and does not tell. The window system does, on both of
//! Linux.
//!
//! Wayland: `wp_presentation` feedback on SDL's surface, the time of the
//! refresh itself. X11: the Present extension's complete events of SDL's
//! window, which any client may select. Under Xwayland their time is the
//! compositor's frame callback, the moment it took the picture; a server of
//! its own shows a picture at once, in the middle of a refresh.

use std::collections::VecDeque;

use podstage_sdlui::sdl3::video::Window;
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{Connection, Dispatch, EventQueue, QueueHandle, WEnum};
use wayland_protocols::wp::presentation_time::client::wp_presentation::{self, WpPresentation};
use wayland_protocols::wp::presentation_time::client::wp_presentation_feedback::{
    self, Kind, WpPresentationFeedback,
};
use x11rb::connection::{Connection as _, RequestConnection as _};
use x11rb::protocol::Event;
use x11rb::protocol::present::{self, CompleteKind, ConnectionExt as _, EventMask};
use x11rb::protocol::xproto::ConnectionExt as _;
use x11rb::rust_connection::RustConnection;

use super::Sign;
use crate::ffi::{Native, native};

/// `CLOCK_MONOTONIC`, the clock of [`super::Stamp`].
const MONOTONIC: u32 = 1;

/// The display's side of one window. It uses SDL's connection and surface:
/// drop it before the window.
pub enum Display {
    Wayland(Wayland),
    X11(Box<X11>),
}

impl Display {
    /// The error says why this window system names no refresh.
    pub fn open(window: &Window) -> Result<Display, String> {
        match native(window) {
            Native::Wayland(conn, surface) => Wayland::open(conn, surface).map(Display::Wayland),
            Native::X11(id) => X11::open(id).map(|x| Display::X11(Box::new(x))),
            Native::Other => Err("no Wayland and no X11 window".to_owned()),
        }
    }

    pub fn name(&self) -> &'static str {
        match self {
            Display::Wayland(_) => "wayland",
            Display::X11(_) => "x11",
        }
    }

    /// Whether [`Sign::Rate`] comes with the signs.
    pub fn names_rate(&self) -> bool {
        matches!(self, Display::Wayland(_))
    }

    /// SDL presents `frame` next.
    pub fn before(&mut self, frame: u64) {
        if let Display::Wayland(w) = self {
            // Of the surface's next commit, which the present makes.
            w.presentation
                .feedback(&w.surface, &w.queue.handle(), frame);
        }
    }

    /// SDL presented `frame`, now `at_ns`.
    pub fn after(&mut self, frame: u64, at_ns: u64) {
        if let Display::X11(x) = self {
            x.sent.push_back((frame, at_ns));
        }
    }

    /// What came since. An error: the display says nothing more.
    pub fn signs(&mut self) -> Result<Vec<Sign>, String> {
        match self {
            // SDL reads the connection, for every queue on it.
            Display::Wayland(w) => {
                (w.queue.dispatch_pending(&mut w.feed)).map_err(|e| e.to_string())?;
                Ok(std::mem::take(&mut w.feed.signs))
            }
            Display::X11(x) => x.signs(),
        }
    }
}

pub struct Wayland {
    queue: EventQueue<Feed>,
    feed: Feed,
    presentation: WpPresentation,
    surface: WlSurface,
}

#[derive(Default)]
struct Feed {
    clock: Option<u32>,
    signs: Vec<Sign>,
}

impl Wayland {
    fn open(conn: Connection, surface: WlSurface) -> Result<Wayland, String> {
        let (globals, mut queue) = registry_queue_init::<Feed>(&conn).map_err(|e| e.to_string())?;
        // Version 1: a refresh of 0 says that the rate varies. Version 2
        // names the fastest one then.
        let presentation = globals
            .bind::<WpPresentation, _, _>(&queue.handle(), 1..=1, ())
            .map_err(|e| format!("wp_presentation: {e}"))?;
        let mut feed = Feed::default();
        queue.roundtrip(&mut feed).map_err(|e| e.to_string())?;
        if feed.clock != Some(MONOTONIC) {
            return Err("wp_presentation has another clock than CLOCK_MONOTONIC".to_owned());
        }
        Ok(Wayland {
            queue,
            feed,
            presentation,
            surface,
        })
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for Feed {
    fn event(
        _: &mut Feed,
        _: &WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Feed>,
    ) {
    }
}

impl Dispatch<WpPresentation, ()> for Feed {
    fn event(
        feed: &mut Feed,
        _: &WpPresentation,
        event: wp_presentation::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Feed>,
    ) {
        if let wp_presentation::Event::ClockId { clk_id } = event {
            feed.clock = Some(clk_id);
        }
    }
}

impl Dispatch<WpPresentationFeedback, u64> for Feed {
    fn event(
        feed: &mut Feed,
        _: &WpPresentationFeedback,
        event: wp_presentation_feedback::Event,
        &frame: &u64,
        _: &Connection,
        _: &QueueHandle<Feed>,
    ) {
        match event {
            wp_presentation_feedback::Event::Presented {
                tv_sec_hi,
                tv_sec_lo,
                tv_nsec,
                refresh,
                flags,
                ..
            } => {
                let secs = u64::from(tv_sec_hi) << 32 | u64::from(tv_sec_lo);
                let at_ns = secs * 1_000_000_000 + u64::from(tv_nsec);
                let synced = matches!(flags, WEnum::Value(f) if f.contains(Kind::Vsync));
                feed.signs.push(if refresh > 0 && synced {
                    Sign::Rate(f64::from(refresh))
                } else {
                    Sign::Loose
                });
                feed.signs.push(Sign::Shown { frame, at_ns });
            }
            wp_presentation_feedback::Event::Discarded => {
                feed.signs.push(Sign::Dropped { frame });
            }
            _ => {}
        }
    }
}

pub struct X11 {
    /// A connection of ours: events of this one alone wait here.
    conn: RustConnection,
    /// Presented and not answered, with the time.
    sent: VecDeque<(u64, u64)>,
    msc: u64,
}

impl X11 {
    fn open(window: u32) -> Result<X11, String> {
        let s = |e: &dyn std::fmt::Display| format!("X11: {e}");
        let (conn, _) = x11rb::connect(None).map_err(|e| s(&e))?;
        if (conn.extension_information(present::X11_EXTENSION_NAME))
            .map_err(|e| s(&e))?
            .is_none()
        {
            return Err("X11 without the Present extension".to_owned());
        }
        let xwayland = (conn.query_extension(b"XWAYLAND"))
            .map_err(|e| s(&e))?
            .reply()
            .map_err(|e| s(&e))?
            .present;
        if !xwayland {
            return Err("X11 shows a picture at once".to_owned());
        }
        let version = conn.present_query_version(1, 2).map_err(|e| s(&e))?;
        version.reply().map_err(|e| s(&e))?;
        let id = conn.generate_id().map_err(|e| s(&e))?;
        conn.present_select_input(id, window, EventMask::COMPLETE_NOTIFY)
            .map_err(|e| s(&e))?
            .check()
            .map_err(|e| s(&e))?;
        Ok(X11 {
            conn,
            sent: VecDeque::new(),
            msc: 0,
        })
    }

    fn signs(&mut self) -> Result<Vec<Sign>, String> {
        let mut signs = Vec::new();
        while let Some(event) = self.conn.poll_for_event().map_err(|e| e.to_string())? {
            if let Event::PresentCompleteNotify(e) = event
                && e.kind == CompleteKind::PIXMAP
            {
                let refresh = (e.ust * 1000, e.msc);
                completed(&mut self.sent, &mut self.msc, refresh, &mut signs);
            }
        }
        Ok(signs)
    }
}

/// One complete event. Xwayland sends it as soon as the compositor has the
/// frame, with the time and the count of the last frame callback: a new
/// count tells when the frames presented before it were taken, its own
/// frame's comes with a later event.
fn completed(
    sent: &mut VecDeque<(u64, u64)>,
    known: &mut u64,
    (at_ns, msc): (u64, u64),
    signs: &mut Vec<Sign>,
) {
    if msc != std::mem::replace(known, msc) {
        while let Some((frame, _)) = sent.pop_front_if(|&mut (_, sent_ns)| sent_ns < at_ns) {
            signs.push(Sign::Shown { frame, at_ns });
        }
    }
    // Events that never came.
    while sent.len() > 8 {
        if let Some((frame, _)) = sent.pop_front() {
            signs.push(Sign::Dropped { frame });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: u64 = 1_000_000;

    fn run(sent: &[(u64, u64)], events: &[(u64, u64)]) -> Vec<Sign> {
        let mut sent = sent.iter().map(|&(f, t)| (f, t * MS)).collect();
        let (mut known, mut signs) = (6, Vec::new());
        for &(at, msc) in events {
            completed(&mut sent, &mut known, (at * MS, msc), &mut signs);
        }
        signs
    }

    fn shown(frame: u64, at: u64) -> Sign {
        Sign::Shown {
            frame,
            at_ns: at * MS,
        }
    }

    /// The event of frame 2 carries the callback that took frame 1, its own
    /// says nothing yet.
    #[test]
    fn an_event_answers_the_frames_before_it() {
        let sent = [(1, 100), (2, 116)];
        assert_eq!(run(&sent, &[(96, 6)]), []);
        assert_eq!(run(&sent, &[(96, 6), (112, 7), (112, 7)]), [shown(1, 112)]);
        assert_eq!(run(&sent, &[(130, 7)]), [shown(1, 130), shown(2, 130)]);
    }

    /// A window the compositor does not draw gets no callbacks: the frames
    /// do not pile up.
    #[test]
    fn frames_without_an_answer_are_given_up() {
        let sent: Vec<_> = (1..=10).map(|f| (f, 100 + f)).collect();
        assert_eq!(
            run(&sent, &[(96, 6)]),
            [Sign::Dropped { frame: 1 }, Sign::Dropped { frame: 2 }]
        );
    }
}
