use std::cell::{Cell, RefCell};
use std::io;
use std::path::{Path, PathBuf};

/// Whether a failure that stays fails the step of this name.
pub type Fails = fn(&str) -> bool;

thread_local! {
    /// Steps until the armed failure, counting the failing one.
    static LEFT: Cell<Option<u32>> = const { Cell::new(None) };
    /// The armed failure ends the thread's work instead ([`cut`]).
    static CUT: Cell<bool> = const { Cell::new(false) };
    /// The armed failure stays ([`stays`]): which steps it fails.
    static STAYS: Cell<Option<Fails>> = const { Cell::new(None) };
    /// The kind of the armed failure.
    static KIND: Cell<io::ErrorKind> = const { Cell::new(io::ErrorKind::Other) };
    /// Devices set by [`device`], last set first.
    static DEVICES: RefCell<Vec<(PathBuf, u64)>> = const { RefCell::new(Vec::new()) };
    /// The mount table set by [`mount_table`] (None inside: one that
    /// cannot be read, [`mount_table_fails`]).
    static TABLE: RefCell<Option<Option<String>>> = const { RefCell::new(None) };
}

/// [`super::mount_point`] reads `text` as this process's mount table in
/// this thread, so its parser runs on a table the test chooses.
/// [`disarm`] forgets it.
pub fn mount_table(text: &str) {
    TABLE.with(|t| *t.borrow_mut() = Some(Some(text.to_owned())));
}

/// The mount table cannot be read in this thread.
pub fn mount_table_fails() {
    TABLE.with(|t| *t.borrow_mut() = Some(None));
}

pub(crate) fn mount_table_of() -> Option<io::Result<Vec<u8>>> {
    TABLE.with(|t| {
        t.borrow().as_ref().map(|table| {
            table
                .as_ref()
                .map(|text| text.as_bytes().to_vec())
                .ok_or_else(|| io::Error::other("failpoint at the mount table"))
        })
    })
}

/// [`super::mount_point`] reads `dev` as the device of the resolved
/// path `path` in this thread, and [`super::Folder::remove_all`] as
/// the device of an open folder at that path: a test builds a mount
/// point without mounting. [`disarm`] forgets every one.
pub fn device(path: &Path, dev: u64) {
    DEVICES.with(|d| d.borrow_mut().push((path.to_owned(), dev)));
}

/// The device [`device`] set for the folder `fd` holds, by the path
/// the kernel has for it.
pub(crate) fn device_of_folder(fd: std::os::fd::BorrowedFd<'_>) -> Option<u64> {
    if DEVICES.with(|d| d.borrow().is_empty()) {
        return None;
    }
    let at = super::folder::read_back(fd).ok()?;
    device_of(&at)
}

pub(crate) fn device_of(path: &Path) -> Option<u64> {
    DEVICES.with(|d| {
        d.borrow()
            .iter()
            .rev()
            .find(|(p, _)| p == path)
            .map(|(_, dev)| *dev)
    })
}

/// The `n`-th write step from now in this thread fails, `1` the next
/// one; the steps after it run. `0` disarms.
pub fn arm(n: u32) {
    arm_as(n, io::ErrorKind::Other);
}

/// [`arm`] with a failure of `kind` (a rename across file systems
/// answers `CrossesDevices`).
pub fn arm_as(n: u32, kind: io::ErrorKind) {
    KIND.with(|k| k.set(kind));
    CUT.with(|c| c.set(false));
    STAYS.with(|s| s.set(None));
    LEFT.with(|left| left.set(Some(n).filter(|n| *n > 0)));
}

/// The `n`-th write step from now in this thread does not happen and nothing
/// after it does: it panics, as a power cut ends a program at its next
/// write. The test catches the unwinding and goes on with what is on the
/// disk. Destructors run, which a power cut leaves out: a test that counts
/// on what one of them removes puts it back.
pub fn cut(n: u32) {
    arm(n);
    CUT.with(|c| c.set(true));
}

/// From the `n`-th write step of this thread on every step whose name
/// `fails` names fails, until [`disarm`]: a disk that stays full or went
/// read-only.
pub fn stays(n: u32, fails: Fails) {
    arm(n);
    STAYS.with(|s| s.set(Some(fails)));
}

type Hook = Box<dyn Fn(&str, &Path)>;

thread_local! {
    static HOOK: RefCell<Option<Hook>> = const { RefCell::new(None) };
}

/// `hook` runs at every [`reached`] of this thread until [`clear_hook`]
/// or [`disarm`], with the point's name and the path it is about: a
/// test changes the disk between a check and the use of what it
/// checked.
pub fn set_hook(hook: impl Fn(&str, &Path) + 'static) {
    HOOK.with(|h| *h.borrow_mut() = Some(Box::new(hook)));
}

pub fn clear_hook() {
    HOOK.with(|h| *h.borrow_mut() = None);
}

/// A named point between a check of `path` and its use: `walk` before
/// each component is opened ([`super::walk`]), `walk open folder` and
/// `walk open` at each try of that open (with `O_DIRECTORY`, without),
/// `own start` between the folders an own file may lie in and the walk
/// to it, `library marker` between the look at a library's `steamapps`
/// and the one at its marker file, `carry rename` between the record of
/// a move under way and the rename of the prefix folder `path`, `copy
/// sync` between a sandbox folder's copy across file systems and the
/// sync of the copy `path`, `save push` between a save mirror and the
/// scan of its source `path`, `save interim` between the copy an interim
/// sync makes of the saves of vault `path` and the check that they did not
/// change, `move conclude` between a failed step of a sandbox move and the
/// read of the config `path` that decides it, `lutris read` between the
/// last row of the Lutris database `path` and the check that the file did
/// not change, `upper compare` before file `path` (its name) of an overlay
/// upper is compared with the desktop's.
pub fn reached(name: &str, path: &Path) {
    HOOK.with(|h| {
        if let Some(hook) = h.borrow().as_ref() {
            hook(name, path);
        }
    });
}

thread_local! {
    static SPLIT: Cell<bool> = const { Cell::new(false) };
    static PAUSED: Cell<bool> = const { Cell::new(false) };
}

/// Runs `f` with no [`step`] counted or failed in this thread: the
/// record of a sandbox move is written before each of its steps, and
/// the walks of a move count the move's own steps. A record that cannot
/// be written still fails the move before its step.
pub fn uncounted<T>(f: impl FnOnce() -> T) -> T {
    let was = PAUSED.with(|p| p.replace(true));
    let out = f();
    PAUSED.with(|p| p.set(was));
    out
}

/// Every folder of [`super::Folder::device`] reads as a device of its
/// own in this thread until [`disarm`]: a rename between two folders
/// is a move across file systems for a caller that compares them.
pub fn split_devices() {
    SPLIT.with(|s| s.set(true));
}

pub(crate) fn devices_split() -> bool {
    SPLIT.with(Cell::get)
}

/// Whether the armed failure has not fired yet: a test that walks a
/// failure over every step knows it went past the last one.
pub fn pending() -> bool {
    LEFT.with(|left| left.get().is_some())
}

/// No step fails, no device and no mount table is set, no hook runs.
pub fn disarm() {
    SPLIT.with(|s| s.set(false));
    LEFT.with(|left| left.set(None));
    STAYS.with(|s| s.set(None));
    DEVICES.with(|d| d.borrow_mut().clear());
    TABLE.with(|t| *t.borrow_mut() = None);
    clear_hook();
}

/// One write step, named for the error. Code that adds a step of its
/// own (a folder rename of a journal) calls this before it.
pub fn step(name: &str) -> io::Result<()> {
    if PAUSED.with(Cell::get) {
        return Ok(());
    }
    if let Some(fails) = STAYS.with(Cell::get) {
        let before = LEFT.with(|left| {
            let more = left.get().filter(|n| *n > 1);
            left.set(more.map(|n| n - 1));
            more.is_some()
        });
        return match !before && fails(name) {
            true => Err(io::Error::other(format!("failpoint stays at {name}"))),
            false => Ok(()),
        };
    }
    LEFT.with(|left| match left.get() {
        Some(1) => {
            left.set(None);
            if CUT.with(|c| c.replace(false)) {
                std::panic::panic_any(format!("cut at {name}"));
            }
            let kind = KIND.with(Cell::get);
            Err(io::Error::new(kind, format!("failpoint at {name}")))
        }
        Some(n) => {
            left.set(Some(n - 1));
            Ok(())
        }
        None => Ok(()),
    })
}
