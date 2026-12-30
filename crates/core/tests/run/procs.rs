//! `/proc` as `SystemProcs` reads it: stat lines, gone and unknown, the
//! machine's name.

use std::fs;
use std::os::unix::fs::symlink;

use podstage_core::sys::{ProcRead, ProcStat, Procs, SystemProcs};
use podstage_testkit::covers;

/// A stat line for `comm` with state `R`, parent 77, process group 4242,
/// session 4343 and start time 987654.
fn stat_line(pid: u32, comm: &[u8]) -> Vec<u8> {
    let mut line = format!("{pid} (").into_bytes();
    line.extend_from_slice(comm);
    line.extend_from_slice(
        b") R 77 4242 4343 0 -1 4194560 0 0 0 0 0 0 0 0 20 0 1 0 987654 1000 10\n",
    );
    line
}

#[test]
fn test_stat_fields_after_a_command_name_in_any_bytes() {
    covers!("T-PLK-07");
    let root = tempfile::tempdir().unwrap();
    let names: [&[u8]; 4] = [
        b"plain",
        b"two words",
        b"x) S 1 2 3 (y",
        b"\xff\xfe) Z 9 (\x01",
    ];
    for (i, comm) in names.iter().enumerate() {
        let pid = 4000 + i as u32;
        fs::create_dir(root.path().join(pid.to_string())).unwrap();
        fs::write(
            root.path().join(format!("{pid}/stat")),
            stat_line(pid, comm),
        )
        .unwrap();
        let procs = SystemProcs::at(root.path());
        let want = ProcStat {
            name: comm.to_vec(),
            state: b'R',
            ppid: 77,
            group: 4242,
            session: 4343,
            start_time: 987654,
        };
        assert_eq!(procs.stat(pid), ProcRead::Found(want), "{comm:?}");
        assert_eq!(procs.ppid(pid), ProcRead::Found(77));
        assert_eq!(procs.start_time(pid), ProcRead::Found(987654));
    }
}

#[test]
fn test_procs_tell_gone_from_unknown() {
    let root = tempfile::tempdir().unwrap();
    let r = root.path();
    fs::create_dir_all(r.join("1/stat")).unwrap(); // unreadable as a file
    fs::create_dir_all(r.join("3/ns")).unwrap();
    fs::create_dir_all(r.join("self")).unwrap();
    fs::write(r.join("3/stat"), b"3 (short) S 1\n").unwrap();
    fs::write(r.join("3/cmdline"), b"steam\0\0-bigpicture\0").unwrap();
    fs::write(r.join("3/environ"), b"HOME=/h\0A=b=c\0junk\0").unwrap();
    fs::write(r.join("3/status"), b"Name:\tx\nNSpid:\t3\t7\n").unwrap();
    symlink("pid:[4026531836]", r.join("3/ns/pid")).unwrap();
    let procs = SystemProcs::at(r);

    assert_eq!(procs.pids().unwrap(), vec![1, 3]);
    assert_eq!(procs.stat(1), ProcRead::Unknown);
    assert_eq!(procs.stat(2), ProcRead::Gone);
    assert_eq!(procs.stat(3), ProcRead::Unknown); // too few fields
    assert_eq!(procs.cmdline(2), ProcRead::Gone);
    assert_eq!(
        procs.cmdline(3),
        ProcRead::Found(vec![b"steam".to_vec(), Vec::new(), b"-bigpicture".to_vec()])
    );
    assert_eq!(
        procs.environ(3),
        ProcRead::Found(vec![
            (b"HOME".to_vec(), b"/h".to_vec()),
            (b"A".to_vec(), b"b=c".to_vec())
        ])
    );
    assert_eq!(procs.environ(1), ProcRead::Gone);
    assert_eq!(procs.pid_ns(3), ProcRead::Found(4026531836));
    assert_eq!(procs.pid_ns(2), ProcRead::Gone);
    assert_eq!(procs.inner_pid(3), ProcRead::Found(7));
    assert_eq!(procs.inner_pid(2), ProcRead::Gone);
    // The owner of the folder, which this test created.
    assert_eq!(procs.uid(3), ProcRead::Found(procs.own_uid()));
    assert_eq!(procs.uid(2), ProcRead::Gone);
}

#[test]
fn test_procs_read_this_process() {
    let procs = SystemProcs::new();
    let me = std::process::id();
    assert!(procs.pids().unwrap().contains(&me));
    // The state is the main thread's: it sleeps while the tests run in
    // other threads, and waits uninterruptibly while one of them forks.
    match procs.stat(me) {
        ProcRead::Found(s) => assert!(
            s.ppid > 0 && s.start_time > 0 && matches!(s.state, b'R' | b'S' | b'D'),
            "{s:?}"
        ),
        other => panic!("{other:?}"),
    }
    assert!(matches!(procs.cmdline(me), ProcRead::Found(args) if !args.is_empty()));
    assert!(matches!(procs.environ(me), ProcRead::Found(_)));
    assert!(matches!(procs.pid_ns(me), ProcRead::Found(_)));
    assert!(matches!(procs.inner_pid(me), ProcRead::Found(_)));
}

#[test]
fn test_procs_read_the_machines_name() {
    covers!("F-CFG-01");
    let root = tempfile::tempdir().unwrap();
    let procs = SystemProcs::at(root.path());
    assert_eq!(procs.hostname(), "");
    fs::create_dir_all(root.path().join("sys/kernel")).unwrap();
    fs::write(root.path().join("sys/kernel/hostname"), "living-room\n").unwrap();
    assert_eq!(procs.hostname(), "living-room\n");
}
