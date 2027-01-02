//! Full and minimal samples of the `api::saves` objects (neutral test data).

use podstage_proto::api::*;

use super::common::{Sample, gid, sid};

pub fn f_save_list() -> SaveList {
    SaveList {
        saves: vec![f_save_entry()],
    }
}

pub fn m_save_list() -> SaveList {
    SaveList { saves: vec![] }
}

pub fn f_save_entry() -> SaveEntry {
    SaveEntry {
        game: gid("example-game"),
        name: "Example Game".into(),
        sandbox: Some(sid("stream-a")),
        state: SaveState::Synced,
        last_sync: Some(1),
        snapshots: 2,
    }
}

pub fn m_save_entry() -> SaveEntry {
    SaveEntry {
        game: gid("example-game"),
        name: "Example Game".into(),
        sandbox: None,
        state: SaveState::Waiting,
        last_sync: None,
        snapshots: 0,
    }
}

pub fn f_save_status() -> SaveStatus {
    SaveStatus {
        status: VaultStatus::Synced,
        last_sync: Some(1),
        pending_resolution: Some(Side::Host),
        running: Some(f_save_run()),
        conflicts: vec![f_save_conflict()],
        snapshots: vec![f_snapshot()],
        problems: vec!["start file missing".into()],
        pairs: vec![f_save_pair_status()],
        scope: SaveScope::Shared,
        sandbox: Some(sid("stream-a")),
        save_sync: true,
        save_lock: Some(f_save_lock()),
    }
}

pub fn m_save_status() -> SaveStatus {
    SaveStatus {
        status: VaultStatus::Synced,
        last_sync: None,
        pending_resolution: None,
        running: None,
        conflicts: vec![],
        snapshots: vec![],
        problems: vec![],
        pairs: vec![],
        scope: SaveScope::Shared,
        sandbox: None,
        save_sync: true,
        save_lock: None,
    }
}

pub fn f_save_lock() -> SaveLock {
    SaveLock {
        sandbox: Some(sid("stream-b")),
    }
}

pub fn m_save_lock() -> SaveLock {
    SaveLock { sandbox: None }
}

pub fn f_save_run() -> SaveRun {
    SaveRun {
        game: gid("example-game"),
        since: 1797490000,
    }
}

pub fn m_save_run() -> SaveRun {
    SaveRun {
        game: gid("example-game"),
        since: 1797490000,
    }
}

pub fn f_save_conflict() -> SaveConflict {
    SaveConflict {
        pair: 1,
        host_snapshot: Some("20261217T100000Z-host-conflict".into()),
        sandbox_snapshot: Some("20261217T100000Z-sandbox-conflict".into()),
        host_mtime: Some(1),
        sandbox_mtime: Some(1),
    }
}

pub fn m_save_conflict() -> SaveConflict {
    SaveConflict {
        pair: 1,
        host_snapshot: None,
        sandbox_snapshot: None,
        host_mtime: None,
        sandbox_mtime: None,
    }
}

pub fn f_snapshot() -> Snapshot {
    Snapshot {
        name: "20261217T100000Z-host-exit".into(),
        when: Some(1),
        side: Some(Side::Host),
        reason: "exit".into(),
        held: true,
    }
}

pub fn m_snapshot() -> Snapshot {
    Snapshot {
        name: "20261217T100000Z-host-exit".into(),
        when: None,
        side: None,
        reason: "exit".into(),
        held: true,
    }
}

pub fn f_save_pair_status() -> SavePairStatus {
    SavePairStatus {
        host: "/srv/saves/example".into(),
        sandbox: "drive_c/users/steamuser/Saved Games/Example".into(),
        default: "AppData/Roaming/Example".into(),
        missing: "".into(),
        reason: "exit".into(),
        status: VaultStatus::Synced,
    }
}

pub fn m_save_pair_status() -> SavePairStatus {
    SavePairStatus {
        host: "/srv/saves/example".into(),
        sandbox: "drive_c/users/steamuser/Saved Games/Example".into(),
        default: "AppData/Roaming/Example".into(),
        missing: "".into(),
        reason: "exit".into(),
        status: VaultStatus::Synced,
    }
}

pub fn f_save_command() -> SaveCommand {
    SaveCommand {
        action: SaveAction::Resolve,
        arg: Some("host".into()),
    }
}

pub fn m_save_command() -> SaveCommand {
    SaveCommand {
        action: SaveAction::Resolve,
        arg: None,
    }
}

pub fn f_save_message() -> SaveMessage {
    SaveMessage {
        message: "synced".into(),
    }
}

pub fn m_save_message() -> SaveMessage {
    SaveMessage {
        message: "synced".into(),
    }
}

pub fn f_save_candidates_request() -> SaveCandidatesRequest {
    SaveCandidatesRequest {
        prefix: Some("/srv/prefixes/example-game".into()),
    }
}

pub fn m_save_candidates_request() -> SaveCandidatesRequest {
    SaveCandidatesRequest { prefix: None }
}

pub fn f_save_candidates() -> SaveCandidates {
    SaveCandidates {
        candidates: vec![f_save_candidate()],
    }
}

pub fn m_save_candidates() -> SaveCandidates {
    SaveCandidates { candidates: vec![] }
}

pub fn f_save_candidate() -> SaveCandidate {
    SaveCandidate {
        rel: "drive_c/users/steamuser/AppData/Roaming/Example".into(),
        files: 1,
        size: 2048,
        newest: Some(1),
        side: Side::Host,
        shown: "~/prefixes/example-game.backup".into(),
        sandbox: "${PREFIX}/drive_c/users/steamuser/AppData/Roaming/Example".into(),
        host: Some("/srv/saves/example".into()),
    }
}

pub fn m_save_candidate() -> SaveCandidate {
    SaveCandidate {
        rel: "drive_c/users/steamuser/AppData/Roaming/Example".into(),
        files: 1,
        size: 2048,
        newest: None,
        side: Side::Host,
        shown: "~/prefixes/example-game.backup".into(),
        sandbox: "${PREFIX}/drive_c/users/steamuser/AppData/Roaming/Example".into(),
        host: None,
    }
}

pub fn samples(out: &mut Vec<Sample>) {
    out.push(sample!(SaveList, f_save_list(), m_save_list()));
    out.push(sample!(SaveEntry, f_save_entry(), m_save_entry()));
    out.push(sample!(SaveStatus, f_save_status(), m_save_status()));
    out.push(sample!(SaveRun, f_save_run(), m_save_run()));
    out.push(sample!(SaveLock, f_save_lock(), m_save_lock()));
    out.push(sample!(SaveConflict, f_save_conflict(), m_save_conflict()));
    out.push(sample!(Snapshot, f_snapshot(), m_snapshot()));
    out.push(sample!(
        SavePairStatus,
        f_save_pair_status(),
        m_save_pair_status()
    ));
    out.push(sample!(SaveCommand, f_save_command(), m_save_command()));
    out.push(sample!(SaveMessage, f_save_message(), m_save_message()));
    out.push(sample!(
        SaveCandidatesRequest,
        f_save_candidates_request(),
        m_save_candidates_request()
    ));
    out.push(sample!(
        SaveCandidates,
        f_save_candidates(),
        m_save_candidates()
    ));
    out.push(sample!(
        SaveCandidate,
        f_save_candidate(),
        m_save_candidate()
    ));
}
