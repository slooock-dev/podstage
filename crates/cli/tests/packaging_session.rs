//! The files of the session image in the AppImage: what
//! `tools/build_appimage.sh` packages, and what it turns down.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output};

use podstage_core::podman::image::source_hash;
use podstage_testkit::covers;

#[path = "support/packaging.rs"]
mod packaging;
mod support;

use packaging::{
    BUILDER_HOME, SESSION_FILES, build, checkout, files, notices, path_as, script, session, text,
};
use support::Cli;

fn appdir(session: &Path, to: &Path, home: &Path, path: &str) -> Output {
    build()
        .env("HOME", home)
        .env("PATH", path)
        .arg("--binary")
        .arg(env!("CARGO_BIN_EXE_podstage"))
        .arg("--session")
        .arg(session)
        .arg("--appdir-only")
        .arg(to)
        .output()
        .unwrap()
}

/// They lie where `podstage runtime build` looks beside its own `bin`, with
/// their modes; without a stamp, or with a path of the builder, nothing is
/// packaged.
#[test]
fn test_the_appdir_holds_the_files_of_the_session_image() {
    covers!("F-PKG-03", "F-RUN-05");
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home/pkgtester");
    let path = path_as(dir.path(), "pkgtester");
    let given = session(dir.path(), &source_hash());
    let to = dir.path().join("AppDir");
    let out = appdir(&given, &to, &home, &path);
    assert!(out.status.success(), "{}", text(&out));
    let lib = to.join("usr/lib/podstage");
    let mut want: Vec<&str> = SESSION_FILES.to_vec();
    want.push("stamp");
    want.sort_unstable();
    assert_eq!(files(&lib), want);
    for name in SESSION_FILES {
        let mode = fs::metadata(lib.join(name)).unwrap().permissions().mode() & 0o777;
        let want = if name.ends_with(".json") {
            0o644
        } else {
            0o755
        };
        assert_eq!(mode, want, "{name}");
    }

    for name in SESSION_FILES {
        let held = format!("{}/.cargo/registry/src/x.rs", home.display());
        let kept = fs::read(given.join(name)).unwrap();
        fs::write(given.join(name), held).unwrap();
        let to = dir.path().join("marked");
        let out = appdir(&given, &to, &home, &path);
        assert!(!out.status.success(), "{name}: {}", text(&out));
        assert!(text(&out).contains("home or login"), "{}", text(&out));
        assert!(!to.exists());
        fs::write(given.join(name), kept).unwrap();
    }

    fs::remove_file(given.join("stamp")).unwrap();
    let out = appdir(&given, &dir.path().join("bare"), &home, &path);
    assert!(!out.status.success());
    assert!(text(&out).contains("no stamp in"), "{}", text(&out));
}

/// An AppImage whose own podstage turns the files down would compile on
/// every machine, silently: it is not made.
#[test]
fn test_files_the_packaged_podstage_turns_down_are_not_packaged() {
    covers!("F-PKG-03", "F-RUN-05");
    let dir = tempfile::tempdir().unwrap();
    let tools = dir.path().join("tools");
    // Reached only once the files were taken: writes no .zsync.
    script(
        &tools.join("appimagetool"),
        "#!/bin/sh\nfor a in \"$@\"; do out=$a; done\n: >\"$out\"\n",
    );
    script(&tools.join("runtime"), "");
    let notices = notices(dir.path());
    let package = |session: &Path| {
        let out = build()
            .arg("--binary")
            .arg(env!("CARGO_BIN_EXE_podstage"))
            .arg("--session")
            .arg(session)
            .arg("--notices")
            .arg(&notices)
            .arg("--out")
            .arg(dir.path().join("dist"))
            .env("APPIMAGETOOL", tools.join("appimagetool"))
            .env("APPIMAGE_RUNTIME", tools.join("runtime"))
            .output()
            .unwrap();
        assert!(!out.status.success(), "{}", text(&out));
        text(&out)
    };
    let good = session(&dir.path().join("good"), &source_hash());
    let said = package(&good);
    assert!(said.contains("wrote no"), "{said}");
    let foreign = session(&dir.path().join("foreign"), &"0".repeat(64));
    let said = package(&foreign);
    assert!(said.contains("belong to other sources"), "{said}");
    assert!(said.contains("not packaged"), "{said}");
}

/// Without `--session` the script has podman build the recipe's stage from
/// the folder the packaged podstage stages, and stamps what lies in its
/// `/out`: the packaged podstage takes it, and turns down one file less.
#[test]
fn test_the_script_stamps_what_the_recipe_compiled() {
    covers!("F-PKG-03", "F-RUN-05");
    let dir = tempfile::tempdir().unwrap();
    let (tree, bin) = (checkout(dir.path()), dir.path().join("bin"));
    let made = session(dir.path(), &source_hash());
    let stamp = fs::read_to_string(made.join("stamp")).unwrap();
    fs::remove_file(made.join("stamp")).unwrap();
    script(
        &bin.join("podman"),
        &format!(
            "#!/bin/sh\necho \"$1 $2 $3\" >>'{}/calls'\ncase $1 in\n\
             build) while [ $# -gt 1 ]; do [ $1 != --iidfile ] || echo an-id >\"$2\"; shift; done\n\
             test -f \"$1/source/Cargo.lock\" ;;\n\
             create) echo \"box-$2\" ;;\n\
             cp) [ \"$2\" = box-an-id:/out/. ] && cp -R '{}/.' \"$3\" ;;\nesac\n",
            dir.path().display(),
            made.display()
        ),
    );
    script(
        &tree.join("tools/gate.sh"),
        "#!/bin/sh\nmkdir -p target/session/notices && cd target/session/notices &&\n\
         touch rust-crates.txt rust-std.html ferriscope-crates.txt\n",
    );
    // Reached only once the files were taken: writes no .zsync.
    script(&bin.join("tool"), "#!/bin/sh\nexit 0\n");
    let podstage = env!("CARGO_BIN_EXE_podstage");
    let path = path_as(dir.path(), "pkgtester");
    let package = || {
        let mut cmd = Command::new("bash");
        cmd.arg(tree.join("tools/build_appimage.sh"))
            .args(["--binary", podstage, "--play", podstage])
            .args(["--remote", podstage, "--notices"])
            .arg(notices(dir.path()))
            .env("HOME", BUILDER_HOME)
            .env("PATH", format!("{}:{path}", bin.display()))
            .env("APPIMAGETOOL", bin.join("tool"))
            .env("APPIMAGE_RUNTIME", bin.join("tool"));
        text(&cmd.output().unwrap())
    };
    let said = package();
    assert!(said.contains("wrote no"), "{said}");
    let got = fs::read_to_string(tree.join("target/session/out/stamp")).unwrap();
    assert_eq!(got, stamp);
    let calls = fs::read_to_string(dir.path().join("calls")).unwrap();
    assert!(calls.starts_with("build --target host-source\n"), "{calls}");

    fs::remove_file(made.join(SESSION_FILES[1])).unwrap();
    let said = package();
    assert!(said.contains("names other files"), "{said}");
    assert!(said.contains("not packaged"), "{said}");
}

/// What tools/build_appimage.sh compiles the prebuilt files from: the
/// folder a build stages, and the hash its stamp needs.
#[test]
fn test_runtime_recipe_writes_the_build_folder() {
    covers!("F-CLI-05", "F-PKG-03");
    let cli = Cli::new();
    let dir = cli.root().join("recipe");
    let ran = cli.ok(&["runtime", "recipe", dir.to_str().unwrap()]);
    let hash = source_hash();
    assert_eq!(ran.out, format!("{hash}\nsource\n"));
    assert!(ran.err.contains("none came with"), "{ran:?}");
    for file in ["Containerfile", "source/Cargo.lock"] {
        assert!(dir.join(file).is_file(), "{file}");
    }
    assert!(!cli.calls().contains("podman"), "{}", cli.calls());
    // The stage removes what is no input: never in a folder that is in use.
    let again = cli.run(&["runtime", "recipe", dir.to_str().unwrap()]);
    assert_eq!(again.code, 1, "{again:?}");
    assert!(again.err.contains("is not empty"), "{again:?}");
}
