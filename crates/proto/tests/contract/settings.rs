//! Full and minimal samples of the `api::settings` objects (neutral test
//! data), and which routes answer `AppImagePlaced`.

use std::collections::{BTreeMap, BTreeSet};

use podstage_proto::api::*;
use podstage_proto::contract::Contract;

use super::common::{Sample, object_in};
use super::contract;

pub fn f_settings() -> Settings {
    Settings {
        host: f_host_settings(),
        web: f_web_settings(),
        app: f_app_settings(),
        experimental: BTreeMap::from([("hdr".into(), true)]),
        sandbox_root: "/srv/sandboxes".into(),
    }
}

pub fn m_settings() -> Settings {
    Settings {
        host: m_host_settings(),
        web: m_web_settings(),
        app: m_app_settings(),
        experimental: BTreeMap::new(),
        sandbox_root: "/srv/sandboxes".into(),
    }
}

pub fn f_host_settings() -> HostSettings {
    HostSettings {
        name: "podstage".into(),
        port_base: 52000,
        max_sessions: 3,
        same_account: true,
        close_desktop_steam: true,
        close_desktop_steam_remote: true,
        mouse_keyboard: true,
        perf_metrics: true,
        session_lan: true,
        guide_hold_ms: 2000,
        preview_keep_last: true,
    }
}

pub fn m_host_settings() -> HostSettings {
    HostSettings {
        name: "podstage".into(),
        port_base: 52000,
        max_sessions: 3,
        same_account: true,
        close_desktop_steam: true,
        close_desktop_steam_remote: true,
        mouse_keyboard: true,
        perf_metrics: true,
        session_lan: true,
        guide_hold_ms: 2000,
        preview_keep_last: true,
    }
}

pub fn f_web_settings() -> WebSettings {
    WebSettings {
        lan: Some(true),
        port: 47900,
        access_requests: true,
    }
}

pub fn m_web_settings() -> WebSettings {
    WebSettings {
        lan: None,
        port: 47900,
        access_requests: true,
    }
}

pub fn f_app_settings() -> AppSettings {
    AppSettings {
        language: "auto".into(),
        game_dirs: vec!["/srv/games".into()],
        tray_load: TrayLoad::Always,
        notifications: true,
        build_image: true,
        login_start: LoginStart::Off,
        login_start_offered: true,
        menu_entry: true,
        appimage: AppImageState::Outside,
    }
}

pub fn m_app_settings() -> AppSettings {
    AppSettings {
        language: "auto".into(),
        game_dirs: vec![],
        tray_load: TrayLoad::Always,
        notifications: true,
        build_image: true,
        login_start: LoginStart::Off,
        login_start_offered: true,
        menu_entry: false,
        appimage: AppImageState::None,
    }
}

pub fn f_settings_patch() -> SettingsPatch {
    SettingsPatch {
        host: Some(f_host_settings_patch()),
        web: Some(f_web_settings_patch()),
        app: Some(f_app_settings_patch()),
        experimental: Some(BTreeMap::from([("hdr".into(), true)])),
    }
}

pub fn m_settings_patch() -> SettingsPatch {
    SettingsPatch {
        host: None,
        web: None,
        app: None,
        experimental: None,
    }
}

pub fn f_host_settings_patch() -> HostSettingsPatch {
    HostSettingsPatch {
        name: Some("Example Game".into()),
        port_base: Some(52000),
        max_sessions: Some(3),
        same_account: Some(true),
        close_desktop_steam: Some(true),
        close_desktop_steam_remote: Some(true),
        mouse_keyboard: Some(true),
        perf_metrics: Some(true),
        session_lan: Some(false),
        guide_hold_ms: Some(2000),
        preview_keep_last: Some(true),
    }
}

pub fn m_host_settings_patch() -> HostSettingsPatch {
    HostSettingsPatch {
        name: None,
        port_base: None,
        max_sessions: None,
        same_account: None,
        close_desktop_steam: None,
        close_desktop_steam_remote: None,
        mouse_keyboard: None,
        perf_metrics: None,
        session_lan: None,
        guide_hold_ms: None,
        preview_keep_last: None,
    }
}

pub fn f_web_settings_patch() -> WebSettingsPatch {
    WebSettingsPatch {
        lan: Some(true),
        port: Some(47900),
        access_requests: Some(true),
    }
}

pub fn m_web_settings_patch() -> WebSettingsPatch {
    WebSettingsPatch {
        lan: None,
        port: None,
        access_requests: None,
    }
}

pub fn f_app_settings_patch() -> AppSettingsPatch {
    AppSettingsPatch {
        language: Some("auto".into()),
        game_dirs: Some(vec!["/srv/games".into()]),
        tray_load: Some(TrayLoad::Always),
        notifications: Some(true),
        build_image: Some(true),
        login_start: Some(LoginStart::Off),
        login_start_offered: Some(true),
        menu_entry: Some(true),
    }
}

pub fn m_app_settings_patch() -> AppSettingsPatch {
    AppSettingsPatch {
        language: None,
        game_dirs: None,
        tray_load: None,
        notifications: None,
        build_image: None,
        login_start: None,
        login_start_offered: None,
        menu_entry: None,
    }
}

pub fn f_service_status() -> ServiceStatus {
    ServiceStatus {
        version: "0.10.5".into(),
        unit_installed: true,
        unit_enabled: true,
        unit_active: Some(true),
        lan: true,
        port: 47900,
        addresses: vec!["192.168.1.50".into()],
        discovery: true,
        update: Some(f_update_state()),
    }
}

pub fn m_service_status() -> ServiceStatus {
    ServiceStatus {
        version: "0.10.5".into(),
        unit_installed: true,
        unit_enabled: true,
        unit_active: None,
        lan: true,
        port: 47900,
        addresses: vec![],
        discovery: true,
        update: None,
    }
}

pub fn f_update_state() -> UpdateState {
    UpdateState {
        running: Some("0.10.6".into()),
        previous: Some("0.10.4".into()),
        failed: Some(f_update_failed()),
    }
}

pub fn m_update_state() -> UpdateState {
    UpdateState::default()
}

pub fn f_update_failed() -> UpdateFailed {
    UpdateFailed {
        version: "0.10.6".into(),
        why: "The change was interrupted. The version before runs.".into(),
    }
}

pub fn m_update_failed() -> UpdateFailed {
    f_update_failed()
}

pub fn f_service_quit() -> ServiceQuit {
    ServiceQuit {
        stop_sessions: true,
    }
}

pub fn m_service_quit() -> ServiceQuit {
    ServiceQuit {
        stop_sessions: false,
    }
}

pub fn f_appimage_placed() -> AppImagePlaced {
    AppImagePlaced {
        path: "/home/player/Applications/podstage-0.10.5-x86_64.AppImage".into(),
        left: vec![
            PlaceLeft::Unit,
            PlaceLeft::Autostart,
            PlaceLeft::Menu,
            PlaceLeft::Source,
        ],
    }
}

pub fn m_appimage_placed() -> AppImagePlaced {
    AppImagePlaced {
        path: "/home/player/Applications/podstage.AppImage".into(),
        left: vec![],
    }
}

pub fn samples(out: &mut Vec<Sample>) {
    out.push(sample!(Settings, f_settings(), m_settings()));
    out.push(sample!(HostSettings, f_host_settings(), m_host_settings()));
    out.push(sample!(WebSettings, f_web_settings(), m_web_settings()));
    out.push(sample!(AppSettings, f_app_settings(), m_app_settings()));
    out.push(sample!(
        SettingsPatch,
        f_settings_patch(),
        m_settings_patch()
    ));
    out.push(sample!(
        HostSettingsPatch,
        f_host_settings_patch(),
        m_host_settings_patch()
    ));
    out.push(sample!(
        WebSettingsPatch,
        f_web_settings_patch(),
        m_web_settings_patch()
    ));
    out.push(sample!(
        AppSettingsPatch,
        f_app_settings_patch(),
        m_app_settings_patch()
    ));
    out.push(sample!(
        ServiceStatus,
        f_service_status(),
        m_service_status()
    ));
    out.push(sample!(UpdateState, f_update_state(), m_update_state()));
    out.push(sample!(UpdateFailed, f_update_failed(), m_update_failed()));
    out.push(sample!(ServiceQuit, f_service_quit(), m_service_quit()));
    out.push(sample!(
        AppImagePlaced,
        f_appimage_placed(),
        m_appimage_placed()
    ));
}

/// The objects reachable from `roots` through their field types, arrays and
/// maps included.
fn reachable(c: &Contract, roots: impl IntoIterator<Item = String>) -> BTreeSet<String> {
    let mut seen = BTreeSet::new();
    let mut todo: Vec<String> = roots.into_iter().collect();
    while let Some(name) = todo.pop() {
        if seen.insert(name.clone()) {
            let fields = c.objects[&name].fields.values();
            todo.extend(fields.filter_map(|t| object_in(c, t)).map(str::to_owned));
        }
    }
    seen
}

/// `AppImagePlaced` is the job result of the local route
/// `settings.appimage_place`, and no answer or job result of a route a device
/// may call reaches it through typed fields. `Job.result` is an untyped
/// object, so what `jobs.get` serves of a finished job is outside this walk.
#[test]
fn test_appimage_placed_is_reachable_only_through_a_local_route() {
    let c = contract();
    let place = c
        .routes
        .iter()
        .find(|r| r.id == "settings.appimage_place")
        .unwrap();
    assert_eq!(place.caller, "local");
    assert_eq!(place.result.as_deref(), Some("AppImagePlaced"));
    let others = c
        .routes
        .iter()
        .filter(|r| r.caller != "local")
        .flat_map(|r| r.responses().map(str::to_owned).chain(r.result.clone()));
    let read = reachable(&c, others);
    assert!(
        read.contains("AppSettings"),
        "the walk reaches the settings"
    );
    assert!(
        !read.contains("AppImagePlaced"),
        "a route a device may call answers AppImagePlaced"
    );
}
