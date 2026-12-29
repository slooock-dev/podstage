//! What the scan looks at in one file: the start-file patterns, the
//! `.desktop` and ELF probes, and the budget of a call.

use std::fs;
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use regex::Regex;
use rustix::fs::{Access, OFlags};

use super::{MAX_SCAN_ENTRIES, MAX_SCAN_READ_BYTES, unreadable};
use crate::config::GameKind;
use crate::error::{Error, Result};
use podstage_proto::Code;

const NAME: &str = "scan";

/// Never the game: uninstallers, runtimes, crash reporters.
pub(super) const EXCLUDE: &str = r"(unins\d*|uninstall|redist|vc_?redist|vcredist|directx|dxsetup|dxwebsetup|dotnet|desktop-runtime|crashhandler|crashreport|crashpad|unitycrashhandler|ue\d?prereq|prereq|oalinst|physx|easyanticheat|eac_setup|cleanup)";
/// Largest `.desktop` file read for its `Exec=` line.
pub(super) const DESKTOP_BYTES: u64 = 64 << 10;

pub(super) struct Patterns {
    pub(super) exclude: Regex,
    pub(super) installer: Regex,
    pub(super) start: Regex,
    pub(super) exec: Regex,
}

impl Patterns {
    pub(super) fn new() -> Result<Patterns> {
        let build = |p: &str| {
            Regex::new(p).map_err(|e| Error::new(Code::Internal, format!("scan pattern: {e}")))
        };
        Ok(Patterns {
            exclude: build(&format!("(?i){EXCLUDE}"))?,
            installer: build("(?i)(setup|install)")?,
            start: build("(?i)^(start|run|launch|play)")?,
            exec: build(r"(?m)^Exec=(\S+)")?,
        })
    }
}

/// One startable file in a game folder.
pub(super) struct Start {
    pub(super) path: PathBuf,
    pub(super) kind: GameKind,
    pub(super) size: u64,
    pub(super) depth: usize,
    pub(super) installer: bool,
}

/// Counts what a call of the scan looked at against [`MAX_SCAN_ENTRIES`]
/// and what it read against [`MAX_SCAN_READ_BYTES`]: both bounds are per
/// call, not per named folder. `left_out` counts files that could not be
/// read or probed (the walk marks the folder's row partial).
pub(super) struct Budget {
    entries: usize,
    bytes: u64,
    pub(super) left_out: usize,
}

impl Budget {
    pub(super) fn new() -> Budget {
        Budget {
            entries: MAX_SCAN_ENTRIES,
            bytes: MAX_SCAN_READ_BYTES,
            left_out: 0,
        }
    }

    pub(super) fn entry(&mut self) -> Result<()> {
        if self.entries == 0 {
            return Err(unreadable(
                NAME,
                "folders",
                format!("more than {MAX_SCAN_ENTRIES} entries"),
            ));
        }
        self.entries -= 1;
        Ok(())
    }

    /// `n` bytes of reading; an error once the call's budget is spent.
    pub(super) fn read(&mut self, n: u64) -> Result<()> {
        if n > self.bytes {
            return Err(unreadable(
                NAME,
                "folders",
                format!("more than {MAX_SCAN_READ_BYTES} bytes read"),
            ));
        }
        self.bytes -= n;
        Ok(())
    }
}

/// Whether `e` says the path names nothing (a file that is gone is not
/// "left out").
fn gone(e: &std::io::Error) -> bool {
    matches!(
        e.kind(),
        std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
    )
}

/// Opens a file the walk listed as a regular file, to read it: a link put
/// there since is not followed, a fifo does not hold the call.
fn open_listed(path: &Path) -> std::io::Result<fs::File> {
    fs::File::options()
        .read(true)
        .custom_flags((OFlags::NONBLOCK | OFlags::NOFOLLOW).bits() as i32)
        .open(path)
}

/// The `Exec=` target of a `.desktop` file when it names a regular file
/// (not a link) inside the game folder: the target as written lies below
/// `folder` as written with no `..`, and resolved below the resolved
/// folder. The written target is returned, so the row's path and its
/// mounts agree. A file that cannot be read or looked at counts in
/// `budget.left_out`.
pub(super) fn desktop_target(
    pats: &Patterns,
    path: &Path,
    folder: &Path,
    budget: &mut Budget,
) -> Result<Option<(PathBuf, u64)>> {
    let mut bytes = Vec::new();
    match open_listed(path).and_then(|f| {
        if !f.metadata()?.is_file() {
            return Err(std::io::Error::other("not a regular file"));
        }
        f.take(DESKTOP_BYTES + 1).read_to_end(&mut bytes)
    }) {
        Ok(n) if n as u64 <= DESKTOP_BYTES => {}
        Err(e) if gone(&e) => return Ok(None),
        _ => {
            budget.left_out += 1;
            return Ok(None);
        }
    }
    budget.read(bytes.len() as u64)?;
    let text = String::from_utf8_lossy(&bytes);
    let Some(word) = pats
        .exec
        .captures(&text)
        .map(|c| c[1].trim_matches('"').to_owned())
    else {
        return Ok(None);
    };
    let target = PathBuf::from(word);
    if !target.is_absolute()
        || !target.starts_with(folder)
        || target
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Ok(None);
    }
    let (real, real_folder) = match (fs::canonicalize(&target), fs::canonicalize(folder)) {
        (Ok(real), Ok(real_folder)) => (real, real_folder),
        (Err(e), _) | (_, Err(e)) => {
            if !gone(&e) {
                budget.left_out += 1;
            }
            return Ok(None);
        }
    };
    if !real.starts_with(&real_folder) {
        return Ok(None);
    }
    match fs::symlink_metadata(&target) {
        Ok(m) if m.is_file() => Ok(Some((target, m.len()))),
        Ok(_) => Ok(None),
        Err(e) => {
            if !gone(&e) {
                budget.left_out += 1;
            }
            Ok(None)
        }
    }
}

/// Whether `path` starts with the ELF magic. An open or read that fails
/// counts in `budget.left_out`; the bytes read are charged.
pub(super) fn is_elf(path: &Path, budget: &mut Budget) -> Result<bool> {
    let mut f = match open_listed(path) {
        Ok(f) => f,
        Err(e) => {
            if !gone(&e) {
                budget.left_out += 1;
            }
            return Ok(false);
        }
    };
    let mut magic = [0u8; 4];
    let n = match f.read(&mut magic) {
        Ok(n) => n,
        Err(_) => {
            budget.left_out += 1;
            return Ok(false);
        }
    };
    budget.read(n as u64)?;
    Ok(n == 4 && magic == *b"\x7fELF")
}

pub(super) fn start_of(
    pats: &Patterns,
    path: &Path,
    name: &str,
    folder: &Path,
    depth: usize,
    budget: &mut Budget,
) -> Result<Option<Start>> {
    let low = name.to_lowercase();
    let size = match fs::metadata(path) {
        Ok(m) => m.len(),
        Err(e) => {
            if !gone(&e) {
                budget.left_out += 1;
            }
            return Ok(None);
        }
    };
    let make = |p: PathBuf, kind, size, installer| Start {
        path: p,
        kind,
        size,
        depth,
        installer,
    };
    if low.ends_with(".exe") {
        if pats.exclude.is_match(&low) {
            return Ok(None);
        }
        return Ok(Some(make(
            path.to_path_buf(),
            GameKind::Proton,
            size,
            pats.installer.is_match(&low),
        )));
    }
    if low.ends_with(".desktop") {
        return Ok(desktop_target(pats, path, folder, budget)?
            .map(|(target, size)| make(target, GameKind::Native, size, false)));
    }
    if low.ends_with(".sh") {
        if pats.exclude.is_match(&low) {
            return Ok(None);
        }
        return Ok(Some(make(
            path.to_path_buf(),
            GameKind::Native,
            size,
            pats.installer.is_match(&low),
        )));
    }
    let dotted = name.trim_start_matches('.').contains('.');
    if dotted && ![".x86_64", ".x86", ".bin"].iter().any(|e| low.ends_with(e)) {
        return Ok(None); // libraries, data files
    }
    if rustix::fs::access(path, Access::EXEC_OK).is_ok() && is_elf(path, budget)? {
        return Ok(Some(make(
            path.to_path_buf(),
            GameKind::Native,
            size,
            false,
        )));
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::symlink;

    use super::{Budget, Patterns, desktop_target, is_elf};

    /// A file swapped for a link after the listing is not read through it.
    #[test]
    fn test_the_probes_follow_no_link_put_at_a_listed_file() {
        podstage_testkit::covers!("F-SRC-05");
        let dir = tempfile::Builder::new().prefix("probe-").tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let game = root.join("game");
        fs::create_dir(&game).unwrap();
        fs::write(root.join("elf"), b"\x7fELF\x02").unwrap();
        fs::write(game.join("target"), "x").unwrap();
        let exec = format!("[Desktop Entry]\nExec={}\n", game.join("target").display());
        fs::write(root.join("real.desktop"), exec).unwrap();
        symlink(root.join("elf"), game.join("linked")).unwrap();
        symlink(root.join("real.desktop"), game.join("linked.desktop")).unwrap();
        let (pats, mut budget) = (Patterns::new().unwrap(), Budget::new());
        assert!(!is_elf(&game.join("linked"), &mut budget).unwrap());
        let found = desktop_target(&pats, &game.join("linked.desktop"), &game, &mut budget);
        assert!(found.unwrap().is_none());
        assert_eq!(budget.left_out, 2);
    }
}
