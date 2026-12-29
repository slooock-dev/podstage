//! The client package: which file the host hands out, its hash cache, the
//! release fetch and the shapes of the invite's script and name.

use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use podstage_core::paths::Paths;
use podstage_core::run::{Cmd, Outcome};
use podstage_core::setup::clientpkg::{self, Packages, Source};
use podstage_proto::Code;
use podstage_testkit::{World, covers};
use sha2::{Digest, Sha256};

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn sha(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn put(path: &Path, bytes: &[u8]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

fn asset() -> String {
    clientpkg::asset_name(VERSION)
}

/// `paths` of an AppImage at `<root>/<name>` holding `bytes`.
fn running(world: &World, name: &str, bytes: &[u8]) -> Paths {
    let file = world.root().join(name);
    put(&file, bytes);
    Paths {
        appimage: Some(file),
        ..world.paths()
    }
}

/// The release stored as `fetch` leaves it.
fn fetched(world: &World, bytes: &[u8], sum: &str) -> PathBuf {
    let file = clientpkg::fetch_dir(&world.paths()).join(asset());
    put(&file, bytes);
    put(
        &file.with_extension("AppImage.sha256"),
        format!("{sum}\n").as_bytes(),
    );
    file
}

fn read(mut file: File) -> Vec<u8> {
    let mut out = Vec::new();
    file.read_to_end(&mut out).unwrap();
    out
}

#[test]
fn test_locate_ignores_an_appimage_that_is_not_this_package() {
    covers!("T-CLK-01", "F-UPD-01", "F-PKG-04");
    let world = World::new();
    let packages = Packages::default();
    for name in [
        "Other.AppImage",
        "podstage-0.0.1-x86_64.AppImage",
        "podstage-client.AppImage",
    ] {
        let paths = running(&world, name, b"other");
        assert!(packages.locate(&paths).is_none(), "{name}");
    }
    let paths = running(&world, &asset(), b"mine");
    let found = packages.locate(&paths).expect("the running AppImage");
    assert_eq!(found.source, Source::Running);
    assert_eq!(found.size, 4);
    assert_eq!(found.sha256, sha(b"mine"));
    assert_eq!(read(found.file), b"mine");
}

#[test]
fn test_locate_takes_the_running_then_the_checkout_then_the_fetched_release() {
    covers!("F-UPD-01");
    let world = World::new();
    let checkout = world.root().join("checkout");
    put(&checkout.join("Cargo.toml"), b"[workspace]\n");
    let mut paths = world.paths();
    paths.exe = Some(checkout.join("target/x86_64-unknown-linux-musl/release/podstage"));
    let packages = Packages::default();
    assert!(packages.locate(&paths).is_none());
    fetched(&world, b"release", &sha(b"release"));
    assert_eq!(packages.locate(&paths).unwrap().source, Source::Fetched);
    put(&checkout.join("dist").join(asset()), b"built");
    assert_eq!(packages.locate(&paths).unwrap().source, Source::Checkout);
    paths.appimage = running(&world, &asset(), b"running").appimage;
    assert_eq!(packages.locate(&paths).unwrap().source, Source::Running);
    // Without the workspace manifest the folder is no checkout.
    paths.appimage = None;
    fs::remove_file(checkout.join("Cargo.toml")).unwrap();
    assert_eq!(packages.locate(&paths).unwrap().source, Source::Fetched);
}

#[test]
fn test_a_fetched_release_that_does_not_match_its_checksum_is_not_served() {
    covers!("F-UPD-01");
    let world = World::new();
    let file = fetched(&world, b"release", &sha(b"another"));
    let packages = Packages::default();
    assert!(packages.locate(&world.paths()).is_none());
    fs::remove_file(file.with_extension("AppImage.sha256")).unwrap();
    assert!(packages.locate(&world.paths()).is_none());
}

#[test]
fn test_sha256_cached_while_mtime_and_size_hold() {
    covers!("T-CLK-01", "F-UPD-01");
    let world = World::new();
    let paths = running(&world, &asset(), b"first");
    let file = paths.appimage.clone().unwrap();
    let at = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let touch = |bytes: &[u8], at| {
        fs::write(&file, bytes).unwrap();
        File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(at)
            .unwrap();
    };
    touch(b"first", at);
    let packages = Packages::default();
    assert_eq!(packages.locate(&paths).unwrap().sha256, sha(b"first"));
    // Same size and mtime: not hashed again.
    touch(b"SECON", at);
    let cached = packages.locate(&paths).unwrap();
    assert_eq!(cached.sha256, sha(b"first"));
    assert_eq!(read(cached.file), b"SECON");
    touch(b"SECON", at + Duration::from_secs(1));
    assert_eq!(packages.locate(&paths).unwrap().sha256, sha(b"SECON"));
    touch(b"longer one", at + Duration::from_secs(1));
    assert_eq!(packages.locate(&paths).unwrap().sha256, sha(b"longer one"));
}

fn output_of(cmd: &Cmd) -> PathBuf {
    let at = cmd.args.iter().position(|a| a == "--output").unwrap();
    PathBuf::from(&cmd.args[at + 1])
}

/// A curl that answers the `.sha256` with `sum` and the asset with `bytes`.
fn curl(world: &World, sum: String, bytes: &'static [u8]) {
    world
        .run()
        .on("curl", [] as [&str; 0])
        .answer_with(move |cmd| {
            let url = cmd.args.last().unwrap().to_str().unwrap();
            assert!(url.starts_with("https://github.com/slooock-dev/podstage/releases/download/v"));
            let body = if url.ends_with(".sha256") {
                sum.clone().into_bytes()
            } else {
                bytes.to_vec()
            };
            fs::write(output_of(cmd), body).unwrap();
            Outcome::Ran {
                status: 0,
                out: String::new(),
                err: String::new(),
                truncated: false,
            }
        });
}

#[test]
fn test_fetch_stores_the_release_and_its_checksum() {
    covers!("F-CLI-14", "F-PKG-04");
    let world = World::new();
    let dir = clientpkg::fetch_dir(&world.paths());
    put(&dir.join("podstage-0.0.1-x86_64.AppImage"), b"old");
    put(&dir.join(".podstage-9-x86_64.AppImage.1.part"), b"half");
    curl(&world, format!("{}  x\n", sha(b"release")), b"release");
    let done = clientpkg::fetch(&world.ctx(), VERSION).unwrap();
    assert_eq!(done, dir.join(asset()));
    let found = Packages::default().locate(&world.paths()).unwrap();
    assert_eq!(found.source, Source::Fetched);
    assert_eq!(found.sha256, sha(b"release"));
    let mut names: Vec<String> = fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    assert_eq!(names, [asset(), format!("{}.sha256", asset())]);
}

#[test]
fn test_fetch_leaves_nothing_behind_on_a_failure() {
    covers!("F-CLI-14");
    let world = World::new();
    let dir = clientpkg::fetch_dir(&world.paths());
    let empty = |dir: &Path| fs::read_dir(dir).unwrap().next().is_none();
    for sum in ["not a checksum".to_owned(), sha(b"another")] {
        let world = World::new();
        let dir = clientpkg::fetch_dir(&world.paths());
        curl(&world, sum, b"release");
        let err = clientpkg::fetch(&world.ctx(), VERSION).unwrap_err();
        assert_eq!(err.code, Code::Internal, "{err}");
        assert!(empty(&dir), "{err}");
    }
    world.run().on("curl", [] as [&str; 0]).no_answer();
    let err = clientpkg::fetch(&world.ctx(), VERSION).unwrap_err();
    assert_eq!(err.code, Code::NoAnswer);
    assert!(empty(&dir));
}

#[test]
fn test_fetch_without_curl_names_it() {
    covers!("F-CLI-14");
    let world = World::new();
    world.run().on("curl", [] as [&str; 0]).not_found();
    let err = clientpkg::fetch(&world.ctx(), VERSION).unwrap_err();
    assert!(err.detail.contains("curl is not installed"), "{err}");
}

#[test]
fn test_the_install_script_takes_no_unchecked_value() {
    covers!("R-SRV-05", "T-AUT-08");
    for bad in [
        "a';rm -rf ~;'.lan:47800",
        "$(id):47800",
        "host:47800 x",
        "host:47800'",
        "host:port",
        "host:",
        "host",
        "Host:47800",
        "-host:47800",
        "[::1';x]:47800",
        "host:478000",
    ] {
        assert!(clientpkg::install_script(bad, "ABC234").is_none(), "{bad}");
    }
    for bad in ["abc234", "ABC23", "ABC2345", "ABC';2", "ABC 34"] {
        assert!(
            clientpkg::install_script("192.168.1.50:47800", bad).is_none(),
            "{bad}"
        );
    }
    for host in [
        "192.168.1.50:47800",
        "podstage.local:47800",
        "[fe80::1]:47800",
    ] {
        let script = clientpkg::install_script(host, "ABC234").unwrap();
        assert!(script.contains(&format!("host='{host}'\n")), "{script}");
        assert!(script.contains("code='ABC234'\n"), "{script}");
        assert!(!script.contains("{{"), "{script}");
    }
}

#[test]
fn test_a_live_invite_on_a_name_the_command_cannot_carry_gets_a_script() {
    // The Host guard admits `_` in a name, the shell command does not: a
    // 200 script that says what to use, never a status curl prints as a
    // bare number.
    covers!("R-SRV-05", "T-AUT-08");
    for host in ["stream_a.local:47800", "-podstage:47800", "podstage"] {
        let script = clientpkg::live_script(host, "ABC234");
        assert_eq!(script, clientpkg::HOST_SCRIPT, "{host}");
        assert!(script.contains("the IP address of the host"), "{script}");
        assert!(!script.contains("ABC234"), "{script}");
    }
    assert_eq!(
        clientpkg::live_script("192.168.1.50:47800", "abc234"),
        clientpkg::DEAD_SCRIPT
    );
    assert_eq!(
        clientpkg::live_script("192.168.1.50:47800", "ABC234"),
        clientpkg::install_script("192.168.1.50:47800", "ABC234").unwrap()
    );
}

#[test]
fn test_the_scripts_pass_shellcheck() {
    covers!("R-SRV-05");
    for script in [
        clientpkg::DEAD_SCRIPT.to_owned(),
        clientpkg::NO_PACKAGE_SCRIPT.to_owned(),
        clientpkg::HOST_SCRIPT.to_owned(),
        clientpkg::install_script("192.168.1.50:47800", "ABC234").unwrap(),
    ] {
        let world = World::new();
        let file = world.root().join("install.sh");
        fs::write(&file, &script).unwrap();
        let out = std::process::Command::new("shellcheck")
            .arg(&file)
            .output()
            .expect("shellcheck is in the development container");
        assert!(
            out.status.success(),
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            script
        );
    }
}

#[test]
fn test_the_invite_download_name_is_one_the_client_reads_back() {
    covers!("F-PKG-04");
    assert_eq!(
        clientpkg::invite_name("podstage.local", 47800, "ABC234"),
        "podstage-client_podstage.local_47800_ABC234.AppImage"
    );
    for (host, port, code) in [
        ("fe80::1", 47800, "ABC234"),
        ("my_host", 47800, "ABC234"),
        ("podstage", 0, "ABC234"),
        ("podstage", 47800, "ABC10O"),
        ("", 47800, "ABC234"),
    ] {
        assert_eq!(
            clientpkg::invite_name(host, port, code),
            clientpkg::DOWNLOAD_NAME
        );
    }
}
