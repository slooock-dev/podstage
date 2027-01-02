//! What the client keeps and finds: its arguments, `client.json`, the
//! player beside it, the hosts on the network and the transport's rules.

mod support;
// The address that wakes a host, in the file.
#[path = "client/wake.rs"]
mod wake;

use std::os::unix::fs::PermissionsExt;

use podstage_client::{ClientError, Fingerprint, normalize_host};
use podstage_remote::args::{self, Command, Missing, Start, StartMode};
use podstage_remote::state::{ClientState, Known, Pointer};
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
    state.pointer = Pointer::Desktop;
    state.save(&path).expect("save");
    let mode = |p: &std::path::Path| std::fs::metadata(p).expect("stat").permissions().mode();
    assert_eq!(mode(&path) & 0o777, 0o600);
    assert_eq!(mode(path.parent().expect("parent")) & 0o777, 0o700);
    assert_eq!(ClientState::load(&path), state);
    assert!(!format!("{state:?}").contains("secret-token"));
}

fn known(last: u8) -> Known {
    Known {
        host: format!("http://192.168.1.{last}:47800"),
        token: format!("secret-{last}"),
        device: "tablet".to_owned(),
        name: format!("pc-{last}"),
        cert: None,
        wake: None,
    }
}

#[test]
fn test_several_hosts_are_saved_and_read_back() {
    covers!("R-CLT-02", "F-CLT-11");
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("client.json");
    let written = |state: &ClientState| -> serde_json::Value {
        state.save(&path).expect("save");
        assert_eq!(&ClientState::load(&path), state);
        serde_json::from_slice(&std::fs::read(&path).expect("read")).expect("json")
    };
    let mut state = ClientState::default();
    state.use_first(known(50), Some(""));
    let one = written(&state);
    assert!(one.get("hosts").is_none(), "one host: no new key: {one}");
    state.use_first(known(51), Some("pc-50"));
    let two = written(&state);
    // A 0.12 client reads the host used last where it looks for it.
    assert_eq!(two["host"], "http://192.168.1.51:47800");
    assert_eq!(two["token"], "secret-51");
    assert_eq!(
        two["hosts"],
        json!([{
            "host": "http://192.168.1.50:47800", "token": "secret-50",
            "device": "tablet", "name": "pc-50",
        }])
    );
    assert!(!format!("{state:?} {:?}", state.hosts).contains("secret"));
    // A new sign-in at a known address replaces the old one.
    let again = Known {
        token: "newer".to_owned(),
        ..known(50)
    };
    state.use_first(again, Some("pc-51"));
    assert_eq!(state.hosts, [known(51)]);
    state.remove(&known(50).host);
    assert_eq!(written(&state).get("hosts"), None, "one is left");
    assert_eq!(
        (&*state.host, &*state.token),
        (&*known(51).host, "secret-51")
    );
    // The last one keeps its address for the next sign-in, as in 0.12.
    state.remove(&known(51).host);
    assert_eq!((&*state.host, &*state.token), (&*known(51).host, ""));
}

/// The host used last keeps its name in the file beside another host, for
/// the start at which it is silent; alone it does not.
#[test]
fn test_the_name_of_the_host_used_last_is_saved_among_several() {
    covers!("R-CLT-02", "F-CLT-11");
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("client.json");
    let name = |state: &ClientState| -> serde_json::Value {
        state.save(&path).expect("save");
        assert_eq!(&ClientState::load(&path), state);
        let file = std::fs::read(&path).expect("read");
        let file: serde_json::Value = serde_json::from_slice(&file).expect("json");
        file.get("name").cloned().unwrap_or_default()
    };
    let mut state = ClientState::default();
    state.use_first(known(50), None);
    assert_eq!(name(&state), json!(null), "one host: no new key");
    assert!(!state.rename(&known(50).host, "pc-new"));
    assert_eq!(name(&state), json!(null));
    state.use_first(known(51), Some("pc-50"));
    assert_eq!(name(&state), "pc-51");
    // What the host says it is called now; unchanged is no news.
    assert!(state.rename(&known(51).host, "pc-new"));
    assert!(!state.rename(&known(51).host, "pc-new"));
    assert_eq!(name(&state), "pc-new");
    assert!(state.rename(&known(50).host, "pc-old"));
    // Another host becomes the one used last.
    let next = state.known(&known(50).host).expect("known");
    state.use_first(next, Some("pc-new"));
    assert_eq!(
        (name(&state), &*state.hosts[0].name),
        (json!("pc-old"), "pc-new")
    );
    // The one used last is removed: the next one of three brings its own.
    state.use_first(known(52), Some("pc-old"));
    state.remove(&known(52).host);
    assert_eq!(name(&state), "pc-old");
    state.remove(&known(50).host);
    assert_eq!(state.host, known(51).host);
    assert_eq!(name(&state), json!(null), "one is left");
}

/// The certificate of each host is in the file once known; not known, the
/// file is the one without it.
#[test]
fn test_the_certificate_of_a_host_is_saved_once_known() {
    covers!("R-CLT-02", "F-CLT-12");
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("client.json");
    let written = |state: &ClientState| {
        state.save(&path).expect("save");
        assert_eq!(&ClientState::load(&path), state);
        std::fs::read_to_string(&path).expect("read")
    };
    let (one, two) = (Fingerprint::of(b"one"), Fingerprint::of(b"two"));
    let mut state = ClientState::default();
    state.use_first(known(51), None);
    state.use_first(known(50), Some("pc-51"));
    let without = written(&state);
    assert!(!without.contains("cert"), "{without}");
    state.pin(&known(50).host, one);
    state.pin(&known(51).host, two);
    // An address without a sign-in has no place for one.
    state.pin(&known(52).host, two);
    let file: serde_json::Value = serde_json::from_str(&written(&state)).expect("json");
    assert_eq!(file["cert"], one.to_string());
    assert_eq!(file["hosts"][0]["cert"], two.to_string());
    assert_eq!(file["host"], known(50).host);
    // It goes along when another host is the one used last, and with the
    // sign-in it belongs to.
    let last = state.known(&known(51).host).expect("known");
    state.use_first(last, Some("pc-50"));
    assert_eq!((state.cert, state.hosts[0].cert), (Some(two), Some(one)));
    state.remove(&known(50).host);
    state.remove(&known(51).host);
    let bare = ClientState {
        host: known(51).host,
        device: "tablet".to_owned(),
        ..ClientState::default()
    };
    assert_eq!(state, bare);
}

/// A certificate that does not read is not "none known": that would send
/// the token over http.
#[test]
fn test_a_damaged_certificate_costs_the_sign_in() {
    covers!("R-CLT-02", "F-CLT-12");
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("client.json");
    let print = Fingerprint::of(b"one").to_string();
    for bad in [json!(""), json!(5), json!(["x"]), json!(&print[1..])] {
        let mut file = json!({
            "host": known(50).host, "token": "last", "device": "tablet",
            "pointer_mode": "desktop", "cert": bad,
        });
        let load = |file: &serde_json::Value| {
            std::fs::write(&path, file.to_string()).expect("write");
            ClientState::load(&path)
        };
        let state = load(&file);
        assert_eq!((&*state.host, &*state.token), (&*known(50).host, ""));
        assert_eq!(state.pointer, Pointer::Desktop);
        // Another host takes its place, with its own certificate; a damaged
        // one there goes.
        let (mut damaged, mut other) = (json!(known(52)), json!(known(51)));
        damaged["cert"] = file["cert"].clone();
        other["cert"] = json!(print);
        file["hosts"] = json!([damaged, other]);
        let state = load(&file);
        assert_eq!(
            (&state.host, state.cert),
            (&known(51).host, print.parse().ok())
        );
        assert_eq!(state.hosts, []);
    }
}

/// A certificate names a PC: a sign-in there at a new address takes the
/// place of the old one, wherever it is in the list.
#[test]
fn test_one_certificate_is_one_pc_whatever_its_address() {
    covers!("F-CLT-11", "F-CLT-12");
    let with = |last, cert: Option<&[u8]>| Known {
        cert: cert.map(Fingerprint::of),
        ..known(last)
    };
    let mut state = ClientState::default();
    state.use_first(with(51, Some(b"two")), None);
    state.use_first(with(50, Some(b"one")), Some("pc-51"));
    state.use_first(with(61, Some(b"two")), Some("pc-50"));
    assert_eq!(state.host, known(61).host);
    assert_eq!(state.hosts, [with(50, Some(b"one"))]);
    // The one used last, too: it does not join the others.
    state.use_first(with(71, Some(b"two")), Some("pc-61"));
    assert_eq!(state.host, known(71).host);
    assert_eq!(state.hosts, [with(50, Some(b"one"))]);
    // None known is no name.
    let mut state = ClientState::default();
    state.use_first(with(51, None), None);
    state.use_first(with(50, None), Some("pc-51"));
    assert_eq!(state.hosts, [known(51)]);
}

#[test]
fn test_a_damaged_host_costs_only_its_own_sign_in() {
    covers!("R-CLT-02", "F-CLT-11");
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("client.json");
    let load = |data: serde_json::Value| {
        std::fs::write(&path, data.to_string()).expect("write");
        ClientState::load(&path)
    };
    let good = json!(known(52));
    let of = |key: &str, value: serde_json::Value| {
        let mut entry = json!(known(51));
        entry[key] = value;
        entry
    };
    let damaged = [
        json!(null),
        json!("http://192.168.1.51:47800"),
        json!({"host": "http://192.168.1.51:47800"}),
        of("host", json!("")),
        of("host", json!("http://192.168.1.51:47800/path")),
        of("token", json!("")),
        of("token", json!(5)),
        of("name", json!(["pc"])),
        // The host used last, and a second one of the same address.
        json!(known(50)),
        of("host", json!(known(52).host)),
    ];
    for entry in damaged {
        let hosts = json!([good, entry]);
        let state = load(json!({
            "host": known(50).host, "token": "last", "device": "tablet", "hosts": hosts,
        }));
        assert_eq!((&*state.host, &*state.token), (&*known(50).host, "last"));
        assert_eq!(state.hosts, [known(52)], "{entry}");
    }
    let state = load(json!({"host": known(50).host, "token": "last", "hosts": 5}));
    assert_eq!((&*state.token, state.hosts.len()), ("last", 0));
    // Damage to the host used last leaves the others their sign-ins.
    for token in [json!(5), json!("")] {
        let state = load(json!({
            "host": known(50).host, "token": token, "hosts": [good, known(53)],
        }));
        assert_eq!(
            (&*state.host, &*state.token),
            (&*known(52).host, "secret-52")
        );
        assert_eq!(state.hosts, [known(53)]);
    }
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
    // Any host this device is signed in at, not only the one used last.
    let mut second = elsewhere;
    second.hosts.push(known(50));
    assert_eq!(args::prefill(&second, "", "", name).1, "");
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
