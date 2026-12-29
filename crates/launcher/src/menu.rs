//! The menu (Start): Close, Resolve save conflicts while one is open,
//! Volume, About, End session; and its questions.

use podstage_proto::api::{PrefixMode, Side};
use podstage_sdlui::tr;
use podstage_sdlui::widgets::color;

use crate::games::Game;
use crate::overlay::{Choice, Kind, Panel};

/// The label of the Volume row, which Left and Right change.
pub fn volume_label(lang: &str, volume: u8) -> String {
    tr(lang, "Volume: ‹ {n} % ›", &[("n", &volume.to_string())])
}

pub fn menu(lang: &str, conflicts: bool, volume: u8) -> Panel {
    let mut p =
        Panel::new(Kind::Menu, tr(lang, "Menu", &[])).button(tr(lang, "Close", &[]), Choice::Close);
    if conflicts {
        p = p.button(tr(lang, "Resolve save conflicts", &[]), Choice::Conflicts);
    }
    p.button(volume_label(lang, volume), Choice::Volume)
        .button(tr(lang, "About", &[]), Choice::About)
        // Last, furthest from the focus on Close: it ends everything.
        .button(tr(lang, "End session", &[]), Choice::EndSession)
}

pub fn about(lang: &str, sandbox: &str) -> Panel {
    let mut p = Panel::new(Kind::About, tr(lang, "About", &[])).line(
        format!("podstage {}", env!("CARGO_PKG_VERSION")),
        color::TEXT,
    );
    if !sandbox.is_empty() {
        p = p.line(
            tr(lang, "Sandbox: {name}", &[("name", sandbox)]),
            color::TEXT,
        );
    }
    p.line(tr(lang, "License: GPL-3.0-or-later", &[]), color::SECONDARY)
        .button(tr(lang, "Close", &[]), Choice::Close)
}

/// The games with an open save conflict.
pub fn conflicts(lang: &str, games: &[&Game]) -> Panel {
    let mut p = Panel::new(Kind::Conflicts, tr(lang, "Resolve save conflicts", &[]));
    for g in games {
        p = p.button(g.name.clone(), Choice::Pick(g.id.clone()));
    }
    p.button(tr(lang, "Close", &[]), Choice::Close)
}

/// Keep host or keep this side: "podstage" for a Shared game (one prefix for
/// every sandbox), the sandbox's name otherwise.
pub fn resolve_question(lang: &str, g: &Game, sandbox: &str) -> Panel {
    let shared = g.prefix_kind == prefix_name(PrefixMode::Shared);
    let mine = if shared {
        tr(lang, "Keep podstage", &[])
    } else {
        tr(lang, "Keep {sandbox}", &[("sandbox", sandbox)])
    };
    let p = Panel::new(
        Kind::Question,
        tr(lang, "{name}: save conflict", &[("name", &g.name)]),
    )
    .line(
        tr(
            lang,
            "Both sides changed. Until you choose, the sandbox plays its own copy.",
            &[],
        ),
        color::TEXT,
    )
    .line(
        tr(lang, "The other state stays as a snapshot.", &[]),
        color::SECONDARY,
    )
    .button(
        tr(lang, "Keep host", &[]),
        Choice::Keep(g.id.clone(), Side::Host),
    )
    .button(mine, Choice::Keep(g.id.clone(), Side::Sandbox))
    .button(tr(lang, "Cancel", &[]), Choice::Cancel);
    on_no(p)
}

pub fn end_session_question(lang: &str) -> Panel {
    let p = Panel::new(Kind::Question, tr(lang, "End session", &[]))
        .line(
            tr(lang, "End the session? The stream disconnects.", &[]),
            color::TEXT,
        )
        .button(tr(lang, "End session", &[]), Choice::ConfirmEndSession)
        .button(tr(lang, "Cancel", &[]), Choice::Cancel);
    on_no(p)
}

/// The focus starts on no, the last button: the press that opened a question
/// must not answer it.
fn on_no(mut p: Panel) -> Panel {
    p.focus = p.buttons.len().saturating_sub(1);
    p
}

/// The games list's name of a prefix mode.
pub(crate) fn prefix_name(mode: PrefixMode) -> String {
    serde_json::to_value(mode)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}
