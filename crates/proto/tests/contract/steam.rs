//! Full and minimal samples of the `api::steam` objects (neutral test data).

use podstage_proto::api::*;

use super::common::{Sample, sid};

pub fn f_steam_games_query() -> SteamGamesQuery {
    SteamGamesQuery {
        sandbox: Some(sid("stream-a")),
    }
}

pub fn f_steam_games() -> SteamGames {
    SteamGames {
        sandbox: Some(sid("stream-a")),
        sandboxes: vec![sid("stream-a"), sid("stream-b")],
        place: SteamPlace::Shared,
        free_bytes: Some(1 << 40),
        spare_bytes: 2 << 30,
        games: vec![f_steam_game()],
        unnamed: 1,
    }
}

pub fn m_steam_games() -> SteamGames {
    SteamGames {
        sandbox: None,
        sandboxes: vec![],
        place: SteamPlace::Sandbox,
        free_bytes: None,
        spare_bytes: 2 << 30,
        games: vec![],
        unnamed: 0,
    }
}

pub fn f_steam_game() -> SteamGame {
    SteamGame {
        appid: 1001,
        name: "Example Game".into(),
        size_bytes: Some(1024),
        size_estimated: true,
        linux: true,
        installed: true,
        place: Some(SteamPlace::Shared),
        update: Some(LibraryUpdate::Waiting),
        removable: true,
        updatable: true,
        prefix: true,
        art: true,
        sandboxes: vec![sid("stream-a")],
    }
}

pub fn m_steam_game() -> SteamGame {
    SteamGame {
        appid: 1002,
        name: "Another Game".into(),
        size_bytes: None,
        size_estimated: false,
        linux: false,
        installed: false,
        place: None,
        update: None,
        removable: false,
        updatable: false,
        prefix: false,
        art: false,
        sandboxes: vec![],
    }
}

pub fn f_steam_order_request() -> SteamOrderRequest {
    SteamOrderRequest {
        action: SteamAction::Remove,
        appid: Some(1001),
        sandbox: Some(sid("stream-a")),
        prefix: true,
    }
}

pub fn m_steam_order_request() -> SteamOrderRequest {
    SteamOrderRequest {
        action: SteamAction::Update,
        appid: None,
        sandbox: None,
        prefix: false,
    }
}

pub fn f_steam_work() -> SteamWork {
    SteamWork {
        run: SteamRun::Running,
        sandbox: Some(sid("stream-a")),
        waits: Some(SteamWait::Session),
        orders: vec![f_steam_order()],
    }
}

pub fn m_steam_work() -> SteamWork {
    SteamWork {
        run: SteamRun::Off,
        sandbox: None,
        waits: None,
        orders: vec![],
    }
}

pub fn f_steam_order() -> SteamOrder {
    SteamOrder {
        appid: 1001,
        name: "Example Game".into(),
        action: SteamAction::Install,
        sandbox: sid("stream-a"),
        state: SteamOrderState::Failed,
        prefix: true,
        done_bytes: Some(512),
        total_bytes: Some(1024),
        why: Some("An English sentence.".into()),
    }
}

pub fn m_steam_order() -> SteamOrder {
    SteamOrder {
        appid: 1002,
        name: "Another Game".into(),
        action: SteamAction::Install,
        sandbox: sid("stream-a"),
        state: SteamOrderState::Waiting,
        prefix: false,
        done_bytes: None,
        total_bytes: None,
        why: None,
    }
}

pub fn samples(out: &mut Vec<Sample>) {
    out.push(sample!(
        SteamGamesQuery,
        f_steam_games_query(),
        SteamGamesQuery::default()
    ));
    out.push(sample!(SteamGames, f_steam_games(), m_steam_games()));
    out.push(sample!(SteamGame, f_steam_game(), m_steam_game()));
    out.push(sample!(
        SteamOrderRequest,
        f_steam_order_request(),
        m_steam_order_request()
    ));
    out.push(sample!(SteamWork, f_steam_work(), m_steam_work()));
    out.push(sample!(SteamOrder, f_steam_order(), m_steam_order()));
}
