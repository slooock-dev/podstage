//! What the core reads from the operating system directly, outside the
//! runner: behind seams a test replaces, the clock, the process table of
//! `/proc`, the ports held on the host and a socket's peer; plain, the
//! link to this process's program, the addresses of the network
//! interfaces, System V message queues and the writers of a file. Other files below `/proc/self`
//! (its mount table, its descriptors) are read where they are used. Also
//! the one place of `unsafe` in the crate; each block names its reason.

#![allow(unsafe_code)]

use std::fs;
use std::io;
use std::os::fd::{BorrowedFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rustix::io::{FdFlags, fcntl_getfd, fcntl_setfd};

mod net;
mod ports;
mod procs;
mod queue;
mod writers;
pub use net::{Link, interface_addresses, interface_ipv4, interface_of, local_links, udp_shared};
pub use ports::{Port, Proto};
pub use procs::{
    ORPHAN_SWEEP, OwnChild, ProcRead, ProcStat, Procs, Reaper, Signal, SystemProcs, adopt_orphans,
    become_child_subreaper, spawn_own,
};
pub use queue::MessageQueue;
pub use writers::open_for_writing;

/// Whole seconds since the Unix epoch of `t`; a time before it is 0.
pub fn unix_secs(t: SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Time, behind a trait so a test can run a wait without waiting.
pub trait Clock: Send + Sync {
    /// Wall time, for stamps that are stored or compared with file times.
    fn now(&self) -> SystemTime;
    /// Monotonic time, for deadlines.
    fn monotonic(&self) -> Instant;
    fn sleep(&self, d: Duration);
}

pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> SystemTime {
        SystemTime::now()
    }

    fn monotonic(&self) -> Instant {
        Instant::now()
    }

    fn sleep(&self, d: Duration) {
        thread::sleep(d);
    }
}

/// The `_IOC` number of an evdev ioctl (`'E'`), as asm-generic/ioctl.h
/// builds it on x86_64 and aarch64.
fn evdev_request(write: bool, nr: u32, size: usize) -> libc::Ioctl {
    let dir: u32 = if write { 1 } else { 2 };
    let size = u32::try_from(size).unwrap_or(0) & 0x3fff;
    (dir << 30 | size << 16 | u32::from(b'E') << 8 | nr) as libc::Ioctl
}

fn evdev_ioctl(rc: libc::c_int) -> io::Result<()> {
    if rc < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// `EVIOCGBIT`: the bitmap of the codes of event type `ev` the evdev node
/// `fd` reports, as many bytes as `bits` holds.
pub fn evdev_bits(fd: BorrowedFd<'_>, ev: u16, bits: &mut [u8]) -> io::Result<()> {
    let request = evdev_request(false, 0x20 + u32::from(ev), bits.len());
    // SAFETY: the kernel writes at most the size encoded in `request`,
    // which is `bits.len()`, into the live buffer `bits`. `fd` is borrowed
    // open for the call.
    evdev_ioctl(unsafe {
        libc::ioctl(
            std::os::fd::AsRawFd::as_raw_fd(&fd),
            request,
            bits.as_mut_ptr(),
        )
    })
}

/// `EVIOCGABS`: minimum and maximum of absolute axis `axis`.
pub fn evdev_abs_range(fd: BorrowedFd<'_>, axis: u16) -> io::Result<(i32, i32)> {
    // struct input_absinfo: value, minimum, maximum, fuzz, flat, resolution.
    let mut info = [0i32; 6];
    let request = evdev_request(false, 0x40 + u32::from(axis), size_of_val(&info));
    // SAFETY: the kernel writes at most the size encoded in `request`,
    // that of `info`, into the live array. `fd` is borrowed open for the
    // call.
    evdev_ioctl(unsafe {
        libc::ioctl(
            std::os::fd::AsRawFd::as_raw_fd(&fd),
            request,
            info.as_mut_ptr(),
        )
    })?;
    Ok((info[1], info[2]))
}

/// `EVIOCGRAB`: while held, only this descriptor reads the node. The
/// kernel drops the grab with the descriptor.
pub fn evdev_grab(fd: BorrowedFd<'_>, on: bool) -> io::Result<()> {
    let request = evdev_request(true, 0x90, size_of::<libc::c_int>());
    // SAFETY: EVIOCGRAB takes its argument by value; no memory is read or
    // written. `fd` is borrowed open for the call.
    evdev_ioctl(unsafe {
        libc::ioctl(
            std::os::fd::AsRawFd::as_raw_fd(&fd),
            request,
            libc::c_int::from(on),
        )
    })
}

/// Makes the child of `cmd` start a new session before it runs the
/// program: no controlling terminal, and no signal for our process group
/// or session reaches it. Without it a detached program dies with the
/// terminal or unit that started podstage.
pub(crate) fn detach_session(cmd: &mut Command) {
    // SAFETY: the closure runs in the forked child before exec, where only
    // async-signal-safe calls are sound. setsid is one system call; it
    // allocates nothing and takes no lock the parent may have held.
    unsafe {
        cmd.pre_exec(|| rustix::process::setsid().map(drop).map_err(io::Error::from));
    }
}

/// Makes the child of `cmd` hold the descriptors 0, 1, 2 and `keep`, and
/// no other one of this process. Every descriptor above 2 is marked
/// close-on-exec here first: one this process got without the flag (from
/// its parent, or from a raw open) would otherwise reach the program, and
/// a game that holds a stray copy of a lock or a pipe keeps it for its
/// whole run, silently. `keep` keeps its flag in this process (a later
/// child does not get it) and loses it in the child only.
pub(crate) fn inherit_only(cmd: &mut Command, keep: Option<RawFd>) {
    let listed: Vec<RawFd> = match fs::read_dir("/proc/self/fd") {
        Ok(dir) => dir
            .flatten()
            .filter_map(|e| e.file_name().to_str()?.parse().ok())
            .collect(),
        Err(e) => {
            log::warn!("cannot list this process's descriptors, a child may get one: {e}");
            Vec::new()
        }
    };
    for raw in listed.into_iter().filter(|fd| *fd > 2 && Some(*fd) != keep) {
        // SAFETY: `raw` was open while the listing ran; the listing's own
        // descriptor is closed by now. fcntl on a closed or reused number
        // fails with EBADF or sets the flag on a newer descriptor, which
        // only keeps it from a child as well; nothing reads or closes it.
        let fd = unsafe { BorrowedFd::borrow_raw(raw) };
        if let Ok(flags) = fcntl_getfd(fd)
            && !flags.contains(FdFlags::CLOEXEC)
        {
            let _ = fcntl_setfd(fd, flags | FdFlags::CLOEXEC);
        }
    }
    if let Some(raw) = keep {
        // SAFETY: the closure runs in the forked child before exec, where
        // only async-signal-safe calls are sound: one fcntl on a number the
        // caller holds open for the spawn, no allocation, no lock.
        unsafe {
            cmd.pre_exec(move || {
                let fd = BorrowedFd::borrow_raw(raw);
                fcntl_setfd(fd, FdFlags::empty()).map_err(io::Error::from)
            });
        }
    }
}

/// The kernel's link to the program this process runs (`/proc/self/exe`)
/// and where it points: the inode that runs, also once its file was
/// replaced or removed (the target then ends in ` (deleted)`).
pub const SELF_EXE: &str = "/proc/self/exe";

/// Where [`SELF_EXE`] points now.
pub fn self_exe_target() -> io::Result<PathBuf> {
    fs::read_link(SELF_EXE)
}

/// The pid of the process at the other end of the connected unix socket
/// `socket` (`SO_PEERCRED`): the creator of a listening socket for the side
/// that connected, as the kernel names it in this process's pid namespace.
/// 0 when the kernel cannot name it there: the peer lives outside this
/// namespace. rustix reads the same option into a type whose pid must not
/// be 0; a peer outside the namespace would make that read undefined.
pub fn peer_pid(socket: BorrowedFd<'_>) -> io::Result<u32> {
    let mut cred = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut len = libc::socklen_t::try_from(std::mem::size_of::<libc::ucred>())
        .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    // SAFETY: `cred` and `len` are live locals of the sizes the call is
    // told; the kernel writes at most `len` bytes into `cred` and the
    // written length into `len`. `socket` is borrowed open for the call.
    let rc = unsafe {
        libc::getsockopt(
            std::os::fd::AsRawFd::as_raw_fd(&socket),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&raw mut cred).cast(),
            &raw mut len,
        )
    };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    if usize::try_from(len).ok() != Some(std::mem::size_of::<libc::ucred>()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "SO_PEERCRED answered a short credential",
        ));
    }
    u32::try_from(cred.pid).map_err(|_| io::Error::from(io::ErrorKind::InvalidData))
}

/// `SO_PEERPIDFD` (Linux 6.5) of asm-generic/socket.h, the value x86_64 and
/// aarch64 use.
const SO_PEERPIDFD: libc::c_int = 77;

/// A pidfd of the process at the other end of the connected unix socket
/// `socket` (`SO_PEERPIDFD`). Unlike [`peer_pid`] it names that process
/// itself: a pid read after the peer exited can name another process that
/// got the number. `None` where the kernel has no such option (before
/// 6.5); the caller then falls back to [`peer_pid`].
pub fn peer_pidfd(socket: BorrowedFd<'_>) -> io::Result<Option<OwnedFd>> {
    let mut fd: libc::c_int = -1;
    let mut len = libc::socklen_t::try_from(std::mem::size_of::<libc::c_int>())
        .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    // SAFETY: `fd` and `len` are live locals of the sizes the call is told;
    // the kernel writes at most `len` bytes into `fd` and the written length
    // into `len`. `socket` is borrowed open for the call.
    let rc = unsafe {
        libc::getsockopt(
            std::os::fd::AsRawFd::as_raw_fd(&socket),
            libc::SOL_SOCKET,
            SO_PEERPIDFD,
            (&raw mut fd).cast(),
            &raw mut len,
        )
    };
    if rc != 0 {
        let e = io::Error::last_os_error();
        return match e.raw_os_error() {
            Some(libc::ENOPROTOOPT) => Ok(None),
            _ => Err(e),
        };
    }
    if usize::try_from(len).ok() != Some(std::mem::size_of::<libc::c_int>()) || fd < 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "SO_PEERPIDFD answered no descriptor",
        ));
    }
    // SAFETY: the kernel opened `fd` for this process in the call above and
    // nothing else holds it; the OwnedFd is its only owner and closes it.
    Ok(Some(unsafe { OwnedFd::from_raw_fd(fd) }))
}

#[cfg(test)]
mod evdev_tests {
    #[test]
    fn test_evdev_requests_are_the_kernel_numbers() {
        podstage_testkit::covers!("R-LCH-04");
        // EVIOCGBIT(EV_KEY, 96), EVIOCGABS(ABS_X), EVIOCGRAB.
        assert_eq!(super::evdev_request(false, 0x21, 96) as u32, 0x8060_4521);
        assert_eq!(super::evdev_request(false, 0x40, 24) as u32, 0x8018_4540);
        assert_eq!(super::evdev_request(true, 0x90, 4) as u32, 0x4004_4590);
    }
}
