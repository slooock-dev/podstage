//! Paths in the games list are claims: the game can rewrite the
//! list, so no claim is checked against another claim. Each is checked
//! against what the host set at the container's start, which the game
//! cannot change: the session's sid (`PS_SESSION`), the vaults it bound
//! (`PS_SAVES_VAULT`), and the data folder (`PS_DATA_DIR`), whose
//! `locks` and game folders are bound at their own path. Of a lock or
//! record path only the name is taken; the folder is the one below the
//! data folder: `<data>/locks` and `<data>/games` are opened as given (a
//! bind mount point and an image folder in a session), the lock file and
//! the game folder below them with no link followed. A claim taken as
//! given reaches another session's saves, locks or records, silently.

use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};

use podstage_proto::Sid;
use podstage_proto::session_files::ManifestGame;
use podstage_proto::session_files::paths::{
    GAMES_DIR, LOCK_SUFFIX, PROTON_BUILD, SAVES_DIR, SHARED_VAULT,
};

/// Hex digits in a prefix lock's name.
const LOCK_HEX: usize = 16;

/// Whether the game's vault is one the host bound for `session`:
/// `<root>/<game>` for a bound vault root `<data>/saves/<session>`, or a
/// bound shared vault `<data>/saves/_shared/<game>` itself. A made-up
/// folder that links to a bound one is no bound one: the comparison is of
/// paths, and the host's are bind targets the game cannot replace.
pub fn vault(game: &ManifestGame, session: &Sid, bound: &[PathBuf]) -> bool {
    let claim = Path::new(&game.vault);
    if !plain(claim) {
        return false;
    }
    let in_saves =
        |dir: &Path| dir.parent().and_then(Path::file_name) == Some(OsStr::new(SAVES_DIR));
    bound.iter().filter(|b| plain(b)).any(|b| {
        let own_root = b.file_name() == Some(OsStr::new(session.as_str())) && in_saves(b);
        let shared = b.file_name() == Some(OsStr::new(&game.id))
            && b.parent()
                .is_some_and(|p| p.file_name() == Some(OsStr::new(SHARED_VAULT)) && in_saves(p));
        (own_root && claim == b.join(&game.id)) || (shared && claim == b.as_path())
    })
}

/// The save lock's name: `save-<game>.lock`.
pub fn save_lock_name(game: &ManifestGame) -> String {
    format!("save-{}{LOCK_SUFFIX}", game.id)
}

/// The name of the game's prefix lock when the claim ends in one: 16
/// lowercase hex digits and `.lock`. The folder of the claim is not used.
pub fn prefix_lock_name(game: &ManifestGame) -> Option<&str> {
    let name = Path::new(&game.lock).file_name()?.to_str()?;
    let stem = name.strip_suffix(LOCK_SUFFIX)?;
    let hex = stem.len() == LOCK_HEX
        && stem
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    hex.then_some(name)
}

/// Whether the game's build record is this session's (`session`) and
/// names the game's own record, `.../games/<game>/proton-build`. It is
/// written to `<game>/proton-build` below the session's record folder,
/// wherever the claim lies.
pub fn build_record(game: &ManifestGame, session: &Sid) -> bool {
    let Some(record) = &game.build_record else {
        return false;
    };
    let path = Path::new(&record.path);
    let folder = path.parent();
    record.sandbox == *session
        && plain(path)
        && path.file_name() == Some(OsStr::new(PROTON_BUILD))
        && folder.and_then(Path::file_name) == Some(OsStr::new(&game.id))
        && folder.and_then(Path::parent).and_then(Path::file_name) == Some(OsStr::new(GAMES_DIR))
}

/// An absolute path of plain names: no `.`, no `..`.
fn plain(path: &Path) -> bool {
    path.is_absolute()
        && path
            .components()
            .all(|c| matches!(c, Component::Normal(_) | Component::RootDir))
}
