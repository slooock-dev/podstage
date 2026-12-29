//! The Steam shortcut identity of a game and the id a new entry gets from
//! its name.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use podstage_proto::GameId;

use crate::config::SANDBOX_HOME;

use super::Kind;

/// Where the shortcut stubs lie in the session.
const LAUNCHERS: &str = ".local/share/podstage/launchers";

/// Longest id stem taken from a name; a `-<n>` suffix fits behind it.
const SLUG_STEM: usize = 56;

/// The shortcut's `Exe` field, quoted as Steam stores it: the target for
/// proton, as [`super::resolve_target`] gives it (stripped, then
/// resolved: the entry rules play no part); the stub for native and umu
/// (by id, so their appid survives a target change).
pub fn shortcut_exe(kind: Kind, target: &str, id: &GameId) -> String {
    match kind {
        Kind::Proton => format!("\"{target}\""),
        Kind::Native | Kind::Umu => format!("\"{}\"", stub_path(id).display()),
    }
}

/// Steam's shortcut appid: CRC-32 (IEEE) over the UTF-8 bytes of `exe`
/// (quotes included) followed by the UTF-8 bytes of `name`, top bit set.
/// Play time, the Steam Input layout, grid art and a parallel prefix at
/// `compatdata/<appid>` hang off it: another formula, encoding or quoting
/// orphans them, silently.
pub fn shortcut_appid(exe: &str, name: &str) -> u32 {
    let mut crc = crc32fast::Hasher::new();
    crc.update(exe.as_bytes());
    crc.update(name.as_bytes());
    crc.finalize() | 0x8000_0000
}

/// The id `steam://rungameid/` takes for a shortcut.
pub fn game_id64(appid: u32) -> u64 {
    (u64::from(appid) << 32) | 0x0200_0000
}

/// The session path of a game's stub,
/// `/home/player/.local/share/podstage/launchers/<id>.sh`, every kind. A
/// native or umu shortcut runs it as `Exe`: the appid hashes this path.
pub fn stub_path(id: &GameId) -> PathBuf {
    Path::new(SANDBOX_HOME)
        .join(LAUNCHERS)
        .join(format!("{id}.sh"))
}

/// A free id from `name`: lowercase, every run of other characters than
/// `a-z0-9` one `-`, none at either end, at most 56 characters, `game`
/// when nothing is left; then `<stem>-2`, `<stem>-3`, ... while the
/// candidate is in `taken` or the id type refuses it (names it reserves).
/// `taken` holds the ids of the list and the names of folders with kept
/// data (R-GAM-01).
pub fn slug(name: &str, taken: &BTreeSet<String>) -> GameId {
    slug_by(name, taken, |s| GameId::parse(s).ok())
}

fn slug_by(name: &str, taken: &BTreeSet<String>, parse: impl Fn(&str) -> Option<GameId>) -> GameId {
    let mut stem = String::new();
    let mut gap = false;
    for c in name.to_lowercase().chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            if gap && !stem.is_empty() {
                stem.push('-');
            }
            stem.push(c);
            gap = false;
        } else {
            gap = true;
        }
    }
    stem.truncate(SLUG_STEM);
    if stem.is_empty() {
        stem.push_str("game");
    }
    let mut candidate = stem.clone();
    let mut n: u64 = 2;
    loop {
        if !taken.contains(&candidate)
            && let Some(id) = parse(&candidate)
        {
            return id;
        }
        let suffix = format!("-{n}");
        // Past a 6-digit n the stem gives way, so every candidate stays
        // within the id's 63 characters.
        let keep = stem.len().min(63usize.saturating_sub(suffix.len()));
        candidate = format!("{}{suffix}", &stem[..keep]);
        n += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn taken(ids: &[&str]) -> BTreeSet<String> {
        ids.iter().map(|s| (*s).to_owned()).collect()
    }

    /// A candidate the id type refuses is skipped like a taken one, with
    /// the same numbering.
    #[test]
    fn test_slug_skips_a_refused_candidate() {
        let refuse = |no: &'static [&'static str]| {
            move |s: &str| (!no.contains(&s)).then(|| GameId::parse(s).ok()).flatten()
        };
        let id = slug_by("Example Game", &taken(&[]), refuse(&["example-game"]));
        assert_eq!(id.as_str(), "example-game-2");
        let id = slug_by(
            "Example Game",
            &taken(&["example-game-3"]),
            refuse(&["example-game", "example-game-2"]),
        );
        assert_eq!(id.as_str(), "example-game-4");
        let id = slug_by("Example Game", &taken(&["example-game-2"]), refuse(&[]));
        assert_eq!(id.as_str(), "example-game");
    }

    /// A seven-digit suffix shortens the stem so the id stays valid.
    #[test]
    fn test_slug_stays_an_id_past_six_digits() {
        let stem = "x".repeat(56);
        let late = |s: &str| {
            s.ends_with("-1000000")
                .then(|| GameId::parse(s).ok())
                .flatten()
        };
        let id = slug_by(&stem, &taken(&[]), late);
        assert_eq!(id.as_str(), format!("{}-1000000", "x".repeat(55)));
    }
}
