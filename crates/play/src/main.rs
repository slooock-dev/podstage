//! `podstage-play --ticket FILE [--fullscreen] [--stats] [--absolute-mouse]
//! [--surface S] [--bitrate KBPS] [--codec C] [--audio A] [--vsync]`: reads the ticket
//! (and removes it), streams the session into a window and reports on
//! stdout, one JSON object per line (`events.rs`). `--stats` shows the
//! stats line from the start; the `stats` event comes once a second either
//! way while the stream runs. The stream options (`args.rs`) left out keep
//! the ticket's stream. SIGTERM and SIGINT end with `ended user`.
//! `podstage-play --decoders` writes one `decoders` line and exits 0.
//!
//! Exit codes: 0 ended by the user or the host, 2 the connection failed or
//! broke, 3 nothing decodes or shows the stream, 4 no usable ticket.

use std::ffi::OsString;
use std::path::PathBuf;
use std::ptr::null_mut;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use podstage_play::args::{Args, Command};
use podstage_play::conn::{Connection, Session, StreamConfig};
use podstage_play::events::{Choice, Emitter, End, Event, Once, panicked};
use podstage_play::faults::Faults;
use podstage_play::input::{Capture, Input, View};
use podstage_play::overlay::Hud;
use podstage_play::pads::Rules;
use podstage_play::phase::Link;
use podstage_play::present::{self, Presenter, Route, SdlScreen, fit};
use podstage_play::trackpad::RightTrackpad;
use podstage_play::video::Ffmpeg;
use podstage_play::{ffi, stats, ticket};
use podstage_proto::i18n::env_lang;
use podstage_sdlui::input::{Raw, StickAxis};
use podstage_sdlui::sdl3::event::{Event as SdlEvent, WindowEvent};
use podstage_sdlui::sdl3::gamepad::Axis;
use podstage_sdlui::sdl3::mouse::MouseButton;
use podstage_sdlui::sdl3::render::WindowCanvas;
use podstage_sdlui::sdl3::video::WindowFlags;
use podstage_sdlui::steam::{self, Gate};
use podstage_sdlui::ui::{key_raw, pad_raw};
use podstage_sdlui::{Cache, Router, scale, sdl3};
use signal_hook::consts::{SIGINT, SIGTERM};

/// The loop looks at least this often: signals, the combo, the stats.
const IDLE: Duration = Duration::from_millis(100);
/// While the overlay moves: the menu's holds and focus, a fade.
const MOVES: Duration = Duration::from_millis(33);

/// Every path named after `--ticket`, whatever else the arguments hold.
fn ticket_paths(args: &[OsString]) -> Vec<PathBuf> {
    args.windows(2)
        .filter(|w| w[0].to_str() == Some("--ticket"))
        .map(|w| PathBuf::from(&w[1]))
        .collect()
}

/// Removes ticket files nothing has taken: they hold the session keys.
fn remove_tickets(paths: &[PathBuf]) {
    for p in paths {
        let _ = std::fs::remove_file(p);
    }
}

/// A panic anywhere still ends with one `ended error` line and its exit
/// code, and removes a ticket not taken yet. Without the hook a panic in a
/// C callback aborts and one on the main thread exits 101, both without an
/// `ended` line.
fn on_panic(done: Arc<Once>, taken: Arc<AtomicBool>, tickets: Vec<PathBuf>) {
    std::panic::set_hook(Box::new(move |info| {
        let at = info.location();
        let place = at.map_or_else(String::new, |l| format!(" at {}:{}", l.file(), l.line()));
        eprintln!(
            "podstage-play: panic{place}: {}",
            info.payload_as_str().unwrap_or("")
        );
        if !done.first() {
            return;
        }
        let ticket_taken = taken.load(Ordering::Acquire);
        if !ticket_taken {
            remove_tickets(&tickets);
        }
        let end = panicked(at, ticket_taken);
        Emitter::new(std::io::stdout()).emit(&end.event());
        std::process::exit(end.exit as i32);
    }));
}

fn main() {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let tickets = ticket_paths(&args);
    let (done, taken) = (Arc::new(Once::default()), Arc::new(AtomicBool::new(false)));
    on_panic(done.clone(), taken.clone(), tickets.clone());
    let mut out = Emitter::new(std::io::stdout());
    let lang = env_lang(|name| std::env::var(name).ok());
    let end = match podstage_play::args::parse(&args) {
        Ok(Command::Decoders) => {
            out.emit(&Event::Decoders {
                codecs: ffi::software_codecs(),
            });
            std::process::exit(0);
        }
        Ok(Command::Stream(args)) => run(&args, lang, &mut out, &taken),
        Err(e) => {
            remove_tickets(&tickets);
            End::ticket(e)
        }
    };
    if done.first() {
        out.emit(&end.event());
    }
    std::process::exit(end.exit as i32);
}

fn run(args: &Args, lang: &str, out: &mut Emitter<std::io::Stdout>, taken: &AtomicBool) -> End {
    let term = Arc::new(AtomicBool::new(false));
    for signal in [SIGTERM, SIGINT] {
        if let Err(e) = signal_hook::flag::register(signal, term.clone()) {
            eprintln!("podstage-play: signal {signal}: {e}");
        }
    }
    // Before any window: a refused ticket opens none. Taken, valid or not,
    // the file is gone.
    let ticket = ticket::take(&args.ticket);
    taken.store(true, Ordering::Release);
    let ticket = match ticket {
        Ok(t) => t,
        Err(e) => return End::ticket(e),
    };
    match stream(args, lang, out, &ticket, &term) {
        Ok(end) => end,
        Err(e) => End::decode(format!("no window: {e}")),
    }
}

fn stream(
    args: &Args,
    lang: &str,
    out: &mut Emitter<std::io::Stdout>,
    ticket: &ticket::NativeTicket,
    term: &AtomicBool,
) -> Result<End, String> {
    let s = |e: &dyn std::fmt::Display| e.to_string();
    for (hint, value) in [
        // signal-hook owns SIGTERM and SIGINT; SDL's handlers would turn
        // them into a quit event that reads as the user closing the window.
        ("SDL_NO_SIGNAL_HANDLERS", "1"),
        // Touch goes to the host as touch, never as a mouse.
        ("SDL_TOUCH_MOUSE_EVENTS", "0"),
        ("SDL_MOUSE_TOUCH_EVENTS", "0"),
        // Without V-Sync a picture is shown when it is decoded, not at the
        // next refresh. SDL reads this when it creates the renderer, on
        // every path of `present::open`.
        ("SDL_RENDER_VSYNC", if args.vsync { "1" } else { "0" }),
    ] {
        sdl3::hint::set(hint, value);
    }
    let env = |name: &str| std::env::var(name).ok();
    let raw = steam::show_deck(env);
    ffi::quiet_ffmpeg();
    let sdl = sdl3::init().map_err(|e| s(&e))?;
    let video = sdl.video().map_err(|e| s(&e))?;
    let events = sdl.event().map_err(|e| s(&e))?;
    let gamepads = sdl.gamepad().map_err(|e| s(&e))?;
    let audio = sdl
        .audio()
        .inspect_err(|e| eprintln!("podstage-play: no sound: {e}"))
        .ok();
    // A renderer named in the environment is SDL's to take. Otherwise the
    // first hardware decoder that opens picks the renderer its pictures
    // reach without a copy; the device opened here is the one it decodes
    // on. The Vulkan device outlives the canvas (declared before it): the
    // renderer draws with it.
    let named = sdl3::hint::get("SDL_RENDER_DRIVER").is_some_and(|v| !v.is_empty());
    let vaapi = if named {
        None
    } else {
        ffi::Device::vaapi()
            .inspect_err(|e| eprintln!("podstage-play: {e}"))
            .ok()
    };
    let vulkan = if named || vaapi.is_some() {
        None
    } else {
        present::vulkan_device()
            .inspect_err(|e| eprintln!("podstage-play: {e}"))
            .ok()
    };
    let plans = present::plans(named, vaapi.is_some(), vulkan.is_some());
    let mut window = video.window(&ticket.sandbox, ticket.mode.width, ticket.mode.height);
    window.resizable().high_pixel_density();
    if args.fullscreen {
        window.fullscreen();
    }
    present::prepare(&mut window, &plans);
    let opened = present::open(window.build().map_err(|e| s(&e))?, &plans, vulkan.as_ref())?;
    // The Vulkan window surface goes after the renderer, which the canvas
    // and the texture creator keep (declared after it), and before FFmpeg's
    // instance (it keeps the device).
    let _surface = opened.surface;
    let mut canvas = opened.canvas;
    let (zero_copy, import) = (opened.zero_copy, opened.import);
    eprintln!(
        "podstage-play: renderer {}, zero copy {zero_copy:?}",
        canvas.renderer_name
    );
    let creator = canvas.texture_creator();
    let mut cache = Cache::new(&creator).map_err(|e| s(&e))?;
    let route = Arc::new(Route::new(zero_copy));
    let mut presenter = Presenter::new(SdlScreen::new(&creator, import), route.clone());
    let mut pump = sdl.event_pump().map_err(|e| s(&e))?;
    let mouse = sdl.mouse();
    let wake_type = ffi::register_event(&events)?;
    // Makes the loop look, from any thread.
    let waker = || {
        let sender = events.event_sender();
        move || {
            let _ = sender.push_event(SdlEvent::User {
                timestamp: 0,
                window_id: 0,
                type_: wake_type,
                code: 0,
                data1: null_mut(),
                data2: null_mut(),
            });
        }
    };

    out.emit(&Event::Connecting);
    let decoders = Ffmpeg {
        vaapi,
        vulkan: vulkan.as_ref().and_then(ffi::Device::try_clone),
        route,
    };
    let session = Arc::new(Session::new(Box::new(waker()), audio.is_some(), decoders));
    // A connect cancelled during the start-up spends no single-use key.
    if term.load(Ordering::Relaxed) {
        return Ok(End::user("SIGTERM"));
    }
    let config = StreamConfig::from_ticket_with(ticket, &args.options, &ffi::software_codecs());
    let mut phase = Link::open(canvas.window(), args.vsync, config.frame_ns());
    let conn = match Connection::start(config, session.clone()) {
        Ok(c) => c,
        Err(e) => return Ok(End::connect(e)),
    };
    let hud = Hud::new(lang, &ticket.sandbox, args.stats);
    let mut router = Router::new(hud.screen());
    let rules = Rules {
        gaming: steam::gaming(env),
        raw,
        right: RightTrackpad::of(args.surface, args.absolute_mouse),
        mouse: ticket.mouse_keyboard,
    };
    eprintln!("podstage-play: pads: {rules:?}");
    let gate = if rules.gaming {
        let (own, look) = (std::env::var("DISPLAY").ok(), waker());
        // Steam's display is gamescope's first; the client has another.
        Gate::watch(
            std::iter::once(":0".to_owned()).chain(own).collect(),
            move |focus, why| {
                eprintln!("podstage-play: the input is with {focus:?} ({why})");
                look();
            },
        )
    } else {
        Gate::open()
    };
    let mut input = Input::new(gamepads, rules);
    let mut focus = gate.now();
    input.focus(focus, false);
    let (mut connected, mut focused, mut captured) = (false, false, false);
    let (mut presented, mut second) = (0u32, Instant::now());
    // A picture taken and not yet on the screen.
    let mut fresh = false;
    let mut faults = Faults::default();
    let mut dirty = true;

    let end = 'run: loop {
        let wait = if hud.moves() { MOVES } else { IDLE };
        let first = pump.wait_event_timeout(wait);
        if term.load(Ordering::Relaxed) {
            break End::user("SIGTERM");
        }
        session.rearm();
        // Before the events: they are for whoever has the input now.
        if gate.now() != focus {
            focus = gate.now();
            input.focus(focus, connected && !hud.is_open());
            router.reset();
        }
        let now = sdl3::timer::ticks();
        let (ww, wh) = canvas.window().size();
        let shown = presenter
            .size()
            .unwrap_or((ticket.mode.width, ticket.mode.height));
        let view = |send| View {
            send,
            now_ms: now,
            window: (ww as f32, wh as f32),
            picture: fit(shown.0, shown.1, (ww as f32, wh as f32)),
            absolute: args.absolute_mouse,
        };
        let mut open_menu = false;
        let batch: Vec<SdlEvent> = first.into_iter().chain(pump.poll_iter()).collect();
        for e in batch {
            match &e {
                SdlEvent::Quit { .. } => break 'run End::user("the window was closed"),
                SdlEvent::Window { win_event, .. } => match win_event {
                    WindowEvent::FocusGained => focused = true,
                    WindowEvent::FocusLost => {
                        focused = false;
                        router.reset();
                    }
                    _ => dirty = true,
                },
                SdlEvent::RenderTargetsReset { .. } | SdlEvent::RenderDeviceReset { .. } => {
                    presenter.lost();
                    cache.clear();
                    dirty = true;
                }
                _ => {}
            }
            if hud.is_open() {
                if input.listens(&e)
                    && let Some(raw) = menu_raw(&e, (ww, wh))
                {
                    router.input(raw, now);
                }
                input.event(&e, &view(false));
                // At the event that closed it: a later one of this batch
                // sends the pad's state.
                if !hud.is_open() {
                    input.resume();
                    dirty = true;
                }
            } else {
                open_menu |= input.event(&e, &view(connected));
            }
        }
        open_menu |= input.combo_due(now);
        if open_menu && !hud.is_open() {
            hud.open();
            router.reset();
            input.release();
            dirty = true;
        }
        router.tick(now);
        if let Some(choice) = hud.take_choice() {
            out.emit(&Event::Menu { choice });
            break End::user(match choice {
                Choice::Disconnect => "disconnect",
                Choice::EndSession => "end session",
            });
        }
        let want = Capture {
            connected,
            focused,
            menu: hud.is_open(),
            absolute: args.absolute_mouse,
            mouse_keyboard: ticket.mouse_keyboard,
        }
        .wanted();
        if want != captured {
            mouse.set_relative_mouse_mode(canvas.window(), want);
            captured = want;
        }

        let news = session.news();
        if let Some(event) = news.connected {
            out.emit(&event);
            connected = true;
            input.announce(hud.is_open());
            second = Instant::now();
        }
        for (pad, low, high) in news.rumble {
            input.rumble(pad, low, high);
        }
        for (pad, kind, rate_hz) in news.motion {
            input.motion(pad, kind, rate_hz);
        }
        if let Some(end) = news.end {
            break end;
        }
        if let Some((picture, stamp)) = session.picture() {
            phase.picture(stamp);
            match presenter.show(picture) {
                Ok(()) => fresh = true,
                Err(e) => faults.note("picture not shown", &e),
            }
            dirty = true;
        }
        if connected {
            phase.turn(canvas.window());
        }
        if second.elapsed() >= Duration::from_secs(1) {
            let stats = session.stats(presented, second.elapsed());
            (presented, second) = (0, Instant::now());
            if connected {
                hud.set_line(stats::line(lang, &stats));
                // The chip and the open menu's caption show the line.
                dirty |= hud.visible();
                out.emit(&stats);
            }
        }
        if dirty || (hud.visible() && router.redraw_due(now)) {
            // SDL marks its renderer hidden together with these flags.
            let flags = WindowFlags::from(canvas.window().window_flags());
            let visible = !flags.intersects(WindowFlags::HIDDEN | WindowFlags::MINIMIZED);
            if visible {
                phase.before();
            }
            let drawn = presenter.frame(visible, |p| {
                draw(&mut canvas, p, &hud, &mut router, &mut cache, now)
            });
            if visible {
                phase.after();
            }
            dirty = false;
            match drawn {
                Ok(()) if visible && fresh => {
                    presented += 1;
                    fresh = false;
                    dirty = hud.pictured(input.has_pad(), now);
                }
                Ok(()) => {}
                Err(e) => faults.note("draw", &e),
            }
        }
    };
    conn.close();
    Ok(end)
}

/// The picture, the overlay over it, onto the screen. Presented after an
/// error too: SDL then submits what it recorded before the frame's Vulkan
/// picture goes back to its decoder, which must not rewrite an image with
/// SDL's reads of it still pending.
fn draw(
    canvas: &mut WindowCanvas,
    presenter: &Presenter<SdlScreen>,
    hud: &Hud,
    router: &mut Router,
    cache: &mut Cache,
    now: u64,
) -> Result<(), String> {
    let drawn = presenter.draw(canvas).and_then(|()| {
        if !hud.visible() {
            return Ok(());
        }
        let (w, h) = canvas.output_size().map_err(|e| e.to_string())?;
        let k = scale(h.max(1));
        let frame = router.frame(w as f32 / k, now);
        cache
            .paint_over(canvas, &frame, k)
            .map_err(|e| e.to_string())
    });
    canvas.present();
    drawn
}

/// The menu's input: pad, keys, mouse and touch as a pointer in logical
/// units. `window` is the window's size in window coordinates, those of
/// mouse events; touch counts from 0 to 1 and SDL makes no mouse of it.
fn menu_raw(e: &SdlEvent, window: (u32, u32)) -> Option<Raw> {
    let k = scale(window.1.max(1));
    let finger = |x: f32, y: f32| (x * window.0 as f32 / k, y * window.1 as f32 / k);
    match e {
        SdlEvent::GamepadButtonDown { which, button, .. } => {
            pad_raw(u32::from(*which), *button, true)
        }
        SdlEvent::GamepadButtonUp { which, button, .. } => {
            pad_raw(u32::from(*which), *button, false)
        }
        SdlEvent::GamepadAxisMotion {
            which, axis, value, ..
        } => {
            let axis = match axis {
                Axis::LeftX => StickAxis::X,
                Axis::LeftY => StickAxis::Y,
                _ => return None,
            };
            Some(Raw::Stick {
                pad: u32::from(*which),
                axis,
                value: *value,
            })
        }
        SdlEvent::GamepadRemoved { which, .. } => Some(Raw::PadGone {
            pad: u32::from(*which),
        }),
        SdlEvent::KeyDown {
            keycode: Some(key),
            repeat,
            ..
        } => key_raw(*key, true, *repeat),
        SdlEvent::KeyUp {
            keycode: Some(key), ..
        } => key_raw(*key, false, false),
        SdlEvent::MouseButtonDown {
            mouse_btn: MouseButton::Left,
            x,
            y,
            ..
        } => Some(Raw::PointerDown { x: x / k, y: y / k }),
        SdlEvent::MouseButtonUp {
            mouse_btn: MouseButton::Left,
            x,
            y,
            ..
        } => Some(Raw::PointerUp { x: x / k, y: y / k }),
        SdlEvent::MouseMotion { x, y, .. } => Some(Raw::PointerMove { x: x / k, y: y / k }),
        SdlEvent::MouseWheel { y, .. } => Some(Raw::Wheel { y: *y }),
        SdlEvent::FingerDown { x, y, .. } => {
            let (x, y) = finger(*x, *y);
            Some(Raw::PointerDown { x, y })
        }
        SdlEvent::FingerUp { x, y, .. } => {
            let (x, y) = finger(*x, *y);
            Some(Raw::PointerUp { x, y })
        }
        SdlEvent::FingerMotion { x, y, .. } => {
            let (x, y) = finger(*x, *y);
            Some(Raw::PointerMove { x, y })
        }
        _ => None,
    }
}
