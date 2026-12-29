//! SIGINT and SIGTERM while a command runs programs. The runner
//! puts each program it waits for into its own process group, which a
//! signal at the terminal does not reach: without this the build or the
//! start goes on after the command is gone. A program attached to the
//! terminal stays in this group and gets the signal itself; the command
//! waits for it and finishes its own steps.
//!
//! A command that ends its own way on a signal ([`Interrupt::defer`],
//! `session start --attach`) gets the first one: the programs it waits
//! for end, the process stays, and the command reads the signal from
//! [`Interrupt::caught`]. A second signal exits at once.
//!
//! When the watch ends the process, the programs end first, and the
//! command may see one fail and return before the watch exits:
//! [`Interrupt::status`] makes that return carry the signal's status too.

use std::fs;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};

use rustix::process::{Pid, Signal, kill_process, kill_process_group};
use signal_hook::consts::{SIGINT, SIGTERM};
use signal_hook::iterator::Signals;

/// What the command made of the signals so far; the command and the
/// watch share it.
#[derive(Debug, Default)]
pub struct Interrupt {
    deferred: AtomicBool,
    caught: AtomicI32,
    ending: AtomicI32,
}

impl Interrupt {
    /// From now on the command handles the first signal itself.
    pub fn defer(&self) {
        self.deferred.store(true, Ordering::SeqCst);
    }

    /// The signal the command took over, None before one came.
    pub fn caught(&self) -> Option<i32> {
        Some(self.caught.load(Ordering::SeqCst)).filter(|s| *s != 0)
    }

    /// The exit status of a command that returned `code`: `128 + signal`
    /// once the watch ends the process on a signal.
    pub fn status(&self, code: ExitCode) -> ExitCode {
        match self.ending.load(Ordering::SeqCst) {
            0 => code,
            signal => ExitCode::from(u8::try_from(128 + signal).unwrap_or(1)),
        }
    }

    /// What the watch does on `signal`: ends each of `groups` with `end`.
    /// An exit is recorded first: the command sees a program end only
    /// after that, so [`Interrupt::status`] holds when it returns.
    fn react(&self, signal: i32, groups: &[i32], alone: bool, mut end: impl FnMut(i32)) -> Then {
        let taken = self.take(signal);
        if !taken && alone {
            self.ending.store(signal, Ordering::SeqCst);
        }
        for &group in groups {
            end(group);
        }
        match (taken, alone) {
            (true, _) => Then::Follow,
            (false, true) => Then::Exit,
            (false, false) => Then::Wait,
        }
    }

    /// Takes `signal`: true when the command handles it, false when the
    /// process exits on it (no deferral, or one was taken already).
    pub fn take(&self, signal: i32) -> bool {
        self.deferred.load(Ordering::SeqCst)
            && self
                .caught
                .compare_exchange(0, signal, Ordering::SeqCst, Ordering::SeqCst)
                .is_ok()
    }
}

/// What is left of a signal once the programs in groups of their own ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Then {
    /// The command took it and ends its own way.
    Follow,
    /// The process exits.
    Exit,
    /// A program attached to the terminal is waited for.
    Wait,
}

/// Starts the watch; `interrupt` says whether the command takes a signal.
/// A failure leaves the default action of each signal.
pub fn watch(interrupt: Arc<Interrupt>) {
    let mut signals = match Signals::new([SIGINT, SIGTERM]) {
        Ok(signals) => signals,
        Err(e) => {
            log::warn!("signals are not watched: {e}");
            return;
        }
    };
    std::thread::spawn(move || {
        for signal in signals.forever() {
            let mut attached = Vec::new();
            let mut groups = Vec::new();
            for child in children(std::process::id()) {
                match child {
                    // A group of its own in this session: a program the
                    // runner waits for. A detached one (`spawn_detached`)
                    // leads a session of its own and lives on.
                    Child {
                        pid,
                        group,
                        session,
                    } if group == pid => {
                        if session != pid {
                            groups.push(pid);
                        }
                    }
                    Child { pid, .. } => attached.push(pid),
                }
            }
            match interrupt.react(signal, &groups, attached.is_empty(), end_group) {
                Then::Follow => continue,
                Then::Exit => std::process::exit(128 + signal),
                Then::Wait => {}
            }
            if signal != SIGINT {
                for pid in attached {
                    send(pid, Signal::TERM);
                }
            }
        }
    });
}

fn end_group(pid: i32) {
    if let Some(pid) = Pid::from_raw(pid) {
        let _ = kill_process_group(pid, Signal::KILL);
    }
}

fn send(pid: i32, signal: Signal) {
    if let Some(pid) = Pid::from_raw(pid) {
        let _ = kill_process(pid, signal);
    }
}

#[derive(Debug, PartialEq)]
struct Child {
    pid: i32,
    group: i32,
    session: i32,
}

/// The processes whose parent is `parent`, ended ones left out.
fn children(parent: u32) -> Vec<Child> {
    let Ok(entries) = fs::read_dir("/proc") else {
        return Vec::new();
    };
    entries
        .filter_map(|e| e.ok()?.file_name().to_str()?.parse::<i32>().ok())
        .filter_map(|pid| {
            let stat = fs::read(format!("/proc/{pid}/stat")).ok()?;
            child(pid, &String::from_utf8_lossy(&stat), parent)
        })
        .collect()
}

/// `stat` is `pid (name) state ppid pgrp session ...`; the name may hold
/// blanks and parentheses, so the fields start after the last `)`.
fn child(pid: i32, stat: &str, parent: u32) -> Option<Child> {
    let mut fields = stat.rsplit_once(')')?.1.split_whitespace();
    let state = fields.next()?;
    let ppid: u32 = fields.next()?.parse().ok()?;
    let group = fields.next()?.parse().ok()?;
    let session = fields.next()?.parse().ok()?;
    (ppid == parent && state != "Z").then_some(Child {
        pid,
        group,
        session,
    })
}

#[cfg(test)]
mod tests {
    use super::{Child, Interrupt, Then, child};
    use podstage_testkit::covers;
    use std::process::ExitCode;

    #[test]
    fn test_a_deferred_command_takes_the_first_signal_only() {
        covers!("F-CLI-21a");
        let plain = Interrupt::default();
        assert!(!plain.take(2), "without a deferral the process exits");
        assert_eq!(plain.caught(), None);
        let attached = Interrupt::default();
        attached.defer();
        assert!(attached.take(2));
        assert_eq!(attached.caught(), Some(2));
        // The second signal, during the command's own stop, exits.
        assert!(!attached.take(15));
        assert_eq!(attached.caught(), Some(2));
    }

    #[test]
    fn test_a_command_that_returns_while_the_watch_ends_it_keeps_the_signal_status() {
        covers!("F-CLI-05");
        let interrupt = Interrupt::default();
        assert_eq!(interrupt.status(ExitCode::FAILURE), ExitCode::FAILURE);
        // The command may return as soon as a group ends.
        let mut returned = Vec::new();
        let then = interrupt.react(2, &[7, 8], true, |_| {
            returned.push(interrupt.status(ExitCode::FAILURE));
        });
        assert_eq!(returned, [ExitCode::from(130); 2]);
        assert_eq!(then, Then::Exit);
        // A signal the command takes, or one an attached program gets
        // too, leaves the command's own status.
        let deferred = Interrupt::default();
        deferred.defer();
        assert_eq!(deferred.react(2, &[], true, |_| {}), Then::Follow);
        let attached = Interrupt::default();
        assert_eq!(attached.react(2, &[], false, |_| {}), Then::Wait);
        for kept in [deferred, attached] {
            assert_eq!(kept.status(ExitCode::FAILURE), ExitCode::FAILURE);
        }
    }

    #[test]
    fn test_stat_names_with_blanks_and_parentheses() {
        covers!("F-CLI-05");
        let stat = "7 (a b) c) S 5 7 3 0";
        assert_eq!(
            child(7, stat, 5),
            Some(Child {
                pid: 7,
                group: 7,
                session: 3
            })
        );
        assert_eq!(child(7, stat, 6), None);
        assert_eq!(child(7, "7 (x) Z 5 7 3 0", 5), None);
    }
}
