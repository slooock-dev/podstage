//! The self-update and its rollback: what `apply` installs, what
//! `launch.sh` does with the marker, and what a client declines.

mod support;
// The trial run against a busy package; a file of its own keeps this one
// under 600 lines.
#[path = "update/busy.rs"]
mod busy;

use std::fs;
use std::io;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use podstage_client::Fingerprint;
use podstage_core::run::SystemRunner;
use podstage_proto::api::{ClientPackage, Hello};
use podstage_remote::args::StartMode;
use podstage_remote::launchsh;
use podstage_remote::screens::App;
use podstage_remote::state::ClientState;
use podstage_remote::update::{self, Decision, Install, UpdateError};
use podstage_testkit::tls::Identity;
use podstage_testkit::{Chmod, covers};
use serde_json::json;
use sha2::{Digest, Sha256};
use support::*;

const OWN: &str = "0.11.0";
const NEXT: &str = "0.11.1";

/// A stand-in AppImage: `--version` prints `version` after a word, any
/// other start appends `<label> <args> <PODSTAGE_LAUNCHER>` to `ran` beside
/// it and exits with `exit`.
fn package(label: &str, version: &str, exit: i32) -> Vec<u8> {
    format!(
        "#!/bin/sh\nif [ \"$1\" = --version ]; then echo \"podstage {version}\"; exit 0; fi\n\
         echo \"{label} $* $PODSTAGE_LAUNCHER\" >> \"$(dirname \"$(readlink -f \"$0\")\")/ran\"\n\
         exit {exit}\n"
    )
    .into_bytes()
}

fn hello(version: &str, api: u32, bytes: Option<&[u8]>) -> Hello {
    Hello {
        product: "podstage".to_owned(),
        version: version.to_owned(),
        api,
        auth: "token".to_owned(),
        host: "podstage".to_owned(),
        client: bytes.map(|b| ClientPackage {
            version: version.to_owned(),
            sha256: Sha256::digest(b)
                .iter()
                .map(|x| format!("{x:02x}"))
                .collect(),
            size: b.len() as u64,
        }),
        lang: None,
        access_requests: false,
        stream_page: None,
        api_tls: false,
    }
}

/// The client's data and config folders with a placed client and
/// `launch.sh`.
struct Placed {
    dir: tempfile::TempDir,
    data: PathBuf,
    state: PathBuf,
}

impl Placed {
    fn new(current: &[u8]) -> Placed {
        let dir = tempfile::tempdir().expect("tempdir");
        let (data, state) = (
            dir.path().join("data"),
            dir.path().join("config/client.json"),
        );
        fs::create_dir_all(&data).expect("data folder");
        put(&data.join(update::CURRENT), current);
        launchsh::write(&data).expect("launch.sh");
        Placed { dir, data, state }
    }

    fn data(&self) -> PathBuf {
        self.data.clone()
    }

    fn state_path(&self) -> &Path {
        &self.state
    }

    fn file(&self, name: &str) -> PathBuf {
        self.data().join(name)
    }

    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.file(name)).unwrap_or_default()
    }

    fn install<'a>(
        &'a self,
        state_path: &'a Path,
        link: fn(&Path, &Path) -> io::Result<()>,
    ) -> Install<'a> {
        Install {
            dir: &self.data,
            state_path,
            runner: &SystemRunner,
            link,
        }
    }

    /// Runs `launch.sh` with `args`; its exit code.
    fn launch(&self, args: &[&str]) -> i32 {
        Command::new("sh")
            .arg(self.file(launchsh::NAME))
            .args(args)
            .env_remove("PODSTAGE_LAUNCHER")
            .status()
            .expect("sh")
            .code()
            .unwrap_or(-1)
    }
}

fn put(path: &Path, bytes: &[u8]) {
    podstage_testkit::script(path, bytes);
}

/// The download, written as [`put`] writes: the trial run's retry on a
/// busy package stays the product's own guard, not a test's luck.
fn fetch(bytes: Vec<u8>) -> impl FnMut(&Path) -> Result<(), String> {
    move |dest: &Path| {
        podstage_testkit::script(dest, &bytes);
        Ok(())
    }
}

#[test]
fn test_crash_before_confirm_is_declined_by_the_launcher_script() {
    covers!("T-CLT-01", "F-UPD-02", "F-UPD-03", "R-CLT-03", "F-CLT-03");
    let old = package("old", OWN, 0);
    let placed = Placed::new(&old);
    let new = package("new", NEXT, 1);
    let mut state = ClientState::default();
    let host = hello(NEXT, 2, Some(&new));
    let launcher = update::apply(
        &placed.install(placed.state_path(), update::hard_link),
        &host,
        &mut state,
        &mut fetch(new.clone()),
    )
    .expect("installed");
    assert_eq!(launcher, placed.file(launchsh::NAME));
    assert_eq!(placed.read(update::MARKER), "0\n");
    assert_eq!(state.pending_version, NEXT);
    assert_eq!(ClientState::load(placed.state_path()).pending_version, NEXT);
    assert_eq!(fs::read(placed.file(update::CURRENT)).expect("read"), new);
    assert_eq!(fs::read(placed.file(update::PREV)).expect("read"), old);

    // The new client crashes before it reaches its host.
    assert_eq!(placed.launch(&["--host", "192.168.1.50"]), 1);
    assert_eq!(placed.read("ran"), "new client --host 192.168.1.50 1\n");
    assert_eq!(placed.read(update::MARKER), "1\n", "the attempt is used");
    // The next start rolls back and runs the old client.
    assert_eq!(placed.launch(&[]), 0);
    assert!(placed.read("ran").ends_with("old client 1\n"));
    assert!(!placed.file(update::MARKER).exists());
    assert!(!placed.file(update::PREV).exists());
    assert_eq!(fs::read(placed.file(update::CURRENT)).expect("read"), old);

    // The old client declines the version that did not come up.
    let mut state = ClientState::load(placed.state_path());
    assert!(update::note_start(OWN, &mut state));
    assert_eq!(state.pending_version, "");
    assert_eq!(state.declined_versions, vec![NEXT.to_owned()]);
    assert_eq!(update::decide(OWN, 2, &host, &state), Decision::None);
    assert!(!update::note_start(OWN, &mut state), "nothing more to do");
}

#[test]
fn test_rolled_back_version_stays_blocked() {
    covers!("T-CLT-01", "R-CLT-04", "F-UPD-02");
    let placed = Placed::new(&package("old", OWN, 0));
    let mut state = ClientState {
        pending_version: NEXT.to_owned(),
        ..ClientState::default()
    };
    // NEXT was rolled back; then another version fails its check.
    assert!(update::note_start(OWN, &mut state));
    let other = "0.11.2";
    let liar = package("liar", "0.9.0", 0);
    let host = hello(other, 2, Some(&liar));
    let err = update::apply(
        &placed.install(placed.state_path(), update::hard_link),
        &host,
        &mut state,
        &mut fetch(liar),
    )
    .expect_err("the check fails");
    assert!(matches!(err, UpdateError::Check(_)), "{err}");
    assert_eq!(
        state.declined_versions,
        vec![NEXT.to_owned(), other.to_owned()]
    );
    for version in [NEXT, other] {
        let offered = hello(version, 2, Some(b"x"));
        assert_eq!(update::decide(OWN, 2, &offered, &state), Decision::None);
    }
    assert_eq!(
        ClientState::load(placed.state_path()).declined_versions,
        state.declined_versions,
        "saved"
    );
}

#[test]
fn test_apply_copies_prev_where_hard_links_fail() {
    covers!("T-CLT-02", "F-UPD-02", "R-CLT-03");
    let old = package("old", OWN, 0);
    let placed = Placed::new(&old);
    let new = package("new", NEXT, 0);
    let mut state = ClientState::default();
    let refuse = |_: &Path, _: &Path| Err(io::Error::from(io::ErrorKind::PermissionDenied));
    update::apply(
        &placed.install(placed.state_path(), refuse),
        &hello(NEXT, 2, Some(&new)),
        &mut state,
        &mut fetch(new.clone()),
    )
    .expect("installed");
    let prev = fs::metadata(placed.file(update::PREV)).expect("prev");
    let current = fs::metadata(placed.file(update::CURRENT)).expect("current");
    assert_ne!(prev.ino(), current.ino());
    assert_eq!(fs::read(placed.file(update::PREV)).expect("read"), old);
    assert_eq!(prev.mode() & 0o111, 0o111, "the copy still runs");
    assert_eq!(fs::read(placed.file(update::CURRENT)).expect("read"), new);
    assert_eq!(placed.read(update::MARKER), "0\n");
}

#[test]
fn test_failed_install_keeps_the_current_client_without_marker() {
    covers!("T-CLT-02", "R-CLT-03", "F-UPD-02");
    let old = package("old", OWN, 0);
    let placed = Placed::new(&old);
    // The state cannot be saved: its folder is a file.
    let blocked = placed.dir.path().join("blocked");
    fs::write(&blocked, "").expect("file");
    let state_path = blocked.join("client.json");
    let new = package("new", NEXT, 0);
    let mut state = ClientState::default();
    let current_before = fs::metadata(placed.file(update::CURRENT)).expect("stat");
    let err = update::apply(
        &placed.install(&state_path, update::hard_link),
        &hello(NEXT, 2, Some(&new)),
        &mut state,
        &mut fetch(new),
    )
    .expect_err("the save fails");
    assert!(matches!(err, UpdateError::Install(_)), "{err}");
    assert_eq!(fs::read(placed.file(update::CURRENT)).expect("read"), old);
    assert_eq!(
        fs::metadata(placed.file(update::CURRENT))
            .expect("stat")
            .ino(),
        current_before.ino(),
        "the running file is never written"
    );
    assert!(!placed.file(update::MARKER).exists());
    assert!(!placed.file(update::NEW).exists());
    assert_eq!(state.pending_version, "");
    assert!(state.declined_versions.is_empty(), "not declined");
}

#[test]
fn test_declined_version_with_other_api_is_still_required() {
    covers!("T-CLT-03", "F-UPD-02");
    let mut state = ClientState::default();
    state.decline(NEXT);
    let package = Some(&b"x"[..]);
    assert_eq!(
        update::decide(OWN, 2, &hello(NEXT, 3, package), &state),
        Decision::Required
    );
    assert_eq!(
        update::decide(OWN, 2, &hello(NEXT, 2, package), &state),
        Decision::None
    );
    assert_eq!(
        update::decide(OWN, 2, &hello("0.11.2", 2, package), &state),
        Decision::Offer
    );
    assert_eq!(
        update::decide(OWN, 2, &hello("0.10.5", 2, package), &state),
        Decision::Offer,
        "the client runs the host's version, an older one too"
    );
    assert_eq!(
        update::decide(OWN, 2, &hello(OWN, 2, package), &state),
        Decision::None
    );
    assert_eq!(
        update::decide(OWN, 2, &hello(NEXT, 3, None), &state),
        Decision::None,
        "no package, nothing to update to"
    );
}

#[test]
fn test_of_several_hosts_only_the_highest_version_above_the_own_is_offered() {
    covers!("F-UPD-02", "F-CLT-11");
    let package = Some(&b"x"[..]);
    let pick = |versions: &[(&str, u32, bool)], state: &ClientState| {
        let hellos: Vec<Hello> = versions
            .iter()
            .map(|(v, api, has)| hello(v, *api, package.filter(|_| *has)))
            .collect();
        update::highest("0.13.0", hellos.iter().enumerate(), state)
    };
    let none = ClientState::default();
    assert_eq!(
        pick(&[("0.13.0", 2, true), ("0.12.0", 2, true)], &none),
        None
    );
    assert_eq!(
        pick(&[("0.12.0", 1, true)], &none),
        None,
        "nothing required"
    );
    let versions = [
        ("0.13.2", 2, true),
        ("0.13.10", 2, true),
        ("0.13.9", 2, true),
    ];
    assert_eq!(pick(&versions, &none), Some(1), "read as numbers");
    let mut declined = ClientState::default();
    declined.decline("0.13.10");
    assert_eq!(pick(&versions, &declined), Some(2));
    assert_eq!(
        pick(&[("0.13.1", 2, true), ("0.14.0", 2, false)], &none),
        Some(0),
        "a host without a package"
    );
    assert_eq!(pick(&[("nightly", 2, true)], &none), None);
    // The same version twice: the host used last, which comes first.
    assert_eq!(
        pick(&[("0.14.0", 2, true), ("0.14.0", 2, true)], &none),
        Some(0)
    );
}

#[test]
fn test_version_check_uses_the_last_word() {
    covers!("F-UPD-02", "R-CLT-04");
    for (printed, ok) in [
        (format!("podstage {NEXT}"), true),
        (format!("podstage-remote {NEXT}"), true),
        (format!("podstage 1{NEXT}"), false),
        (format!("{NEXT} beta"), false),
        (String::new(), false),
    ] {
        let placed = Placed::new(&package("old", OWN, 0));
        let script = format!("#!/bin/sh\necho '{printed}'\n").into_bytes();
        let mut state = ClientState::default();
        let result = update::apply(
            &placed.install(placed.state_path(), update::hard_link),
            &hello(NEXT, 2, Some(&script)),
            &mut state,
            &mut fetch(script.clone()),
        );
        assert_eq!(result.is_ok(), ok, "{printed:?}: {result:?}");
        if !ok {
            assert_eq!(state.declined_versions, vec![NEXT.to_owned()]);
            assert!(!placed.file(update::NEW).exists());
            assert!(!placed.file(update::MARKER).exists());
        }
    }
    // Size and sha256 come first: a package that is not the announced one
    // never runs.
    let placed = Placed::new(&package("old", OWN, 0));
    let mut state = ClientState::default();
    let mut announced = hello(NEXT, 2, Some(b"other"));
    let err = update::apply(
        &placed.install(placed.state_path(), update::hard_link),
        &announced,
        &mut state,
        &mut fetch(b"bytes".to_vec()),
    )
    .expect_err("the sha256 differs");
    assert!(matches!(err, UpdateError::Check(_)), "{err}");
    if let Some(p) = announced.client.as_mut() {
        p.size = 99;
    }
    let err = update::apply(
        &placed.install(placed.state_path(), update::hard_link),
        &announced,
        &mut ClientState::default(),
        &mut fetch(b"other".to_vec()),
    )
    .expect_err("the size differs");
    assert!(matches!(err, UpdateError::Check(_)), "{err}");
}

#[test]
fn test_a_failed_download_does_not_decline() {
    covers!("R-CLT-04");
    let placed = Placed::new(&package("old", OWN, 0));
    let mut state = ClientState::default();
    let err = update::apply(
        &placed.install(placed.state_path(), update::hard_link),
        &hello(NEXT, 2, Some(b"x")),
        &mut state,
        &mut |dest: &Path| {
            fs::write(dest, "half").expect("write");
            Err("the host does not answer".to_owned())
        },
    )
    .expect_err("no package");
    assert!(matches!(err, UpdateError::Download(_)), "{err}");
    assert!(state.declined_versions.is_empty());
    assert!(!placed.file(update::NEW).exists());
    // Without launch.sh nothing could start the new client.
    fs::remove_file(placed.file(launchsh::NAME)).expect("remove");
    let err = update::apply(
        &placed.install(placed.state_path(), update::hard_link),
        &hello(NEXT, 2, Some(b"x")),
        &mut state,
        &mut fetch(b"x".to_vec()),
    )
    .expect_err("no launcher");
    assert!(matches!(err, UpdateError::NoLauncher(_)), "{err}");
}

#[test]
fn test_launch_keeps_the_marker_when_the_rollback_fails() {
    covers!("T-CLT-02", "F-UPD-03");
    let placed = Placed::new(&package("new", NEXT, 1));
    put(&placed.file(update::PREV), &package("old", OWN, 0));
    fs::write(placed.file(update::MARKER), "1\n").expect("marker");
    // The folder takes no rename.
    let data = placed.data();
    let closed = Chmod::set(&data, 0o555);
    let writable = fs::write(data.join("probe"), "").is_ok();
    let exit = placed.launch(&[]);
    drop(closed);
    if writable {
        // Root writes anyway; nothing to show here.
        return;
    }
    assert_eq!(placed.read(update::MARKER), "1\n");
    assert!(placed.file(update::PREV).exists());
    // The stand-in cannot note its start in the read-only folder; its exit
    // names it: the new one exits 1, the old one 0.
    assert_eq!(exit, 1, "the current client still runs");
}

#[test]
fn test_launch_script_passes_its_arguments_with_the_launcher_mark() {
    covers!("F-UPD-03", "F-CLT-02");
    let placed = Placed::new(&package("old", OWN, 0));
    assert_eq!(placed.launch(&["--code", "ABC234"]), 0);
    assert_eq!(placed.read("ran"), "old client --code ABC234 1\n");
    assert!(
        !placed.file(update::MARKER).exists(),
        "no marker, no attempt"
    );
    let mode = fs::metadata(placed.file(launchsh::NAME))
        .expect("stat")
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o755);
    assert!(launchsh::SCRIPT.contains("export PODSTAGE_LAUNCHER=1"));
}

#[test]
fn test_download_reads_the_package_and_follows_no_redirect() {
    covers!("F-UPD-02", "R-CLT-01");
    let bytes: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
    let served = bytes.clone();
    let host = FakeHost::start(move |r: &Req| match r.path.as_str() {
        update::PACKAGE_PATH => Answer {
            status: 200,
            headers: String::new(),
            body: served.clone(),
        },
        _ => refuse(404, "not_found", json!({})),
    });
    let dir = tempfile::tempdir().expect("tempdir");
    let dest = dir.path().join(update::NEW);
    let mut seen = Vec::new();
    update::download(&host.client(), &dest, 200_000, &mut |done, total| {
        seen.push((done, total))
    })
    .expect("downloaded");
    assert_eq!(fs::read(&dest).expect("read"), bytes);
    assert_eq!(seen.last(), Some(&(200_000, 200_000)));
    assert_eq!(host.last(update::PACKAGE_PATH).auth, None, "no token");
    // Another length than the host announced writes nothing.
    let big = dir.path().join("big");
    for size in [199_999, 200_001] {
        let err = update::download(&host.client(), &big, size, &mut |_, _| {
            panic!("a byte was taken")
        })
        .expect_err("size");
        assert!(err.contains("announced"), "{err}");
        assert!(!big.exists());
    }

    let moved = FakeHost::start(|_: &Req| Answer {
        status: 302,
        headers: "Location: http://192.168.1.50:47800/elsewhere\r\n".to_owned(),
        body: Vec::new(),
    });
    let dest = dir.path().join("second");
    let err = update::download(&moved.client(), &dest, 0, &mut |_, _| {}).expect_err("302");
    assert!(err.contains("302"), "{err}");
    assert!(!dest.exists());
    let none = FakeHost::start(|_: &Req| refuse(404, "no_client_package", json!({})));
    let err = update::download(&none.client(), &dest, 0, &mut |_, _| {}).expect_err("404");
    assert!(err.contains("refused by the test"), "{err}");
    assert!(!dest.exists());
}

/// The package of a pinned host comes over TLS, without the token; another
/// certificate gives none.
#[test]
fn test_download_comes_over_tls_from_a_pinned_host() {
    covers!("F-UPD-01", "F-CLT-12");
    let bytes: Vec<u8> = (0..200_000u32).map(|i| i.to_le_bytes()[1]).collect();
    let body = bytes.clone();
    let host = FakeHost::start(move |_: &Req| Answer {
        status: 200,
        headers: String::new(),
        body: body.clone(),
    });
    let identity = Arc::new(Identity::new());
    host.show(Some(&identity));
    let dir = tempfile::tempdir().expect("tempdir");
    let dest = dir.path().join(update::NEW);
    let pinned = host.client().with_pin(Fingerprint::of(identity.der()));
    let get = |dest: &Path| update::download(&pinned, dest, 200_000, &mut |_, _| {});
    get(&dest).expect("downloaded");
    assert_eq!(fs::read(&dest).expect("read"), bytes);
    let asked = host.last(update::PACKAGE_PATH);
    assert_eq!((asked.auth, asked.tls), (None, true));
    host.show(Some(&Arc::new(Identity::new())));
    let other = dir.path().join("other");
    get(&other).expect_err("another certificate");
    assert!(!other.exists());
    assert_eq!(host.requests().len(), 1);
}

#[test]
fn test_new_client_confirms_once_its_hello_call_ends() {
    covers!("F-UPD-03", "T-CLT-01", "F-CLT-03");
    for answers in [true, false] {
        let home = Home::new("");
        let dirs = home.dirs();
        fs::create_dir_all(&dirs.data).expect("data");
        fs::write(dirs.data.join(update::MARKER), "1\n").expect("marker");
        // Held to the end: it reports its answers when it goes.
        let host = answers.then(|| FakeHost::start(plain(false)));
        let base = if let Some(host) = &host {
            host.base.clone()
        } else {
            // Nothing listens: an absent host must not roll back a working
            // update.
            let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
            format!("http://{}", listener.local_addr().expect("address"))
        };
        let state = ClientState {
            host: base,
            token: "test-token".to_owned(),
            device: "tablet".to_owned(),
            pending_version: OWN.to_owned(),
            ..ClientState::default()
        };
        state.save(&dirs.state_file()).expect("save");
        let mut app = App::new(home.env(), state, StartMode::Tiles, "", "");
        assert!(
            dirs.data.join(update::MARKER).exists(),
            "not before the host's answer"
        );
        let mut now = 0;
        until("the confirm", || {
            now += 100;
            app.tick(now);
            !dirs.data.join(update::MARKER).exists()
        });
        assert_eq!(app.state.pending_version, "");
        assert_eq!(ClientState::load(&dirs.state_file()).pending_version, "");
    }
}
