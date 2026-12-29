//! Full and minimal samples of the `api::games_files` objects (neutral test data).

use podstage_proto::api::*;

use super::common::Sample;
use super::games::{f_game_patch, m_game_patch};

pub fn f_art_stored() -> ArtStored {
    ArtStored {
        path: "staged/grid-1a2b.png".into(),
    }
}

pub fn m_art_stored() -> ArtStored {
    ArtStored {
        path: "staged/grid-1a2b.png".into(),
    }
}

pub fn f_art_query() -> ArtQuery {
    ArtQuery {
        v: Some("grid-1a2b.png".into()),
    }
}

pub fn m_art_query() -> ArtQuery {
    ArtQuery { v: None }
}

pub fn f_mo2_query() -> Mo2Query {
    Mo2Query {
        target: "/srv/games/example/ModOrganizer.exe".into(),
        args: Some("-windowed".into()),
    }
}

pub fn m_mo2_query() -> Mo2Query {
    Mo2Query {
        target: "/srv/games/example/ModOrganizer.exe".into(),
        args: None,
    }
}

pub fn f_mo2_starts() -> Mo2Starts {
    Mo2Starts {
        mo2: Some(f_mo2_choices()),
    }
}

pub fn m_mo2_starts() -> Mo2Starts {
    Mo2Starts { mo2: None }
}

pub fn f_mo2_choices() -> Mo2Choices {
    Mo2Choices {
        titles: vec!["Example Game".into()],
        start: "".into(),
    }
}

pub fn m_mo2_choices() -> Mo2Choices {
    Mo2Choices {
        titles: vec![],
        start: "".into(),
    }
}

pub fn f_own_add() -> OwnAdd {
    OwnAdd {
        original_id: Some("example-game".into()),
        game: f_game_patch(),
        path: "/srv/games/example/example.ini".into(),
    }
}

pub fn m_own_add() -> OwnAdd {
    OwnAdd {
        original_id: None,
        game: m_game_patch(),
        path: "/srv/games/example/example.ini".into(),
    }
}

pub fn f_own_line() -> OwnLine {
    OwnLine {
        line: "~/.config/example.ini".into(),
        host: "/srv/games/example/example.ini".into(),
    }
}

pub fn m_own_line() -> OwnLine {
    OwnLine {
        line: "~/.config/example.ini".into(),
        host: "/srv/games/example/example.ini".into(),
    }
}

pub fn f_own_path() -> OwnPath {
    OwnPath {
        path: "~/.config/example.ini".into(),
    }
}

pub fn m_own_path() -> OwnPath {
    OwnPath {
        path: "~/.config/example.ini".into(),
    }
}

pub fn f_own_write() -> OwnWrite {
    OwnWrite {
        path: "/srv/games/example".into(),
        text: "[display]\nwidth=1280\n".into(),
        newline: Some("\n".into()),
    }
}

pub fn m_own_write() -> OwnWrite {
    OwnWrite {
        path: "/srv/games/example".into(),
        text: "[display]\nwidth=1280\n".into(),
        newline: None,
    }
}

pub fn f_own_text() -> OwnText {
    OwnText {
        path: "~/.config/example.ini".into(),
        host: "/srv/games/example/example.ini".into(),
        text: "[display]\nwidth=1280\n".into(),
        size: 2048,
        source: OwnSource::Copy,
        max: 1,
        newline: "\n".into(),
    }
}

pub fn m_own_text() -> OwnText {
    OwnText {
        path: "~/.config/example.ini".into(),
        host: "/srv/games/example/example.ini".into(),
        text: "[display]\nwidth=1280\n".into(),
        size: 2048,
        source: OwnSource::Copy,
        max: 1,
        newline: "\n".into(),
    }
}

pub fn f_own_file() -> OwnFile {
    OwnFile {
        path: "~/.config/example.ini".into(),
        host: "/srv/games/example/example.ini".into(),
        copy: "/srv/sandboxes/stream-a/own/example.ini".into(),
        copied: true,
        desktop_missing: true,
        not_regular: true,
        live: true,
    }
}

pub fn m_own_file() -> OwnFile {
    OwnFile {
        path: "~/.config/example.ini".into(),
        host: "/srv/games/example/example.ini".into(),
        copy: "/srv/sandboxes/stream-a/own/example.ini".into(),
        copied: true,
        desktop_missing: true,
        not_regular: true,
        live: true,
    }
}

pub fn f_fs_query() -> FsQuery {
    FsQuery {
        path: Some("/srv/games".into()),
        kind: Some(FsKind::Dir),
    }
}

pub fn m_fs_query() -> FsQuery {
    FsQuery {
        path: None,
        kind: None,
    }
}

pub fn f_fs_listing() -> FsListing {
    FsListing {
        path: "/srv/games/example".into(),
        parent: "/srv/games".into(),
        truncated: true,
        entries: vec![f_fs_entry()],
    }
}

pub fn m_fs_listing() -> FsListing {
    FsListing {
        path: "/srv/games/example".into(),
        parent: "/srv/games".into(),
        truncated: true,
        entries: vec![],
    }
}

pub fn f_fs_entry() -> FsEntry {
    FsEntry {
        name: "example".into(),
        dir: true,
    }
}

pub fn m_fs_entry() -> FsEntry {
    FsEntry {
        name: "example".into(),
        dir: true,
    }
}

pub fn samples(out: &mut Vec<Sample>) {
    out.push(sample!(ArtStored, f_art_stored(), m_art_stored()));
    out.push(sample!(ArtQuery, f_art_query(), m_art_query()));
    out.push(sample!(Mo2Query, f_mo2_query(), m_mo2_query()));
    out.push(sample!(Mo2Starts, f_mo2_starts(), m_mo2_starts()));
    out.push(sample!(Mo2Choices, f_mo2_choices(), m_mo2_choices()));
    out.push(sample!(OwnAdd, f_own_add(), m_own_add()));
    out.push(sample!(OwnLine, f_own_line(), m_own_line()));
    out.push(sample!(OwnPath, f_own_path(), m_own_path()));
    out.push(sample!(OwnWrite, f_own_write(), m_own_write()));
    out.push(sample!(OwnText, f_own_text(), m_own_text()));
    out.push(sample!(OwnFile, f_own_file(), m_own_file()));
    out.push(sample!(FsQuery, f_fs_query(), m_fs_query()));
    out.push(sample!(FsListing, f_fs_listing(), m_fs_listing()));
    out.push(sample!(FsEntry, f_fs_entry(), m_fs_entry()));
}
