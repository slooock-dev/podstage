//! The folders behind the links a start needs: a session has the game's
//! folder, not what a link in it names elsewhere. An add shares them along,
//! read-only, as mounts of the entry.

use std::path::{Component, Path, PathBuf};

use podstage_proto::api::{GameNew, GameSource, Note, PrefixMode, SourceRef};

use crate::config::{self, Config, is_system_path, trim_space};
use crate::fsx;
use crate::games::model::{self, Game, Roots};
use crate::games::mounts;
use crate::games::places::{self, KeptLibraries, SessionReach};
use crate::podman::argv;
use crate::run::{Caller, Ctx};
use crate::sources::{self, Found};

use super::{entry_for, write};

const SHARED: &str = crate::tr_key!(
    "Sessions get {folder} as well, read-only: the start needs it through the link {link}."
);
const DEAD_LINK: &str = crate::tr_key!(
    "The start needs the link {link} to {target}, which is missing in the session. After adding, \
     enter {folder} under 'Folders in the session' in the editor, or replace the link with a copy."
);
const DEAD_LINK_COPY: &str = crate::tr_key!(
    "The start needs the link {link} to {target}, which is missing in the session. Replace the \
     link with a copy."
);
const DEAD_LINK_DEVICE: &str = crate::tr_key!(
    "The start needs the link {link}, which leads to a place missing in the session. Add the game \
     on the PC itself, which shares that place as well, or replace the link with a copy."
);

/// The most folders one link leads through.
const CHAIN_MAX: usize = 5;

/// Shares the folders behind the links the start of `found` needs
/// ([`Found::leads`]) that lead to a place a session of at least one sandbox
/// does not have: a new game shows in every sandbox. They go into the
/// mounts of the row's entry, a note each, and are returned. What a session
/// has is the start's own answer ([`argv::reach`]): the game's folders, the
/// host libraries, the sandbox's extra mounts, not the folders of other
/// games.
///
/// The link may be one a session planted, so this is for an add, which
/// shows the folder first, and never for a start; and a warning takes the
/// place of a folder that is not shared by itself ([`shareable`]). Nor does
/// a device share one: what it opens to sessions lies in the game folders,
/// and it is not told where the link leads.
pub(in crate::ops::games) fn share(
    ctx: &Ctx,
    caller: &Caller,
    cfg: &Config,
    roots: &Roots,
    libs: &KeptLibraries,
    found: &mut Found,
) -> Vec<String> {
    if found.leads.is_empty() || !found.row.blocked.is_empty() {
        return Vec::new();
    }
    let row = &found.row;
    let mut entry = entry_for(row, None, row.prefix.unwrap_or(PrefixMode::None));
    let link = places::home_link_here(ctx);
    let mut folders: Vec<String> = Vec::new();
    let (mut notes, mut warnings) = (Vec::new(), Vec::new());
    for lead in &found.leads {
        // Behind a folder the next link may lead on.
        for _ in 0..CHAIN_MAX {
            let Some(end) = reaches(ctx, cfg, roots, libs, &entry)
                .iter()
                .find_map(|reach| sources::dead_end(&lead.path, reach))
            else {
                break;
            };
            if matches!(caller, Caller::Device(_)) {
                warnings.push(sources::note(DEAD_LINK_DEVICE, &[("link", &lead.link)]));
                break;
            }
            let end = places::session_path(&end, link.as_ref());
            let folder = match end.parent() {
                Some(parent) if !end.is_dir() => parent,
                _ => &end,
            };
            let shown = sources::home_relative(roots, folder);
            if shareable(ctx, cfg, roots, folder) && !folders.contains(&shown) {
                notes.push(sources::note(
                    SHARED,
                    &[("folder", &shown), ("link", &lead.link)],
                ));
                entry.mounts.get_or_insert_default().push(shown.clone());
                folders.push(shown);
                continue;
            }
            warnings.push(missing(roots, &lead.link, &end, folder));
            break;
        }
    }
    let row = &mut found.row;
    row.entry.mounts = entry.mounts;
    row.warnings = warnings;
    row.notes.extend(notes);
    row.note = sources::joined(&row.notes);
    folders
}

/// `mounts` of an entry whose start file `target` somebody typed, with the
/// folders [`share`] finds for it; None when none joins them. Looks at a
/// start file the scan would offer in its folder, and adds no folder one of
/// `mounts` holds.
pub(in crate::ops::games) fn typed(
    ctx: &Ctx,
    caller: &Caller,
    target: &str,
    mounts: &[String],
) -> Option<Vec<String>> {
    let roots = Roots::resolve(&ctx.paths);
    let at = |text: &str| PathBuf::from(sources::expand(&roots, text));
    let file = at(trim_space(target));
    let folder = file.parent().filter(|f| mountable(&roots, f))?;
    if matches!(caller, Caller::Device(_)) || !file.is_absolute() {
        return None;
    }
    let text = |p: &Path| p.to_str().map(str::to_owned);
    let r#ref = SourceRef {
        folder: text(folder),
        target: text(&file),
        ..SourceRef::default()
    };
    let cfg = config::load(ctx).ok()?;
    let mut found = match sources::find(ctx, GameSource::Scan.as_str(), &r#ref) {
        Ok(found) => found?,
        Err(e) => {
            log::debug!("{target}: the links of its start are not known: {e}");
            return None;
        }
    };
    let libs = KeptLibraries::for_call();
    let mut out = mounts.to_vec();
    for folder in share(ctx, caller, &cfg, &roots, &libs, &mut found) {
        let held = |m: &String| at(&folder).starts_with(at(m.strip_suffix(":rw").unwrap_or(m)));
        if !out.iter().any(held) {
            out.push(folder);
        }
    }
    (out.len() > mounts.len()).then_some(out)
}

/// What a session of each sandbox reaches of the game `entry`; without a
/// sandbox what one would.
fn reaches(
    ctx: &Ctx,
    cfg: &Config,
    roots: &Roots,
    libs: &KeptLibraries,
    entry: &GameNew,
) -> Vec<SessionReach> {
    let game =
        model::merged(cfg, None, &write::patch_of(entry)).and_then(|raw| Game::parse(&raw, roots));
    let Ok(game) = game else {
        return Vec::new();
    };
    if cfg.sandboxes.is_empty() {
        let own = mounts::rows(&game).into_iter().map(|r| r.path);
        let shared = libs.get(ctx).map(|l| l.paths.clone()).unwrap_or_default();
        return vec![SessionReach::new(
            own.chain(shared).collect(),
            places::home_link_here(ctx),
        )];
    }
    cfg.sandboxes
        .iter()
        .map(|s| argv::reach(ctx, cfg, &s.name, &game, libs))
        .collect()
}

/// `folder` is shared without a question: it is there, and neither as
/// written nor resolved a folder of the system, the home or one above it, a
/// sandbox's HOME, or one with a hidden folder in its path, where programs
/// keep keys and sign-ins.
fn shareable(ctx: &Ctx, cfg: &Config, roots: &Roots, folder: &Path) -> bool {
    let hidden = |c: Component<'_>| c.as_os_str().as_encoded_bytes().starts_with(b".");
    let plain = |p: &Path| mountable(roots, p) && !p.components().any(hidden);
    folder.is_dir()
        && plain(folder)
        && plain(&fsx::canonicalize_lax(folder))
        && !folder.as_os_str().as_encoded_bytes().contains(&b':')
        && sources::in_a_sandbox(ctx, cfg, folder).is_ok_and(|inside| !inside)
}

/// The home itself, one above it and a system folder are no folder to
/// share.
fn mountable(roots: &Roots, folder: &Path) -> bool {
    let home = roots.host_home.as_deref();
    !is_system_path(folder) && !home.is_some_and(|h| h.starts_with(folder))
}

fn missing(roots: &Roots, link: &str, end: &Path, folder: &Path) -> Note {
    let target = sources::home_relative(roots, end);
    let mut params = vec![("link", link), ("target", target.as_str())];
    if !mountable(roots, folder) {
        return sources::note(DEAD_LINK_COPY, &params);
    }
    let folder = sources::home_relative(roots, folder);
    params.push(("folder", &folder));
    sources::note(DEAD_LINK, &params)
}
