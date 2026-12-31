//! The license texts and notices that ship in the AppImage.

use std::fs;
use std::process::{Command, Stdio};

use podstage_testkit::covers;

#[path = "support/packaging.rs"]
mod packaging;

use packaging::{
    BUILDER_HOME, checkout, files, licenses, notices, path_as, read, root, session, text,
};

/// The rows of packaging/bundled.list, the list tools/build_play.sh links
/// from: the project and the file that holds its text.
fn bundled() -> Vec<(String, String)> {
    let list = read("packaging/bundled.list");
    let rows = list.lines().filter(|l| !l.starts_with('#'));
    rows.map(|row| {
        let mut fields = row.split('|');
        let (project, file) = (fields.next(), fields.next());
        (project.unwrap().to_owned(), file.unwrap().to_owned())
    })
    .collect()
}

#[test]
fn test_license_names_every_bundled_project() {
    covers!("F-PKG-04");
    let notice = read("NOTICE");
    let rows = bundled();
    assert!(rows.len() > 20, "{rows:?}");
    for (project, file) in &rows {
        assert!(notice.contains(project), "NOTICE lacks {project:?}");
        let file = if file == "LICENSE" {
            file.clone()
        } else {
            format!("LICENSES/{file}")
        };
        assert!(notice.contains(&file), "NOTICE lacks {file}");
        assert!(
            root().join(&file).metadata().is_ok_and(|m| m.len() > 200),
            "{file}"
        );
    }
    // Every license text belongs to a row or to a project NOTICE names alone.
    for name in licenses() {
        assert!(notice.contains(&name), "NOTICE does not name {name}");
    }
    // The build links the distribution's libraries from the same list.
    let build = read("tools/build_play.sh");
    for part in [
        "packaging/bundled.list",
        "vendor_static \"$name\" \"$lib\" \"$libs\" \"$requires\"",
        "done < <(rows deb)",
        "snapshot.debian.org/archive/debian/$SNAPSHOT",
        "build-manifest.txt",
        "/usr/share/doc/$package/copyright",
    ] {
        assert!(build.contains(part), "{part}");
    }
    assert!(
        !build.contains("lib/x86_64-linux-gnu/libz"),
        "a library beside the list"
    );
    // Every pin of the vendored sources is named.
    for line in read("vendor/pins.toml").lines() {
        if let Some(name) = line.strip_prefix("name = ") {
            let name = name.trim_matches('"');
            let shown = match name {
                "ffmpeg" => "FFmpeg",
                "sdl3" => "SDL3 ",
                "sdl3-ttf" => "SDL3_ttf",
                "enet" => "ENet",
                other => other,
            };
            assert!(notice.contains(shown), "{name}");
        }
    }
}

#[test]
fn test_appdir_holds_tracked_licenses_and_the_given_notices() {
    covers!("F-PKG-04");
    let dir = tempfile::tempdir().unwrap();
    let tree = checkout(dir.path());
    let notices = notices(dir.path());
    let session = session(dir.path(), "a hash");
    let bin = env!("CARGO_BIN_EXE_podstage");
    // The tree is a copy without the sources, so a login that names one of
    // their folders (a CI's "runner") is a mark of the debug binary: the
    // login is made up and names nothing the binary holds.
    let as_builder = path_as(dir.path(), "pkgtester");
    let run = |args: &[&str]| {
        let mut cmd = Command::new("bash");
        cmd.arg(tree.join("tools/build_appimage.sh"))
            .args(["--binary", bin, "--play", bin, "--remote", bin])
            .arg("--session")
            .arg(&session)
            .args(args)
            .env("HOME", BUILDER_HOME)
            .env("PATH", &as_builder)
            .stdin(Stdio::null());
        cmd.output().unwrap()
    };

    // An AppImage of given binaries needs their notices.
    let out = run(&["--out", dir.path().join("out").to_str().unwrap()]);
    assert!(!out.status.success());
    assert!(text(&out).contains("need --notices"), "{}", text(&out));

    let appdir = dir.path().join("AppDir");
    let out = run(&[
        "--notices",
        notices.to_str().unwrap(),
        "--appdir-only",
        appdir.to_str().unwrap(),
    ]);
    assert!(out.status.success(), "{}", text(&out));
    assert_eq!(
        files(&appdir.join("usr/share/licenses")),
        [
            "podstage/LICENSE",
            "podstage/MIT.txt",
            "podstage/NOTICE",
            "podstage/client/build-manifest.txt",
            "podstage/client/debian-packages.txt",
            "podstage/client/rust-crates.txt",
            "podstage/client/rust-std.html",
            "podstage/podstage/rust-crates.txt",
            "podstage/podstage/rust-std.html",
            "podstage/session/ferriscope-crates.txt",
            "podstage/session/rust-crates.txt",
            "podstage/session/rust-std.html",
        ]
    );

    // A notice folder without the Debian files stops the build.
    fs::remove_file(notices.join("client/debian-packages.txt")).unwrap();
    let out = run(&[
        "--notices",
        notices.to_str().unwrap(),
        "--appdir-only",
        dir.path().join("Static").to_str().unwrap(),
    ]);
    assert!(!out.status.success());
    assert!(text(&out).contains("no notice at"), "{}", text(&out));

    // A notice folder without the generated files stops the build.
    fs::remove_file(notices.join("client/rust-crates.txt")).unwrap();
    let out = run(&[
        "--notices",
        notices.to_str().unwrap(),
        "--appdir-only",
        dir.path().join("Other").to_str().unwrap(),
    ]);
    assert!(!out.status.success());
    assert!(text(&out).contains("no notice at"), "{}", text(&out));
}
