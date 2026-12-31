//! The desktop shortcuts of the scanned folders: which folder lists a
//! shortcut's row in place of its own.

use std::cmp::Reverse;

use podstage_proto::api::{GameSource, StartKind};

use crate::fsx;
use crate::games::model::Roots;
use crate::run::Ctx;
use crate::sources::desktop_steam::{self, Listed};
use crate::sources::{Cand, plain, within};

use super::{Suggestion, below};

const DESKTOP_UNUSED: &str = crate::tr_key!("desktop shortcut not used: {reason}");

/// A folder a desktop shortcut starts from lists that shortcut's row
/// (source `desktop-steam`): added from the scan, the game would start on
/// an empty prefix, the desktop's prefix and its saves left behind, and a
/// later take-over of the shortcut would not read as a duplicate, all
/// silently. A shortcut that cannot be taken over leaves the scan row with
/// why in its note. A desktop source that cannot be read leaves every
/// scan row (the desktop source names why).
pub(super) fn swap_desktop(ctx: &Ctx, roots: &Roots, found: &[Suggestion], out: &mut [Cand]) {
    let desk = match desktop_steam::listed(ctx) {
        Ok(desk) => desk,
        Err(e) => {
            log::info!("scan: the desktop shortcuts are not read: {}", e.detail);
            return;
        }
    };
    let pairs = matched(found, &desk);
    let mut desk: Vec<Option<Listed>> = desk.into_iter().map(Some).collect();
    for (i, j) in pairs {
        let (Some(row), Some(l)) = (out.get_mut(i), desk.get_mut(j).and_then(Option::take)) else {
            continue;
        };
        match &l.cand.blocked {
            None => {
                *row = Cand {
                    source: Some(GameSource::DesktopSteam),
                    start: Some((
                        below(roots, &found[i].folder, &l.exe),
                        StartKind::WindowsExe,
                    )),
                    ..l.cand
                };
            }
            Some(why) => row
                .notes
                .push(within(plain(DESKTOP_UNUSED), "reason", why.clone())),
        }
    }
}

/// `(folder, shortcut)` index pairs, each side at most once (two rows
/// taking over one shortcut would both be added): a start file inside the
/// folder beats a start folder inside it, then the deeper folder wins.
/// Both sides are compared resolved: the scan may name the `/home`
/// spelling of a folder the shortcut names resolved.
fn matched(found: &[Suggestion], desk: &[Listed]) -> Vec<(usize, usize)> {
    let mut pairs = Vec::new();
    for (i, s) in found.iter().enumerate() {
        let real = fsx::canonicalize_lax(&s.folder);
        let depth = real.components().count();
        for (j, l) in desk.iter().enumerate() {
            let rank = if fsx::canonicalize_lax(&l.exe).starts_with(&real) {
                2
            } else if l
                .start
                .as_deref()
                .is_some_and(|d| fsx::canonicalize_lax(d).starts_with(&real))
            {
                1
            } else {
                continue;
            };
            pairs.push((Reverse(rank), Reverse(depth), i, j));
        }
    }
    pairs.sort();
    let mut out: Vec<(usize, usize)> = Vec::new();
    for (_, _, i, j) in pairs {
        if out.iter().all(|(a, b)| *a != i && *b != j) {
            out.push((i, j));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    use super::{Listed, Suggestion, matched};
    use crate::config::GameKind;
    use crate::sources::Cand;

    fn folder(path: &str) -> Suggestion {
        Suggestion {
            folder: PathBuf::from(path),
            name: path.to_owned(),
            starts: Vec::new(),
            links: Vec::new(),
            art: BTreeMap::new(),
            partial: false,
            unlisted: false,
        }
    }

    fn shortcut(exe: &str, start: Option<&str>) -> Listed {
        Listed {
            exe: PathBuf::from(exe),
            start: start.map(PathBuf::from),
            cand: Cand::new("1", "Example Game", GameKind::Proton),
        }
    }

    /// The folder holding the start file wins over one holding only the
    /// start folder, of two nested folders the deeper one, and two
    /// shortcuts of one folder swap one row.
    #[test]
    fn test_a_shortcut_goes_to_one_folder_exe_before_start_dir_then_the_deeper() {
        podstage_testkit::covers!("F-SRC-05", "F-GAC-15");
        // The pairs name the folder by its place in the slice.
        let by_exe = matched(
            &[folder("/g/start"), folder("/g/exe")],
            &[shortcut("/g/exe/a.exe", Some("/g/start"))],
        );
        assert_eq!(by_exe, [(1, 0)]);
        let deeper = matched(
            &[folder("/g/outer"), folder("/g/outer/inner")],
            &[shortcut("/g/outer/inner/a.exe", None)],
        );
        assert_eq!(deeper, [(1, 0)]);
        let one_row = matched(
            &[folder("/g/one")],
            &[
                shortcut("/g/one/a.exe", None),
                shortcut("/g/one/b.exe", None),
            ],
        );
        assert_eq!(one_row, [(0, 0)]);
    }
}
