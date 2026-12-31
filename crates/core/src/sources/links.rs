//! The links a scan row's start depends on that lead out of its game
//! folder. A session mounts the game folder, not what a link in it names
//! elsewhere: there the start ends with "No such file or directory".
//!
//! A start depends on a link when the way to its start file runs through
//! one, or when its start script names one of the links the walk met in the
//! game folder ([`Script::names`]). The script is read as text, its first
//! [`super::probe::SCRIPT_BYTES`], and never run. [`dead_end`] follows a
//! link as a session does, by the folders that session has: a chain through
//! a place outside is dead there even when it ends inside.
//!
//! Not detected, the row then carries no warning:
//!
//! - a link the script does not name itself: one it reaches through a
//!   variable's value, a pattern, another script or a config file, and one
//!   the started program opens;
//! - a name past the first bytes of a script, or in one read after the
//!   call's read budget is spent; a link in another folder that the script
//!   enters with `cd` and then names without `./`;
//! - a link deeper than the walk goes, in a folder it skips or cannot list,
//!   or with a name that is not UTF-8;
//! - a link into the session's own system (`/usr`, `/etc`): whether the
//!   image has the file is not known here;
//! - what a Windows exe or a Linux program needs: only scripts are read.
//!
//! A name in a comment line does not count, one in a printed text does. A
//! start file that is a link itself never gets here: the scan offers none.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use crate::config::is_system_path;
use crate::fsx::{LINKS_MAX, beneath};
use crate::games::model::Roots;
use crate::games::mounts::{self, HomeLink};
use crate::games::places::{SessionReach, session_path};
use crate::paths;

use super::probe::{Budget, Start, script_text};

/// The most links one row warns of.
const MAX_LEADS: usize = 5;

/// A link of a game folder that the start of its row depends on and that
/// leaves the folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lead {
    /// Its path below the game folder.
    pub link: String,
    /// Its host path.
    pub path: PathBuf,
}

/// The first [`MAX_LEADS`] links that `start` of the game folder `folder`
/// depends on (see the module text) and that leave the folder; `links` are
/// the ones the walk met. `home`: the session's `/home/<user>` link.
pub(super) fn leads(
    folder: &Path,
    start: &Start,
    links: &[PathBuf],
    roots: &Roots,
    home: Option<&HomeLink>,
    budget: &mut Budget,
) -> Vec<Lead> {
    let mut needed: Vec<&Path> = start
        .path
        .ancestors()
        .take_while(|p| *p != folder)
        .filter(|p| p.is_symlink())
        .collect();
    needed.reverse();
    let text = if links.is_empty() {
        None
    } else {
        script_text(start, budget)
    };
    if let Some(text) = text {
        let script = Script::new(&text, folder, &start.path, roots, home);
        let named = links.iter().filter(|l| {
            l.strip_prefix(folder)
                .ok()
                .and_then(Path::to_str)
                .is_some_and(|rel| script.names(rel))
        });
        needed.extend(named.map(PathBuf::as_path));
    }
    let own = SessionReach::new(vec![folder.to_path_buf()], home.cloned());
    let mut out: Vec<Lead> = Vec::new();
    for path in needed {
        let Some(link) = path.strip_prefix(folder).ok().and_then(Path::to_str) else {
            continue;
        };
        if out.len() < MAX_LEADS
            && out.iter().all(|l| l.path != path)
            && dead_end(path, &own).is_some()
        {
            out.push(Lead {
                link: link.to_owned(),
                path: path.to_path_buf(),
            });
        }
    }
    out
}

/// Where `path` ends in a session that has `reach`, when that is a place it
/// does not have: the first path a link on the way names outside. None
/// when it leads to one of its folders, into its own system, round in
/// links, or when the session does not have `path` in the first place.
///
/// A link is followed only below a folder the session has. That folder and
/// what lies above it are made by the mount: a link there (`/mnt` to
/// `var/mnt`, a game folder that is one) exists on the host only.
pub(crate) fn dead_end(path: &Path, reach: &SessionReach) -> Option<PathBuf> {
    if !reach.has(path) {
        return None;
    }
    let mut at = PathBuf::from("/");
    let mut todo: Vec<OsString> = Vec::new();
    paths::push_parts(&mut todo, path);
    let mut links = 0;
    while let Some(part) = todo.pop() {
        if part == ".." {
            at.pop();
            continue;
        }
        let Some(target) = link_target(&at, &part, reach) else {
            at.push(&part);
            continue;
        };
        links += 1;
        if links > LINKS_MAX {
            return None;
        }
        if target.is_absolute() {
            at = PathBuf::from("/");
        }
        paths::push_parts(&mut todo, &target);
    }
    (!reach.has(&at) && !is_system_path(&at)).then_some(at)
}

/// The target of link `name` in `folder`, a path with no link below the
/// session's mount that holds it; None outside the mounts and for a name
/// that is no link. Only the stored text is read, nothing it names.
fn link_target(folder: &Path, name: &OsStr, reach: &SessionReach) -> Option<PathBuf> {
    let (base, rest) = reach.mounted(folder)?;
    let folder = beneath::find_dir(&base, &rest).ok()??;
    folder.read_link(name).ok().map(PathBuf::from)
}

/// A start script as text, with what its paths start from.
struct Script<'a> {
    text: String,
    /// The game folder as a script can spell it.
    folders: Vec<String>,
    /// The script's own folder, its parts below the game folder.
    dir: Vec<&'a str>,
}

/// Characters a word of a script starts after, besides white space.
const OPENS: &str = "\"'`=:(;|&<>,";
/// Characters a path part ends before, besides white space.
const ENDS: &str = "\"'`/:);|&<>,}";

impl<'a> Script<'a> {
    fn new(
        text: &str,
        folder: &Path,
        file: &'a Path,
        roots: &Roots,
        home: Option<&HomeLink>,
    ) -> Script<'a> {
        let real = session_path(folder, home);
        let mut folders = vec![folder.to_path_buf(), real.clone()];
        folders.extend(home.and_then(|link| mounts::alias(&real, link)));
        let mut folders: Vec<String> = folders
            .iter()
            .filter_map(|p| p.to_str().map(str::to_owned))
            .collect();
        let below = roots
            .host_home
            .as_deref()
            .and_then(|h| real.strip_prefix(h).ok())
            .and_then(Path::to_str);
        if let Some(rel) = below {
            folders.extend(["~", "$HOME", "${HOME}"].map(|h| format!("{h}/{rel}")));
        }
        let dir = file
            .strip_prefix(folder)
            .ok()
            .and_then(Path::parent)
            .and_then(Path::to_str)
            .map(|d| d.split('/').filter(|p| !p.is_empty()).collect())
            .unwrap_or_default();
        Script {
            // `Example\ Game` and "Example Game" are one name.
            text: text.replace("\\ ", " "),
            folders,
            dir,
        }
    }

    /// Whether a line that is no comment names `link`, a path below the
    /// game folder: by its path from the game folder or from the script's
    /// folder, by its full path, or behind `./`, `../`, a variable or a
    /// command's output with the end of its path (`$DIR/bin/link`). The
    /// folders such a spelling leaves out must be named elsewhere in the
    /// script: `./link` alone is no link in `bin`, after `cd bin` it is.
    fn names(&self, link: &str) -> bool {
        let parts: Vec<&str> = link.split('/').collect();
        let Some((name, parent)) = parts.split_last() else {
            return false;
        };
        let ends = |rest: &str| {
            rest.chars()
                .next()
                .is_none_or(|c| c.is_whitespace() || ENDS.contains(c))
        };
        self.text.contains(name)
            && self
                .text
                .lines()
                .filter(|line| !line.trim_start().starts_with('#'))
                .any(|line| {
                    line.match_indices(name).any(|(at, _)| {
                        ends(&line[at + name.len()..]) && self.reaches(&line[..at], parent)
                    })
                })
    }

    /// Whether the text `before` a name ends with a place that, with the
    /// last parts of `parent` it spells, is the folder `parent`.
    fn reaches(&self, before: &str, parent: &[&str]) -> bool {
        (0..=parent.len()).any(|k| {
            let (above, spelled) = parent.split_at(k);
            let spelled: String = spelled.iter().map(|p| format!("{p}/")).collect();
            before
                .strip_suffix(spelled.as_str())
                .is_some_and(|head| self.base(head, above))
        })
    }

    /// Whether `head` ends with a place that can be the folder `above`,
    /// the parts of a link's folder the text after `head` leaves out.
    fn base(&self, head: &str, above: &[&str]) -> bool {
        let opened = |text: &str| {
            text.chars()
                .next_back()
                .is_none_or(|c| c.is_whitespace() || OPENS.contains(c))
        };
        if opened(head) {
            return above.is_empty() || above == self.dir;
        }
        let Some(place) = head.strip_suffix('/') else {
            return false;
        };
        let full = |folder: &String| {
            place
                .trim_end_matches(['"', '\''])
                .strip_suffix(folder.as_str())
                .is_some_and(opened)
        };
        if above.is_empty() && self.folders.iter().any(full) {
            return true;
        }
        let word: String = place
            .rsplit(|c: char| c.is_whitespace() || "=:(;|&<>,".contains(c))
            .next()
            .unwrap_or_default()
            .replace(['"', '\''], "");
        let mut parts: Vec<&str> = word.split('/').collect();
        let mut ups = 0;
        while parts.last() == Some(&"..") {
            parts.pop();
            ups += 1;
        }
        let known = match parts.last() {
            None | Some(&".") => true,
            Some(last) => computed(last),
        };
        known
            && ups <= self.dir.len()
            && (above.is_empty() || (ups == 0 && above == self.dir) || self.names(&above.join("/")))
    }
}

/// `part` of a path is a variable or the end of a command's output, so the
/// path starts at a place the text does not say. The user's home and the
/// folders of the desktop are no game folder.
fn computed(part: &str) -> bool {
    let name = part.trim_start_matches(['$', '{']);
    let elsewhere = name == "HOME" || name.starts_with("HOME}") || name.starts_with("XDG_");
    (part.contains('$') || part.ends_with([')', '`', '}'])) && !elsewhere
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::Script;
    use crate::games::model::Roots;

    /// The script `bin/start.sh` or `start.sh` of /srv/games/Example Game.
    fn names(file: &str, line: &str, link: &str) -> bool {
        let folder = Path::new("/srv/games/Example Game");
        let file = folder.join(file);
        let roots = Roots {
            home: None,
            host_home: None,
            games_dir: PathBuf::new(),
            locks_dir: PathBuf::new(),
        };
        Script::new(line, folder, &file, &roots, None).names(link)
    }

    #[test]
    fn test_a_script_names_a_link_in_the_spellings_of_a_shell() {
        podstage_testkit::covers!("F-SRC-05");
        for line in [
            "./build/game",
            "exec build/game \"$@\"",
            "cd build && ./game",
            "exec \"$(dirname \"$0\")/build/game\"",
            "exec \"$(dirname \"$0\")\"/build/game",
            "`dirname $0`/build/game",
            "\"$DIR\"/build/game",
            "\"${DIR}/build\"",
            "BIN=build",
            "LD_LIBRARY_PATH=\"$DIR/build:$LD_LIBRARY_PATH\" ./game",
            "'/srv/games/Example Game/build/game'",
            "/srv/games/Example\\ Game/build/game",
            "true;./build",
        ] {
            assert!(names("start.sh", line, "build"), "{line}");
        }
        for line in [
            "#!/usr/build/env bash",
            "  # ./build/game",
            "/usr/build/env",
            "exec \"/build\"",
            "./builder; ./rebuild; ./build.sh; ./build-2; my_build=1",
            "$HOME/build/game",
            "${HOME}/build/game",
            "$XDG_DATA_HOME/build",
            "~/build/game",
            "../build/game",
            "other/build/game",
            "$DIR/other/build",
            "build=1",
            "$build",
        ] {
            assert!(!names("start.sh", line, "build"), "{line}");
        }
    }

    #[test]
    fn test_a_link_in_a_subfolder_is_named_with_its_folder() {
        podstage_testkit::covers!("F-SRC-05");
        for (file, line) in [
            ("start.sh", "./data/libs/run"),
            ("start.sh", "$DIR/data/libs/run"),
            ("start.sh", "cd data/libs; ./run"),
            ("start.sh", "cd data; $PWD/libs/run"),
            ("start.sh", "DIR=$PWD/data/libs\nexec \"$DIR/run\""),
            ("data/libs/start.sh", "run"),
            ("data/libs/start.sh", "$HERE/run"),
            ("bin/start.sh", "../data/libs/run"),
        ] {
            assert!(names(file, line, "data/libs/run"), "{file}: {line}");
        }
        for (file, line) in [
            ("start.sh", "run"),
            ("start.sh", "./run"),
            ("start.sh", "$DIR/run"),
            ("start.sh", "libs/run"),
            ("start.sh", "$DIR/other/run"),
            ("start.sh", "../data/libs/run"),
        ] {
            assert!(!names(file, line, "data/libs/run"), "{file}: {line}");
        }
    }
}
