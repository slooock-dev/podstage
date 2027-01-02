//! `podstage open` as a process, against a running `podstage serve`.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use podstage_testkit::covers;

/// Every XDG folder below `root`, instance `dev`, and a `PATH` with no
/// program at all: no `systemd-run`, no `systemctl`, no desktop.
fn podstage(root: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_podstage"));
    cmd.args(args)
        .env_clear()
        .env("PATH", root.join("bin"))
        .env("HOME", root.join("home"))
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_DATA_HOME", root.join("data"))
        .env("XDG_RUNTIME_DIR", root.join("runtime"))
        .env("PODSTAGE_INSTANCE", "dev")
        .stdin(Stdio::null());
    cmd
}

/// Waits until the service answers on its socket.
fn answering(child: &mut Child, socket: &Path) {
    let deadline = podstage_testkit::wait::deadline();
    loop {
        if let Ok(mut s) = UnixStream::connect(socket) {
            let _ = s.write_all(
                b"GET /api/v1/hello HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
            );
            let mut out = String::new();
            if s.read_to_string(&mut out).is_ok() && out.starts_with("HTTP/1.1 200") {
                return;
            }
        }
        if let Ok(Some(status)) = child.try_wait() {
            panic!("serve ended early with {status}");
        }
        assert!(Instant::now() < deadline, "serve never answered");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn test_open_prints_the_url_without_a_desktop() {
    covers!("R-LOC-08");
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join("bin")).unwrap();
    let port = podstage_testkit::net::free_port();
    let config = root.join("config/podstage/podstage.toml");
    std::fs::create_dir_all(config.parent().unwrap()).unwrap();
    std::fs::write(&config, format!("schema = 1\n\n[web]\nport = {port}\n")).unwrap();

    let mut serve = podstage(root, &["serve"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    answering(&mut serve, &root.join("runtime/podstage-api-dev/api.sock"));

    let out = podstage(root, &["open", "--page", "setup"])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stderr}");
    assert!(stderr.contains("systemd-run is not installed"), "{stderr}");
    let url = stdout.trim();
    let prefix = format!("http://127.0.0.1:{port}/local?t=");
    assert!(url.starts_with(&prefix), "{url}");
    assert!(
        !stderr.contains(&url[prefix.len()..]),
        "the ticket is printed once"
    );

    // The address trades for a local session once.
    let target = &url[format!("http://127.0.0.1:{port}").len()..];
    let get = |target: &str| {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        write!(
            s,
            "GET {target} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
        let mut answer = String::new();
        s.read_to_string(&mut answer).unwrap();
        answer
    };
    let first = get(target);
    assert!(first.starts_with("HTTP/1.1 200"), "{first}");
    assert!(first.contains("content=\"0;url=/#setup\""), "{first}");
    assert!(first.contains("\r\nset-cookie: podstage_local="), "{first}");
    let second = get(target);
    assert!(second.starts_with("HTTP/1.1 200"), "{second}");
    assert!(!second.contains("set-cookie"), "{second}");

    // An unknown page is refused before anything runs.
    let bad = podstage(root, &["open", "--page", "nowhere"])
        .output()
        .unwrap();
    assert!(!bad.status.success());

    rustix::process::kill_process(
        rustix::process::Pid::from_raw(serve.id() as i32).unwrap(),
        rustix::process::Signal::TERM,
    )
    .unwrap();
    assert!(serve.wait().unwrap().success());
}

/// A copy started from another file than the one its unit names (a moved
/// or renamed AppImage) takes the unit over before it asks for the
/// service: the unit started nothing. `systemctl` is a script that logs.
#[test]
fn test_a_start_takes_over_the_unit_of_a_gone_launcher() {
    covers!("F-SVC-01", "F-SVC-02");
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let bin = root.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let log = root.join("systemctl.log");
    let systemctl = bin.join("systemctl");
    podstage_testkit::script(
        &systemctl,
        format!("#!/bin/sh\necho \"$*\" >> '{}'\nexit 0\n", log.display()),
    );
    let unit = root.join("home/.config/systemd/user/podstage-dev.service");
    std::fs::create_dir_all(unit.parent().unwrap()).unwrap();
    let r = root.display();
    std::fs::write(
        &unit,
        format!(
            "[Unit]\nDescription=podstage service\n\n[Service]\n\
             Environment=\"PODSTAGE_INSTANCE=dev\"\n\
             Environment=\"XDG_CONFIG_HOME={r}/config\"\n\
             Environment=\"XDG_DATA_HOME={r}/data\"\n\
             Environment=\"XDG_RUNTIME_DIR={r}/runtime\"\n\
             ExecStart=\"{r}/gone/podstage\" serve\n"
        ),
    )
    .unwrap();

    // No service answers: the start of the unit is asked, then the wait
    // ends. The takeover came first.
    let out = podstage(root, &["--tray"]).output().unwrap();
    assert!(!out.status.success());
    let text = std::fs::read_to_string(&unit).unwrap();
    let exe = std::fs::canonicalize(env!("CARGO_BIN_EXE_podstage")).unwrap();
    assert!(
        text.contains(&format!("ExecStart=\"{}\" serve\n", exe.display())),
        "{text}"
    );
    assert!(text.contains("KillMode=mixed\n"), "{text}");
    let calls = std::fs::read_to_string(&log).unwrap();
    let reload = calls.find("--user daemon-reload").expect(&calls);
    let start = calls
        .find("--user start podstage-dev.service")
        .expect(&calls);
    assert!(reload < start, "{calls}");
}
