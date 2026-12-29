//! `podstage-launcher`: the launcher inside a session, run by the image's
//! `podstage-entrypoint launcher`, which restarts it on every exit.

use std::cell::RefCell;
use std::env;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::Arc;

use podstage_core::run::SystemRunner;
use podstage_core::sys::SystemProcs;
use podstage_launcher::app::{Launcher, Setup};
use podstage_launcher::pads::{Evdev, Pads};
use podstage_launcher::procs::Times;
use podstage_launcher::window::{self, Window};
use podstage_sdlui::sdl3;

/// Warnings to stderr, which the session's journal keeps.
struct Stderr;

impl log::Log for Stderr {
    fn enabled(&self, meta: &log::Metadata) -> bool {
        meta.level() <= log::Level::Info
    }

    fn log(&self, record: &log::Record) {
        if self.enabled(record.metadata()) {
            eprintln!("podstage-launcher: {}", record.args());
        }
    }

    fn flush(&self) {}
}

fn var(name: &str) -> Option<String> {
    env::var(name).ok().filter(|v| !v.is_empty())
}

fn main() -> ExitCode {
    static LOG: Stderr = Stderr;
    if log::set_logger(&LOG).is_ok() {
        log::set_max_level(log::LevelFilter::Info);
    }
    // A game's orphans stay below the launcher: an unreadable process
    // counts for the game only in its tree (procs.rs).
    if let Err(e) = podstage_core::sys::become_child_subreaper() {
        log::warn!("not a child subreaper, a game's orphans go to init: {e}");
    }
    let Some(home) = var("HOME").map(PathBuf::from) else {
        eprintln!("podstage-launcher: HOME is not set");
        return ExitCode::FAILURE;
    };
    // The app folder of the share dir, where launch.json lies.
    let share = var("PS_SHARE_DIR")
        .map_or_else(
            || PathBuf::from(podstage_core::podman::argv::SHARE_TARGET),
            PathBuf::from,
        )
        .join(podstage_proto::session_files::paths::APP_SHARE);
    // "auto" follows the session's locale.
    let lang = var("LANG").filter(|l| l.starts_with("de"));
    // Games are X11 clients of gamescope's Xwayland, and its focus follows
    // the newest mapped window: the launcher must be an X11 one too.
    sdl3::hint::set("SDL_VIDEO_DRIVER", "x11,wayland");
    let runner = Arc::new(SystemRunner);
    let windows = runner.clone();
    let mut setup = Setup {
        home,
        share,
        runner,
        procs: Arc::new(SystemProcs::new()),
        windows: Box::new(move || window::top_level_ids(windows.as_ref())),
        lang: None,
        times: Times::default(),
    };
    let listed = podstage_launcher::games::load(&setup.home).language;
    if !matches!(listed.as_str(), "de" | "en") {
        setup.lang = lang.map(|_| "de".to_owned());
    }
    let launcher = Rc::new(RefCell::new(Launcher::new(setup)));
    let run = Window::new(launcher.clone(), 1280, 800, true).and_then(|mut w| {
        launcher.borrow_mut().start();
        w.run(Pads::new(Path::new("/dev/input"), Evdev))
    });
    match run {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("podstage-launcher: {e}");
            ExitCode::FAILURE
        }
    }
}
