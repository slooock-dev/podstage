//! Whether a file is open for writing anywhere on the machine.

use std::fs::File;
use std::io;
use std::os::fd::AsRawFd;

/// `F_SETSIG` of asm-generic/fcntl.h; libc names it on some targets only.
const F_SETSIG: libc::c_int = 10;

/// Whether any process holds `file`, which the caller opened read-only, open
/// for writing or keeps a writable mapping of it. The kernel's own count,
/// so a process that may not be looked at and one of another namespace
/// count too. It is asked with a read lease (`F_SETLEASE`), refused while
/// the count is not zero and given back at once. An error is no answer: the
/// file of another user, a file system without leases (NFS, most of FUSE).
///
/// For the microsecond the lease is held, an open for writing by another
/// process waits, and one with `O_NONBLOCK` (Wine's) fails with `EAGAIN`.
/// Ask only for a file that nothing has written for a while, never in a
/// poll: a game's save could fail on it, silently.
pub fn open_for_writing(file: &File) -> io::Result<bool> {
    let fd = file.as_raw_fd();
    let call = |op: libc::c_int, arg: libc::c_int| {
        // SAFETY: a system call on a descriptor `file` keeps open; each
        // operation below takes one integer and no pointer.
        match unsafe { libc::fcntl(fd, op, arg) } {
            -1 => Err(io::Error::last_os_error()),
            _ => Ok(()),
        }
    };
    // The signal of an open that meets the lease: SIGIO ends a process
    // that does not handle it, SIGURG is ignored.
    call(F_SETSIG, libc::SIGURG)?;
    match call(libc::F_SETLEASE, libc::F_RDLCK as libc::c_int) {
        Ok(()) => call(libc::F_SETLEASE, libc::F_UNLCK as libc::c_int).map(|()| false),
        Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(true),
        Err(e) => Err(e),
    }
}
