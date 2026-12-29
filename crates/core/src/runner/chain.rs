//! Steam's launch chain (F-GRN-03, R-GRN-05): a Proton shortcut's
//! `LaunchOptions` hand the runner `-- %command%`, the chain Steam built
//! with the Proton it picked. Steam's choice wins in Big Picture: the
//! chain runs as given, and the runner only says so when it differs from
//! the entry's Proton.

use std::ffi::OsString;
use std::path::Path;

use podstage_proto::api::GameKind;
use podstage_proto::session_files::ManifestGame;

use crate::fsx;
use crate::paths;
use crate::run::Cmd;

/// The command of Steam's `chain` for `game`: the chain as given, with
/// the runner's variables `env` ([`super::environment`]) and, for a
/// prefix outside the game's own compatdata (`compat_external`),
/// `STEAM_COMPAT_DATA_PATH` set to it. Without that variable Proton runs
/// the shortcut's own fresh prefix, silently. An empty chain gives an
/// empty program, which fails to spawn.
pub fn command(game: &ManifestGame, chain: &[String], env: Vec<(OsString, OsString)>) -> Cmd {
    let (program, args) = chain
        .split_first()
        .map_or(("", &[][..]), |(p, a)| (p.as_str(), a));
    let mut cmd = Cmd::new(program).args(args);
    cmd.env = env;
    if game.compat_external && !game.compat_dir.is_empty() {
        cmd = cmd.env("STEAM_COMPAT_DATA_PATH", &game.compat_dir);
    }
    cmd
}

/// The Proton folder the chain runs: the folder of its first argument
/// that ends in `/proton`; "" for none.
pub fn tool(chain: &[String]) -> &str {
    chain
        .iter()
        .find_map(|a| a.strip_suffix("/proton"))
        .unwrap_or("")
}

/// The last component of `path` after `.` and `..` were folded, "" for
/// an empty path.
pub fn folder_name(path: &str) -> String {
    if path.is_empty() {
        return String::new();
    }
    paths::normalize(Path::new(path))
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// One tool: the same real folder, or the same folder name (the session
/// can see a tool under another path than the host wrote).
pub fn same_tool(a: &str, b: &str) -> bool {
    fsx::canonicalize_lax(Path::new(a)) == fsx::canonicalize_lax(Path::new(b))
        || folder_name(a) == folder_name(b)
}

/// Whether the chain runs `tool` ("" for none) other than the Proton the
/// host resolved for `game` (`proton`: the entry's pin, or the sandbox
/// default when `proton_pinned` is false). A game without a resolved
/// folder differs only from no tool at all.
pub fn differs(game: &ManifestGame, tool: &str) -> bool {
    tool.is_empty() || (!game.proton.is_empty() && !same_tool(tool, &game.proton))
}

/// The one line the runner prints for a proton game whose chain runs
/// another Proton than the entry names, None for none. Unpinned, Steam's
/// pick per game is the choice: a line only when it runs no Proton at
/// all.
pub fn note(game: &ManifestGame, tool: &str) -> Option<String> {
    if game.kind != GameKind::Proton || !differs(game, tool) {
        return None;
    }
    if !game.proton_pinned && !tool.is_empty() {
        return None;
    }
    let ran = match folder_name(tool) {
        n if n.is_empty() => "no Proton".to_owned(),
        n => n,
    };
    let named = if game.proton_pinned && !game.proton.is_empty() {
        proton_name(game)
    } else {
        String::new()
    };
    let mut line = format!("{}: Steam runs {ran}", game.name);
    if !named.is_empty() {
        line.push_str(&format!(", the entry names {named}"));
    }
    Some(line)
}

/// The entry's Proton by name: `proton_name`, else the folder name of
/// `proton`.
pub fn proton_name(game: &ManifestGame) -> String {
    if game.proton_name.is_empty() {
        folder_name(&game.proton)
    } else {
        game.proton_name.clone()
    }
}
