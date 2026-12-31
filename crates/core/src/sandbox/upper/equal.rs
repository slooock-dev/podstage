//! The sandbox's copy of an update the desktop has too: at one version of
//! an app, what its overlay upper holds twice goes, and the session reads
//! the desktop's files through the overlay.
//!
//! What a session sees is the same before and after, in content, mode and
//! owner: an entry goes only when the overlay shows the same without it.
//! Each removal holds on its own, so a stop or a crash in between leaves a
//! correct view and the next start goes on. In doubt an entry stays.
//!
//! - A regular file goes when the desktop's file at its path has the same
//!   bytes, mode and owner.
//! - A whiteout goes when the desktop has nothing at its path.
//! - An empty folder goes when the desktop has a folder there with the same
//!   mode and owner.
//! - Links, files with a second name, and entries with an attribute not in
//!   [`SILENT`] on either side stay.
//! - A folder stays with everything below it when it does not merge with
//!   the desktop's ([`merges`]), or when the desktop has something else at
//!   its path: a link, a file, another mount (an overlay looks below it). A
//!   file removed there would be gone, not shown from the desktop's
//!   library, silently.
//!
//! The marks rootless podman 4.9 and 6.2 leave in an upper. The kernel's
//! overlay (mounted with `userxattr`): a whiteout is a character device
//! 0:0, an opaque folder has `user.overlay.opaque`. fuse-overlayfs: the
//! same whiteout, or a file `.wh.<name>` where it may make no device; an
//! opaque folder has `user.fuseoverlayfs.opaque` and entries `.wh..opq` and
//! `.wh..wh..opq`.

use std::ffi::{OsStr, OsString};
use std::fs::{File, Metadata};
use std::io::{self, BufReader, Read};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::time::{Duration, Instant};

use crate::fsx::{self, Folder, Kind, Opened, failpoint};
use crate::run::{Ctx, Progress};
use crate::steam::libraries::Library;
use crate::sys::Clock;

use super::super::overlay;

/// What the comparison may take in one run, all apps together.
const LIMIT: Duration = Duration::from_secs(30);
/// How long the read rate is taken before the rest of a file is judged by
/// it.
const WINDOW: Duration = Duration::from_secs(2);
/// One read of a file: large, or a hard disk seeks between the two files
/// most of the time.
const CHUNK: usize = 4 << 20;
/// From this size on a file is announced before it is compared: it may
/// take seconds.
const LARGE: u64 = 256 << 20;
/// The deepest folder looked into, counted from the app's.
const DEPTH_MAX: usize = 64;
/// Attributes that change nothing a session sees: the label, where an
/// entry was copied up from, whether a folder holds such entries, the
/// overlay's id, how btrfs stores a file.
const SILENT: [&str; 6] = [
    "security.selinux",
    "user.overlay.origin",
    "user.overlay.impure",
    "user.overlay.uuid",
    "user.fuseoverlayfs.origin",
    "btrfs.compression",
];
/// Attributes only an overlay sets.
const OVERLAY: [&str; 4] = [
    "user.overlay.",
    "trusted.overlay.",
    "user.fuseoverlayfs.",
    "user.containers.",
];

/// One run over the uppers of a sandbox's shared apps, and what it did.
pub(in crate::sandbox) struct Sweep<'a> {
    ctx: &'a Ctx,
    progress: &'a dyn Progress,
    /// What is left of [`LIMIT`] for the next app.
    left: Duration,
    /// When the app under way stops.
    end: Instant,
    /// Bytes per second, as last taken for the app under way.
    rate: Option<f64>,
    announced: bool,
    /// The files removed, and the disk space they took.
    pub files: usize,
    pub bytes: u64,
    /// Something was not looked at for want of time.
    late: bool,
    /// Files [`LIMIT`] is too short for.
    too_large: usize,
    failed: usize,
    first_failure: String,
}

impl<'a> Sweep<'a> {
    pub fn new(ctx: &'a Ctx, progress: &'a dyn Progress) -> Sweep<'a> {
        Sweep {
            ctx,
            progress,
            left: LIMIT,
            end: ctx.clock.monotonic(),
            rate: None,
            announced: false,
            files: 0,
            bytes: 0,
            late: false,
            too_large: 0,
            failed: 0,
            first_failure: String::new(),
        }
    }

    /// Drops from the upper of `lib` and the sandbox HOME `home` what
    /// `common/<installdir>` holds as the desktop's library (`steamapps`,
    /// open) does. The caller holds the sandbox's session lock, no session
    /// has the overlay mounted, and both sides have the same version of the
    /// app. A failure keeps the entry and is counted, never returned.
    pub fn app(&mut self, home: &Path, lib: &Library, installdir: &str, steamapps: &Folder) {
        let begun = self.ctx.clock.monotonic();
        self.end = begun + self.left;
        self.rate = None;
        let upper = overlay::dirs(self.ctx, home, &lib.steamapps()).upper;
        if let Err(e) = self.library(&upper, OsStr::new(installdir), steamapps) {
            self.fail(&upper.join("common").join(installdir), &e);
        }
        let took = self.ctx.clock.monotonic().saturating_duration_since(begun);
        self.left = self.left.saturating_sub(took);
    }

    fn library(&mut self, upper: &Path, app: &OsStr, steamapps: &Folder) -> io::Result<()> {
        let base = self.ctx.paths.overlays_dir();
        let rel = upper.strip_prefix(&base).map_err(io::Error::other)?;
        let Some(upper) = fsx::beneath::find_dir(&base, rel)? else {
            return Ok(());
        };
        let common = OsStr::new("common");
        // A link there, or nothing: no upper of the app.
        let is_dir = |folder: &Folder, name| -> io::Result<bool> {
            Ok(folder.lstat(name)?.is_some_and(|m| m.kind == Kind::Dir))
        };
        if !is_dir(&upper, common)? || upper.crosses(common)? || !merges(&upper)? {
            return Ok(());
        }
        let upper = upper.open_dir(common)?;
        if !is_dir(&upper, app)? || !merges(&upper)? {
            return Ok(());
        }
        let Below::Folder(desktop) = below(steamapps, common)? else {
            return Ok(());
        };
        // No folder an overlay finds there: a link, a mount, or gone since the
        // library was read.
        let Below::Folder(_) = below(&desktop, app)? else {
            return Ok(());
        };
        self.folder(&upper, Some(&desktop), app, 0)
    }

    /// Folder `name` of `upper`, `desktop` being the desktop's folder at the
    /// path of `upper`, None when it has none.
    fn folder(
        &mut self,
        upper: &Folder,
        desktop: Option<&Folder>,
        name: &OsStr,
        depth: usize,
    ) -> io::Result<()> {
        if depth == DEPTH_MAX || upper.crosses(name)? {
            return Ok(());
        }
        let own = upper.open_dir(name)?;
        if !merges(&own)? {
            return Ok(());
        }
        let theirs = match desktop.map(|d| below(d, name)).transpose()? {
            None | Some(Below::Nothing) => None,
            Some(Below::Folder(folder)) => Some(folder),
            Some(Below::Other) => return Ok(()),
        };
        self.entries(&own, theirs.as_ref(), depth)?;
        if let Some(theirs) = theirs
            && own.mode()? == theirs.mode()?
            && own.owner()? == theirs.owner()?
            && theirs.xattrs()?.iter().all(|x| silent(x))
        {
            upper.remove_empty_dir(name)?;
        }
        Ok(())
    }

    fn entries(
        &mut self,
        upper: &Folder,
        desktop: Option<&Folder>,
        depth: usize,
    ) -> io::Result<()> {
        let mut entries: Vec<(OsString, Kind)> = upper.entries()?.collect::<io::Result<_>>()?;
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        for (name, kind) in entries {
            if self.ctx.clock.monotonic() >= self.end {
                self.late = true;
                return Ok(());
            }
            let done = match (kind, desktop) {
                (Kind::Regular, Some(desktop)) => self.file(upper, desktop, &name),
                (Kind::Other, _) => whiteout(upper, desktop, &name),
                (Kind::Dir, _) => self.folder(upper, desktop, &name, depth + 1),
                (Kind::Regular, None) | (Kind::Link, _) => Ok(()),
            };
            if let Err(e) = done {
                let folder = upper.real_path().unwrap_or_default();
                self.fail(&folder.join(&name), &e);
            }
        }
        Ok(())
    }

    /// Removes file `name` of `upper` when the desktop's is the same.
    fn file(&mut self, upper: &Folder, desktop: &Folder, name: &OsStr) -> io::Result<()> {
        let regular = |m: fsx::Meta| m.kind == Kind::Regular;
        if !desktop.lstat(name)?.is_some_and(regular) || desktop.crosses(name)? {
            return Ok(());
        }
        let Opened::Regular(theirs, desk) = desktop.open_regular(name)? else {
            return Ok(());
        };
        let Opened::Regular(own, mine) = upper.open_regular(name)? else {
            return Ok(());
        };
        let looks = |m: &Metadata| (m.len(), m.mode(), m.uid(), m.gid());
        if looks(&mine) != looks(&desk)
            || mine.nlink() != 1
            || !upper.xattrs_of(name)?.iter().all(|x| silent(x))
            || !desktop.xattrs_of(name)?.iter().all(|x| silent(x))
        {
            return Ok(());
        }
        failpoint::reached("upper compare", Path::new(name));
        if !self.equal(own, theirs, mine.len())? {
            return Ok(());
        }
        // The desktop's Steam runs beside this: a file it replaced or wrote
        // since is not the one compared.
        let since = desk.modified()?;
        let compared = |m: fsx::Meta| regular(m) && m.ino == desk.ino() && m.mtime == since;
        if desktop.lstat(name)?.is_some_and(compared) && upper.remove(name)? {
            self.files += 1;
            self.bytes += mine.blocks() * 512;
        }
        Ok(())
    }

    /// Whether the files hold the same bytes; false also when the time does
    /// not reach, which is counted.
    fn equal(&mut self, own: File, theirs: File, size: u64) -> io::Result<bool> {
        let left = self
            .end
            .saturating_duration_since(self.ctx.clock.monotonic());
        let slow = LIMIT.saturating_sub(left) >= WINDOW;
        if (slow || size >= LARGE) && !self.announced {
            self.announced = true;
            self.progress.step(&format!(
                "comparing the files of game updates with the desktop's, at most {} s",
                LIMIT.as_secs()
            ));
        }
        let mut pace = Pace::new(size, self.end, self.rate);
        let buffer = usize::try_from(size).map_or(CHUNK, |size| size.min(CHUNK));
        let own = Timed {
            file: own,
            clock: &*self.ctx.clock,
            pace: &mut pace,
        };
        let same = fsx::same_bytes(
            &mut BufReader::with_capacity(buffer, own),
            &mut BufReader::with_capacity(buffer, theirs),
        );
        self.rate = pace.rate;
        match pace.stopped {
            None => return same,
            Some(Stop::Late) => self.late = true,
            Some(Stop::TooLarge) => self.too_large += 1,
        }
        Ok(false)
    }

    fn fail(&mut self, path: &Path, e: &io::Error) {
        if self.failed == 0 {
            self.first_failure = format!("{}: {e}", path.display());
        }
        self.failed += 1;
    }

    /// The progress lines: what was dropped, what waits for the next run,
    /// what stays and why.
    pub fn report(&self) {
        let step = |line: String| self.progress.step(&line);
        step(format!(
            "files dropped from the overlay, the desktop has the same: {}, {:.0} MB freed",
            self.files,
            self.bytes as f64 / 1e6
        ));
        let limit = LIMIT.as_secs();
        if self.late {
            step(format!(
                "not every file was compared with the desktop's within {limit} s: the rest \
                 follows at the next start"
            ));
        }
        if self.too_large > 0 {
            step(format!(
                "{} file(s) stay in the overlay: comparing one with the desktop's takes longer \
                 than {limit} s",
                self.too_large
            ));
        }
        if self.failed > 0 {
            step(format!(
                "{} file(s) or folder(s) stay in the overlay, not read or not removed, first {}",
                self.failed, self.first_failure
            ));
        }
    }
}

/// Removes `name` of `upper` when it is a whiteout and `desktop` has nothing
/// there to hide.
fn whiteout(upper: &Folder, desktop: Option<&Folder>, name: &OsStr) -> io::Result<()> {
    let hides = match desktop {
        Some(desktop) => desktop.lstat(name)?.is_some(),
        None => false,
    };
    if !hides && upper.is_whiteout(name)? {
        upper.remove(name)?;
    }
    Ok(())
}

/// What an overlay finds at a name of a folder of the desktop's library.
enum Below {
    Nothing,
    Folder(Folder),
    /// A link, a file, or a mount, whose content an overlay does not see.
    Other,
}

fn below(desktop: &Folder, name: &OsStr) -> io::Result<Below> {
    Ok(match desktop.lstat(name)? {
        None => Below::Nothing,
        Some(m) if m.kind == Kind::Dir && !desktop.crosses(name)? => {
            Below::Folder(desktop.open_dir(name)?)
        }
        Some(_) => Below::Other,
    })
}

/// Whether an overlay shows `folder` of an upper together with the
/// desktop's folder at its path. Not with a mark that says otherwise (an
/// opaque folder), nor with one this code does not know, on the folder or
/// on an entry.
fn merges(folder: &Folder) -> io::Result<bool> {
    if !folder.xattrs()?.iter().all(|x| silent(x)) {
        return Ok(false);
    }
    for entry in folder.entries()? {
        let (name, kind) = entry?;
        if name.as_bytes().starts_with(b".wh.") {
            return Ok(false);
        }
        let marked = |x: &OsString| !silent(x) && OVERLAY.iter().any(|p| starts_with(x, p));
        if kind == Kind::Regular && folder.xattrs_of(&name)?.iter().any(marked) {
            return Ok(false);
        }
    }
    Ok(true)
}

fn silent(xattr: &OsStr) -> bool {
    SILENT.iter().any(|s| xattr == OsStr::new(s))
}

fn starts_with(xattr: &OsStr, prefix: &str) -> bool {
    xattr.as_bytes().starts_with(prefix.as_bytes())
}

/// Why the comparison of a file ended before its end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stop {
    /// The time is used up, or what is left of it is too short.
    Late,
    /// The whole of [`LIMIT`] is too short for the file.
    TooLarge,
}

/// How far the comparison of one file is and how fast it goes. A file the
/// time does not reach for is left at once, not at the end of it: a file
/// too large for [`LIMIT`] would take the whole of it at every start.
#[derive(Debug)]
struct Pace {
    size: u64,
    done: u64,
    end: Instant,
    /// When the rate was last taken, and how far the file was then.
    since: Option<(Instant, u64)>,
    rate: Option<f64>,
    stopped: Option<Stop>,
}

impl Pace {
    /// `rate`: as taken for another file of the library, None when none was.
    fn new(size: u64, end: Instant, rate: Option<f64>) -> Pace {
        Pace {
            size,
            done: 0,
            end,
            since: None,
            rate,
            stopped: None,
        }
    }

    /// Asked before each read: why the comparison ends here, None to go on.
    fn stop(&mut self, now: Instant) -> Option<Stop> {
        let left = self.end.saturating_duration_since(now);
        if left.is_zero() {
            return Some(Stop::Late);
        }
        // Not from the first read on: a disk may have to spin up for it.
        if self.done > 0 {
            let (since, from) = *self.since.get_or_insert((now, self.done));
            let took = now.saturating_duration_since(since);
            if took >= WINDOW {
                self.rate = Some((self.done - from) as f64 / took.as_secs_f64());
                self.since = Some((now, self.done));
            }
        }
        let rate = self.rate?;
        let takes = |bytes: u64| bytes as f64 / rate;
        if takes(self.size.saturating_sub(self.done)) <= left.as_secs_f64() {
            None
        } else if takes(self.size) > LIMIT.as_secs_f64() {
            Some(Stop::TooLarge)
        } else {
            Some(Stop::Late)
        }
    }
}

/// A file read at its [`Pace`]: a read past the time is an error, with the
/// reason in [`Pace::stopped`].
struct Timed<'a> {
    file: File,
    clock: &'a dyn Clock,
    pace: &'a mut Pace,
}

impl Read for Timed<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.pace.stopped = self.pace.stop(self.clock.monotonic());
        if self.pace.stopped.is_some() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        let n = self.file.read(buf)?;
        self.pace.done += n as u64;
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GB: u64 = 1_000_000_000;

    /// How a comparison of `size` bytes that starts `used` seconds into the
    /// time ends, at `rate` bytes per second and one read per 0.1 s, after a
    /// first read of `first` seconds: the reason, and the seconds it took.
    fn paced(size: u64, used: u64, rate: u64, first: u64) -> (Option<Stop>, u64) {
        let start = Instant::now();
        let mut now = start;
        let end = start + LIMIT - Duration::from_secs(used);
        let mut pace = Pace::new(size, end, None);
        while pace.done < size {
            if let Some(stop) = pace.stop(now) {
                return (Some(stop), (now - start).as_secs());
            }
            now += match pace.done {
                0 => Duration::from_secs(first),
                _ => Duration::from_millis(100),
            };
            pace.done += rate / 10;
        }
        (None, (now - start).as_secs())
    }

    /// 0.15 GB/s, a hard disk: a file of 4 GB fits into the time and one of
    /// 10 GB never does, which shows after seconds, not at the end of it.
    #[test]
    fn test_a_file_the_time_does_not_reach_for_is_left_at_once() {
        podstage_testkit::covers!("F-PRV-04");
        let disk = GB * 15 / 100;
        assert_eq!(paced(4 * GB, 0, disk, 0), (None, 26));
        assert_eq!(paced(10 * GB, 0, disk, 0), (Some(Stop::TooLarge), 2));
        // Fits a whole run, not what is left of this one.
        assert_eq!(paced(4 * GB, 10, disk, 0), (Some(Stop::Late), 2));
        // A disk that spins up for 8 s is not taken for a slow one.
        assert_eq!(paced(2 * GB, 0, disk, 8), (None, 21));
        // The time ends within the first read.
        assert_eq!(paced(GB, 0, disk, 40), (Some(Stop::Late), 40));
    }

    /// A rate taken for one file judges the next before it is read.
    #[test]
    fn test_a_known_rate_judges_a_file_before_it_is_read() {
        podstage_testkit::covers!("F-PRV-04");
        let now = Instant::now();
        let judged = |size, left| {
            let end = now + Duration::from_secs(left);
            Pace::new(size, end, Some(GB as f64 / 10.0)).stop(now)
        };
        assert_eq!(judged(GB, 30), None);
        assert_eq!(judged(GB, 5), Some(Stop::Late));
        assert_eq!(judged(4 * GB, 30), Some(Stop::TooLarge));
        assert_eq!(judged(0, 0), Some(Stop::Late));
    }
}
