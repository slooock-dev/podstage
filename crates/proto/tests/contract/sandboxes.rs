//! Full and minimal samples of the `api::sandboxes` objects (neutral test data).

use std::collections::BTreeMap;

use podstage_proto::api::*;

use super::common::{Sample, gid, sid};

pub fn f_sandbox_list() -> SandboxList {
    SandboxList {
        sandboxes: vec![f_sandbox()],
    }
}

pub fn m_sandbox_list() -> SandboxList {
    SandboxList { sandboxes: vec![] }
}

pub fn f_sandbox() -> Sandbox {
    Sandbox {
        name: sid("stream-a"),
        home: "/srv/sandboxes/stream-a".into(),
        home_dir: "/srv/sandboxes/stream-a".into(),
        resolution: "deck".into(),
        dynamic_resolution: true,
        port_base: 52000,
        apps: vec![480],
        preview_interval_s: 10,
        extra_mounts: vec!["/srv/games/shared".into()],
        library_rw: true,
        steam: true,
        surface: Surface::Bigpicture,
        fec_percent: 20,
        keyboard_layout: "us".into(),
        keyboard_variant: "intl".into(),
        disconnect_grace_min: 10,
        autostart_game: Some(gid("example-game")),
        autostart_app: Some(480),
        hidden_games: vec![gid("example-game")],
        login: LoginState::None,
        running: true,
    }
}

pub fn m_sandbox() -> Sandbox {
    Sandbox {
        name: sid("stream-a"),
        home: "/srv/sandboxes/stream-a".into(),
        home_dir: "/srv/sandboxes/stream-a".into(),
        resolution: "deck".into(),
        dynamic_resolution: true,
        port_base: 52000,
        apps: vec![],
        preview_interval_s: 10,
        extra_mounts: vec![],
        library_rw: true,
        steam: true,
        surface: Surface::Bigpicture,
        fec_percent: 20,
        keyboard_layout: "us".into(),
        keyboard_variant: "intl".into(),
        disconnect_grace_min: 10,
        autostart_game: None,
        autostart_app: None,
        hidden_games: vec![],
        login: LoginState::None,
        running: true,
    }
}

pub fn f_sandbox_new() -> SandboxNew {
    SandboxNew {
        name: "stream-c".into(),
        home: Some("/srv/sandboxes/stream-c".into()),
        resolution: Some("deck".into()),
        dynamic_resolution: Some(true),
        port_base: Some(52000),
        apps: Some(vec![480]),
        preview_interval_s: Some(10),
        extra_mounts: Some(vec!["/srv/games/shared".into()]),
        library_rw: Some(true),
        steam: Some(true),
        surface: Some(Surface::Bigpicture),
        fec_percent: Some(20),
        keyboard_layout: Some("us".into()),
        keyboard_variant: Some("intl".into()),
        disconnect_grace_min: Some(10),
    }
}

pub fn m_sandbox_new() -> SandboxNew {
    SandboxNew {
        name: "stream-c".into(),
        home: None,
        resolution: None,
        dynamic_resolution: None,
        port_base: None,
        apps: None,
        preview_interval_s: None,
        extra_mounts: None,
        library_rw: None,
        steam: None,
        surface: None,
        fec_percent: None,
        keyboard_layout: None,
        keyboard_variant: None,
        disconnect_grace_min: None,
    }
}

pub fn f_sandbox_patch() -> SandboxPatch {
    SandboxPatch {
        resolution: Some("deck".into()),
        dynamic_resolution: Some(true),
        port_base: Some(52000),
        apps: Some(vec![480]),
        preview_interval_s: Some(10),
        extra_mounts: Some(vec!["/srv/games/shared".into()]),
        library_rw: Some(true),
        steam: Some(true),
        surface: Some(Surface::Bigpicture),
        fec_percent: Some(20),
        keyboard_layout: Some("us".into()),
        keyboard_variant: Some("intl".into()),
        disconnect_grace_min: Some(10),
        autostart_app: Some(Some(480)),
    }
}

pub fn m_sandbox_patch() -> SandboxPatch {
    SandboxPatch {
        resolution: None,
        dynamic_resolution: None,
        port_base: None,
        apps: None,
        preview_interval_s: None,
        extra_mounts: None,
        library_rw: None,
        steam: None,
        surface: None,
        fec_percent: None,
        keyboard_layout: None,
        keyboard_variant: None,
        disconnect_grace_min: None,
        autostart_app: None,
    }
}

pub fn f_sandbox_rename() -> SandboxRename {
    SandboxRename {
        name: "stream-c".into(),
    }
}

pub fn m_sandbox_rename() -> SandboxRename {
    SandboxRename {
        name: "stream-c".into(),
    }
}

pub fn f_sandbox_delete() -> SandboxDelete {
    SandboxDelete { delete_data: true }
}

pub fn m_sandbox_delete() -> SandboxDelete {
    SandboxDelete { delete_data: false }
}

pub fn f_sandbox_deleted() -> SandboxDeleted {
    SandboxDeleted {
        name: sid("stream-a"),
        home: "/srv/sandboxes/stream-a".into(),
        data_deleted: true,
    }
}

pub fn m_sandbox_deleted() -> SandboxDeleted {
    SandboxDeleted {
        name: sid("stream-a"),
        home: "/srv/sandboxes/stream-a".into(),
        data_deleted: true,
    }
}

pub fn f_sizes() -> Sizes {
    Sizes {
        sandbox: sid("stream-a"),
        home: Some(1),
        overlay: Some(1),
        measured: 1797490060,
    }
}

pub fn m_sizes() -> Sizes {
    Sizes {
        sandbox: sid("stream-a"),
        home: None,
        overlay: None,
        measured: 1797490060,
    }
}

pub fn f_adopt_check() -> AdoptCheck {
    AdoptCheck {
        path: "/srv/sandboxes/stream-c".into(),
    }
}

pub fn m_adopt_check() -> AdoptCheck {
    AdoptCheck {
        path: "/srv/sandboxes/stream-c".into(),
    }
}

pub fn f_adoptable() -> Adoptable {
    Adoptable {
        path: "/srv/sandboxes/stream-c".into(),
        login: LoginState::None,
        library: true,
        prefixes: 1,
        leftover_names: vec![sid("stream-a")],
    }
}

pub fn m_adoptable() -> Adoptable {
    Adoptable {
        path: "/srv/sandboxes/stream-c".into(),
        login: LoginState::None,
        library: true,
        prefixes: 1,
        leftover_names: vec![],
    }
}

pub fn f_adoptable_list() -> AdoptableList {
    AdoptableList {
        root: "/srv/sandboxes".into(),
        folders: vec![f_adopt_candidate()],
    }
}

pub fn m_adoptable_list() -> AdoptableList {
    AdoptableList {
        root: "/srv/sandboxes".into(),
        folders: vec![],
    }
}

pub fn f_adopt_candidate() -> AdoptCandidate {
    AdoptCandidate {
        name: "stream-c".into(),
        path: "/srv/sandboxes/stream-c".into(),
    }
}

pub fn m_adopt_candidate() -> AdoptCandidate {
    AdoptCandidate {
        name: "stream-c".into(),
        path: "/srv/sandboxes/stream-c".into(),
    }
}

pub fn f_host_login_prepare() -> HostLoginPrepare {
    HostLoginPrepare {
        confirm_desktop_steam: true,
        always_close_desktop_steam: true,
    }
}

pub fn m_host_login_prepare() -> HostLoginPrepare {
    HostLoginPrepare {
        confirm_desktop_steam: false,
        always_close_desktop_steam: false,
    }
}

pub fn f_host_login_launch() -> HostLoginLaunch {
    HostLoginLaunch {
        argv: vec!["steam".into()],
        env: BTreeMap::from([("DXVK_HUD".into(), "env".into())]),
        lease: "lease-7f3a".into(),
        lease_wait_s: 120,
    }
}

pub fn m_host_login_launch() -> HostLoginLaunch {
    HostLoginLaunch {
        argv: vec![],
        env: BTreeMap::new(),
        lease: "lease-7f3a".into(),
        lease_wait_s: 120,
    }
}

pub fn f_host_login_finish() -> HostLoginFinish {
    HostLoginFinish {
        lease: "lease-7f3a".into(),
    }
}

pub fn m_host_login_finish() -> HostLoginFinish {
    HostLoginFinish {
        lease: "lease-7f3a".into(),
    }
}

pub fn f_host_login_done() -> HostLoginDone {
    HostLoginDone {
        sandbox: sid("stream-a"),
        login: LoginState::None,
        provisioned: true,
    }
}

pub fn m_host_login_done() -> HostLoginDone {
    HostLoginDone {
        sandbox: sid("stream-a"),
        login: LoginState::None,
        provisioned: true,
    }
}

pub fn f_home_root_move() -> HomeRootMove {
    HomeRootMove {
        path: "/srv/sandboxes".into(),
    }
}

pub fn m_home_root_move() -> HomeRootMove {
    HomeRootMove {
        path: "/srv/sandboxes".into(),
    }
}

pub fn f_home_root() -> HomeRoot {
    HomeRoot {
        path: "/srv/sandboxes".into(),
    }
}

pub fn m_home_root() -> HomeRoot {
    HomeRoot {
        path: "/srv/sandboxes".into(),
    }
}

pub fn f_steam_library() -> SteamLibrary {
    SteamLibrary {
        apps: vec![f_steam_app()],
    }
}

pub fn m_steam_library() -> SteamLibrary {
    SteamLibrary { apps: vec![] }
}

pub fn f_steam_app() -> SteamApp {
    SteamApp {
        appid: 480,
        name: "Demo Racer".into(),
    }
}

pub fn m_steam_app() -> SteamApp {
    SteamApp {
        appid: 480,
        name: "Demo Racer".into(),
    }
}

pub fn samples(out: &mut Vec<Sample>) {
    out.push(sample!(SandboxList, f_sandbox_list(), m_sandbox_list()));
    out.push(sample!(Sandbox, f_sandbox(), m_sandbox()));
    out.push(sample!(SandboxNew, f_sandbox_new(), m_sandbox_new()));
    out.push(sample!(SandboxPatch, f_sandbox_patch(), m_sandbox_patch()));
    out.push(sample!(
        SandboxRename,
        f_sandbox_rename(),
        m_sandbox_rename()
    ));
    out.push(sample!(
        SandboxDelete,
        f_sandbox_delete(),
        m_sandbox_delete()
    ));
    out.push(sample!(
        SandboxDeleted,
        f_sandbox_deleted(),
        m_sandbox_deleted()
    ));
    out.push(sample!(Sizes, f_sizes(), m_sizes()));
    out.push(sample!(AdoptCheck, f_adopt_check(), m_adopt_check()));
    out.push(sample!(Adoptable, f_adoptable(), m_adoptable()));
    out.push(sample!(
        AdoptableList,
        f_adoptable_list(),
        m_adoptable_list()
    ));
    out.push(sample!(
        AdoptCandidate,
        f_adopt_candidate(),
        m_adopt_candidate()
    ));
    out.push(sample!(
        HostLoginPrepare,
        f_host_login_prepare(),
        m_host_login_prepare()
    ));
    out.push(sample!(
        HostLoginLaunch,
        f_host_login_launch(),
        m_host_login_launch()
    ));
    out.push(sample!(
        HostLoginFinish,
        f_host_login_finish(),
        m_host_login_finish()
    ));
    out.push(sample!(
        HostLoginDone,
        f_host_login_done(),
        m_host_login_done()
    ));
    out.push(sample!(
        HomeRootMove,
        f_home_root_move(),
        m_home_root_move()
    ));
    out.push(sample!(HomeRoot, f_home_root(), m_home_root()));
    out.push(sample!(SteamLibrary, f_steam_library(), m_steam_library()));
    out.push(sample!(SteamApp, f_steam_app(), m_steam_app()));
}
