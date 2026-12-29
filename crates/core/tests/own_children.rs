//! A reaping sweep beside the process's own spawns. A binary of its own:
//! a sweep reaps any child of its process.

use std::fs;
use std::process::Command;

use podstage_core::sys::{Reaper, SystemProcs, spawn_own};
use podstage_testkit::{covers, wait};

fn zombie(pid: u32) -> bool {
    fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
        stat.rsplit_once(')')
            .is_some_and(|(_, rest)| rest.trim_start().starts_with('Z'))
    })
}

#[test]
fn test_a_sweep_leaves_an_ended_child_to_the_wait_of_its_spawner() {
    covers!("F-LCH-05");
    let (mut child, own) = spawn_own(Command::new("/bin/sh").args(["-c", "exit 7"])).unwrap();
    wait::until("the child ends", || zombie(child.id()));
    let procs = SystemProcs::new();
    let mut reaper = Reaper::default();
    reaper.sweep(&procs);
    reaper.sweep(&procs);
    assert_eq!(child.wait().unwrap().code(), Some(7));
    drop(own);
}
