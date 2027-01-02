//! What a release download has to be before a byte of it is used: fetched
//! from the project's own pages, within its limits, and what the checksum
//! beside it says. Whoever holds those pages chooses file and checksum, so
//! nothing here tells a forged release from a real one.

use std::fs;
use std::path::PathBuf;

use podstage_core::run::{Cmd, Outcome};
use podstage_core::setup::clientpkg;
use podstage_core::setup::release::{self, DOWNLOADS, RELEASE_PAGES, RELEASES_API, asset_name};
use podstage_proto::Code;
use podstage_testkit::{World, covers};
use sha2::{Digest, Sha256};

const VERSION: &str = "1.2.3";
const BYTES: &[u8] = b"a release";

fn sha(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The address of a build: GitHub over https. A tree changed for a trial
/// fails here.
#[test]
fn test_a_build_takes_releases_from_github() {
    covers!("F-UPD-04");
    assert_eq!(
        RELEASES_API,
        "https://api.github.com/repos/slooock-dev/podstage/releases/latest"
    );
    for page in [RELEASE_PAGES, DOWNLOADS] {
        assert!(
            page.starts_with("https://github.com/slooock-dev/podstage/releases/"),
            "{page}"
        );
    }
}

/// A trial build prints the version of a shipped one; its log tells them
/// apart.
#[test]
fn test_a_trial_build_says_so_in_its_log() {
    covers!("F-UPD-04");
    assert_eq!(release::trial(DOWNLOADS), None);
    for other in [
        "http://127.0.0.1:8000/slooock-dev/podstage/releases/download/",
        "https://github.com.example.org/slooock-dev/podstage/releases/download/",
        "https://github.com/somebody/podstage/releases/download/",
    ] {
        let said = release::trial(other).unwrap();
        assert!(said.contains(other), "{said}");
    }
}

fn output_of(cmd: &Cmd) -> PathBuf {
    let at = cmd.args.iter().position(|a| a == "--output").unwrap();
    PathBuf::from(&cmd.args[at + 1])
}

/// A release server: the AppImage's `bytes` and, when given, what lies in
/// its `.sha256`; anything else is curl's answer to a 404.
fn serves(world: &World, bytes: &'static [u8], sum: Option<String>) {
    world
        .run()
        .on("curl", [] as [&str; 0])
        .answer_with(move |cmd| {
            let url = cmd.args.last().unwrap().to_str().unwrap();
            let asset = format!("{DOWNLOADS}v{VERSION}/{}", asset_name(VERSION));
            let body = match url.strip_prefix(&asset) {
                Some("") => Some(bytes.to_vec()),
                Some(".sha256") => sum.clone().map(String::into_bytes),
                _ => None,
            };
            let (status, err) = match body {
                Some(body) => {
                    fs::write(output_of(cmd), body).unwrap();
                    (0, "")
                }
                None => (22, "The requested URL returned error: 404"),
            };
            Outcome::Ran {
                status,
                out: String::new(),
                err: err.to_owned(),
                truncated: false,
            }
        });
}

/// The addresses asked for, in order.
fn asked(world: &World) -> Vec<String> {
    let calls = world.run().calls();
    let last = calls.iter().map(|c| c.args.last().unwrap());
    last.map(|url| url.to_string_lossy().into_owned()).collect()
}

/// Two requests, both for this version's own assets, the checksum first.
#[test]
fn test_a_release_is_its_file_and_the_checksum_beside_it() {
    covers!("F-UPD-04", "F-CLI-14");
    let asset = asset_name(VERSION);
    let hash = sha(BYTES);
    // The bare hash, as the release workflow writes it, and a line of
    // sha256sum in its text and its binary form.
    for sum in [
        format!("{hash}\n"),
        hash.to_uppercase(),
        format!("{hash}  {asset}\n"),
        format!("{hash} *{asset}\n"),
    ] {
        let world = World::new();
        serves(&world, BYTES, Some(sum));
        let done = clientpkg::fetch(&world.ctx(), VERSION).unwrap();
        assert_eq!(fs::read(&done).unwrap(), BYTES);
        let file = format!("{DOWNLOADS}v{VERSION}/{asset}");
        assert_eq!(asked(&world), [format!("{file}.sha256"), file]);
    }
}

/// A checksum file that is missing, of another file or of several is none,
/// and the AppImage is not even asked for.
#[test]
fn test_a_checksum_that_is_not_this_files_alone_is_refused() {
    covers!("F-UPD-04", "F-CLI-14");
    let asset = asset_name(VERSION);
    let (hash, other) = (sha(BYTES), sha(b"another"));
    let mut sums = vec![None];
    sums.extend(
        [
            String::new(),
            "not a checksum".to_owned(),
            hash[1..].to_owned(),
            format!("{hash}  {}\n", asset_name("1.2.2")),
            format!("{hash}  ./{asset}\n"),
            format!("{hash}\n{other}\n"),
            format!("{hash}  {asset}\n{other}  {asset}\n"),
            format!("{other}  {}\n{hash}  {asset}\n", asset_name("1.2.2")),
        ]
        .map(Some),
    );
    for sum in sums {
        let world = World::new();
        let what = format!("{sum:?}");
        serves(&world, BYTES, sum);
        let err = clientpkg::fetch(&world.ctx(), VERSION).expect_err(&what);
        assert_eq!(err.code, Code::UpdateFailed, "{what}: {err}");
        assert_eq!(asked(&world).len(), 1, "{what}");
        let left = fs::read_dir(clientpkg::fetch_dir(&world.paths())).unwrap();
        assert_eq!(left.count(), 0, "{what}");
    }
}

/// curl reads no config file, speaks https only, on a redirect too, and stops
/// at a size; an answer past it is refused also when curl let it through.
#[test]
fn test_a_download_is_bounded() {
    covers!("F-UPD-04");
    let world = World::new();
    serves(&world, BYTES, Some("x".repeat(64 << 10)));
    let err = clientpkg::fetch(&world.ctx(), VERSION).unwrap_err();
    assert_eq!(err.code, Code::UpdateFailed, "{err}");
    assert_eq!(err.detail, release::NO_DOWNLOAD);

    let world = World::new();
    serves(&world, BYTES, Some(sha(BYTES)));
    clientpkg::fetch(&world.ctx(), VERSION).unwrap();
    for call in world.run().calls() {
        let args: Vec<String> = call
            .args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(args[0], "-q");
        for (flag, value) in [("--proto", "=https"), ("--proto-redir", "=https")] {
            let at = args.iter().position(|a| a == flag).unwrap();
            assert_eq!(args[at + 1], value, "{flag}");
        }
        // A server that only trickles does not hold the lane for long.
        for (flag, value) in [("--speed-limit", "10240"), ("--speed-time", "60")] {
            let at = args.iter().position(|a| a == flag).expect(flag);
            assert_eq!(args[at + 1], value, "{flag}");
        }
        let at = args.iter().position(|a| a == "--max-filesize").unwrap();
        let max: u64 = args[at + 1].parse().unwrap();
        assert!(max <= 1 << 30, "{max}");
        assert!(!call.env.iter().any(|(k, _)| k == "PATH"));
    }
    assert!(release::asset_name("1.0").ends_with("-x86_64.AppImage"));
}
