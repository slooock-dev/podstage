//! The door of a session place: a file or folder below a root the host
//! chose, named by a relative path and reached one component at a time
//! with [`Folder`], no link followed.

use std::ffi::OsStr;
use std::io;
use std::path::{Component, Path};

use rustix::io::Errno;

use super::Folder;

/// The plain names of `rel`, in order. `InvalidInput` for an absolute
/// path or a `..`: a path that leaves its root is no path below it. A `.`
/// is dropped.
pub fn names(rel: &Path) -> io::Result<Vec<&OsStr>> {
    rel.components()
        .filter(|c| *c != Component::CurDir)
        .map(|c| match c {
            Component::Normal(name) => Ok(name),
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "not a relative path of plain names",
            )),
        })
        .collect()
}

/// The folder `rel` below `base`: `base` opened following links (the host
/// chose it), each component below with `O_NOFOLLOW`, so a link there is
/// an error (`ENOTDIR` or `ELOOP`). `create` makes a missing component.
pub fn open_dir(base: &Path, rel: &Path, create: bool) -> io::Result<Folder> {
    Folder::open_beneath(base, &names(rel)?, create)
}

/// [`open_dir`] without making anything; None when `base` does not exist
/// or is no folder (the host's choice holds nothing), or a component does
/// not exist. Below `base`, a link or a file where a folder is needed is
/// an error, never "missing": a caller that took it for absent would act
/// on a planted link as on an empty place, silently.
pub fn find_dir(base: &Path, rel: &Path) -> io::Result<Option<Folder>> {
    let errno = |e: &io::Error| e.raw_os_error().map(Errno::from_raw_os_error);
    let root = match Folder::open_beneath(base, &[], false) {
        Ok(root) => root,
        Err(e) if matches!(errno(&e), Some(Errno::NOENT | Errno::NOTDIR)) => return Ok(None),
        Err(e) => return Err(e),
    };
    match root.open_below(&names(rel)?, false) {
        Ok(folder) => Ok(Some(folder)),
        Err(e) if errno(&e) == Some(Errno::NOENT) => Ok(None),
        Err(e) => Err(e),
    }
}

/// The folder holding `rel` and its last name. `InvalidInput` for an empty
/// path.
fn split(rel: &Path) -> io::Result<(&Path, &OsStr)> {
    let name = rel.file_name().ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidInput, "no file name below the root")
    })?;
    names(rel)?;
    Ok((rel.parent().unwrap_or(Path::new("")), name))
}

/// The regular file `rel` below `base`, read whole as
/// [`Folder::read_regular`] reads it (`O_NOFOLLOW|O_NONBLOCK`, `fstat`,
/// at most `limit` bytes); None when it or a folder on its way does not
/// exist. A link on the way is an error ([`find_dir`]); a link, fifo,
/// device or folder at the name is `InvalidData`: nothing is read.
pub fn read(base: &Path, rel: &Path, limit: u64) -> io::Result<Option<Vec<u8>>> {
    let (dir, name) = split(rel)?;
    match find_dir(base, dir)? {
        Some(folder) => folder.read_regular(name, limit),
        None => Ok(None),
    }
}

/// Writes `bytes` to `rel` below `base` as [`Folder::write_atomic`] does
/// (exactly `mode`, a link at the name replaced, never written through),
/// the folders on its way made when missing. A link on the way is an
/// error and nothing is written.
pub fn write(base: &Path, rel: &Path, mode: u32, bytes: &[u8]) -> io::Result<()> {
    let (dir, name) = split(rel)?;
    open_dir(base, dir, true)?.write_atomic(name, mode, |f| io::Write::write_all(f, bytes))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::symlink;
    use std::path::{Path, PathBuf};

    use super::*;

    fn root() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::Builder::new().prefix("fsx-").tempdir().unwrap();
        let real = dir.path().canonicalize().unwrap();
        (dir, real)
    }

    #[test]
    fn test_beneath_reads_and_writes_without_following_a_link() {
        podstage_testkit::covers!("R-PRV-03", "R-GAM-19");
        let (_dir, root) = root();
        let (base, out) = (root.join("home"), root.join("out"));
        fs::create_dir_all(base.join("a")).unwrap();
        fs::create_dir_all(&out).unwrap();
        fs::write(out.join("secret"), "secret").unwrap();
        fs::write(base.join("a/own"), "own").unwrap();
        let rel = Path::new;
        assert_eq!(read(&base, rel("a/own"), 16).unwrap().unwrap(), b"own");
        assert_eq!(read(&base, rel("a/none"), 16).unwrap(), None);
        assert_eq!(read(&base, rel("b/none"), 16).unwrap(), None);
        // A link at the name or on the way: nothing outside is read.
        symlink(out.join("secret"), base.join("a/file")).unwrap();
        symlink(&out, base.join("b")).unwrap();
        assert_eq!(
            read(&base, rel("a/file"), 16).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert!(read(&base, rel("b/secret"), 16).is_err());
        assert!(find_dir(&base, rel("b")).is_err());
        // A root that is a file or missing holds nothing.
        assert!(find_dir(&base.join("a/own"), rel("x")).unwrap().is_none());
        assert_eq!(read(&root.join("none"), rel("x/y"), 16).unwrap(), None);
        // A fifo at the name does not hold the read.
        rustix::fs::mknodat(
            rustix::fs::CWD,
            base.join("a/fifo"),
            rustix::fs::FileType::Fifo,
            rustix::fs::Mode::from_raw_mode(0o600),
            0,
        )
        .unwrap();
        assert!(read(&base, rel("a/fifo"), 16).is_err());
        // Writes: a link at the name is replaced, a link on the way refuses,
        // a missing folder is made.
        write(&base, rel("a/file"), 0o600, b"new").unwrap();
        assert_eq!(fs::read(base.join("a/file")).unwrap(), b"new");
        assert!(write(&base, rel("b/secret"), 0o600, b"new").is_err());
        assert!(write(&base, rel("b/made/x"), 0o600, b"new").is_err());
        assert_eq!(fs::read(out.join("secret")).unwrap(), b"secret");
        assert_eq!(fs::read_dir(&out).unwrap().count(), 1);
        write(&base, rel("c/d/e"), 0o640, b"made").unwrap();
        assert_eq!(fs::read(base.join("c/d/e")).unwrap(), b"made");
        // A path that leaves the root is no path below it.
        for bad in ["../out/secret", "/abs", ""] {
            assert!(read(&base, rel(bad), 16).is_err(), "{bad}");
            assert!(write(&base, rel(bad), 0o600, b"x").is_err(), "{bad}");
        }
    }
}
