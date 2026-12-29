//! A proton or umu game started without Steam (F-GRN-04): through
//! umu-run, on the prefix and the Proton the host resolved.

use std::ffi::OsString;
use std::path::Path;

use podstage_proto::session_files::ManifestGame;

use crate::run::Cmd;

use super::chain::proton_name;

/// The umu launcher in the image.
pub const UMU_RUN: &str = "umu-run";

/// `umu-run <argv> <extra>` for `game`, with the runner's variables `env`
/// ([`super::environment`]) and then `WINEPREFIX` (the prefix),
/// `PROTONPATH` (the resolved Proton) and `GAMEID` (the entry's own wins,
/// else `podstage-<id>`: umu-run's default id would put every such game in
/// one prefix). Err: the refusal line when the resolved Proton folder is
/// missing; umu-run's own default Proton would run the prefix on another
/// Proton, silently.
pub fn command(
    game: &ManifestGame,
    extra: &[String],
    env: Vec<(OsString, OsString)>,
) -> Result<Cmd, String> {
    if !game.proton.is_empty() && !Path::new(&game.proton).is_dir() {
        let words: Vec<String> = ["Proton".to_owned(), proton_name(game)]
            .into_iter()
            .filter(|w| !w.is_empty())
            .collect();
        return Err(format!("{} is not installed on the host", words.join(" ")));
    }
    let mut cmd = Cmd::new(UMU_RUN).args(game.argv.iter().chain(extra));
    cmd.env = env;
    if !game.compat_dir.is_empty() {
        cmd = cmd.env("WINEPREFIX", &game.compat_dir);
    }
    if !game.proton.is_empty() {
        cmd = cmd.env("PROTONPATH", &game.proton);
    }
    if !game.env.0.iter().any(|(k, _)| k == "GAMEID") {
        let id = if game.gameid.is_empty() {
            format!("podstage-{}", game.id)
        } else {
            game.gameid.clone()
        };
        cmd = cmd.env("GAMEID", id);
    }
    Ok(cmd)
}
