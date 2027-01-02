//! `podstage-remote`: the client's window. The environment is read here and
//! nowhere else in the crate; the arguments before SDL, so `--help` and
//! `--version` need no display.

use std::cell::RefCell;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use podstage_core::run::SystemRunner;
use podstage_proto::api::StreamMode;
use podstage_proto::i18n::env_lang;
use podstage_remote::args::{self, Command, Missing, Start, StartMode, USAGE};
use podstage_remote::mdns;
use podstage_remote::paths::Dirs;
use podstage_remote::play::{self, Player};
use podstage_remote::screens::{App, Env, OWN_VERSION, Shell};
use podstage_remote::state::ClientState;
use podstage_remote::stream::{display_pixels, display_rate};
use podstage_remote::{setup, update, wake};
use podstage_sdlui::sdl3::gamepad::Button;
use podstage_sdlui::sdl3::properties::Getter;
use podstage_sdlui::steam::{self, Gate, Traits};
use podstage_sdlui::{Cache, Hook, Options, Ui};
use signal_hook::consts::{SIGINT, SIGTERM};

const DEFAULT_MODE: (u32, u32, u32) = (1280, 800, 60);

fn var(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

fn steamos() -> bool {
    std::fs::read_to_string("/etc/os-release")
        .is_ok_and(|text| text.lines().any(|l| l == "ID=steamos"))
}

/// `podstage: <level>: <message>` on stderr, as the other podstage binaries
/// write; `RUST_LOG` names the level, Info without it.
struct Stderr;

static LOGGER: Stderr = Stderr;

impl log::Log for Stderr {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        metadata.level() <= log::max_level()
    }

    fn log(&self, record: &log::Record<'_>) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let word = match record.level() {
            log::Level::Error => "error",
            log::Level::Warn => "warning",
            log::Level::Info => "info",
            log::Level::Debug => "debug",
            log::Level::Trace => "trace",
        };
        eprintln!("podstage: {word}: {}", record.args());
    }

    fn flush(&self) {}
}

/// The pads' buttons for the page that takes some ([`App::pad`]).
struct Pads(Rc<RefCell<App>>);

impl Hook for Pads {
    fn pad(&mut self, pad: u32, button: Button, down: bool, traits: &Traits) -> bool {
        self.0.borrow_mut().pad(pad, button, down, traits)
    }

    fn pad_gone(&mut self, pad: u32) {
        self.0.borrow_mut().pad_gone(pad);
    }
}

fn main() -> ExitCode {
    if log::set_logger(&LOGGER).is_ok() {
        let level = var("RUST_LOG").and_then(|v| v.parse().ok());
        log::set_max_level(level.unwrap_or(log::LevelFilter::Info));
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (host, code) = match args::parse(&args) {
        Ok(Command::Help) => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Ok(Command::Version) => {
            println!("podstage-remote {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        Ok(Command::Run { host, code }) => (host, code),
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };
    match run(host, code) {
        Ok(Some(launcher)) => {
            // The updated client through `launch.sh`, in this process. Not
            // through the Runner: it has no exec, and a spawn would
            // start a new PID; Steam tracks the PID it started, so the
            // client would drop out of Steam's view and focus. Returns only
            // on failure.
            let e = std::process::Command::new(&launcher).exec();
            eprintln!("podstage-remote: {}: {e}", launcher.display());
            ExitCode::FAILURE
        }
        Ok(None) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("podstage-remote: {e}");
            ExitCode::FAILURE
        }
    }
}

/// The window's run; `launch.sh` of an installed update to execute.
fn run(host: String, code: String) -> Result<Option<PathBuf>, String> {
    let home = PathBuf::from(var("HOME").ok_or("HOME is not set")?);
    let dirs = Dirs::new(
        &home,
        var("XDG_CONFIG_HOME").as_deref(),
        var("XDG_DATA_HOME").as_deref(),
        var("XDG_RUNTIME_DIR").as_deref(),
    );
    let mut state = ClientState::load(&dirs.state_file());
    update::clean(&dirs.data);
    if update::note_start(OWN_VERSION, &mut state)
        && let Err(e) = state.save(&dirs.state_file())
    {
        log::warn!("client.json not saved: {e}");
    }
    let appimage = var("APPIMAGE");
    let (host, code) = args::prefill(
        &state,
        &host,
        &code,
        appimage.as_deref().unwrap_or_default(),
    );
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(PathBuf::from));
    let binary = play::find(exe_dir.as_deref(), std::env::var_os("PATH").as_deref());
    // Gaming Mode runs the client under gamescope, which shows one window
    // fullscreen.
    let gaming = steam::gaming(var);
    let by_steam = args::by_launcher(var("PODSTAGE_LAUNCHER").as_deref()) || gaming;
    let runner = Arc::new(SystemRunner);
    let on_steamos = steamos();
    let start = Start {
        prefilled: !host.is_empty() || !code.is_empty(),
        by_steam,
        has_player: binary.is_some(),
        placed: setup::placed(&dirs.data),
        steamos: on_steamos,
    };
    let mode = args::start_mode(&state, &start);
    log_missing(&mode);
    // `$XDG_DATA_HOME/applications`, beside the data folder.
    let applications = dirs
        .data
        .parent()
        .filter(|_| !on_steamos)
        .map(|share| share.join("applications"));
    let appimage = appimage.map(PathBuf::from);
    if mode == StartMode::Tiles && !by_steam {
        // An AppImage opened by hand replaces the placed client, an older
        // one too (the host then offers the update again). Nothing is placed
        // from a checkout; a failed copy keeps the placed client.
        if let Err(e) = setup::place(appimage.as_deref(), &dirs.data, applications.as_deref())
            && e != setup::PlaceError::NotAppImage
        {
            log::warn!("the client is not placed: {e}");
        }
    }

    let stop = Arc::new(AtomicBool::new(false));
    for signal in [SIGTERM, SIGINT] {
        signal_hook::flag::register(signal, stop.clone())
            .map_err(|e| format!("signal {signal}: {e}"))?;
    }

    let (width, height, fps) = DEFAULT_MODE;
    let env = Env {
        runner: runner.clone(),
        player: Player::new(binary, runner, dirs.runtime.clone()),
        mode: StreamMode { width, height, fps },
        fps_millihz: None,
        hdr: false,
        lang: env_lang(var).to_owned(),
        device_name: if on_steamos { "steamdeck" } else { "client" }.to_owned(),
        pause: Duration::from_millis(500),
        dirs,
        home,
        appimage,
        applications,
        by_steam,
        steams_pad: false,
        mdns: Some(mdns::GROUP),
        wake: Box::new(wake::send),
    };
    let app = Rc::new(RefCell::new(App::new(env, state, mode, &host, &code)));
    steam::show_deck(var);
    let mut ui = Ui::new(
        Options {
            title: "podstage".to_owned(),
            width: DEFAULT_MODE.0,
            height: DEFAULT_MODE.1,
            fullscreen: gaming,
        },
        Box::new(Shell::new(app.clone())),
    )
    .map_err(|e| format!("no window: {e}"))?;
    if let Some((mode, fps_millihz)) = device_mode(&mut ui) {
        let env = &mut app.borrow_mut().env;
        (env.mode, env.fps_millihz) = (mode, fps_millihz);
    }

    if gaming {
        // Steam's display is gamescope's first; the client has another.
        let displays = std::iter::once(":0".to_owned()).chain(var("DISPLAY"));
        ui.follow(Gate::watch(displays.collect(), |focus, why| {
            log::info!("the input is with {focus:?} ({why})");
        }));
    }

    let creator = ui.textures();
    let mut cache = Cache::new(&creator).map_err(|e| format!("no renderer: {e}"))?;
    let mut hidden = false;
    let mut pads = Pads(app.clone());
    let end = loop {
        match ui.step_with(&mut cache, &mut pads) {
            Ok(true) => {}
            Ok(false) => break Ok(()),
            Err(e) => break Err(e.to_string()),
        }
        if stop.load(Ordering::Acquire) {
            break Ok(());
        }
        // `podstage-play` shows the stream; hiding and showing gives the
        // focus back afterwards.
        app.borrow_mut().env.steams_pad = gaming && ui.only_steams_pad();
        app.borrow_mut().env.hdr = has_hdr(&mut ui);
        let streaming = app.borrow().streaming();
        if streaming != hidden {
            hidden = streaming;
            let window = ui.window_mut();
            if streaming {
                window.hide();
            } else {
                window.show();
                window.raise();
                ui.router().invalidate();
            }
        }
    };
    app.borrow_mut().shutdown();
    end?;
    let exec = app.borrow_mut().exec.take();
    Ok(exec)
}

/// The mode of the window's display in pixels, which the stream asks for, and the
/// exact rate where the display's is no whole one.
fn device_mode(ui: &mut Ui) -> Option<(StreamMode, Option<u32>)> {
    let mode = ui.window_mut().get_display().ok()?.get_mode().ok()?;
    let (fps, fps_millihz) = display_rate(
        mode.refresh_rate_numerator,
        mode.refresh_rate_denominator,
        mode.refresh_rate,
    );
    let mode = StreamMode {
        width: display_pixels(mode.w, mode.pixel_density)?,
        height: display_pixels(mode.h, mode.pixel_density)?,
        fps: if fps == 0 { DEFAULT_MODE.2 } else { fps },
    };
    Some((mode, fps_millihz))
}

/// Whether the window is on a screen with HDR on, as the desktop says now.
/// SDL names it under Wayland alone.
fn has_hdr(ui: &mut Ui) -> bool {
    let properties = ui.window_mut().properties().ok();
    properties.is_some_and(|p| p.get("SDL.window.HDR_enabled", false).unwrap_or(false))
}

fn log_missing(mode: &StartMode) {
    if let StartMode::Missing(missing) = mode
        && missing.contains(&Missing::Player)
    {
        eprintln!("podstage-remote: {} is missing", play::BINARY);
    }
}
