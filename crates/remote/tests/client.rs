//! What the client keeps and finds: its arguments, `client.json`, the
//! player beside it, the hosts on the network and the transport's rules.

mod support;

use std::os::unix::fs::PermissionsExt;

use podstage_client::{ClientError, normalize_host};
use podstage_remote::args::{self, Command, Missing, Start, StartMode};
use podstage_remote::state::{ClientState, Pointer};
use podstage_remote::{discover, play};
use podstage_testkit::covers;
use serde_json::json;
use support::*;

#[test]
fn test_find_play_beside_the_binary_then_path() {
    covers!("F-RMT-01", "R-CLT-05");
    let dir = tempfile::tempdir().expect("tempdir");
    let (beside, listed) = (dir.path().join("a"), dir.path().join("b"));
    for d in [&beside, &listed] {
        std::fs::create_dir_all(d).expect("folder");
    }
    let put = |d: &std::path::Path, mode| {
        let p = d.join("podstage-play");
        std::fs::write(&p, "").expect("file");
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(mode)).expect("mode");
        p
    };
    let path = std::env::join_paths([&listed]).expect("path");
    assert_eq!(play::find(Some(&beside), Some(&path)), None);
    let second = put(&listed, 0o755);
    assert_eq!(play::find(Some(&beside), Some(&path)), Some(second.clone()));
    put(&beside, 0o644);
    assert_eq!(
        play::find(Some(&beside), Some(&path)),
        Some(second),
        "a file that does not run is not it"
    );
    let first = put(&beside, 0o755);
    assert_eq!(play::find(Some(&beside), Some(&path)), Some(first));
}

#[test]
fn test_unreadable_client_json_loads_as_defaults() {
    covers!("R-CLT-02");
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("podstage-client/client.json");
    assert_eq!(ClientState::load(&path), ClientState::default());
    std::fs::create_dir_all(path.parent().expect("parent")).expect("folder");
    for bad in ["{", "[1]", "\u{0}"] {
        std::fs::write(&path, bad).expect("write");
        assert_eq!(ClientState::load(&path), ClientState::default(), "{bad:?}");
    }
    std::fs::write(
        &path,
        json!({"host": "http://192.168.1.50:47800", "token": 5}).to_string(),
    )
    .expect("write");
    assert_eq!(
        ClientState::load(&path),
        ClientState::default(),
        "a field of the wrong type gives the defaults, as in 0.10"
    );
}

#[test]
fn test_state_is_saved_private_and_reads_back() {
    covers!("R-CLT-02");
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("podstage-client/client.json");
    let mut state = ClientState {
        host: "http://192.168.1.50:47800".to_owned(),
        token: "secret-token".to_owned(),
        device: "steamdeck".to_owned(),
        ..ClientState::default()
    };
    state
        .pointer
        .insert("stream-a".to_owned(), Pointer::Desktop);
    state.save(&path).expect("save");
    let mode = |p: &std::path::Path| std::fs::metadata(p).expect("stat").permissions().mode();
    assert_eq!(mode(&path) & 0o777, 0o600);
    assert_eq!(mode(path.parent().expect("parent")) & 0o777, 0o700);
    assert_eq!(ClientState::load(&path), state);
    assert_eq!(state.pointer_of("stream-b"), Pointer::Game);
    assert!(!format!("{state:?}").contains("secret-token"));
}

#[test]
fn test_arguments_need_no_display() {
    covers!("F-CLT-01");
    let parse = |a: &[&str]| args::parse(&a.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>());
    assert_eq!(parse(&["--version"]), Ok(Command::Version));
    assert_eq!(parse(&["--help"]), Ok(Command::Help));
    assert_eq!(
        parse(&["--host", "192.168.1.50", "--code", "ABC234"]),
        Ok(Command::Run {
            host: "192.168.1.50".to_owned(),
            code: "ABC234".to_owned()
        })
    );
    assert!(parse(&["--bogus"]).is_err());
    assert!(parse(&["--host"]).is_err());
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_podstage-remote"))
        .arg("--version")
        .env_clear()
        .output()
        .expect("run");
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        format!("podstage-remote {}\n", env!("CARGO_PKG_VERSION"))
    );
}

#[test]
fn test_prefill_ignored_when_signed_in() {
    covers!("F-CLT-01", "F-CLT-02");
    let name = "/home/x/podstage-client_192.168.1.50_47800_ABC234.AppImage";
    let fresh = ClientState::default();
    let (host, code) = args::prefill(&fresh, "", "", name);
    assert_eq!(
        (host.as_str(), code.as_str()),
        ("192.168.1.50:47800", "ABC234")
    );
    let signed = ClientState {
        host: "http://192.168.1.50:47800".to_owned(),
        token: "t".to_owned(),
        ..ClientState::default()
    };
    assert_eq!(
        args::prefill(&signed, "", "", name),
        (String::new(), String::new())
    );
    let elsewhere = ClientState {
        host: "http://podstage:47800".to_owned(),
        ..signed.clone()
    };
    assert_eq!(args::prefill(&elsewhere, "", "", name).1, "ABC234");
    let set_up = Start {
        has_player: true,
        placed: true,
        ..Start::default()
    };
    assert_eq!(args::start_mode(&signed, &set_up), StartMode::Tiles);
    let prefilled = Start {
        prefilled: true,
        ..set_up
    };
    assert_eq!(args::start_mode(&signed, &prefilled), StartMode::Assistant);
    let by_steam = Start {
        by_steam: true,
        ..Start::default()
    };
    assert!(matches!(
        args::start_mode(&fresh, &by_steam),
        StartMode::Missing(m) if m == [Missing::SignIn, Missing::Player]
    ));
}

#[test]
fn test_a_start_through_the_launcher_counts_as_steam() {
    covers!("F-CLT-02");
    // 0.10's installed launch.sh exports 1.
    for value in ["1", "steam"] {
        assert!(args::by_launcher(Some(value)), "{value}");
    }
    assert!(!args::by_launcher(Some("")));
    assert!(!args::by_launcher(None));
}

#[test]
fn test_left_ticket_files_are_removed() {
    covers!("F-RMT-01");
    let dir = tempfile::tempdir().expect("tempdir");
    let mut gone = std::process::Command::new("true").spawn().expect("spawn");
    let dead = gone.id();
    gone.wait().expect("wait");
    let alive = 1;
    let put = |name: String| {
        let p = dir.path().join(name);
        std::fs::write(&p, "{}").expect("write");
        p
    };
    let left = put(format!("ticket-{dead}-0.json"));
    let own = put(format!("ticket-{}-0.json", std::process::id()));
    let running = put(format!("ticket-{alive}-0.json"));
    let other = put("client.json".to_owned());
    play::sweep(dir.path());
    assert!(!left.exists());
    assert!(
        !own.exists(),
        "a reused process id: written by an earlier client"
    );
    assert!(running.exists());
    assert!(other.exists());
}

#[test]
fn test_redirect_is_not_followed() {
    covers!("R-CLT-01", "T-CLT-04");
    let other = FakeHost::start(plain(false));
    let to = format!("Location: {}/api/v1/state\r\n", other.base);
    let host = FakeHost::start(move |_: &Req| Answer {
        status: 302,
        headers: to.clone(),
        body: Vec::new(),
    });
    let answered = host.client().play_state();
    assert!(
        matches!(answered, Err(ClientError::Protocol(_))),
        "{answered:?}"
    );
    assert!(other.requests().is_empty(), "the token goes nowhere else");

    // A name in a path stays one segment.
    let quoting = FakeHost::start(|_: &Req| refuse(404, "not_found", json!({})));
    let _ = quoting.client().jobs_get("a b/c?d");
    assert_eq!(quoting.requests()[0].path, "/api/v1/jobs/a%20b%2Fc%3Fd");
}

#[test]
fn test_a_host_address_is_normalised() {
    covers!("R-CLT-01");
    for (typed, base) in [
        ("192.168.1.50", "http://192.168.1.50:47800"),
        ("http://PodStage:8/", "http://podstage:8"),
        (" podstage ", "http://podstage:47800"),
    ] {
        assert_eq!(normalize_host(typed).expect(typed), base);
    }
    for bad in [
        "",
        "https://podstage",
        "ftp://podstage",
        "podstage/path",
        "user@podstage",
        "podstage:0",
        "podstage:x",
        "pod stage",
        "podstage?q",
    ] {
        assert!(normalize_host(bad).is_err(), "{bad:?}");
    }
}

#[test]
fn test_found_hosts_are_read_from_avahi() {
    let line = |name: &str, addr: &str, port: &str| {
        format!("=;eth0;IPv4;{name};_podstage._tcp;local;podstage.local;{addr};{port};")
    };
    let text = [
        line("Demo\\032Racer", "192.168.1.50", "47800"),
        line("Demo\\032Racer", "192.168.1.50", "47800"),
        line("bad\\027[31m", "192.0.2.51", "47800"),
        line("nope", "fe80::1", "47800"),
        "+;eth0;IPv4;x;_podstage._tcp;local".to_owned(),
    ]
    .join("\n");
    let found = discover::parse(&text);
    assert_eq!(found[0].name, "Demo Racer");
    assert_eq!(found[0].port, 47800);
    assert_eq!(found.len(), 2, "{found:?}");
    assert!(!found[1].name.contains('\u{1b}'));
}

#[test]
fn test_a_saved_moonlight_choice_loads_as_the_own_client() {
    covers!("F-CLT-02");
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("client.json");
    let written = json!({
        "host": "http://192.168.1.50:47800", "token": "t", "device": "tablet",
        "engine": "moonlight", "paired": {"stream-a": true},
    });
    std::fs::write(&path, written.to_string()).expect("write");
    let state = ClientState::load(&path);
    assert_eq!(state.host, "http://192.168.1.50:47800");
    assert_eq!(state.token, "t");
    state.save(&path).expect("save");
    let text = std::fs::read_to_string(&path).expect("read");
    for gone in ["engine", "paired", "moonlight"] {
        assert!(!text.contains(gone), "{text}");
    }
}

#[test]
fn test_start_modes_name_what_a_start_is_missing() {
    covers!("T-CLT-06", "F-CLT-02");
    let signed = ClientState {
        host: "http://192.168.1.50:47800".to_owned(),
        token: "t".to_owned(),
        ..ClientState::default()
    };
    let by_steam = Start {
        by_steam: true,
        ..Start::default()
    };
    assert_eq!(
        args::start_mode(&signed, &by_steam),
        StartMode::Missing(vec![Missing::Player])
    );
    let ready = Start {
        has_player: true,
        ..by_steam
    };
    assert_eq!(args::start_mode(&signed, &ready), StartMode::Tiles);
    // A manual start: the tiles only for a placed client off SteamOS.
    let manual = Start {
        has_player: true,
        placed: true,
        ..Start::default()
    };
    assert_eq!(args::start_mode(&signed, &manual), StartMode::Tiles);
    for start in [
        Start {
            steamos: true,
            ..manual
        },
        Start {
            placed: false,
            ..manual
        },
        Start {
            has_player: false,
            ..manual
        },
    ] {
        assert_eq!(args::start_mode(&signed, &start), StartMode::Assistant);
    }
    assert_eq!(
        args::start_mode(&ClientState::default(), &manual),
        StartMode::Assistant
    );
}
