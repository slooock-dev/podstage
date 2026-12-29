//! Full and minimal samples of the `api::games` objects (neutral test data).

use std::collections::BTreeMap;

use podstage_proto::api::*;

use super::common::{Sample, gid, sid};

pub fn f_game_list() -> GameList {
    GameList {
        games: vec![f_game()],
    }
}

pub fn m_game_list() -> GameList {
    GameList { games: vec![] }
}

pub fn f_game() -> Game {
    Game {
        id: gid("example-game"),
        name: "Example Game".into(),
        kind: GameKind::Proton,
        target: "/srv/games/example/game.exe".into(),
        args: "-windowed".into(),
        workdir: "/srv/games/example".into(),
        env: BTreeMap::from([("DXVK_HUD".into(), "env".into())]),
        compat_tool: "GE-Proton9-20".into(),
        prefix_mode: PrefixMode::None,
        prefix_path: "/srv/prefixes/example-game".into(),
        prefix_base: PrefixMode::Shared,
        mounts: vec!["/srv/games/shared".into()],
        art: BTreeMap::from([("grid".into(), "art".into())]),
        host_lock: "example.exe".into(),
        saves: vec![f_save_pair()],
        own_files: vec!["/srv/games/example/example.ini".into()],
        desktop_appid: 480,
        source: Some(GameSource::Heroic),
        source_ref: "example".into(),
        proton_drift_ok: true,
        save_sync: true,
        appears_in: vec![f_game_appearance()],
        hidden_in: vec![sid("stream-b")],
        sandbox_count: 1,
        takes_over: true,
        has_source: true,
        prefix_shown: "~/prefixes/example-game".into(),
        shared_blocked: "".into(),
        problems: vec!["start file missing".into()],
        art_slots: vec![ArtSlot::Grid],
    }
}

pub fn m_game() -> Game {
    Game {
        id: gid("example-game"),
        name: "Example Game".into(),
        kind: GameKind::Proton,
        target: "/srv/games/example/game.exe".into(),
        args: "-windowed".into(),
        workdir: "/srv/games/example".into(),
        env: BTreeMap::new(),
        compat_tool: "GE-Proton9-20".into(),
        prefix_mode: PrefixMode::None,
        prefix_path: "/srv/prefixes/example-game".into(),
        prefix_base: PrefixMode::Shared,
        mounts: vec![],
        art: BTreeMap::new(),
        host_lock: "example.exe".into(),
        saves: vec![],
        own_files: vec![],
        desktop_appid: 480,
        source: None,
        source_ref: "example".into(),
        proton_drift_ok: true,
        save_sync: true,
        appears_in: vec![],
        hidden_in: vec![],
        sandbox_count: 1,
        takes_over: true,
        has_source: true,
        prefix_shown: "~/prefixes/example-game".into(),
        shared_blocked: "".into(),
        problems: vec![],
        art_slots: vec![],
    }
}

pub fn f_save_pair() -> SavePair {
    SavePair {
        host: "/srv/saves/example".into(),
        sandbox: "drive_c/users/steamuser/Saved Games/Example".into(),
    }
}

pub fn m_save_pair() -> SavePair {
    SavePair {
        host: "/srv/saves/example".into(),
        sandbox: "drive_c/users/steamuser/Saved Games/Example".into(),
    }
}

pub fn f_game_appearance() -> GameAppearance {
    GameAppearance {
        sandbox: sid("stream-a"),
        autostart: true,
        status: EntryStatus::PathMissing,
        left_out: "".into(),
    }
}

pub fn m_game_appearance() -> GameAppearance {
    GameAppearance {
        sandbox: sid("stream-a"),
        autostart: true,
        status: EntryStatus::PathMissing,
        left_out: "".into(),
    }
}

pub fn f_game_new() -> GameNew {
    GameNew {
        id: Some("example-game".into()),
        name: "Example Game".into(),
        target: "/srv/games/example/game.exe".into(),
        kind: Some(GameKind::Proton),
        args: Some("-windowed".into()),
        workdir: Some("/srv/games/example".into()),
        env: Some(BTreeMap::from([("DXVK_HUD".into(), "env".into())])),
        compat_tool: Some("GE-Proton9-20".into()),
        prefix_mode: Some(PrefixMode::None),
        prefix_path: Some("/srv/prefixes/example-game".into()),
        mounts: Some(vec!["/srv/games/shared".into()]),
        art: Some(BTreeMap::from([("grid".into(), "art".into())])),
        host_lock: Some("example.exe".into()),
        saves: Some(vec![f_save_pair()]),
        own_files: Some(vec!["/srv/games/example/example.ini".into()]),
        desktop_appid: Some(480),
        source: Some(GameSource::Heroic),
        source_ref: Some("example".into()),
        proton_drift_ok: Some(true),
        save_sync: Some(true),
        appears_in: Some(vec![sid("stream-a")]),
        adopt_data: true,
        confirm: Some(vec!["new_shortcut_id".into()]),
    }
}

pub fn m_game_new() -> GameNew {
    GameNew {
        id: None,
        name: "Example Game".into(),
        target: "/srv/games/example/game.exe".into(),
        kind: None,
        args: None,
        workdir: None,
        env: None,
        compat_tool: None,
        prefix_mode: None,
        prefix_path: None,
        mounts: None,
        art: None,
        host_lock: None,
        saves: None,
        own_files: None,
        desktop_appid: None,
        source: None,
        source_ref: None,
        proton_drift_ok: None,
        save_sync: None,
        appears_in: None,
        adopt_data: false,
        confirm: None,
    }
}

pub fn f_game_patch() -> GamePatch {
    GamePatch {
        name: Some("Example Game".into()),
        kind: Some(GameKind::Proton),
        target: Some("/srv/games/example/game.exe".into()),
        args: Some("-windowed".into()),
        workdir: Some("/srv/games/example".into()),
        env: Some(BTreeMap::from([("DXVK_HUD".into(), "env".into())])),
        compat_tool: Some("GE-Proton9-20".into()),
        prefix_mode: Some(PrefixMode::None),
        prefix_path: Some("/srv/prefixes/example-game".into()),
        mounts: Some(vec!["/srv/games/shared".into()]),
        art: Some(BTreeMap::from([("grid".into(), "art".into())])),
        host_lock: Some("example.exe".into()),
        saves: Some(vec![f_save_pair()]),
        own_files: Some(vec!["/srv/games/example/example.ini".into()]),
        desktop_appid: Some(480),
        source: Some(GameSource::Heroic),
        source_ref: Some("example".into()),
        proton_drift_ok: Some(true),
        save_sync: Some(true),
        appears_in: Some(vec![sid("stream-a")]),
        mo2_start: Some("".into()),
        confirm: Some(vec!["new_shortcut_id".into()]),
    }
}

pub fn m_game_patch() -> GamePatch {
    GamePatch {
        name: None,
        kind: None,
        target: None,
        args: None,
        workdir: None,
        env: None,
        compat_tool: None,
        prefix_mode: None,
        prefix_path: None,
        mounts: None,
        art: None,
        host_lock: None,
        saves: None,
        own_files: None,
        desktop_appid: None,
        source: None,
        source_ref: None,
        proton_drift_ok: None,
        save_sync: None,
        appears_in: None,
        mo2_start: None,
        confirm: None,
    }
}

pub fn f_game_saved() -> GameSaved {
    GameSaved {
        game: f_game(),
        library_rw: vec![sid("stream-b")],
        pinned: "GE-Proton9-20".into(),
        unpinned: "".into(),
        new_shortcut_id: true,
        dropped_own: vec!["/srv/games/example/example.ini".into()],
        own_errors: vec!["copy busy".into()],
    }
}

pub fn m_game_saved() -> GameSaved {
    GameSaved {
        game: m_game(),
        library_rw: vec![],
        pinned: "GE-Proton9-20".into(),
        unpinned: "".into(),
        new_shortcut_id: true,
        dropped_own: vec![],
        own_errors: vec![],
    }
}

pub fn f_game_delete() -> GameDelete {
    GameDelete {
        delete_prefix: true,
    }
}

pub fn m_game_delete() -> GameDelete {
    GameDelete {
        delete_prefix: false,
    }
}

pub fn f_game_deleted() -> GameDeleted {
    GameDeleted {
        id: gid("example-game"),
        sandbox_count: 1,
        own_errors: vec!["copy busy".into()],
        prefix_deleted: true,
        prefix_error: "".into(),
    }
}

pub fn m_game_deleted() -> GameDeleted {
    GameDeleted {
        id: gid("example-game"),
        sandbox_count: 1,
        own_errors: vec![],
        prefix_deleted: true,
        prefix_error: "".into(),
    }
}

pub fn f_game_membership() -> GameMembership {
    GameMembership {
        shown: Some(true),
        autostart: Some(true),
        confirm: Some(vec!["new_shortcut_id".into()]),
    }
}

pub fn m_game_membership() -> GameMembership {
    GameMembership {
        shown: None,
        autostart: None,
        confirm: None,
    }
}

pub fn f_membership_saved() -> MembershipSaved {
    MembershipSaved {
        game: f_game(),
        autostart_from: "".into(),
    }
}

pub fn m_membership_saved() -> MembershipSaved {
    MembershipSaved {
        game: m_game(),
        autostart_from: "".into(),
    }
}

pub fn f_game_status() -> GameStatus {
    GameStatus {
        game: gid("example-game"),
        lock: Some(f_lock_holder()),
        proton_change: Some(f_proton_change()),
        backups: 1,
        saves_status: vec![f_vault_state()],
    }
}

pub fn m_game_status() -> GameStatus {
    GameStatus {
        game: gid("example-game"),
        lock: None,
        proton_change: None,
        backups: 1,
        saves_status: vec![],
    }
}

pub fn f_lock_holder() -> LockHolder {
    LockHolder {
        sandbox: Some(sid("stream-a")),
        since: Some("2026-12-17T10:00:00+0100".into()),
    }
}

pub fn m_lock_holder() -> LockHolder {
    LockHolder {
        sandbox: None,
        since: None,
    }
}

pub fn f_proton_change() -> ProtonChange {
    ProtonChange {
        from: "GE-Proton9-20".into(),
        to: "proton_experimental".into(),
        sandbox: Some(sid("stream-a")),
        older: true,
        at: 1797490030,
    }
}

pub fn m_proton_change() -> ProtonChange {
    ProtonChange {
        from: "GE-Proton9-20".into(),
        to: "proton_experimental".into(),
        sandbox: None,
        older: true,
        at: 1797490030,
    }
}

pub fn f_vault_state() -> VaultState {
    VaultState {
        sandbox: Some(sid("stream-a")),
        status: VaultStatus::Synced,
    }
}

pub fn m_vault_state() -> VaultState {
    VaultState {
        sandbox: None,
        status: VaultStatus::Synced,
    }
}

pub fn f_leftover_list() -> LeftoverList {
    LeftoverList {
        games: vec![f_leftover_game()],
    }
}

pub fn m_leftover_list() -> LeftoverList {
    LeftoverList { games: vec![] }
}

pub fn f_leftover_game() -> LeftoverGame {
    LeftoverGame {
        id: gid("example-game"),
        prefix_bytes: Some(1),
        snapshots: 1,
        vaults: 1,
        own_files: 1,
        backups: 1,
    }
}

pub fn m_leftover_game() -> LeftoverGame {
    LeftoverGame {
        id: gid("example-game"),
        prefix_bytes: None,
        snapshots: 1,
        vaults: 1,
        own_files: 1,
        backups: 1,
    }
}

pub fn f_prefix_change() -> PrefixChange {
    PrefixChange {
        mode: PrefixMode::Parallel,
        from_sandbox: Some(sid("stream-b")),
        keep_sync: Some(true),
    }
}

pub fn m_prefix_change() -> PrefixChange {
    PrefixChange {
        mode: PrefixMode::Parallel,
        from_sandbox: None,
        keep_sync: None,
    }
}

pub fn f_prefix_report() -> PrefixReport {
    PrefixReport {
        moved: vec![f_prefix_move()],
        backups: vec![f_backup()],
        waiting: vec![f_prefix_line()],
        failed: vec![f_prefix_line()],
        notes: vec![f_prefix_line()],
        summary: vec!["prefix of stream-a moved".into()],
        pinned: "GE-Proton9-20".into(),
        game: f_game(),
    }
}

pub fn m_prefix_report() -> PrefixReport {
    PrefixReport {
        moved: vec![],
        backups: vec![],
        waiting: vec![],
        failed: vec![],
        notes: vec![],
        summary: vec![],
        pinned: "GE-Proton9-20".into(),
        game: m_game(),
    }
}

pub fn f_prefix_move() -> PrefixMove {
    PrefixMove {
        game: gid("example-game"),
        sandbox: Some(sid("stream-a")),
        how: MoveHow::Rename,
    }
}

pub fn m_prefix_move() -> PrefixMove {
    PrefixMove {
        game: gid("example-game"),
        sandbox: None,
        how: MoveHow::Rename,
    }
}

pub fn f_prefix_line() -> PrefixLine {
    PrefixLine {
        game: gid("example-game"),
        text: "line".into(),
    }
}

pub fn m_prefix_line() -> PrefixLine {
    PrefixLine {
        game: gid("example-game"),
        text: "line".into(),
    }
}

pub fn f_backup_query() -> BackupQuery {
    BackupQuery { measure: true }
}

pub fn m_backup_query() -> BackupQuery {
    BackupQuery { measure: false }
}

pub fn f_backup_list() -> BackupList {
    BackupList {
        backups: vec![f_backup()],
    }
}

pub fn m_backup_list() -> BackupList {
    BackupList { backups: vec![] }
}

pub fn f_backup() -> Backup {
    Backup {
        index: 1,
        game: gid("example-game"),
        path: "/srv/prefixes/example-game.backup".into(),
        shown: "~/prefixes/example-game.backup".into(),
        sandbox: Some(sid("stream-a")),
        why: "switch".into(),
        size: Some(2048),
        measured: true,
    }
}

pub fn m_backup() -> Backup {
    Backup {
        index: 1,
        game: gid("example-game"),
        path: "/srv/prefixes/example-game.backup".into(),
        shown: "~/prefixes/example-game.backup".into(),
        sandbox: None,
        why: "switch".into(),
        size: None,
        measured: true,
    }
}

pub fn f_backup_delete() -> BackupDelete {
    BackupDelete {
        path: "/srv/games/example".into(),
    }
}

pub fn m_backup_delete() -> BackupDelete {
    f_backup_delete()
}

pub fn samples(out: &mut Vec<Sample>) {
    out.push(sample!(GameList, f_game_list(), m_game_list()));
    out.push(sample!(Game, f_game(), m_game()));
    out.push(sample!(SavePair, f_save_pair(), m_save_pair()));
    out.push(sample!(
        GameAppearance,
        f_game_appearance(),
        m_game_appearance()
    ));
    out.push(sample!(GameNew, f_game_new(), m_game_new()));
    out.push(sample!(GamePatch, f_game_patch(), m_game_patch()));
    out.push(sample!(GameSaved, f_game_saved(), m_game_saved()));
    out.push(sample!(GameDelete, f_game_delete(), m_game_delete()));
    out.push(sample!(GameDeleted, f_game_deleted(), m_game_deleted()));
    out.push(sample!(
        GameMembership,
        f_game_membership(),
        m_game_membership()
    ));
    out.push(sample!(
        MembershipSaved,
        f_membership_saved(),
        m_membership_saved()
    ));
    out.push(sample!(GameStatus, f_game_status(), m_game_status()));
    out.push(sample!(LockHolder, f_lock_holder(), m_lock_holder()));
    out.push(sample!(ProtonChange, f_proton_change(), m_proton_change()));
    out.push(sample!(VaultState, f_vault_state(), m_vault_state()));
    out.push(sample!(LeftoverList, f_leftover_list(), m_leftover_list()));
    out.push(sample!(LeftoverGame, f_leftover_game(), m_leftover_game()));
    out.push(sample!(PrefixChange, f_prefix_change(), m_prefix_change()));
    out.push(sample!(PrefixReport, f_prefix_report(), m_prefix_report()));
    out.push(sample!(PrefixMove, f_prefix_move(), m_prefix_move()));
    out.push(sample!(PrefixLine, f_prefix_line(), m_prefix_line()));
    out.push(sample!(BackupQuery, f_backup_query(), m_backup_query()));
    out.push(sample!(BackupList, f_backup_list(), m_backup_list()));
    out.push(sample!(Backup, f_backup(), m_backup()));
    out.push(sample!(BackupDelete, f_backup_delete(), m_backup_delete()));
}
