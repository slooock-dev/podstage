//! The warnings of a scan row whose start needs a link that is dead in a
//! session.

use podstage_proto::api::{Note, PrefixMode};

use crate::config::{Config, is_system_path};
use crate::games::model::{self, Game, Roots};
use crate::games::mounts;
use crate::games::places::{self, KeptLibraries, SessionReach};
use crate::podman::argv;
use crate::run::{Caller, Ctx};
use crate::sources::{self, Found};

use super::{entry_for, write};

const DEAD_LINK: &str = crate::tr_key!(
    "The start needs the link {link} to {target}, which is missing in the session. After adding, \
     enter {folder} under 'Folders in the session' in the editor, or replace the link with a copy."
);
const DEAD_LINK_COPY: &str = crate::tr_key!(
    "The start needs the link {link} to {target}, which is missing in the session. Replace the \
     link with a copy."
);
const DEAD_LINK_DEVICE: &str = crate::tr_key!(
    "The start needs the link {link}, which leads to a place missing in the session. Replace the \
     link with a copy, or enter its folder on the host in the game's editor."
);

/// The links the start of `found` needs ([`Found::leads`]) that lead to a
/// place a session of at least one sandbox does not have, a sentence each:
/// a new game shows in every sandbox. What a session has is the start's own
/// answer ([`argv::reach`]): the game's folders, the host libraries, the
/// sandbox's extra mounts, not the folders of other games. A device is not
/// told where the link leads: outside the game folders it learns nothing.
pub(super) fn dead_links(
    ctx: &Ctx,
    caller: &Caller,
    cfg: &Config,
    roots: &Roots,
    libs: &KeptLibraries,
    found: &Found,
) -> Vec<Note> {
    let row = &found.row;
    if found.leads.is_empty() || !row.blocked.is_empty() {
        return Vec::new();
    }
    let entry = entry_for(row, None, row.prefix.unwrap_or(PrefixMode::None));
    let game =
        model::merged(cfg, None, &write::patch_of(&entry)).and_then(|raw| Game::parse(&raw, roots));
    let Ok(game) = game else {
        return Vec::new();
    };
    let link = places::home_link_here(ctx);
    let reaches: Vec<SessionReach> = if cfg.sandboxes.is_empty() {
        let own = mounts::rows(&game).into_iter().map(|r| r.path);
        let shared = libs.get(ctx).map(|l| l.paths.clone()).unwrap_or_default();
        vec![SessionReach::new(own.chain(shared).collect(), link.clone())]
    } else {
        cfg.sandboxes
            .iter()
            .map(|s| argv::reach(ctx, cfg, &s.name, &game, libs))
            .collect()
    };
    found
        .leads
        .iter()
        .filter_map(|lead| {
            let end = reaches
                .iter()
                .find_map(|reach| sources::dead_end(&lead.path, reach))?;
            if matches!(caller, Caller::Device(_)) {
                return Some(sources::note(DEAD_LINK_DEVICE, &[("link", &lead.link)]));
            }
            let end = places::session_path(&end, link.as_ref());
            let folder = match end.parent() {
                Some(parent) if !end.is_dir() => parent,
                _ => &end,
            };
            let target = sources::home_relative(roots, &end);
            let mut params = vec![("link", lead.link.as_str()), ("target", target.as_str())];
            // The home itself, one above it and a system folder are no
            // folder to share.
            let home = roots.host_home.as_deref();
            if is_system_path(folder) || home.is_some_and(|h| h.starts_with(folder)) {
                return Some(sources::note(DEAD_LINK_COPY, &params));
            }
            let folder = sources::home_relative(roots, folder);
            params.push(("folder", &folder));
            Some(sources::note(DEAD_LINK, &params))
        })
        .collect()
}
