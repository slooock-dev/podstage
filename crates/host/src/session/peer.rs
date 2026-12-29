//! The peer check of `host.sock` (contract note "Peer check"): admitted
//! are a peer outside the session's pid namespace (the service, the CLI)
//! and a process of the session itself. The app sandbox runs in a child
//! pid namespace and is refused, and the connection closes without an
//! answer; without the check a game could stop or take over its own
//! session's stream. The refusal is silent for the game and for the user:
//! keep it.

use std::fs;
use std::os::fd::{AsRawFd, BorrowedFd};

use podstage_core::sys::{self, ProcRead, Procs, SystemProcs};
use podstage_proto::host::peer_admitted;

/// Whether the peer of the connected socket `conn` may talk to the
/// streamer. Through a pidfd where the kernel has `SO_PEERPIDFD`: it names
/// the peer itself, so a peer that exits between the connect and the
/// check cannot pass as a process that got its pid. Else through the pid
/// and `/proc/<pid>/ns/pid`. A peer that cannot be read is refused.
pub fn admitted(conn: BorrowedFd<'_>) -> bool {
    match sys::peer_pidfd(conn) {
        Ok(Some(pidfd)) => {
            let path = format!("/proc/self/fdinfo/{}", pidfd.as_raw_fd());
            let own = fs::read_to_string("/proc/self/status").unwrap_or_default();
            match fs::read_to_string(path) {
                Ok(info) => match pidfd_verdict(&info, &own) {
                    Some(verdict) => verdict,
                    None => by_pid(conn),
                },
                Err(_) => false,
            }
        }
        Ok(None) => by_pid(conn),
        Err(_) => false,
    }
}

/// The verdict a pidfd's fdinfo gives. `Pid` is the peer's pid in the pid
/// namespace of this `/proc`: 0 when it lives outside it (admitted), -1
/// once it exited (refused). `NSpid` lists its pids from that namespace
/// down to its own: one entry is a process of that namespace, more a
/// process of a child namespace. `None` when the streamer itself is not
/// in the namespace of this `/proc` (`own`, `/proc/self/status`, lists
/// more than one), or the fdinfo does not read: the pid check decides.
pub fn pidfd_verdict(fdinfo: &str, own: &str) -> Option<bool> {
    let pid: i64 = field(fdinfo, "Pid:")?
        .split_whitespace()
        .next()?
        .parse()
        .ok()?;
    match pid {
        0 => Some(true),
        p if p < 0 => Some(false),
        _ => {
            if levels(own)? != 1 {
                return None;
            }
            Some(levels(fdinfo)? == 1)
        }
    }
}

/// The value of the line that starts with `key`.
fn field<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    text.lines().find_map(|line| line.strip_prefix(key))
}

/// How many pid namespaces `NSpid` lists.
fn levels(text: &str) -> Option<usize> {
    let n = field(text, "NSpid:")?.split_whitespace().count();
    (n > 0).then_some(n)
}

/// The check without a pidfd: `SO_PEERCRED`'s pid, then the pid
/// namespaces of the peer and the streamer compared.
fn by_pid(conn: BorrowedFd<'_>) -> bool {
    let Ok(pid) = sys::peer_pid(conn) else {
        return false;
    };
    let Ok(signed) = i32::try_from(pid) else {
        return false;
    };
    if signed == 0 {
        return peer_admitted(0, None);
    }
    let procs = SystemProcs::new();
    let same = match (procs.pid_ns(pid), procs.pid_ns(std::process::id())) {
        (ProcRead::Found(theirs), ProcRead::Found(mine)) => Some(theirs == mine),
        _ => None,
    };
    peer_admitted(signed, same)
}

#[cfg(test)]
mod tests {
    use std::os::fd::AsFd;
    use std::os::unix::net::UnixStream;

    use super::*;

    const OWN: &str = "Name:\tpodstage-host\nPid:\t40\nNSpid:\t40\n";

    #[test]
    fn a_peer_outside_the_namespace_is_admitted() {
        podstage_testkit::covers!("F-HST-12");
        assert_eq!(
            pidfd_verdict("pos:\t0\nPid:\t0\nNSpid:\t0\n", OWN),
            Some(true)
        );
    }

    #[test]
    fn a_peer_of_the_namespace_is_admitted() {
        podstage_testkit::covers!("F-HST-12");
        assert_eq!(pidfd_verdict("Pid:\t41\nNSpid:\t41\n", OWN), Some(true));
    }

    #[test]
    fn a_peer_in_a_child_namespace_is_refused() {
        podstage_testkit::covers!("F-HST-12");
        assert_eq!(pidfd_verdict("Pid:\t57\nNSpid:\t57\t2\n", OWN), Some(false));
    }

    #[test]
    fn a_peer_that_exited_is_refused() {
        podstage_testkit::covers!("F-HST-12");
        assert_eq!(pidfd_verdict("Pid:\t-1\nNSpid:\t-1\n", OWN), Some(false));
    }

    #[test]
    fn a_streamer_outside_its_proc_namespace_leaves_it_to_the_pid() {
        podstage_testkit::covers!("F-HST-12");
        let nested = "Pid:\t40\nNSpid:\t40\t3\n";
        assert_eq!(pidfd_verdict("Pid:\t41\nNSpid:\t41\n", nested), None);
        assert_eq!(pidfd_verdict("no fields\n", OWN), None);
    }

    #[test]
    fn a_socket_pair_admits_this_process() {
        podstage_testkit::covers!("F-HST-12");
        let (a, _b) = UnixStream::pair().expect("socket pair");
        assert!(admitted(a.as_fd()));
        assert!(by_pid(a.as_fd()));
    }
}
