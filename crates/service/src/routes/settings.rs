//! The settings routes: settings, the old config hint, the service and its
//! quit, and the AppImage place.

use podstage_core::config::{Language, TrayLoad as ConfigTray};
use podstage_core::locks;
use podstage_core::ops::settings as ops;
use podstage_core::setup::selfupdate;
use podstage_proto::Code;
use podstage_proto::api::{
    AppSettings, Empty, HostSettings, ServiceQuit, ServiceStatus, Settings, SettingsPatch,
    TrayLoad, WebSettings,
};

use super::request::invalid;
use super::{Answer, Handler, Refusal, Reply, Req};
use crate::guards::lan_addresses;
use crate::jobs::{Jobs, Spec};
use crate::server::Shared;

pub static HANDLERS: &[(&str, Handler)] = &[
    ("settings.get", get),
    ("settings.patch", patch),
    ("settings.hint_dismiss", hint_dismiss),
    ("settings.service", service),
    ("settings.quit", quit),
    ("settings.appimage_place", appimage_place),
];

fn get(shared: &Shared, req: Req) -> Answer {
    Reply::ok(&answer(ops::get(&shared.ctx, req.caller()?)?))
}

fn patch(shared: &Shared, req: Req) -> Answer {
    let ask: SettingsPatch = req.json()?;
    // The port served now is the service's own: no probe refuses it.
    let serving = shared.tcp_addr().map(|a| a.port());
    let written = ops::patch_serving(&shared.ctx, req.caller()?, core_patch(ask)?, serving)?;
    // LAN access or the port may have changed.
    shared.follow_config();
    Reply::ok(&answer(written))
}

fn hint_dismiss(shared: &Shared, req: Req) -> Answer {
    let _: Empty = req.json()?;
    ops::dismiss_hint(&shared.ctx, req.caller()?)?;
    Reply::ok(&Empty {})
}

fn service(shared: &Shared, req: Req) -> Answer {
    let caller = req.caller()?;
    let unit = ops::unit_status(&shared.ctx, caller.clone())?;
    let lan = shared.lan_bound();
    let port = match shared.tcp_addr() {
        Some(addr) => addr.port(),
        None => ops::get(&shared.ctx, caller)?.web.port,
    };
    let addresses = if lan {
        lan_addresses(&shared.ctx)
            .iter()
            .map(ToString::to_string)
            .collect()
    } else {
        Vec::new()
    };
    Reply::ok(&ServiceStatus {
        version: env!("CARGO_PKG_VERSION").to_owned(),
        unit_installed: unit.installed,
        unit_enabled: unit.enabled,
        unit_active: unit.active,
        lan,
        port,
        addresses,
        discovery: shared.discovery.published(),
        update: selfupdate::state(&shared.ctx.paths),
    })
}

/// Refused `busy` while a job of the service runs, one whose checks run
/// included: its end would be lost with the process. The jobs lock is
/// taken exclusive before that look and kept until the process ends
/// ([`Shared::keep_jobs_out`]), so no job of another process begins
/// between the look and the stop. The look closes the service's own
/// board in the same step (`Jobs::close`): a start from then on is
/// refused `busy`. A refusal of `ops::quit` reopens the board and releases
/// the lock. A jobs lock that cannot be opened (`no_answer` of
/// `locks::jobs_hold`) leaves the closed board alone: jobs then run
/// unheld and no hold could keep one out, and a refusal would leave the
/// service without a way to quit. The answer is written before the
/// service ends.
fn quit(shared: &Shared, req: Req) -> Answer {
    let ask: ServiceQuit = req.json()?;
    let caller = req.caller()?;
    let hold = match locks::jobs_hold(&shared.ctx) {
        Ok(Some(hold)) => Some(hold),
        Ok(None) => return Err(busy(shared.jobs.holder())),
        Err(e) if e.code == Code::NoAnswer => {
            log::warn!("quit without the jobs lock: {e}");
            None
        }
        Err(e) => return Err(e.into()),
    };
    if let Some(job) = shared.jobs.close() {
        return Err(busy(Some(job)));
    }
    let closed = Closed(Some(&shared.jobs));
    ops::quit(&shared.ctx, caller, ask)?;
    closed.keep();
    if let Some(hold) = hold {
        shared.keep_jobs_out(hold);
    }
    shared.request_stop();
    Reply::ok(&Empty {})
}

/// The job board a quit closed: reopened on drop, so a refusal or a panic
/// of the quit leaves jobs open. Without it a panic would leave every
/// later job start refused `busy` until a restart, silently past the one
/// `internal` answer.
struct Closed<'a>(Option<&'a Jobs>);

impl Closed<'_> {
    /// The quit stops the service: the board stays closed.
    fn keep(mut self) {
        self.0 = None;
    }
}

impl Drop for Closed<'_> {
    fn drop(&mut self) {
        if let Some(jobs) = self.0 {
            jobs.reopen();
        }
    }
}

/// `busy` naming `job` when it is one of this service's; without one, a
/// hold of another process (a restart, an uninstall) has the jobs lock.
fn busy(job: Option<String>) -> Refusal {
    match job {
        Some(id) => {
            let mut refusal = Refusal::new(Code::Busy, format!("job {id} runs"));
            refusal.extra.job = Some(id);
            refusal
        }
        None => Refusal::new(Code::Busy, "another process holds the jobs lock"),
    }
}

fn appimage_place(shared: &Shared, req: Req) -> Answer {
    let _: Empty = req.json()?;
    let (ctx, caller) = (shared.ctx.clone(), req.caller()?);
    let spec = Spec::for_route(&req.route, None)?;
    let (check_ctx, check_caller) = (ctx.clone(), caller.clone());
    let id = shared.jobs.start(
        spec,
        move || ops::appimage_check(&check_ctx, check_caller),
        move |job| ops::appimage_place(&ctx, caller, job),
    )?;
    Reply::started(id)
}

/// The settings field by field: the core's `host` and `web` have no
/// `Serialize` that keeps defaults.
fn answer(s: ops::Settings) -> Settings {
    let (h, w, a) = (s.host, s.web, s.app);
    Settings {
        host: HostSettings {
            name: s.host_name,
            port_base: h.port_base,
            max_sessions: h.max_sessions,
            same_account: h.same_account,
            close_desktop_steam: h.close_desktop_steam,
            close_desktop_steam_remote: h.close_desktop_steam_remote,
            mouse_keyboard: h.mouse_keyboard,
            perf_metrics: h.perf_metrics,
            session_lan: h.session_lan,
            guide_hold_ms: h.guide_hold_ms,
            preview_keep_last: h.preview_keep_last,
        },
        web: WebSettings {
            lan: w.lan,
            port: w.port,
            access_requests: w.access_requests,
        },
        app: AppSettings {
            language: match a.language {
                Language::Auto => "auto",
                Language::En => "en",
                Language::De => "de",
            }
            .to_owned(),
            game_dirs: a.game_dirs,
            tray_load: match a.tray_load {
                ConfigTray::Always => TrayLoad::Always,
                ConfigTray::Window => TrayLoad::Window,
                ConfigTray::Off => TrayLoad::Off,
            },
            notifications: a.notifications,
            build_image: a.build_image,
            login_start: a.login_start,
            login_start_offered: a.login_start_offered,
            menu_entry: a.menu_entry,
            appimage: a.appimage,
        },
        experimental: s.experimental,
        sandbox_root: s.sandbox_root.to_string_lossy().into_owned(),
    }
}

fn core_patch(patch: SettingsPatch) -> Result<ops::SettingsPatch, Refusal> {
    let h = patch.host.unwrap_or_default();
    let w = patch.web.unwrap_or_default();
    let a = patch.app.unwrap_or_default();
    let language = match a.language.as_deref() {
        None => None,
        Some("auto") => Some(Language::Auto),
        Some("en") => Some(Language::En),
        Some("de") => Some(Language::De),
        Some(_) => return Err(invalid("app.language", "auto, en or de")),
    };
    Ok(ops::SettingsPatch {
        host: ops::HostPatch {
            name: h.name,
            port_base: h.port_base,
            max_sessions: h.max_sessions,
            same_account: h.same_account,
            close_desktop_steam: h.close_desktop_steam,
            close_desktop_steam_remote: h.close_desktop_steam_remote,
            mouse_keyboard: h.mouse_keyboard,
            perf_metrics: h.perf_metrics,
            session_lan: h.session_lan,
            guide_hold_ms: h.guide_hold_ms,
            preview_keep_last: h.preview_keep_last,
        },
        web: ops::WebPatch {
            lan: w.lan,
            port: w.port,
            access_requests: w.access_requests,
        },
        app: ops::AppPatch {
            language,
            game_dirs: a.game_dirs,
            tray_load: a.tray_load.and_then(|t| match t {
                TrayLoad::Always => Some(ConfigTray::Always),
                TrayLoad::Window => Some(ConfigTray::Window),
                TrayLoad::Off => Some(ConfigTray::Off),
                TrayLoad::Other(_) => None,
            }),
            notifications: a.notifications,
            build_image: a.build_image,
            login_start_offered: a.login_start_offered,
            login_start: a.login_start,
            menu_entry: a.menu_entry,
        },
        experimental: patch.experimental.unwrap_or_default(),
    })
}
