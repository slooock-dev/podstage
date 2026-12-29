//! Desktop processes that use a game's prefix (R-PLK-06): one case per
//! clause, and the ancestor walk over a command name in any bytes.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;

use podstage_core::prefix::desktop::{self, Via};
use podstage_testkit::covers;

use crate::support::*;

const RACER: &str = r#"
[[game]]
id = "demo-racer"
name = "Demo Racer"
kind = "proton"
target = "/srv/games/racer/racer.exe"
compat_tool = "GE-Proton9-20"
prefix_mode = "shared"
host_lock = "racer\\.exe --online"
"#;

const SESSION_NS: u64 = 4_026_532_900;
const INIT: u32 = 3000;

/// What the process table holds besides the process under test.
#[derive(Clone, Copy)]
enum Around {
    Nothing,
    /// A session of stream-a runs with its init at [`INIT`].
    Session,
}

struct Case {
    clause: &'static str,
    around: Around,
    /// Sets up pid 2001 in the world; the shared prefix is `s`.
    proc: fn(&Fix, &Path),
    want: Option<Via>,
}

fn env(f: &Fix, key: &str, value: &Path) {
    f.w.procs()
        .add_complete(2001, "wine64")
        .cmdline(["wine64", "C:\\game.exe"])
        .environ([(key, value.to_str().unwrap())]);
}

#[test]
fn test_desktop_hits_table() {
    covers!("R-PLK-06", "F-GAM-13", "T-PLK-06");
    let cases = [
        Case {
            clause: "the host_lock pattern over the stripped command line",
            around: Around::Nothing,
            proc: |f, _| {
                f.w.procs().add_complete(2001, "racer.exe").cmdline([
                    "/srv/games/racer/racer.exe",
                    "--online",
                    "",
                ]);
            },
            want: Some(Via::Pattern),
        },
        Case {
            clause: "a pattern that matches nothing",
            around: Around::Nothing,
            proc: |f, _| {
                f.w.procs()
                    .add_complete(2001, "racer.exe")
                    .cmdline(["/srv/games/racer/racer.exe", "--offline"]);
            },
            want: None,
        },
        Case {
            clause: "STEAM_COMPAT_DATA_PATH names the data folder",
            around: Around::Nothing,
            proc: |f, s| env(f, "STEAM_COMPAT_DATA_PATH", s),
            want: Some(Via::Prefix),
        },
        Case {
            clause: "WINEPREFIX names the pfx folder",
            around: Around::Nothing,
            proc: |f, s| env(f, "WINEPREFIX", &s.join("pfx")),
            want: Some(Via::Prefix),
        },
        Case {
            clause: "WINEPREFIX names the data folder, as umu-run takes it",
            around: Around::Nothing,
            proc: |f, s| env(f, "WINEPREFIX", s),
            want: Some(Via::Prefix),
        },
        Case {
            clause: "another spelling of the folder resolves to it",
            around: Around::Nothing,
            proc: |f, s| {
                let link = f.root().join("spelled");
                symlink(s.parent().unwrap(), &link).unwrap();
                env(f, "WINEPREFIX", &link.join("prefix/pfx"));
            },
            want: Some(Via::Prefix),
        },
        Case {
            clause: "another prefix is no use of this one",
            around: Around::Nothing,
            proc: |f, s| env(f, "WINEPREFIX", &s.with_file_name("other")),
            want: None,
        },
        Case {
            clause: "a process in a running session's pid namespace is the session's",
            around: Around::Session,
            proc: |f, s| {
                f.w.procs()
                    .add_complete(2001, "wine64")
                    .ns(SESSION_NS)
                    .environ([("WINEPREFIX", s.join("pfx").to_str().unwrap())]);
            },
            want: None,
        },
        Case {
            clause: "a descendant of a session's init is the session's",
            around: Around::Session,
            proc: |f, s| {
                f.w.procs()
                    .add_child(2001, INIT, "wine64")
                    .cmdline(["wine64"])
                    .environ([("WINEPREFIX", s.join("pfx").to_str().unwrap())]);
            },
            want: None,
        },
        Case {
            clause: "a process outside the session while one runs is the desktop's",
            around: Around::Session,
            proc: |f, s| env(f, "WINEPREFIX", &s.join("pfx")),
            want: Some(Via::Prefix),
        },
        Case {
            clause: "only what runs now: an ended process is no use",
            around: Around::Nothing,
            proc: |f, s| {
                env(f, "WINEPREFIX", &s.join("pfx"));
                f.w.procs().remove(2001);
            },
            want: None,
        },
    ];
    for case in cases {
        let f = fix(RACER);
        let s = f.s("demo-racer");
        fs::create_dir_all(s.join("pfx")).unwrap();
        if let Around::Session = case.around {
            f.session_runs("stream-a");
            f.w.run()
                .on(
                    "podman",
                    ["container", "inspect", "--format", "{{.State.Pid}}"],
                )
                .ok(&format!("{INIT}\n"));
            f.w.procs()
                .add_complete(INIT, "catatonit")
                .ns(SESSION_NS)
                .cmdline(["/run/podman-init"]);
        }
        (case.proc)(&f, &s);
        let game = f.game("demo-racer");
        let hits = desktop::hits(&f.ctx(), &[&game]);
        let got = hits.iter().find(|h| h.pid == 2001).map(|h| h.via);
        assert_eq!(got, case.want, "{}: {hits:?}", case.clause);
        if let Some(hit) = hits.first() {
            assert_eq!(hit.game.as_str(), "demo-racer");
            assert_eq!(hit.cmdline, hit.cmdline.trim(), "{}", case.clause);
        }
    }
}

#[test]
fn test_command_name_in_any_bytes_keeps_the_ancestor_walk() {
    covers!("T-PLK-07", "R-PLK-06");
    let f = fix(RACER);
    let s = f.s("demo-racer");
    fs::create_dir_all(s.join("pfx")).unwrap();
    let own = std::process::id();
    let pfx = s.join("pfx");
    let pfx = pfx.to_str().unwrap();
    // podstage runs below a launcher that runs in the prefix; its name is
    // no UTF-8 and holds the bytes a stat line splits at.
    f.w.procs().add_complete(own, "podstage").ppid(900);
    f.w.procs()
        .add_complete(900, "x")
        .name(b"\xff) S 1 (\xfe")
        .ppid(901)
        .environ([("WINEPREFIX", pfx)]);
    f.w.procs()
        .add_complete(901, "launcher")
        .ppid(1)
        .environ([("STEAM_COMPAT_DATA_PATH", s.to_str().unwrap())]);
    f.w.procs()
        .add_complete(902, "wine64")
        .environ([("WINEPREFIX", pfx)]);
    let game = f.game("demo-racer");
    let pids: Vec<u32> = desktop::hits(&f.ctx(), &[&game])
        .iter()
        .map(|h| h.pid)
        .collect();
    assert_eq!(pids, vec![902], "an ancestor counted as the desktop's");
    let users = desktop::users(&f.ctx(), std::slice::from_ref(&s));
    assert_eq!(users, vec![(s.clone(), 902)]);
}

#[test]
fn test_the_init_pid_of_the_listing_and_of_an_inspect_give_the_same_hits() {
    covers!("R-PLK-06");
    // podman's listing names the init's pid; without it one inspect asks.
    for listed in [true, false] {
        let f = fix(RACER);
        let s = f.s("demo-racer");
        fs::create_dir_all(s.join("pfx")).unwrap();
        let pid = if listed {
            format!("\"Pid\":{INIT},")
        } else {
            String::new()
        };
        let instance = f.ctx().paths.instance;
        // Longer than the fake podman's own rule, so it wins.
        let ps = ["ps", "-a", "--filter", "name=^podstage-session-"];
        f.w.run().on("podman", ps).ok(&format!(
            "[{{\"Id\":\"aaaaaaaaaaaa\",\"Names\":[\"podstage-session-stream-a\"],\
             \"State\":\"running\",{pid}\"Labels\":{{\"io.podstage.session\":\"stream-a\",\
             \"io.podstage.instance\":\"{instance}\"}}}}]"
        ));
        f.w.run()
            .on(
                "podman",
                ["container", "inspect", "--format", "{{.State.Pid}}"],
            )
            .ok(&format!("{INIT}\n"));
        f.w.procs()
            .add_complete(INIT, "catatonit")
            .ns(SESSION_NS)
            .cmdline(["/run/podman-init"]);
        let pfx = s.join("pfx");
        let pfx = pfx.to_str().unwrap();
        // In the session by its namespace, below its init, and outside.
        f.w.procs()
            .add_complete(2001, "wine64")
            .ns(SESSION_NS)
            .environ([("WINEPREFIX", pfx)]);
        f.w.procs()
            .add_child(2002, INIT, "wine64")
            .cmdline(["wine64"])
            .environ([("WINEPREFIX", pfx)]);
        let game = f.game("demo-racer");
        assert_eq!(desktop::hits(&f.ctx(), &[&game]), [], "listed {listed}");
        f.w.procs()
            .add_complete(2003, "wine64")
            .environ([("WINEPREFIX", pfx)]);
        let pids: Vec<u32> = desktop::hits(&f.ctx(), &[&game])
            .iter()
            .map(|h| h.pid)
            .collect();
        assert_eq!(pids, [2003], "listed {listed}");
        let inspected = f.w.run().calls().iter().any(|c| {
            c.display()
                .starts_with("podman container inspect --format {{.State.Pid}}")
        });
        assert_eq!(inspected, !listed);
    }
}
