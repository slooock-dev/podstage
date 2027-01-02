//! Full and minimal samples of the `api::games_sources` objects (neutral test data).

use std::collections::BTreeMap;

use podstage_proto::api::*;
use podstage_proto::codes::Code;

use super::common::{Sample, gid, sid};
use super::games::{f_game_new, m_game_new};
use super::saves::f_save_candidate;

pub fn f_source_scan() -> SourceScan {
    SourceScan {
        dirs: Some(vec!["/srv/games".into()]),
    }
}

pub fn m_source_scan() -> SourceScan {
    SourceScan { dirs: None }
}

pub fn f_source_rows() -> SourceRows {
    SourceRows {
        source: GameSource::Heroic,
        rows: vec![f_source_row()],
    }
}

pub fn m_source_rows() -> SourceRows {
    SourceRows {
        source: GameSource::Heroic,
        rows: vec![],
    }
}

pub fn f_source_ref() -> SourceRef {
    SourceRef {
        key: Some("example".into()),
        folder: Some("/srv/games/example".into()),
        target: Some("/srv/games/example/game.exe".into()),
    }
}

pub fn m_source_ref() -> SourceRef {
    SourceRef {
        key: Some("example".into()),
        folder: None,
        target: None,
    }
}

pub fn f_source_row() -> SourceRow {
    SourceRow {
        r#ref: f_source_ref(),
        source: GameSource::Heroic,
        name: "Sample Quest".into(),
        kind: GameKind::Proton,
        runs_with: "GE-Proton9-20".into(),
        prefix_choices: vec![PrefixMode::Desktop, PrefixMode::Shared],
        prefix: Some(PrefixMode::Shared),
        note: "".into(),
        notes: vec![f_note()],
        sandboxes_note: vec![sid("stream-b")],
        duplicate: "".into(),
        blocked: "".into(),
        blocked_note: Some(f_note()),
        save_hint: Some("AppData/Roaming/Example".into()),
        save_candidates: vec![f_save_candidate()],
        entry: f_game_new(),
        default_pick: true,
        start_file: Some("bin/game".into()),
        start_kind: Some(StartKind::Program),
        warnings: vec![f_note()],
        start_choices: vec![f_start_choice()],
    }
}

pub fn m_source_row() -> SourceRow {
    SourceRow {
        r#ref: m_source_ref(),
        source: GameSource::Heroic,
        name: "Sample Quest".into(),
        kind: GameKind::Proton,
        runs_with: "GE-Proton9-20".into(),
        prefix_choices: vec![],
        prefix: None,
        note: "".into(),
        notes: Vec::new(),
        sandboxes_note: vec![],
        duplicate: "".into(),
        blocked: "".into(),
        blocked_note: None,
        save_hint: None,
        save_candidates: vec![],
        entry: m_game_new(),
        default_pick: true,
        start_file: None,
        start_kind: None,
        warnings: vec![],
        start_choices: vec![],
    }
}

pub fn f_start_choice() -> StartChoice {
    StartChoice {
        target: "/srv/games/example/game.sh".into(),
        start_file: "game.sh".into(),
        start_kind: StartKind::Script,
        kind: GameKind::Native,
        runs_with: "Linux".into(),
        prefix: Some(PrefixMode::Shared),
        notes: vec![f_note()],
        duplicate: "Sample Quest".into(),
        warnings: vec![f_note()],
    }
}

pub fn m_start_choice() -> StartChoice {
    StartChoice {
        target: "/srv/games/example/game.sh".into(),
        start_file: "game.sh".into(),
        start_kind: StartKind::Script,
        kind: GameKind::Native,
        runs_with: "Linux".into(),
        prefix: None,
        notes: Vec::new(),
        duplicate: "".into(),
        warnings: vec![],
    }
}

pub fn f_batch_add() -> BatchAdd {
    BatchAdd {
        items: vec![f_batch_item()],
        confirm: Some(vec!["new_shortcut_id".into()]),
    }
}

pub fn m_batch_add() -> BatchAdd {
    BatchAdd {
        items: vec![],
        confirm: None,
    }
}

pub fn f_batch_item() -> BatchItem {
    BatchItem {
        source: GameSource::Heroic,
        r#ref: f_source_ref(),
        prefix: Some(PrefixMode::Parallel),
        name: Some("Sample Quest".into()),
        save: true,
        save_pairs: vec!["/srv/prefixes/example-game/Saved Games".into()],
        id: Some("sample-quest".into()),
        adopt_data: true,
    }
}

pub fn m_batch_item() -> BatchItem {
    BatchItem {
        source: GameSource::Heroic,
        r#ref: m_source_ref(),
        prefix: None,
        name: None,
        save: false,
        save_pairs: vec![],
        id: None,
        adopt_data: false,
    }
}

pub fn f_batch_result() -> BatchResult {
    BatchResult {
        added_items: vec![f_batch_added()],
        skipped: vec![f_batch_skip()],
        library_rw: vec![sid("stream-b")],
        pinned: BTreeMap::from([("example-game".into(), "GE-Proton9-20".into())]),
        notes: vec![f_batch_note()],
    }
}

pub fn m_batch_result() -> BatchResult {
    BatchResult {
        added_items: vec![],
        skipped: vec![],
        library_rw: vec![],
        pinned: BTreeMap::new(),
        notes: vec![],
    }
}

pub fn f_batch_added() -> BatchAdded {
    BatchAdded {
        index: 1,
        id: gid("example-game"),
    }
}

pub fn m_batch_added() -> BatchAdded {
    BatchAdded {
        index: 1,
        id: gid("example-game"),
    }
}

pub fn f_batch_skip() -> BatchSkip {
    BatchSkip {
        r#ref: f_source_ref(),
        index: 1,
        code: Code::Duplicate,
        detail: "listed already".into(),
        note: Some(f_note()),
    }
}

pub fn m_batch_skip() -> BatchSkip {
    BatchSkip {
        r#ref: m_source_ref(),
        index: 1,
        code: Code::Duplicate,
        detail: "listed already".into(),
        note: None,
    }
}

pub fn f_batch_note() -> BatchNote {
    BatchNote {
        r#ref: f_source_ref(),
        index: 1,
        id: gid("example-game"),
        code: NoteCode::SaveNotAdded,
        detail: "no save folder found".into(),
        note: Some(f_note()),
    }
}

pub fn m_batch_note() -> BatchNote {
    BatchNote {
        r#ref: m_source_ref(),
        index: 1,
        id: gid("example-game"),
        code: NoteCode::SaveNotAdded,
        detail: "no save folder found".into(),
        note: None,
    }
}

pub fn f_note() -> Note {
    Note {
        key: "desktop shortcut not used: {reason}".into(),
        params: [("n".to_owned(), "1".to_owned())].into(),
        nested: [("reason".to_owned(), m_note())].into(),
    }
}

pub fn m_note() -> Note {
    Note {
        key: "copied".into(),
        params: std::collections::BTreeMap::new(),
        nested: std::collections::BTreeMap::new(),
    }
}

pub fn f_source_apply() -> SourceApply {
    SourceApply {
        confirm: Some(vec!["new_shortcut_id".into()]),
    }
}

pub fn m_source_apply() -> SourceApply {
    SourceApply { confirm: None }
}

pub fn f_source_update() -> SourceUpdate {
    SourceUpdate {
        source: GameSource::Heroic,
        changes: vec![f_field_change()],
        prefix_note: Some(f_source_note()),
        applied: true,
        new_shortcut_id: true,
    }
}

pub fn m_source_update() -> SourceUpdate {
    SourceUpdate {
        source: GameSource::Heroic,
        changes: vec![],
        prefix_note: None,
        applied: true,
        new_shortcut_id: true,
    }
}

pub fn f_field_change() -> FieldChange {
    FieldChange {
        field: "compat_tool".into(),
        old: "GE-Proton9-20".into(),
        new: "proton_experimental".into(),
    }
}

pub fn m_field_change() -> FieldChange {
    FieldChange {
        field: "compat_tool".into(),
        old: "GE-Proton9-20".into(),
        new: "proton_experimental".into(),
    }
}

pub fn f_source_note() -> SourceNote {
    SourceNote {
        code: NoteCode::PrefixChangedAtSource,
        detail: "the source has another prefix folder".into(),
        note: f_note(),
    }
}

pub fn m_source_note() -> SourceNote {
    SourceNote {
        code: NoteCode::PrefixChangedAtSource,
        detail: "the source has another prefix folder".into(),
        note: m_note(),
    }
}

pub fn samples(out: &mut Vec<Sample>) {
    out.push(sample!(Note, f_note(), m_note()));
    out.push(sample!(SourceScan, f_source_scan(), m_source_scan()));
    out.push(sample!(SourceRows, f_source_rows(), m_source_rows()));
    out.push(sample!(SourceRef, f_source_ref(), m_source_ref()));
    out.push(sample!(SourceRow, f_source_row(), m_source_row()));
    out.push(sample!(StartChoice, f_start_choice(), m_start_choice()));
    out.push(sample!(BatchAdd, f_batch_add(), m_batch_add()));
    out.push(sample!(BatchItem, f_batch_item(), m_batch_item()));
    out.push(sample!(BatchResult, f_batch_result(), m_batch_result()));
    out.push(sample!(BatchAdded, f_batch_added(), m_batch_added()));
    out.push(sample!(BatchSkip, f_batch_skip(), m_batch_skip()));
    out.push(sample!(BatchNote, f_batch_note(), m_batch_note()));
    out.push(sample!(SourceApply, f_source_apply(), m_source_apply()));
    out.push(sample!(SourceUpdate, f_source_update(), m_source_update()));
    out.push(sample!(FieldChange, f_field_change(), m_field_change()));
    out.push(sample!(SourceNote, f_source_note(), m_source_note()));
}
