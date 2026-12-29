//! The games list of a session (`games.json`, session-files contract
//! GamesFile and ManifestGame): one record per game, read by the runner
//! (`podstage game-run`) and the launcher in the session. The runner
//! checks every path in it against what the host bound: a record
//! is a claim a game can rewrite.

use std::path::Path;

use podstage_proto::api;
use podstage_proto::session_files::paths::PROTON_BUILD;
use podstage_proto::session_files::{
    BuildRecordRef, GamesFile, ManifestGame, Ordered, ReasonCode, TextMap, limits,
};
use podstage_proto::{Code, Sid};
use serde::Serialize;
use serde_json::ser::{PrettyFormatter, Serializer};

use crate::config::SANDBOX_HOME;
use crate::error::{Error, Result};
use crate::games::mo2::shlex;
use crate::games::model::{COMPATDATA, Game, Kind, PrefixMode};
use crate::games::mounts::{self, HomeLink};
use crate::games::shortcuts;
use crate::paths;
use crate::prefix::{lock, pin};
use crate::run::Ctx;
use crate::sources::proton::{self, Resolved};

/// `version` of the file.
pub const VERSION: u32 = 1;

/// Keys of `env` that name the prefix or the Proton of a Wine game: they
/// reach the runner as `compat_dir` and `proton`; a copy in `env` would
/// compete with them.
const PREFIX_ENV: [&str; 3] = ["WINEPREFIX", "STEAM_COMPAT_DATA_PATH", "PROTONPATH"];

/// What a record holds besides the game's own fields.
pub struct Given<'a> {
    pub sandbox: &'a Sid,
    /// `sources::proton::resolve` of the game in this sandbox.
    pub proton: &'a Resolved,
    /// Why the start left the game out; None for a kept game.
    pub left_out: Option<String>,
    /// The game's vault when it syncs in this session (`SavePlan::vaults`).
    /// A vault the plan did not make is never named: the runner would sync
    /// a vault whose host folders the session does not see.
    pub vault: Option<&'a Path>,
    /// Slot to copy, relative to `.local/share/podstage`, of each picture
    /// copied.
    pub art: TextMap,
    /// The session's `/home/<user>` link.
    pub link: Option<&'a HomeLink>,
}

/// The record of `game`. `startable` is false only for a refusal that
/// holds on every path: `left_out`, or a native or umu problem (its Steam
/// shortcut runs the runner without a chain too). A proton game's problem
/// with its own arguments or Proton matters only without Steam, which
/// parses its launch options and runs its own pick: `startable_nosteam`
/// false with the `reason_code` (`bad_args`, `proton_missing`,
/// `needs_big_picture` for Valve's Proton, the default included).
/// `compat_external`: Steam does not pick `compat_dir` itself (it is not
/// the shortcut's `compatdata/<appid>`), so the runner hands it to a Steam
/// start; left to Steam, the game runs in a fresh prefix, silently.
pub fn record(ctx: &Ctx, game: &Game, given: Given<'_>) -> ManifestGame {
    let proton = given.proton;
    let mut problems: Vec<(String, ReasonCode, TextMap)> = Vec::new();
    let mut argv = vec![game.target.clone()];
    match shlex::words(&game.args) {
        Ok(words) => argv.extend(words.into_iter().map(|w| w.text)),
        Err(why) => problems.push((
            format!("arguments do not parse ({})", why.text()),
            ReasonCode::BadArgs,
            TextMap::default(),
        )),
    }
    if !proton.problem.is_empty() {
        problems.push((
            proton.problem.clone(),
            ReasonCode::ProtonMissing,
            Ordered(vec![("tool".to_owned(), proton.name.clone())]),
        ));
    }
    let steam_runs = game.kind == Kind::Proton;
    if steam_runs && (proton.path.is_empty() || proton::is_official(&proton.name)) {
        problems.push((
            String::new(),
            ReasonCode::NeedsBigPicture,
            TextMap::default(),
        ));
    }
    let (startable, nosteam, reason, reason_code, reason_args) =
        match (given.left_out, problems.into_iter().next()) {
            (Some(why), _) => (false, false, why, ReasonCode::None, TextMap::default()),
            (None, Some((why, code, args))) => (steam_runs, false, why, code, args),
            (None, None) => (
                true,
                true,
                String::new(),
                ReasonCode::None,
                TextMap::default(),
            ),
        };
    let compat = game.prefix().compat_dir().unwrap_or("");
    let own = match game.kind {
        Kind::Proton => format!("{SANDBOX_HOME}/{COMPATDATA}/{}", game.appid()),
        _ => String::new(),
    };
    let protonpath = game
        .env
        .get("PROTONPATH")
        .is_some_and(|v| !v.trim().is_empty());
    // A umu keyword (no folder resolved from it) reaches umu-run as it is.
    let keyword = game.kind == Kind::Umu && proton.path.is_empty() && protonpath;
    let env = game
        .env
        .iter()
        .filter(|(k, _)| {
            game.kind == Kind::Native
                || !PREFIX_ENV.contains(&k.as_str())
                || (k.as_str() == "PROTONPATH" && keyword)
        })
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let pv = mounts::pv_lists(&mounts::rows(game), given.link);
    let text = |p: &Path| p.to_string_lossy().into_owned();
    ManifestGame {
        id: game.id.as_str().to_owned(),
        name: game.name.clone(),
        kind: kind(game.kind),
        source: game.source.clone(),
        prefix_kind: mode(game.prefix().mode()),
        argv,
        cwd: shortcuts::workdir(game),
        env: Ordered(env),
        pv_rw: pv.rw.iter().map(|p| text(p)).collect(),
        pv_ro: pv.ro.iter().map(|p| text(p)).collect(),
        compat_dir: compat.to_owned(),
        compat_external: !compat.is_empty()
            && paths::normalize(Path::new(compat)) != Path::new(&own),
        proton: proton.path.clone(),
        proton_name: proton.name.clone(),
        // False: the default tool, not the entry's choice (the runner says
        // nothing when Steam runs its own pick instead).
        proton_pinned: !game.compat_tool.trim().is_empty()
            || (game.kind == Kind::Umu && protonpath),
        gameid: format!("podstage-{}", game.id),
        lock: game
            .prefix()
            .host_folder()
            .map(|h| text(&lock::path(ctx, h.path())))
            .unwrap_or_default(),
        vault: given.vault.map(text).unwrap_or_default(),
        build_record: pin::applies(game).then(|| BuildRecordRef {
            path: text(
                &ctx.paths
                    .games_dir()
                    .join(game.id.as_str())
                    .join(PROTON_BUILD),
            ),
            sandbox: given.sandbox.clone(),
            tool: game.compat_tool.trim().to_owned(),
        }),
        art: given.art,
        startable,
        startable_nosteam: nosteam,
        reason,
        reason_code,
        reason_args,
    }
}

/// The bytes of `file`: `json.dumps` indent 1 with UTF-8 text (not
/// escaped) and one LF, keys in the order of the types. `Code::Invalid`
/// past the contract's limits, which every reader applies: a list it
/// refuses starts no game, silently.
pub fn bytes(file: &GamesFile) -> Result<Vec<u8>> {
    if file.games.len() as u64 > limits::GAMES_FILE_GAMES_ITEMS {
        return Err(over(format!(
            "{} games, more than {}",
            file.games.len(),
            limits::GAMES_FILE_GAMES_ITEMS
        )));
    }
    let mut out = Vec::new();
    file.serialize(&mut Serializer::with_formatter(
        &mut out,
        PrettyFormatter::with_indent(b" "),
    ))
    .map_err(|e| Error::new(Code::Internal, format!("cannot encode the games list: {e}")))?;
    out.push(b'\n');
    if out.len() as u64 > limits::GAMES_FILE_BYTES {
        return Err(over(format!(
            "{} bytes, more than {}",
            out.len(),
            limits::GAMES_FILE_BYTES
        )));
    }
    Ok(out)
}

fn over(what: String) -> Error {
    Error::new(
        Code::Invalid,
        format!("the session's games list would hold {what}; the session reads none of it"),
    )
}

fn kind(kind: Kind) -> api::GameKind {
    match kind {
        Kind::Proton => api::GameKind::Proton,
        Kind::Native => api::GameKind::Native,
        Kind::Umu => api::GameKind::Umu,
    }
}

fn mode(mode: PrefixMode) -> api::PrefixMode {
    match mode {
        PrefixMode::None => api::PrefixMode::None,
        PrefixMode::Desktop => api::PrefixMode::Desktop,
        PrefixMode::Parallel => api::PrefixMode::Parallel,
        PrefixMode::Shared => api::PrefixMode::Shared,
    }
}
