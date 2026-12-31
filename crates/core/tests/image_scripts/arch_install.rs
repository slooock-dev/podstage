//! arch-install.sh: the packages of the image from one server, fetched
//! again when it does not deliver, in one transaction.

use super::*;

/// `pacman` notes each call and fails the first `fails` downloads (`-Suw`)
/// with `error`; `sleep` returns at once. The package cache holds a package
/// and the folder a real download step leaves; an install that succeeds
/// empties it.
fn install(fails: u32, error: &str) -> (Run, Vec<String>) {
    let scene = Scene::new();
    let cache = scene.path("cache");
    fs::create_dir_all(cache.join("download-x")).expect("cache folder");
    fs::write(cache.join("steam.pkg.tar.zst"), "x").expect("a package");
    fs::write(scene.path("record/error"), error).expect("pacman's error");
    let rec = scene.path("record");
    let rec = rec.display();
    scene.exe(
        "bin/pacman",
        &format!(
            "echo \"$*\" >> '{rec}/pacman'\n\
             case $1 in -Suw)\n\
             echo x >> '{rec}/fetches'\n\
             [ \"$(wc -l < '{rec}/fetches')\" -gt {fails} ] || {{ cat '{rec}/error' >&2; exit 1; }}\n\
             esac\n"
        ),
    );
    scene.exe("bin/sleep", "exit 0\n");
    let env = [("ARCH_INSTALL_CACHE", cache.clone())];
    let run = scene.run_env("arch-install.sh", &["steam", "mesa"], &env);
    let left = fs::read_dir(&cache).expect("the cache").count();
    assert_eq!(left == 0, run.code == Some(0), "{left} left");
    let calls = fs::read_to_string(scene.path("record/pacman")).expect("pacman ran");
    (run, calls.lines().map(str::to_owned).collect())
}

const KEYS: &str = "-Sy --noconfirm --needed archlinux-keyring";
const FETCH: &str = "-Suw --noconfirm --needed steam mesa";
const INSTALL: &str = "-Su --noconfirm --needed steam mesa";
const NETWORK: &str = "error: failed retrieving file 'mesa-1-x86_64.pkg.tar.zst' from \
    archive.archlinux.org : The requested URL returned error: 503\n\
    warning: failed to retrieve some files\n";

#[test]
fn test_packages_install_in_one_transaction_after_their_download() {
    podstage_testkit::covers!("F-RUN-05");
    let (run, calls) = install(0, "");
    assert_eq!(run.code, Some(0), "{}", run.stderr);
    assert_eq!(calls, [KEYS, FETCH, INSTALL]);
}

#[test]
fn test_a_download_that_fails_runs_again() {
    podstage_testkit::covers!("F-RUN-05");
    let (run, calls) = install(2, NETWORK);
    assert_eq!(run.code, Some(0), "{}", run.stderr);
    assert_eq!(calls, [KEYS, FETCH, KEYS, FETCH, KEYS, FETCH, INSTALL]);
    assert!(!run.stderr.contains("podstage: "), "{}", run.stderr);
}

/// Nothing is installed from a partial download, and the last line names
/// the server for the build's error (`image::build`).
#[test]
fn test_a_server_that_never_delivers_ends_the_build_with_its_name() {
    podstage_testkit::covers!("F-RUN-05");
    let (run, calls) = install(100, NETWORK);
    assert_eq!(run.code, Some(1), "{}", run.stderr);
    assert_eq!(calls.iter().filter(|c| *c == FETCH).count(), 5);
    assert!(!calls.iter().any(|c| c == INSTALL), "{calls:?}");
    let last = run.stderr.lines().last().unwrap_or_default();
    assert!(
        last.starts_with("podstage: ") && last.contains("archive.archlinux.org"),
        "{last}"
    );
}

/// What another try cannot mend ends the build at once, with pacman's own
/// error in the line the build's error starts with, not the network's.
#[test]
fn test_an_error_that_is_not_the_networks_ends_the_build_at_once() {
    podstage_testkit::covers!("F-RUN-05");
    let cases = [
        (
            "a full disk",
            "error: failed retrieving file 'steam-1-x86_64.pkg.tar.zst' from \
             archive.archlinux.org : Operation was aborted\n\
             error: failed retrieving file 'mesa-1-x86_64.pkg.tar.zst' from \
             archive.archlinux.org : Failure writing output to destination\n",
            "Failure writing output to destination",
        ),
        (
            "a package the archive lacks",
            "error: target not found: steam\n",
            "target not found: steam",
        ),
        (
            "a signature that does not hold",
            "warning: a new key\n\
             error: mesa: signature from \"A Packager <a@example.org>\" is invalid\n\
             error: failed to commit transaction (invalid or corrupted package (PGP signature))\n",
            "mesa: signature from \"A Packager <a@example.org>\" is invalid",
        ),
        ("no word", "", "it named no error"),
    ];
    for (what, error, said) in cases {
        let (run, calls) = install(100, error);
        assert_eq!(run.code, Some(1), "{what}: {}", run.stderr);
        assert_eq!(calls, [KEYS, FETCH], "{what}");
        assert!(run.stderr.starts_with(error), "{what}: {}", run.stderr);
        let last = run.stderr.lines().last().unwrap_or_default();
        assert!(
            last.starts_with("podstage: pacman stopped: ") && last.ends_with(said),
            "{what}: {last}"
        );
    }
}
