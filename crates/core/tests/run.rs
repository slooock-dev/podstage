//! The context a core call runs in: paths, the runner for external
//! programs, `/proc`, the error type and the catalog lookup.

use std::collections::HashMap;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use podstage_core::error::Error;
use podstage_core::i18n::tr;
use podstage_core::paths::Paths;
use podstage_core::run::{Cmd, Outcome, Runner, SystemRunner};
use podstage_core::sys::{ProcRead, ProcStat, Procs, SystemProcs};
use podstage_proto::codes::ErrorExtra;
use podstage_proto::{ApiError, Code, Sid};
use podstage_testkit::covers;

// `Runner::run_lines`; a file of its own keeps this one under 600 lines.
#[path = "run/lines.rs"]
mod lines;

fn sid(name: &str) -> Sid {
    Sid::parse(name).unwrap()
}

fn sh(script: &str) -> Cmd {
    Cmd::new("sh").args(["-c", script, "sh"])
}

// ---- runner ----------------------------------------------------------------

/// Waits for `path` to hold a pid: a loaded machine may take long to
/// fork.
fn read_pid(path: &Path) -> u32 {
    let deadline = podstage_testkit::wait::deadline();
    loop {
        if let Some(pid) = fs::read_to_string(path)
            .ok()
            .and_then(|s| s.trim().parse().ok())
        {
            return pid;
        }
        assert!(Instant::now() < deadline, "no pid in {}", path.display());
        thread::sleep(Duration::from_millis(10));
    }
}

/// The peak resident size of this process in KiB.
fn peak_kib() -> u64 {
    let status = fs::read_to_string("/proc/self/status").unwrap();
    let line = status.lines().find(|l| l.starts_with("VmHWM:")).unwrap();
    line.split_whitespace().nth(1).unwrap().parse().unwrap()
}

#[test]
fn test_timeout_is_no_answer() {
    covers!("R-RUN-05");
    let dir = tempfile::tempdir().unwrap();
    let pid_file = dir.path().join("grandchild");
    // The pid file goes through a rename, so a read never sees half of it.
    // The grandchild outlives the wait for its end below: only the group
    // kill ends it in time.
    let orphan = 2 * podstage_testkit::wait::LIVENESS.as_secs();
    let cmd = sh(&format!(
        "sleep {orphan} & echo $! > \"$1.tmp\" && mv \"$1.tmp\" \"$1\"; sleep 30"
    ))
    .arg(&pid_file)
    .timeout(Duration::from_secs(2));
    let t = Instant::now();
    let run = thread::spawn(move || SystemRunner.run(&cmd));
    let pid = read_pid(&pid_file);
    assert_eq!(run.join().unwrap(), Outcome::NoAnswer);
    assert!(t.elapsed() < Duration::from_secs(10), "{:?}", t.elapsed());

    // The whole process group went with it: the grandchild is dead.
    let procs = SystemProcs::new();
    let deadline = podstage_testkit::wait::deadline();
    loop {
        match procs.stat(pid) {
            ProcRead::Gone => break,
            ProcRead::Found(s) if matches!(s.state, b'Z' | b'X') => break,
            other => {
                assert!(Instant::now() < deadline, "grandchild lives: {other:?}");
                thread::sleep(Duration::from_millis(20));
            }
        }
    }

    // A child that closes its output and lingers is no answer either.
    let cmd = sh("exec >/dev/null 2>&1; sleep 30").timeout(Duration::from_millis(300));
    assert_eq!(SystemRunner.run(&cmd), Outcome::NoAnswer);
}

#[test]
fn test_a_flooding_child_ends_at_its_timeout_with_bounded_memory() {
    // The pipe never runs empty against `cat /dev/zero`: only a loop that
    // goes back to its deadline check after each read ends here.
    let before = peak_kib();
    let cmd = sh("cat /dev/zero").timeout(Duration::from_millis(300));
    let t = Instant::now();
    assert_eq!(SystemRunner.run(&cmd), Outcome::NoAnswer);
    assert!(
        t.elapsed() < Duration::from_millis(1500),
        "{:?}",
        t.elapsed()
    );
    // At most the 8 MiB cap is kept (twice that in Vec capacity); without
    // the cap 300 ms of /dev/zero is gigabytes.
    let grown = peak_kib().saturating_sub(before);
    assert!(grown < 128 * 1024, "peak grew by {grown} KiB");
}

#[test]
fn test_output_past_the_cap_is_cut_and_marked() {
    let script = "head -c 100000 /dev/zero | tr '\\0' a; echo warn >&2";
    match SystemRunner.run(&sh(script).max_output(1000)) {
        Outcome::Ran {
            status: 0,
            out,
            err,
            truncated: true,
        } => {
            assert_eq!(out, "a".repeat(1000));
            assert_eq!(err, "warn\n");
        }
        other => panic!("{other:?}"),
    }
    // Output of exactly the cap is whole, and stderr is cut alone too.
    match SystemRunner.run(&sh("printf abcd; printf efgh >&2").max_output(4)) {
        Outcome::Ran {
            out,
            err,
            truncated,
            ..
        } => assert_eq!(
            (out.as_str(), err.as_str(), truncated),
            ("abcd", "efgh", false)
        ),
        other => panic!("{other:?}"),
    }
    match SystemRunner.run(&sh("printf abcd; printf efghi >&2").max_output(4)) {
        Outcome::Ran {
            out,
            err,
            truncated,
            ..
        } => assert_eq!(
            (out.as_str(), err.as_str(), truncated),
            ("abcd", "efgh", true)
        ),
        other => panic!("{other:?}"),
    }
    // A flood past the cap is read to its end: the program is not blocked.
    let cmd = sh("head -c 50000000 /dev/zero").max_output(1 << 20);
    match SystemRunner.run(&cmd) {
        Outcome::Ran {
            status: 0,
            out,
            truncated: true,
            ..
        } => assert_eq!(out.len(), 1 << 20),
        other => panic!("{other:?}"),
    }
}

#[test]
fn test_missing_program_is_not_found() {
    covers!("R-RUN-05");
    for program in [
        "podstage-test-no-such-program",
        "/nonexistent/podstage/prog",
    ] {
        assert_eq!(SystemRunner.run(&Cmd::new(program)), Outcome::NotFound);
        let err = SystemRunner.spawn_detached(&Cmd::new(program)).unwrap_err();
        assert_eq!(err.code, Code::NotFound, "{program}");
    }
    // A program that exits 127 ran: its status is no "not found".
    match SystemRunner.run(&sh("exit 127")) {
        Outcome::Ran { status, .. } => assert_eq!(status, 127),
        other => panic!("{other:?}"),
    }
}

/// `run_started` hands out the start's error: a busy executable (ETXTBSY,
/// a write descriptor of it open somewhere) is told from one that does not
/// run, which `run` answers `NoAnswer` alike.
#[test]
fn test_run_started_reports_the_start_error() {
    covers!("R-RUN-05", "F-UPD-02");
    let dir = tempfile::tempdir().unwrap();
    let prog = dir.path().join("prog");
    podstage_testkit::script(&prog, "#!/bin/sh\necho ran\n");
    let held = fs::OpenOptions::new().write(true).open(&prog).unwrap();
    let busy = SystemRunner.run_started(&Cmd::new(&prog)).unwrap_err();
    assert_eq!(busy.kind(), io::ErrorKind::ExecutableFileBusy, "{busy}");
    assert_eq!(SystemRunner.run(&Cmd::new(&prog)), Outcome::NoAnswer);
    drop(held);
    // A child another test thread forked meanwhile holds a copy of the
    // descriptor until its exec: the race `run_started` exists for.
    let ran = (0..100).find_map(|_| match SystemRunner.run_started(&Cmd::new(&prog)) {
        Err(e) if e.kind() == io::ErrorKind::ExecutableFileBusy => {
            thread::sleep(Duration::from_millis(20));
            None
        }
        other => Some(other.unwrap()),
    });
    match ran {
        Some(Outcome::Ran { status, out, .. }) => assert_eq!((status, out.as_str()), (0, "ran\n")),
        other => panic!("{other:?}"),
    }
    let missing = SystemRunner.run_started(&Cmd::new("/nonexistent/podstage/prog"));
    assert_eq!(missing.unwrap_err().kind(), io::ErrorKind::NotFound);
}

#[test]
fn test_run_passes_arguments_environment_and_input() {
    let cmd = sh("printf '%s|%s|' \"$1\" \"$PODSTAGE_TEST_VALUE\"; cat; echo warn >&2; exit 3")
        .arg("two words")
        .env("PODSTAGE_TEST_VALUE", "stream-a")
        .stdin("input");
    assert_eq!(
        SystemRunner.run(&cmd),
        Outcome::Ran {
            status: 3,
            out: "two words|stream-a|input".into(),
            err: "warn\n".into(),
            truncated: false,
        }
    );

    // Without input stdin is empty, never the caller's terminal.
    match SystemRunner.run(&sh("cat")) {
        Outcome::Ran { status: 0, out, .. } => assert_eq!(out, ""),
        other => panic!("{other:?}"),
    }

    // More than a pipe buffer each way at once does not stall.
    let big = "x".repeat(1 << 20);
    match SystemRunner.run(&sh("cat; head -c 300000 /dev/zero >&2").stdin(big.clone())) {
        Outcome::Ran {
            status: 0,
            out,
            err,
            truncated: false,
        } => {
            assert_eq!(out.len(), big.len());
            assert_eq!(err.len(), 300_000);
        }
        other => panic!("{other:?}"),
    }

    // A signal death is a status, shell style.
    match SystemRunner.run(&sh("kill -TERM $$")) {
        Outcome::Ran { status, .. } => assert_eq!(status, 128 + 15),
        other => panic!("{other:?}"),
    }
}

#[test]
fn test_spawn_detached_runs_in_its_own_session() {
    let dir = tempfile::tempdir().unwrap();
    let pid_file = dir.path().join("pid");
    // `exec` keeps the pid; the child lives until it is killed below, so
    // it outlives the read of its stat however slow the machine is.
    let cmd = sh("echo $$ > \"$1.tmp\" && mv \"$1.tmp\" \"$1\"; exec sleep 30").arg(&pid_file);
    let pid = SystemRunner.spawn_detached(&cmd).unwrap();
    assert_eq!(read_pid(&pid_file), pid);
    // Field 6 of stat, the session id, is its own pid after setsid.
    let stat = fs::read(format!("/proc/{pid}/stat"));
    let _ = Command::new("kill").arg(pid.to_string()).status();
    let stat = stat.unwrap();
    let close = stat.iter().rposition(|b| *b == b')').unwrap();
    let fields: Vec<&str> = std::str::from_utf8(&stat[close + 1..])
        .unwrap()
        .split_whitespace()
        .collect();
    assert_eq!(fields[3], pid.to_string());
}

// ---- paths -----------------------------------------------------------------

#[test]
fn test_instance_suffixes_every_name() {
    let root = Path::new("/scratch");
    let mut paths = Paths::under(root);
    let a = sid("stream-a");
    let rt = root.join("runtime");
    assert_eq!(paths.instance, "");
    assert_eq!(paths.container_name(&a), "podstage-session-stream-a");
    assert_eq!(
        paths.container_name(&Sid::RUNTIME),
        "podstage-session-_runtime"
    );
    assert_eq!(paths.network_name(), "podstage-lan");
    assert_eq!(paths.unit_name(), "podstage.service");
    assert_eq!(paths.desktop_entry_name(), "podstage.desktop");
    assert_eq!(paths.api_socket(), rt.join("podstage-api/api.sock"));
    assert_eq!(paths.share_dir(&a), rt.join("podstage-sessions/stream-a"));

    paths.instance = "dev".into();
    assert_eq!(paths.container_name(&a), "podstage-session-stream-a-dev");
    assert_eq!(
        paths.container_name(&Sid::RUNTIME),
        "podstage-session-_runtime-dev"
    );
    assert_eq!(paths.network_name(), "podstage-lan-dev");
    assert_eq!(paths.unit_name(), "podstage-dev.service");
    assert_eq!(paths.desktop_entry_name(), "podstage-dev.desktop");
    assert_eq!(paths.api_socket(), rt.join("podstage-api-dev/api.sock"));
    assert_eq!(
        paths.share_dir(&a),
        rt.join("podstage-sessions-dev/stream-a")
    );
}

#[test]
fn test_socket_and_share_dirs_are_outside_the_old_share_folder() {
    let a = sid("stream-a");
    for instance in ["", "dev"] {
        let mut paths = Paths::under(Path::new("/scratch"));
        paths.instance = instance.into();
        // 0.10 binds this folder writable into its container.
        let old = paths.runtime_dir.clone().unwrap().join("podstage");
        assert!(!paths.api_socket().starts_with(&old));
        assert!(!paths.share_dir(&a).starts_with(&old));

        // Without a runtime dir: under state/, not 0.10's fallback.
        paths.runtime_dir = None;
        let old = paths.data_dir.join("runtime").join("podstage");
        let state = paths.state_dir();
        assert!(paths.api_socket().starts_with(&state), "{instance}");
        assert!(paths.share_dir(&a).starts_with(&state), "{instance}");
        assert!(!paths.api_socket().starts_with(&old));
        assert!(!paths.share_dir(&a).starts_with(&old));
        assert_ne!(paths.share_dir(&a), paths.session_dir(&a));
    }
}

fn vars(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> {
    let map: HashMap<String, OsString> = pairs
        .iter()
        .map(|(k, v)| (k.to_string(), OsString::from(v)))
        .collect();
    move |k| map.get(k).cloned()
}

#[test]
fn test_paths_resolve_from_the_xdg_variables() {
    covers!("F-CFG-11");
    let p = Paths::from_vars(vars(&[
        ("HOME", "/home/player"),
        ("XDG_CONFIG_HOME", "/cfg"),
        ("XDG_DATA_HOME", "/data"),
        ("XDG_RUNTIME_DIR", "/run/user/1000"),
        ("PODSTAGE_INSTANCE", "dev"),
        ("PODSTAGE_GPU_VENDOR", " NVIDIA "),
    ]))
    .unwrap();
    assert_eq!(p.config_dir, PathBuf::from("/cfg/podstage"));
    assert_eq!(p.data_dir, PathBuf::from("/data/podstage"));
    assert_eq!(p.runtime_dir, Some(PathBuf::from("/run/user/1000")));
    assert_eq!(p.instance, "dev");
    assert_eq!(p.gpu_vendor_override.as_deref(), Some("nvidia"));
    assert_eq!(p.home, Some(PathBuf::from("/home/player")));

    // Unset, empty or relative XDG values fall back to HOME.
    for xdg in ["", "relative/dir"] {
        let p = Paths::from_vars(vars(&[
            ("HOME", "/home/player"),
            ("XDG_CONFIG_HOME", xdg),
            ("XDG_DATA_HOME", xdg),
            ("XDG_RUNTIME_DIR", xdg),
            ("PODSTAGE_GPU_VENDOR", ""),
        ]))
        .unwrap();
        assert_eq!(p.config_dir, PathBuf::from("/home/player/.config/podstage"));
        assert_eq!(
            p.data_dir,
            PathBuf::from("/home/player/.local/share/podstage")
        );
        assert_eq!(p.runtime_dir, None);
        assert_eq!(p.instance, "");
        assert_eq!(p.gpu_vendor_override, None);
    }

    let long = "a".repeat(33);
    for bad in ["Dev", "dev_1", "-dev", "dev/x", long.as_str()] {
        let err =
            Paths::from_vars(vars(&[("HOME", "/h"), ("PODSTAGE_INSTANCE", bad)])).unwrap_err();
        assert_eq!(err.code, Code::Invalid, "{bad}");
    }
    // No HOME, or an empty or relative one, is no home directory.
    for home in [None, Some(""), Some("home/player")] {
        let pairs: Vec<_> = home.map(|h| ("HOME", h)).into_iter().collect();
        let err = Paths::from_vars(vars(&pairs)).unwrap_err();
        assert_eq!(err.code, Code::Invalid, "{home:?}");
        assert!(err.detail.contains("no home directory"), "{}", err.detail);
    }
    // XDG values that are set do not need it.
    let p = Paths::from_vars(vars(&[
        ("HOME", "home/player"),
        ("XDG_CONFIG_HOME", "/cfg"),
        ("XDG_DATA_HOME", "/data"),
    ]))
    .unwrap();
    assert_eq!(p.data_dir, PathBuf::from("/data/podstage"));
    // A relative HOME is no home: `~` in the config then cannot expand.
    assert_eq!(p.home, None);

    // The files and folders that hold data keep the 0.10 layout.
    let p = Paths::under(Path::new("/scratch"));
    let d = PathBuf::from("/scratch/data");
    assert_eq!(p.data_dir, d);
    assert_eq!(p.home, Some(PathBuf::from("/scratch/home")));
    assert_eq!(
        p.config_file(),
        PathBuf::from("/scratch/config/podstage.toml")
    );
    assert_eq!(
        p.old_config_file(),
        PathBuf::from("/scratch/config/config.toml")
    );
    assert_eq!(p.overlays_dir(), d.join("overlays"));
    assert_eq!(p.saves_dir(), d.join("saves"));
    assert_eq!(p.games_dir(), d.join("games"));
    assert_eq!(p.own_dir(), d.join("own"));
    assert_eq!(p.locks_dir(), d.join("locks"));
    assert_eq!(p.art_dir(), d.join("art"));
    assert_eq!(p.state_dir(), d.join("state"));
    assert_eq!(
        p.session_dir(&sid("stream-a")),
        d.join("state/sessions/stream-a")
    );
}

// ---- /proc -----------------------------------------------------------------

/// A stat line for `comm` with state `R`, parent 77 and start time 987654.
fn stat_line(pid: u32, comm: &[u8]) -> Vec<u8> {
    let mut line = format!("{pid} (").into_bytes();
    line.extend_from_slice(comm);
    line.extend_from_slice(
        b") R 77 4242 4242 0 -1 4194560 0 0 0 0 0 0 0 0 20 0 1 0 987654 1000 10\n",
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

// ---- errors and the catalog ------------------------------------------------

#[test]
fn test_error_carries_code_detail_and_extras() {
    let err = Error::new(Code::Busy, "held elsewhere")
        .with("lock", "sandbox")
        .with("sandbox", "stream-a");
    assert_eq!(err.to_string(), "busy: held elsewhere");
    assert_eq!(err.extra["lock"], "sandbox");
    assert_eq!(err.extra["sandbox"], "stream-a");
    let api: ApiError = err.clone().into();
    assert_eq!(api.code, Code::Busy);
    assert_eq!(api.detail, "held elsewhere");
    // `lock` and `sandbox` are core-side diagnostics, no contract keys.
    assert_eq!(api.blockers, None);
    assert_eq!(api.extra, ErrorExtra::default());
}

#[test]
fn test_tr_looks_up_german_and_fills_placeholders() {
    assert_eq!(tr("de", "busy", &[]), "beschäftigt");
    assert_eq!(tr("en", "busy", &[]), "busy");
    assert_eq!(
        tr("de", "'{name}' removed.", &[("name", "stream-a")]),
        "'stream-a' entfernt."
    );
    assert_eq!(
        tr("en", "'{name}' removed.", &[("name", "{name}")]),
        "'{name}' removed."
    );
    // A missing entry returns the key, placeholders filled.
    let key = String::from("No entry for {name}");
    assert_eq!(tr("de", &key, &[("name", "x")]), "No entry for x");
    assert_eq!(podstage_core::tr_key!("busy"), "busy");
}

#[test]
fn test_the_catalog_is_embedded_from_the_repository_root() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../i18n/de.toml");
    let table: toml::Table = fs::read_to_string(path).unwrap().parse().unwrap();
    assert!(table.len() > 500);
    for (key, value) in &table {
        let value = value.as_str().unwrap();
        if !key.contains('{') {
            assert_eq!(tr("de", key, &[]), value, "{key}");
        }
    }
}
