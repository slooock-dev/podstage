//! A full and a minimal sample of every object of
//! `contracts/session-files-v1.json` that has fields: the vault and the
//! data files of prefix moves, kept in the layout 0.10 wrote.

use std::collections::BTreeMap;

use podstage_proto::session_files::{
    BackupEntry, CopierFile, GameAppidsFile, Identity, JournalOp, JournalStep, Loose, MoveMethod,
    Ordered, OwnPrefixStamp, PairConflict, PairState, ProtonBuildFile, ProtonChangeFile,
    RunningMarker, SnapshotIdentityFile, SwitchFile, TreeProcess, VaultPair, VaultStateFile,
};
use serde_json::Map;

use crate::common::{Sample, sample};

const ISO: &str = "2001-02-03T04:05:06+00:00";

/// In the order given, as switch.json keeps it. The samples pass through
/// `serde_json::Value`, which sorts: give the keys in sorted order.
fn texts(pairs: &[(&str, &str)]) -> Ordered<String> {
    Ordered(
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect(),
    )
}

fn pair_identity() -> Identity {
    Loose::Typed([
        "/home/user/Saved/Example".into(),
        "/home/player/Saved".into(),
    ])
}

fn vault() -> Vec<Sample> {
    let pair = VaultPair {
        host: "/run/podstage-saves/example-game/0".into(),
        sandbox: "/data/games/example-game/prefix/pfx/drive_c/users/steamuser/Saved Games/Example"
            .into(),
        host_real: Some("/home/user/Saved/Example".into()),
        lock: Some("/data/locks/292634db5db1cd75.lock".into()),
    };
    let pair_min = VaultPair {
        host_real: None,
        lock: None,
        ..pair.clone()
    };
    let conflict = PairConflict {
        host_mtime: Some(Some(981_086_706.5)),
        host_snapshot: Some(Some("20010203T040506Z-host-conflict".into())),
        sandbox_mtime: Some(None),
        sandbox_snapshot: Some(None),
        extra: Map::new(),
    };
    let conflict_min = PairConflict {
        host_mtime: None,
        host_snapshot: None,
        sandbox_mtime: None,
        sandbox_snapshot: None,
        extra: Map::new(),
    };
    let entry = PairState {
        conflict: Some(conflict.clone()),
        identity: Some(pair_identity()),
        manifest: Some(BTreeMap::from([(
            "save.dat".to_owned(),
            (10, 981_086_706_000_000_000, "ab".repeat(32)),
        )])),
        status: Some("conflict".into()),
        synced_at: Some(981_173_106.0),
        extra: Map::new(),
    };
    let entry_min = PairState {
        conflict: None,
        identity: None,
        manifest: None,
        status: None,
        synced_at: None,
        extra: Map::new(),
    };
    let tree = TreeProcess {
        pid: 4243,
        start: Some("777010".into()),
        extra: Map::new(),
    };
    let tree_min = TreeProcess {
        start: None,
        ..tree.clone()
    };
    let running = RunningMarker {
        error: Some("cannot copy save.dat".into()),
        failed_at: Some(981_173_107.0),
        fingerprint: Some("cd".repeat(32)),
        game: "example-game".into(),
        ns: Some("pid:[4026531836]".into()),
        pid: 4242,
        since: 981_173_106.0,
        start: Some("777000".into()),
        tree: Some(Some(vec![tree.clone()])),
        extra: Map::new(),
    };
    let running_min = RunningMarker {
        error: None,
        failed_at: None,
        fingerprint: None,
        ns: None,
        start: None,
        tree: None,
        extra: Map::new(),
        ..running.clone()
    };
    let state = VaultStateFile {
        last_sync: Some(981_173_106.0),
        pairs: BTreeMap::from([("0".to_owned(), entry.clone())]),
        pending_resolution: Some("host".into()),
        running: Some(running.clone()),
        extra: Map::new(),
    };
    let state_min = VaultStateFile {
        pairs: BTreeMap::new(),
        pending_resolution: None,
        running: None,
        extra: Map::new(),
        ..state.clone()
    };
    let identity = SnapshotIdentityFile {
        identity: Some(pair_identity()),
        extra: Map::new(),
    };
    vec![
        sample("VaultPair", pair, pair_min),
        sample("VaultStateFile", state, state_min),
        sample("PairState", entry, entry_min),
        sample("PairConflict", conflict, conflict_min),
        sample("RunningMarker", running, running_min),
        sample("TreeProcess", tree, tree_min),
        sample(
            "SnapshotIdentityFile",
            identity.clone(),
            SnapshotIdentityFile {
                extra: Map::new(),
                ..identity
            },
        ),
    ]
}

fn prefix() -> Vec<Sample> {
    let copier = CopierFile {
        pid: 4242,
        start: "777000".into(),
        dest: "/data/games/example-game/prefix.partial-20010203T040506000000Z".into(),
        extra: Map::new(),
    };
    let switch = SwitchFile {
        op: JournalOp::Detach,
        game: "example-game".into(),
        sandbox: Some("stream-a".into()),
        source: Some("/home/player/.local/share/Steam/steamapps/compatdata/4242".into()),
        method: Some(MoveMethod::Copy),
        step: JournalStep::Move,
        stamp: "20010203T040506Z".into(),
        replaced: Some(String::new()),
        vault_replaced: Some(String::new()),
        others: Some(texts(&[("stream-b", "/sessions/stream-b/compatdata/4242")])),
        kept: Some(texts(&[(
            "stream-b",
            "/sessions/stream-b/Games/umu/umu-default",
        )])),
        kept_why: Some(texts(&[(
            "stream-b",
            "umu-run's default folder, an earlier switch kept it",
        )])),
        vaults: Some(texts(&[("stream-a", "/data/saves/stream-a/example-game")])),
        roots: Some(texts(&[(
            "stream-a",
            "/home/player/.local/share/Steam/steamapps/compatdata/4242/pfx",
        )])),
        new_root: Some("/data/games/example-game/prefix/pfx".into()),
        pin: Some("GE-Proton9-20".into()),
        kind: "proton".into(),
        count: Some(2),
        at: Some(ISO.into()),
        state_from: Some(String::new()),
        own: Some(vec![[
            "/sessions/stream-a/own".into(),
            "/data/games/example-game/own-stream-a".into(),
        ]]),
        own_files: Some(vec!["user.reg".into()]),
        aside: Some(texts(&[(
            "/sessions/stream-a/compatdata/4242",
            "/sessions/stream-a/compatdata/4242.backup-20010203T040506Z",
        )])),
        save_sync: Some(None),
        copier: Some(copier.clone()),
        error: Some("no space left on device".into()),
        busy: Some("/data/games/example-game/prefix.partial-20010203T040506000000Z".into()),
        extra: Map::new(),
    };
    let switch_min = SwitchFile {
        op: JournalOp::ToParallel,
        sandbox: None,
        source: None,
        method: None,
        step: JournalStep::Done,
        replaced: None,
        vault_replaced: None,
        others: None,
        kept: None,
        kept_why: None,
        vaults: None,
        roots: None,
        new_root: None,
        pin: None,
        count: None,
        at: None,
        state_from: None,
        own: None,
        own_files: None,
        aside: None,
        save_sync: None,
        copier: None,
        error: None,
        busy: None,
        extra: Map::new(),
        ..switch.clone()
    };
    let backup = BackupEntry {
        path: "/data/games/example-game/prefix.replaced-20010203T040506Z".into(),
        sandbox: "stream-b".into(),
        why: "not chosen".into(),
        size: Some(65),
        measured: Some(ISO.into()),
        extra: Map::new(),
    };
    let backup_min = BackupEntry {
        sandbox: String::new(),
        why: "replaced".into(),
        extra: Map::new(),
        ..backup.clone()
    };
    let appids = GameAppidsFile {
        appids: BTreeMap::new(),
        moving: Some(Loose::Typed(BTreeMap::from([(
            "example-game".to_owned(),
            Loose::Typed((
                4_040_770_936,
                2_512_678_696,
                1_234_567,
                981_086_709_000_000_000,
            )),
        )]))),
    };
    let appids_min = GameAppidsFile {
        appids: BTreeMap::new(),
        moving: None,
    };
    let stamp = OwnPrefixStamp {
        prefix: "/data/games/example-game/prefix".into(),
        stamp: Some(981_086_715_000_000_000),
        extra: Map::new(),
    };
    let stamp_min = OwnPrefixStamp {
        stamp: None,
        extra: Map::new(),
        ..stamp.clone()
    };
    let build = ProtonBuildFile {
        build: "1700000000 GE-Proton9-20".into(),
        sandbox: "stream-a".into(),
        tool: "GE-Proton9-20".into(),
        at: ISO.into(),
    };
    let change = ProtonChangeFile {
        from: "1700000000 proton-10.0-1".into(),
        to: "1690000000 proton-9.0-4".into(),
        sandbox: "stream-a".into(),
        older: true,
        at: ISO.into(),
        dismissed: false,
        extra: Map::new(),
    };
    vec![
        sample("SwitchFile", switch, switch_min),
        sample("CopierFile", copier.clone(), copier),
        sample("BackupEntry", backup, backup_min),
        sample("GameAppidsFile", appids, appids_min),
        sample("OwnPrefixStamp", stamp, stamp_min),
        sample("ProtonBuildFile", build.clone(), build),
        sample(
            "ProtonChangeFile",
            change.clone(),
            ProtonChangeFile {
                extra: Map::new(),
                ..change
            },
        ),
    ]
}

pub fn all() -> Vec<Sample> {
    let mut out = vault();
    out.extend(prefix());
    out
}
