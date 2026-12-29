//! The rules of one `[[game]]` entry that depend on the file alone, and
//! the names they share with `games::model`: the placeholders, the
//! session HOME, the system paths.
//!
//! [`Config::validate`](super::Config::validate) runs them for every
//! entry at every load and write, `games::model::Game::parse` for one
//! entry: the rules exist once. Nothing here reads a folder: a refused
//! config stops every part of the program, and a fact of the machine (a
//! missing target, a prefix that resolves into a sandbox HOME) only leaves
//! a game out of one session start.

use std::path::{Component, Path, PathBuf};

use regex::{Regex, RegexBuilder};
use unicode_properties::{GeneralCategoryGroup, UnicodeGeneralCategory};

use super::folders::REMOVABLE;
use super::schema::{GameKind, PrefixMode, RawGame};
use crate::fsx;

/// The sandbox HOME as the session container mounts it. `${SANDBOX_HOME}`
/// expands to it; a host folder mounted there would hide the HOME.
pub const SANDBOX_HOME: &str = "/home/player";
/// Expands to the host home with symlinks resolved, anywhere in a value.
pub const HOST_HOME_VAR: &str = "${HOST_HOME}";
/// Expands to [`SANDBOX_HOME`], anywhere in a value.
pub const SANDBOX_HOME_VAR: &str = "${SANDBOX_HOME}";
/// The game's Wine prefix root; only in the session side of a save pair,
/// resolved by the save plan.
pub const PREFIX_VAR: &str = "${PREFIX}";

/// Where a game entry came from: a source's name, or typed in. Empty is
/// allowed too.
pub const GAME_SOURCES: [&str; 5] = ["desktop-steam", "scan", "manual", "heroic", "lutris"];

/// A mount over one of these folders or anything below it hides the
/// session's own system. `/var/run` and `/var/lock` are links into `/run`
/// on the host and in the session image: a mount there lands on the
/// session's `/run` (its share folder and the host socket included).
const SESSION_SYSTEM_TREES: [&str; 15] = [
    "/usr",
    "/etc",
    "/bin",
    "/sbin",
    "/lib",
    "/lib32",
    "/lib64",
    "/proc",
    "/sys",
    "/dev",
    "/run",
    "/var/run",
    "/var/lock",
    "/boot",
    SANDBOX_HOME,
];

/// Roots that also hold user data (homes below `/var` on image-based distros,
/// `/mnt`, `/media`, `/tmp`): only the folder itself is a system path. So is
/// [`REMOVABLE`] (`/run/media`): the desktop mounts the user's drives below
/// it (udisks, a second disk, an SD card), and a library or game there is
/// user data; the `/run` tree stops there. Everything else below `/run`
/// stays a system tree: `/run/podstage*` (the session's share folder and
/// save staging), `/run/udev`, `/run/user` (the user's runtime folder with
/// the API socket).
const SESSION_SYSTEM_ROOTS: [&str; 9] = [
    "/", "/home", "/var", "/opt", "/mnt", "/media", "/srv", "/tmp", REMOVABLE,
];

/// Longest game name, in characters.
const GAME_NAME_MAX: usize = podstage_proto::api::limits::GAME_NAME_MAX as usize;

/// Compile limits of a `host_lock` pattern, which a device can set through
/// the API: compiling is bounded in time and memory by the program size.
/// An escaped exe path of 4000 characters needs under 256 KiB; a large
/// bounded repeat of a Unicode class (`\w{100}`) needs more and is
/// refused.
const HOST_LOCK_SIZE: usize = 1 << 20;
/// Cache of the lazy DFA per pattern while matching.
const HOST_LOCK_DFA: usize = 1 << 20;
/// Group and repeat depth; a hand-written pattern stays far below it, and
/// the parser's recursion is bounded by it.
const HOST_LOCK_NEST: u32 = 32;

/// The characters Python's `str.strip()` removes (`str.isspace`): Unicode
/// White_Space plus U+001C to U+001F, which Rust's `trim` keeps. The appid
/// hashes the stripped target: another set keys another appid, silently.
const SPACE: [char; 29] = [
    '\t', '\n', '\u{b}', '\u{c}', '\r', '\u{1c}', '\u{1d}', '\u{1e}', '\u{1f}', ' ', '\u{85}',
    '\u{a0}', '\u{1680}', '\u{2000}', '\u{2001}', '\u{2002}', '\u{2003}', '\u{2004}', '\u{2005}',
    '\u{2006}', '\u{2007}', '\u{2008}', '\u{2009}', '\u{200a}', '\u{2028}', '\u{2029}', '\u{202f}',
    '\u{205f}', '\u{3000}',
];

const PATH_FORM: &str = "must be an absolute path, ~, ~/..., or start with ${HOST_HOME} or \
                         ${SANDBOX_HOME}";
const NO_COLON: &str = "must not contain : (podman splits a mount there)";

/// True for a folder the session's own system needs: one of the roots
/// itself, or a system tree and anything below it, `/run/media/...`
/// aside. Compared after a lexical normalisation that folds `..`, so
/// `/srv/../usr` is `/usr`. A relative path is none.
pub fn is_system_path(path: &Path) -> bool {
    let Some(path) = normalise(path) else {
        return false;
    };
    SESSION_SYSTEM_ROOTS
        .iter()
        .any(|root| path == Path::new(root))
        || (SESSION_SYSTEM_TREES
            .iter()
            .any(|tree| path.starts_with(tree))
            && !path.starts_with(REMOVABLE))
}

/// The env key that names a game's prefix in place of podstage's folder:
/// `STEAM_COMPAT_DATA_PATH` for proton (Proton reads it), `WINEPREFIX` for
/// umu (umu-run reads it); None for native.
pub fn env_prefix_key(kind: GameKind) -> Option<&'static str> {
    match kind {
        GameKind::Proton => Some("STEAM_COMPAT_DATA_PATH"),
        GameKind::Umu => Some("WINEPREFIX"),
        GameKind::Native => None,
    }
}

/// `value` without the [`SPACE`] characters at either end: the one strip
/// of every text field of a game entry, the shortcut identity included.
pub fn trim_space(value: &str) -> &str {
    value.trim_matches(|c| SPACE.contains(&c))
}

/// True when `value` holds a code point of Unicode general category C:
/// control (Cc), format (Cf), surrogate (Cs, never in a Rust string),
/// private use (Co) or unassigned (Cn), from the tables of the
/// `unicode-properties` crate. Such a character is invisible or
/// meaningless in a list, a log or a Steam shortcut.
pub fn has_category_c(value: &str) -> bool {
    value
        .chars()
        .any(|c| c.general_category_group() == GeneralCategoryGroup::Other)
}

/// `pattern` compiled as a `host_lock`, within the compile limits
/// ([`HOST_LOCK_SIZE`], [`HOST_LOCK_DFA`], [`HOST_LOCK_NEST`]). The error
/// quotes the pattern: never pass it on.
fn host_lock_regex(pattern: &str) -> Result<Regex, regex::Error> {
    RegexBuilder::new(pattern)
        .size_limit(HOST_LOCK_SIZE)
        .dfa_size_limit(HOST_LOCK_DFA)
        .nest_limit(HOST_LOCK_NEST)
        .build()
}

/// `path` absolute, without `.` and `..` (folded, [`fsx::fold`]) and
/// without repeated or trailing slashes; None for a relative path.
pub(super) fn normalise(path: &Path) -> Option<PathBuf> {
    path.has_root().then(|| fsx::fold(path))
}

/// What a path value of a game entry resolves against. A placeholder
/// counts only at the start: elsewhere it is expanded, but the value stays
/// relative.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Form {
    /// `/...`
    Absolute,
    /// `~`, `~/...`, `${HOST_HOME}...`: the host home.
    HostHome,
    /// `${SANDBOX_HOME}...`: the sandbox HOME in the session.
    SandboxHome,
    /// Anything else, `~user/...` too (another user's home is never meant).
    Relative,
}

fn form(value: &str) -> Form {
    if value.starts_with('/') {
        Form::Absolute
    } else if value == "~" || value.starts_with("~/") || value.starts_with(HOST_HOME_VAR) {
        Form::HostHome
    } else if value.starts_with(SANDBOX_HOME_VAR) {
        Form::SandboxHome
    } else {
        Form::Relative
    }
}

/// Whether `value` (stripped) is written as a path: absolute, `~`, `~/...`
/// or starting with `${HOST_HOME}` or `${SANDBOX_HOME}`. A `compat_tool`
/// that is none names a tool.
pub(crate) fn is_path_form(value: &str) -> bool {
    form(value) != Form::Relative
}

/// A system path already in the file: `value` names no host home, which
/// only a session start knows (then `games::model::left_out` judges it),
/// and is a system path with `${SANDBOX_HOME}` expanded.
fn system_in_file(value: &str) -> bool {
    let host = form(value) == Form::HostHome || value.contains(HOST_HOME_VAR);
    !host && is_system_path(Path::new(&value.replace(SANDBOX_HOME_VAR, SANDBOX_HOME)))
}

/// A folder written in its one spelling: after its root form, no empty,
/// `.` or `..` part and no trailing slash. A tool folder is mounted at
/// its host path: `..` or `//` would show another folder than written.
fn clean_folder(value: &str) -> bool {
    let rest = match form(value) {
        Form::Absolute => value,
        Form::HostHome if value.starts_with('~') => &value[1..],
        Form::HostHome => &value[HOST_HOME_VAR.len()..],
        Form::SandboxHome => &value[SANDBOX_HOME_VAR.len()..],
        Form::Relative => return false,
    };
    rest.is_empty()
        || rest == "/"
        || rest
            .strip_prefix('/')
            .is_some_and(|r| r.split('/').all(|p| !p.is_empty() && p != "." && p != ".."))
}

/// `[A-Za-z_][A-Za-z0-9_]*`.
fn env_key(key: &str) -> bool {
    let mut chars = key.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// The host side of a save pair lies in a Wine user folder
/// (`.../drive_c/users/<name>...`); its default session side is then in
/// `${PREFIX}`. Lexical, `..` folded.
pub(crate) fn in_wine_user_folder(host: &str) -> bool {
    let mut names: Vec<&std::ffi::OsStr> = Vec::new();
    for part in Path::new(host).components() {
        match part {
            Component::Normal(name) => names.push(name),
            Component::ParentDir => {
                names.pop();
            }
            _ => {}
        }
    }
    names
        .windows(3)
        .any(|w| w[0] == "drive_c" && w[1] == "users")
}

/// The list rule of `[[game]]`: every id once. One `(key, message)` per
/// repeat, keyed `game[i].id` and naming the earlier entry. A repeated id
/// names two games in one stub, one shortcut and one prefix folder.
pub fn duplicate_ids(games: &[RawGame]) -> Vec<(String, String)> {
    games
        .iter()
        .enumerate()
        .filter_map(|(i, game)| {
            let j = games[..i].iter().position(|o| o.id == game.id)?;
            Some((
                format!("game[{i}].id"),
                format!("is also the id of game[{j}]"),
            ))
        })
        .collect()
}

impl RawGame {
    /// The rules of this entry that depend on the file alone, as `(key,
    /// message)` with the key below the entry (`mounts[0]`); empty for a
    /// valid entry. Unique ids are a rule of the list
    /// ([`Config::validate`]). `games::model::Game::parse` runs these
    /// rules, so they exist once.
    pub fn problems(&self) -> Vec<(String, &'static str)> {
        self.examine().0
    }

    /// [`RawGame::problems`] and the compiled `host_lock` (None when empty
    /// or refused): the one compile of a pattern per check.
    pub(crate) fn examine(&self) -> (Vec<(String, &'static str)>, Option<Regex>) {
        let mut out: Vec<(String, &'static str)> = Vec::new();
        let mut add = |key: String, message: &'static str| out.push((key, message));
        let proton = self.kind == GameKind::Proton;
        let mode = self.prefix_mode;

        if trim_space(&self.name).is_empty() {
            add("name".into(), "must not be blank");
        } else if self.name.chars().count() > GAME_NAME_MAX {
            add("name".into(), "must be at most 128 characters");
        } else if has_category_c(&self.name) {
            add(
                "name".into(),
                "must not contain control, format, private-use or unassigned characters",
            );
        }
        if trim_space(&self.target).is_empty() {
            add("target".into(), "must not be blank");
        } else if has_category_c(&self.target) {
            add(
                "target".into(),
                "must not contain control, format, private-use or unassigned characters",
            );
        }
        let workdir = trim_space(&self.workdir);
        if !workdir.is_empty() && form(workdir) == Form::Relative {
            // The runner's `cd` fails on it: the game would not start, silently.
            add("workdir".into(), PATH_FORM);
        }

        if !self.env.keys().all(|k| env_key(k)) {
            add(
                "env".into(),
                "keys must be letters, digits and _, not starting with a digit",
            );
        }
        if let Some(key) = env_prefix_key(self.kind)
            && let Some(value) = self.env.get(key)
        {
            if proton && mode == PrefixMode::Desktop {
                add(format!("env.{key}"), "contradicts prefix_mode desktop");
            } else if !trim_space(value).is_empty() && mode != PrefixMode::Parallel {
                // A shared or desktop prefix would replace the folder the
                // user named, without a word.
                add(
                    format!("env.{key}"),
                    "names the prefix: needs prefix_mode parallel",
                );
            }
        }

        let tool = trim_space(&self.compat_tool);
        if form(tool) != Form::Relative && (!clean_folder(tool) || tool.contains(':')) {
            add(
                "compat_tool".into(),
                "a folder must be written without ., .., repeated or trailing slashes and :",
            );
        } else if proton && mode == PrefixMode::Shared && tool.is_empty() && !self.proton_drift_ok {
            // One prefix for every sandbox runs on one Proton build: Steam's
            // moving default would upgrade it under the others.
            add(
                "compat_tool".into(),
                "a shared prefix needs a pinned compat_tool (or proton_drift_ok)",
            );
        }

        // Stored, never derived (design 6.13): a native game has no prefix,
        // a Windows game always has one.
        match (self.kind, mode) {
            (GameKind::Native, PrefixMode::None) => {}
            (GameKind::Native, _) => add("prefix_mode".into(), "must be none for kind native"),
            (_, PrefixMode::None) => add(
                "prefix_mode".into(),
                "must be desktop, parallel or shared for kind proton and umu",
            ),
            _ => {}
        }
        let path = trim_space(&self.prefix_path);
        if mode == PrefixMode::Desktop {
            if path.is_empty() {
                add("prefix_path".into(), "must be set for prefix_mode desktop");
            } else if form(path) == Form::Relative {
                add("prefix_path".into(), PATH_FORM);
            } else if path.contains(':') {
                add("prefix_path".into(), NO_COLON);
            } else if system_in_file(path) {
                add("prefix_path".into(), "must not be a system path");
            }
        } else if !path.is_empty() {
            add("prefix_path".into(), "is only for prefix_mode desktop");
        }

        self.mount_problems(&mut add);

        let host_lock = match self.host_lock.as_str() {
            "" => None,
            pattern => host_lock_regex(pattern)
                .map_err(|_| {
                    add(
                        "host_lock".into(),
                        "does not compile as a Rust regex within the size limits \
                         (no lookaround, no backreferences)",
                    );
                })
                .ok(),
        };

        if proton && mode == PrefixMode::Desktop && !self.saves.is_empty() {
            add(
                "saves".into(),
                "must be empty for prefix_mode desktop: the saves are the desktop's",
            );
        }
        if mode == PrefixMode::Shared {
            for (k, pair) in self.saves.iter().enumerate() {
                let side = trim_space(&pair.sandbox);
                let inside = if side.is_empty() {
                    self.kind != GameKind::Native && in_wine_user_folder(trim_space(&pair.host))
                } else {
                    side == PREFIX_VAR || side.starts_with(&format!("{PREFIX_VAR}/"))
                };
                if !inside {
                    // One vault serves every sandbox; a folder outside the
                    // prefix differs per sandbox HOME.
                    add(
                        format!("saves[{k}]"),
                        "must lie under ${PREFIX} for prefix_mode shared",
                    );
                }
            }
        }

        self.own_file_problems(&mut add);

        if !self.source.is_empty() && !GAME_SOURCES.contains(&self.source.as_str()) {
            add(
                "source".into(),
                "must be desktop-steam, scan, manual, heroic, lutris or empty",
            );
        }
        (out, host_lock)
    }

    /// The rules of `mounts` and `own_files` alone, as
    /// [`RawGame::problems`] has them: the shape the editor's *Add file*
    /// checks on an entry it has not saved, whose other fields may still
    /// break a rule.
    pub fn list_problems(&self) -> Vec<(String, &'static str)> {
        let mut out = Vec::new();
        let mut add = |key: String, message: &'static str| out.push((key, message));
        self.mount_problems(&mut add);
        self.own_file_problems(&mut add);
        out
    }

    fn mount_problems(&self, add: &mut impl FnMut(String, &'static str)) {
        for (k, entry) in self.mounts.iter().enumerate() {
            let path = entry.strip_suffix(":rw").unwrap_or(entry);
            if form(path) == Form::Relative {
                add(format!("mounts[{k}]"), PATH_FORM);
            } else if system_in_file(path) {
                add(
                    format!("mounts[{k}]"),
                    "would hide the session's own system",
                );
            }
        }
    }

    fn own_file_problems(&self, add: &mut impl FnMut(String, &'static str)) {
        for (k, file) in self.own_files.iter().enumerate() {
            let file = trim_space(file);
            if file.is_empty() {
                // A blank line names no file.
                continue;
            } else if form(file) == Form::Relative {
                add(format!("own_files[{k}]"), PATH_FORM);
            } else if file.contains(':') {
                add(format!("own_files[{k}]"), NO_COLON);
            }
        }
    }
}
