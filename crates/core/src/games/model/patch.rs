//! The editor's entry: a stored entry with the fields of a patch.

use podstage_proto::api::{self, GamePatch};
use podstage_proto::{Code, GameId};

use crate::config::{
    self, Art, Config, GameKind, PrefixBase, PrefixMode, RawGame, SavePair, trim_space,
};
use crate::error::{Error, Result};

/// `base` (a stored entry, None a new one) with the fields `patch` names,
/// unchecked: the entry as the editor holds it, for the save and for *Add
/// file*. `appears_in`, `mo2_start` and `confirm` change no entry field
/// and are not read. A new entry is a Proton game with a prefix per sandbox
/// (none for kind native), with neither a name nor a start file, under an
/// id no stored game has. `Invalid` with the field `game.art.<slot>` for a
/// slot that does not exist.
///
/// A stored `prefix_path` the patch clears drops `desktop_appid` unless the
/// patch names it: the entry no longer runs in the desktop's prefix and no
/// longer stands for the desktop's shortcut (R-GAM-11). Kept, a batch add
/// reads that shortcut as added already and a later take-over of it is
/// left out as taken twice, silently. A detach keeps both on purpose; it
/// writes no patch.
pub fn merged(cfg: &Config, base: Option<&RawGame>, patch: &GamePatch) -> Result<RawGame> {
    let mut g = match base {
        Some(stored) => stored.clone(),
        None => blank(cfg)?,
    };
    let set = |to: &mut String, from: &Option<String>| {
        if let Some(v) = from {
            to.clone_from(v);
        }
    };
    set(&mut g.name, &patch.name);
    set(&mut g.target, &patch.target);
    set(&mut g.args, &patch.args);
    set(&mut g.workdir, &patch.workdir);
    set(&mut g.compat_tool, &patch.compat_tool);
    set(&mut g.prefix_path, &patch.prefix_path);
    set(&mut g.host_lock, &patch.host_lock);
    set(&mut g.source_ref, &patch.source_ref);
    if let Some(kind) = patch.kind {
        g.kind = match kind {
            api::GameKind::Proton => GameKind::Proton,
            api::GameKind::Native => GameKind::Native,
            api::GameKind::Umu => GameKind::Umu,
            api::GameKind::Other(_) => g.kind,
        };
    }
    g.prefix_mode = match patch.prefix_mode {
        Some(api::PrefixMode::None) => PrefixMode::None,
        Some(api::PrefixMode::Desktop) => PrefixMode::Desktop,
        Some(api::PrefixMode::Parallel) => PrefixMode::Parallel,
        Some(api::PrefixMode::Shared) => PrefixMode::Shared,
        None if base.is_none() && g.kind == GameKind::Native => PrefixMode::None,
        Some(api::PrefixMode::Other(_)) | None => g.prefix_mode,
    };
    // The base is kept only while the game is in desktop: the save that
    // enters desktop stores the mode it leaves, a new desktop game gets
    // shared, a game that stays keeps it.
    g.prefix_base = match (base.map(|b| b.prefix_mode), g.prefix_mode) {
        (Some(PrefixMode::Parallel), PrefixMode::Desktop) => PrefixBase::Parallel,
        (Some(PrefixMode::Desktop), PrefixMode::Desktop) => g.prefix_base,
        _ => PrefixBase::default(),
    };
    if let Some(env) = &patch.env {
        g.env.clone_from(env);
    }
    if let Some(mounts) = &patch.mounts {
        g.mounts.clone_from(mounts);
    }
    if let Some(files) = &patch.own_files {
        g.own_files.clone_from(files);
    }
    if let Some(saves) = &patch.saves {
        g.saves = saves
            .iter()
            .map(|p| SavePair {
                host: p.host.clone(),
                sandbox: p.sandbox.clone(),
            })
            .collect();
    }
    if let Some(pictures) = &patch.art {
        let mut art = Art::default();
        for (slot, value) in pictures {
            let to = match slot.as_str() {
                "grid" => &mut art.grid,
                "wide" => &mut art.wide,
                "hero" => &mut art.hero,
                "logo" => &mut art.logo,
                "icon" => &mut art.icon,
                _ => return Err(config::field(&format!("game.art.{slot}"), "not a slot")),
            };
            to.clone_from(value);
        }
        g.art = art;
    }
    if let Some(appid) = patch.desktop_appid {
        g.desktop_appid = appid;
    } else if base.is_some_and(|b| !trim_space(&b.prefix_path).is_empty())
        && trim_space(&g.prefix_path).is_empty()
    {
        g.desktop_appid = 0;
    }
    if let Some(source) = patch.source {
        g.source = source.as_str().to_owned();
    }
    if let Some(ok) = patch.proton_drift_ok {
        g.proton_drift_ok = ok;
    }
    if let Some(sync) = patch.save_sync {
        g.save_sync = sync;
    }
    Ok(g)
}

/// The entry a new game starts from: see [`merged`].
fn blank(cfg: &Config) -> Result<RawGame> {
    let id = (1u32..)
        .map(|n| match n {
            1 => "new-game".to_owned(),
            n => format!("new-game-{n}"),
        })
        .find(|id| !cfg.games.iter().any(|g| g.id.as_str() == id))
        .and_then(|id| GameId::parse(&id).ok())
        .ok_or_else(|| Error::new(Code::Internal, "no free id for a new game"))?;
    Ok(RawGame {
        id,
        name: String::new(),
        kind: GameKind::Proton,
        target: String::new(),
        args: String::new(),
        workdir: String::new(),
        env: Default::default(),
        compat_tool: String::new(),
        prefix_mode: PrefixMode::Parallel,
        prefix_path: String::new(),
        prefix_base: PrefixBase::default(),
        mounts: Vec::new(),
        art: Art::default(),
        host_lock: String::new(),
        saves: Vec::new(),
        own_files: Vec::new(),
        desktop_appid: 0,
        source: String::new(),
        source_ref: String::new(),
        proton_drift_ok: false,
        save_sync: true,
    })
}
