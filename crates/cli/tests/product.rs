//! What the product build of `podstage` contains. `cargo test --workspace`
//! unifies features across the workspace, so a test hook of a library is
//! on in every test binary, this one included; only cargo's own feature
//! resolution of the product graph shows what `podstage` is built with.

use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// How long one `cargo tree` may take; it reads the lock file and the
/// local registry only (`--offline`), so far less is normal.
const CARGO_TREE_LIMIT: Duration = Duration::from_secs(120);

/// The features cargo resolves for `podstage-service` when building
/// `package` along `edges`. Fails when `cargo tree` runs past
/// [`CARGO_TREE_LIMIT`] (it is killed) or fails.
fn service_features(package: &str, edges: &str) -> String {
    let manifest = concat!(env!("CARGO_MANIFEST_DIR"), "/../../Cargo.toml");
    let mut child = Command::new(env!("CARGO"))
        .args([
            "tree",
            "--offline",
            "--manifest-path",
            manifest,
            "-p",
            package,
            "-e",
            edges,
            "--prefix",
            "none",
            "-f",
            "{p}|{f}",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start cargo tree");
    // Read both pipes on their own threads: a full pipe would stall the
    // child and the wait below would run into its limit.
    let mut stdout = child.stdout.take().unwrap();
    let mut stderr = child.stderr.take().unwrap();
    let out = std::thread::spawn(move || {
        let mut text = String::new();
        stdout.read_to_string(&mut text).map(|_| text)
    });
    let err = std::thread::spawn(move || {
        let mut text = String::new();
        stderr.read_to_string(&mut text).map(|_| text)
    });
    let deadline = Instant::now() + CARGO_TREE_LIMIT;
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!(
                "cargo tree for {package} ran past {} s and was killed",
                CARGO_TREE_LIMIT.as_secs()
            );
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let text = out.join().unwrap().unwrap();
    let errors = err.join().unwrap().unwrap();
    assert!(status.success(), "cargo tree for {package}: {errors}");
    let line = text
        .lines()
        .find(|l| l.starts_with("podstage-service "))
        .unwrap_or_else(|| panic!("no podstage-service in {text}"));
    line.split_once('|').unwrap().1.to_owned()
}

/// `podstage` cannot replace a route's handler: the service's test
/// feature `stand-ins` is off in its product graph, and on where the
/// service's own tests are built (so the check is not vacuous).
#[test]
fn test_the_product_build_has_no_stand_ins() {
    let product = service_features("podstage-cli", "normal,build");
    assert!(!product.contains("stand-ins"), "{product}");
    let tests = service_features("podstage-service", "normal,build,dev");
    assert!(tests.contains("stand-ins"), "{tests}");
}
