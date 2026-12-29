//! [`walk`]: a path a device or a config row named, resolved from `/` one
//! component at a time, each judged before it is touched.
//!
//! A path that is resolved first and judged afterwards tells what exists
//! where it may not look: the resolution itself opens, `lstat`s and reads
//! links inside a refused folder, and its answer (a link resolved, a name
//! missing) differs by what is there. Here the caller's judge sees every
//! candidate before the kernel does.

use std::collections::VecDeque;
use std::ffi::OsString;
use std::io;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::ffi::OsStringExt;
use std::path::{Component, Path, PathBuf};

use rustix::fs as at;
use rustix::fs::{FileType, Mode, OFlags};
use rustix::io::Errno;

use super::folder::read_back;
use super::{Folder, Kind, failpoint, fold};

/// Links one walk follows at most; one more is [`Stop::Bound`], as the
/// kernel answers `ELOOP` past its own bound of 40.
pub const LINKS_MAX: u32 = 40;

/// What a judged path is to the walk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// On the way, about to be touched: the path as written first, then
    /// each candidate. A refusal here means nothing at or below the path is
    /// opened, listed, `lstat`ed or read through.
    Way,
    /// The path the walk answers about: what it found (as walked and as
    /// read back from the descriptor), a missing path, or the path a
    /// refusal or an error stopped short of. A refusal here is the answer.
    End,
}

/// Why a walk was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stop<R> {
    /// The judge refused a path, with its reason.
    Judged(R),
    /// A link on the way below a folder where links are not followed.
    Link,
    /// More than [`LINKS_MAX`] links, or the budget of opens of
    /// [`walk_within`] spent.
    Bound,
}

/// The answer of [`walk`].
#[derive(Debug)]
pub enum Walked<R> {
    /// What the path names; never a link that was followed.
    Found(Reached),
    /// A component does not exist: the path, resolved up to it and the rest
    /// folded by text.
    Missing(PathBuf),
    Refused(Stop<R>),
}

/// What a walk found.
#[derive(Debug)]
pub struct Reached {
    /// The path the kernel has for it, read back from the descriptor and
    /// judged; no link in it.
    pub real: PathBuf,
    /// A folder, a file, or [`Kind::Link`] for a link that was not followed
    /// (the last component below a folder of `no_links_below`).
    pub kind: Kind,
    /// The last component when the path names no folder; None for a folder.
    pub name: Option<OsString>,
    /// `O_PATH`: the folder the path names, or the folder holding it.
    dir: OwnedFd,
}

impl Reached {
    /// The folder the path names, or the folder holding what it names,
    /// opened for reading from the walk's descriptor: nothing is looked up
    /// by path again.
    pub fn folder(&self) -> io::Result<Folder> {
        Folder::reopen(self.dir.as_fd())
    }
}

/// `path` resolved from `/`, one component at a time.
///
/// 1. `path` must be absolute (`InvalidInput`). It is folded by text
///    ([`fold`]) and judged as written (`Place::Way`).
/// 2. Before a component is touched, the candidate (the real path so far
///    plus the component) is judged (`Place::Way`). A refusal ends the
///    walk.
/// 3. The component is opened relative to its folder's descriptor with
///    `O_PATH|O_NOFOLLOW`, with `O_DIRECTORY` first (an automount at the
///    last component is triggered), and `fstat`ed. A folder is the next
///    parent. A link is read from its own descriptor (`readlinkat`) and its
///    target replaces the component as text: an absolute one restarts at
///    `/`, a relative one goes on from the link's folder, `..` returns to
///    the folder the walk came from. Each component of the target goes
///    through step 2. At most [`LINKS_MAX`] links.
/// 4. Below a folder of `no_links_below` (real paths) a link is not
///    followed: on the way it is [`Stop::Link`]; as the last component it
///    is what the walk found, [`Kind::Link`].
/// 5. `ENOENT` is [`Walked::Missing`]: by step 2 only for a candidate the
///    judge let through.
/// 6. The answer's path is judged (`Place::End`) as walked and as read back
///    from the descriptor. A missing path, an error and a refusal on the
///    way are judged as the whole path they stopped short of (the rest
///    folded by text): a refusal there is the answer and its reason. So
///    what cannot be opened answers as what can when its path is refused,
///    and a refusal names the reason of the whole path.
///
/// `judge` says why a path may not be touched (`Way`) or used (`End`), None
/// when it may; `End` must refuse whatever `Way` refuses. An error is a
/// component that cannot be opened for another reason than its absence, or
/// a file where a folder is needed (`ENOTDIR`), when the path it stopped
/// short of is not refused.
pub fn walk<R>(
    path: &Path,
    judge: &dyn Fn(&Path, Place) -> Option<R>,
    no_links_below: &[PathBuf],
) -> io::Result<Walked<R>> {
    let mut unbounded = u32::MAX;
    walk_within(path, judge, no_links_below, &mut unbounded)
}

/// [`walk`] that opens at most `opens` components, `/` included, and
/// takes each open off `opens`: callers that walk many paths for one answer
/// share one budget (the links of a listing, `ops::fs::list`). [`LINKS_MAX`]
/// bounds the links of one walk, not its cost: a link's target can name
/// some two thousand components. With the budget spent the walk is
/// [`Stop::Bound`] before the next open.
pub fn walk_within<R>(
    path: &Path,
    judge: &dyn Fn(&Path, Place) -> Option<R>,
    no_links_below: &[PathBuf],
    opens: &mut u32,
) -> io::Result<Walked<R>> {
    if !path.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not an absolute path",
        ));
    }
    let written = fold(path);
    let root = PathBuf::from("/");
    for at in [&written, &root] {
        if let Some(reason) = judge(at, Place::Way) {
            let reason = judge(&written, Place::End).unwrap_or(reason);
            return Ok(Walked::Refused(Stop::Judged(reason)));
        }
    }
    if !spend(opens) {
        return Ok(Walked::Refused(Stop::Bound));
    }
    failpoint::reached("walk", &root);
    let fd = at::openat(
        at::CWD,
        "/",
        PATH_FLAGS.union(OFlags::DIRECTORY),
        Mode::empty(),
    )?;
    let rest = written
        .components()
        .filter_map(|c| match c {
            Component::Normal(name) => Some(name.to_owned()),
            _ => None,
        })
        .collect();
    Walker {
        judge,
        no_links_below,
        rest,
        root: fd,
        below: Vec::new(),
        real: root,
        links: 0,
        opens,
    }
    .run()
}

/// One open off `opens`; false when none is left.
fn spend(opens: &mut u32) -> bool {
    let left = *opens > 0;
    *opens = opens.saturating_sub(1);
    left
}

const PATH_FLAGS: OFlags = OFlags::PATH.union(OFlags::NOFOLLOW).union(OFlags::CLOEXEC);

/// One component opened with `open` (an `openat` below its folder): first
/// [`PATH_FLAGS`] with `O_DIRECTORY`, then, for anything that is no folder
/// (`ENOTDIR`; `ELOOP` where a kernel answers a link so), without it. An
/// `O_PATH` open without `O_DIRECTORY` does not trigger a systemd automount
/// at the last component: a library or a game folder on a drive not yet
/// mounted would read as empty or missing, silently. A link opens as the
/// link itself on the second try. Both opens come after the judgement of
/// the candidate; what the second opens is told by its own `fstat`.
fn open_dir_first(open: impl Fn(OFlags) -> Result<OwnedFd, Errno>) -> Result<OwnedFd, Errno> {
    match open(PATH_FLAGS.union(OFlags::DIRECTORY)) {
        Err(Errno::NOTDIR | Errno::LOOP) => open(PATH_FLAGS),
        other => other,
    }
}

/// A component of `rest` that returns to the folder walked before (from a
/// link's target). A name never is `..`: `Path::components` gives it as
/// `Component::ParentDir`.
const UP: &str = "..";

struct Walker<'a, R> {
    judge: &'a dyn Fn(&Path, Place) -> Option<R>,
    no_links_below: &'a [PathBuf],
    /// The components still to walk, the next first.
    rest: VecDeque<OsString>,
    /// `O_PATH` descriptor of `/`.
    root: OwnedFd,
    /// The folders walked below `/`, in order; the last is the parent of
    /// the next component.
    below: Vec<OwnedFd>,
    /// The real path of the last folder walked.
    real: PathBuf,
    links: u32,
    /// The opens left ([`walk_within`]).
    opens: &'a mut u32,
}

impl<R> Walker<'_, R> {
    fn run(mut self) -> io::Result<Walked<R>> {
        while let Some(part) = self.rest.pop_front() {
            if part == UP {
                if self.below.pop().is_some() {
                    self.real.pop();
                }
                continue;
            }
            let candidate = self.real.join(&part);
            if let Some(reason) = (self.judge)(&candidate, Place::Way) {
                return Ok(self.refused(&candidate, reason));
            }
            if !spend(self.opens) {
                return Ok(Walked::Refused(Stop::Bound));
            }
            failpoint::reached("walk", &candidate);
            let parent = self.parent();
            let fd = match open_dir_first(|flags| {
                // Names each open, so a test sees `open_dir_first` in use.
                let point = if flags.contains(OFlags::DIRECTORY) {
                    "walk open folder"
                } else {
                    "walk open"
                };
                failpoint::reached(point, &candidate);
                at::openat(parent, &part, flags, Mode::empty())
            }) {
                Ok(fd) => fd,
                Err(Errno::NOENT) => return self.missing(&candidate),
                Err(e) => return self.failed(&candidate, e.into()),
            };
            let kind = match at::fstat(&fd) {
                Ok(st) => kind_of(st.st_mode),
                Err(e) => return self.failed(&candidate, e.into()),
            };
            match kind {
                Kind::Dir => {
                    self.below.push(fd);
                    self.real = candidate;
                }
                Kind::Link if self.links_stop() => {
                    if !self.rest.is_empty() {
                        return Ok(Walked::Refused(Stop::Link));
                    }
                    return self.found(candidate, Some((fd, Kind::Link, part)));
                }
                Kind::Link => {
                    self.links += 1;
                    if self.links > LINKS_MAX {
                        return Ok(Walked::Refused(Stop::Bound));
                    }
                    let target = match at::readlinkat(&fd, "", Vec::new()) {
                        Ok(target) => PathBuf::from(OsString::from_vec(target.into_bytes())),
                        Err(e) => return self.failed(&candidate, e.into()),
                    };
                    // An empty target names nothing, as the kernel has it.
                    if target.as_os_str().is_empty() {
                        return self.missing(&candidate);
                    }
                    if target.is_absolute() {
                        self.below.clear();
                        self.real = PathBuf::from("/");
                    }
                    for c in target.components().rev() {
                        match c {
                            Component::Normal(name) => self.rest.push_front(name.to_owned()),
                            Component::ParentDir => self.rest.push_front(UP.into()),
                            _ => {}
                        }
                    }
                }
                _ if !self.rest.is_empty() => {
                    return self.failed(&candidate, Errno::NOTDIR.into());
                }
                other => return self.found(candidate, Some((fd, other, part))),
            }
        }
        let real = self.real.clone();
        self.found(real, None)
    }

    fn parent(&self) -> &OwnedFd {
        self.below.last().unwrap_or(&self.root)
    }

    /// The parent folder lies in a folder of `no_links_below`.
    fn links_stop(&self) -> bool {
        self.no_links_below.iter().any(|w| self.real.starts_with(w))
    }

    /// `at` with the components still to walk, folded by text.
    fn whole(&self, at: &Path) -> PathBuf {
        let mut path = at.to_path_buf();
        path.extend(&self.rest);
        fold(&path)
    }

    fn refused(&self, candidate: &Path, reason: R) -> Walked<R> {
        let whole = self.whole(candidate);
        let reason = (self.judge)(&whole, Place::End).unwrap_or(reason);
        Walked::Refused(Stop::Judged(reason))
    }

    fn failed(&self, candidate: &Path, e: io::Error) -> io::Result<Walked<R>> {
        let whole = self.whole(candidate);
        match (self.judge)(&whole, Place::End) {
            Some(reason) => Ok(Walked::Refused(Stop::Judged(reason))),
            None => Err(e),
        }
    }

    fn missing(&self, candidate: &Path) -> io::Result<Walked<R>> {
        let walked = self.whole(candidate);
        let mut back = read_back(self.parent().as_fd())?;
        back.extend(candidate.file_name());
        let back = self.whole(&back);
        Ok(match judge_end(self.judge, &walked, &back) {
            Some(reason) => Walked::Refused(Stop::Judged(reason)),
            None => Walked::Missing(back),
        })
    }

    /// `last`: what the path names when it is no folder, with its kind and
    /// name; None when it names the last folder walked.
    fn found(
        self,
        walked: PathBuf,
        last: Option<(OwnedFd, Kind, OsString)>,
    ) -> io::Result<Walked<R>> {
        let Walker {
            judge,
            mut below,
            root,
            ..
        } = self;
        let dir = below.pop().unwrap_or(root);
        let (kind, name, back) = match last {
            Some((fd, kind, name)) => (kind, Some(name), read_back(fd.as_fd())?),
            None => (Kind::Dir, None, read_back(dir.as_fd())?),
        };
        if let Some(reason) = judge_end(judge, &walked, &back) {
            return Ok(Walked::Refused(Stop::Judged(reason)));
        }
        Ok(Walked::Found(Reached {
            real: back,
            kind,
            name,
            dir,
        }))
    }
}

/// The `End` judgement of a path as walked, then as read back.
fn judge_end<R>(
    judge: &dyn Fn(&Path, Place) -> Option<R>,
    walked: &Path,
    back: &Path,
) -> Option<R> {
    judge(walked, Place::End).or_else(|| judge(back, Place::End))
}

fn kind_of(mode: at::RawMode) -> Kind {
    match FileType::from_raw_mode(mode) {
        FileType::RegularFile => Kind::Regular,
        FileType::Directory => Kind::Dir,
        FileType::Symlink => Kind::Link,
        _ => Kind::Other,
    }
}

#[cfg(test)]
#[path = "walk_tests.rs"]
mod tests;
