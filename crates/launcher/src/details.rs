//! Details (hold Y), read only: what the game is, what it runs with, its
//! save state, who else runs it, why it cannot start and its last failure.

use podstage_proto::api::PrefixMode;
use podstage_sdlui::tr;
use podstage_sdlui::widgets::{Image, color};

use crate::games::{self, Game, Save};
use crate::menu::prefix_name;
use crate::overlay::{Choice, Kind, Panel};

/// What [`details`] shows of a game beside its own record.
pub struct Facts<'a> {
    pub art: Option<Image>,
    pub save: Save,
    pub elsewhere: bool,
    pub failure: &'a [String],
}

fn kind_text(lang: &str, kind: &str) -> String {
    match kind {
        "native" => "Linux".to_owned(),
        "proton" => tr(lang, "Windows | Proton", &[]),
        "umu" => tr(lang, "Windows | umu-run", &[]),
        other => other.to_owned(),
    }
}

fn prefix_text(lang: &str, mode: &str) -> Option<String> {
    let is = |m| mode == prefix_name(m);
    if is(PrefixMode::Shared) {
        Some(tr(lang, "Shared", &[]))
    } else if is(PrefixMode::Desktop) {
        Some(tr(lang, "From the desktop", &[]))
    } else if is(PrefixMode::Parallel) {
        Some(tr(lang, "Parallel", &[]))
    } else {
        None
    }
}

pub fn details(lang: &str, g: &Game, facts: Facts) -> Panel {
    let mut p = Panel::new(Kind::Details, g.name.clone());
    p.picture = facts.art;
    if !g.kind.is_empty() {
        p = p.line(kind_text(lang, &g.kind), color::TEXT);
    }
    if let Some(prefix) = prefix_text(lang, &g.prefix_kind) {
        p = p.line(
            tr(lang, "Prefix: {kind}", &[("kind", &prefix)]),
            color::TEXT,
        );
    }
    if !g.runs_with.is_empty() {
        p = p.line(
            tr(lang, "Runs with {tool}", &[("tool", &g.runs_with)]),
            color::TEXT,
        );
    }
    let save = games::save_text(lang, facts.save, &g.name);
    if !save.is_empty() {
        p = p.line(save, color::TEXT);
    }
    if facts.elsewhere {
        p = p.line(tr(lang, "Running elsewhere", &[]), color::DANGER);
    }
    if !g.startable {
        let why = games::reason_text(lang, g);
        p = p.line(
            tr(lang, "Cannot start: {reason}", &[("reason", &why)]),
            color::DANGER,
        );
    }
    if !facts.failure.is_empty() {
        // The log's rows are cut at the panel's edge, never wrapped: the
        // tail stays above the buttons.
        p.log = std::iter::once(tr(lang, "Last start:", &[]))
            .chain(facts.failure.iter().cloned())
            .collect();
    }
    p.button(tr(lang, "Close", &[]), Choice::Close)
}
