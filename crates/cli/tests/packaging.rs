//! The AppImage (`packaging/`, `tools/build_appimage.sh`): AppRun, what it
//! holds, and what an installed one writes into the unit and the menu entry.
//!
//! The full AppImage build downloads pinned tools, so it is ignored in the
//! gate: `tools/gate.sh --run cargo test -p podstage-cli --test packaging
//! -- --ignored`.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use podstage_core::podman::image::source_hash;
use podstage_testkit::covers;

#[path = "support/packaging.rs"]
mod packaging;

use packaging::{
    VERSION, build, files, licenses, notices, path_as, read, root, script, session, text,
};

/// The login of this process, as the build script reads it.
fn login() -> String {
    let out = Command::new("id").arg("-un").output().unwrap();
    assert!(out.status.success(), "{}", text(&out));
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

/// Whether a folder of the source tree is named `name`: such a login is no
/// mark of the builder.
fn source_folder(name: &str) -> bool {
    let out = Command::new("git")
        .arg("-C")
        .arg(root())
        .arg("ls-files")
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out));
    String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .any(|file| file.split('/').rev().skip(1).any(|part| part == name))
}

/// The build script refused to package into `appdir`, over a mark.
fn refused(cmd: &mut Command, appdir: &Path) {
    let out = cmd.arg("--appdir-only").arg(appdir).output().unwrap();
    assert!(!out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("home or login"), "{}", text(&out));
    assert!(!appdir.exists());
}

/// An AppDir whose three programs print their name and arguments, with
/// `os_release` in place of `/etc/os-release`.
fn apprun(dir: &Path, os_release: &str) -> PathBuf {
    let app = dir.join("App Dir");
    let release = dir.join("os-release");
    fs::write(&release, os_release).unwrap();
    let text = read("packaging/AppRun");
    assert!(text.contains("/etc/os-release"), "{text}");
    script(
        &app.join("AppRun"),
        &text.replace("/etc/os-release", release.to_str().unwrap()),
    );
    for name in ["podstage", "podstage-remote", "podstage-play"] {
        script(
            &app.join("usr/bin").join(name),
            &format!("#!/bin/sh\necho {name}\nfor a in \"$@\"; do printf '[%s]' \"$a\"; done\n"),
        );
    }
    app.join("AppRun")
}

/// What `apprun` runs: the program's name and its arguments.
fn ran(apprun: &Path, appimage: Option<&str>, args: &[&str]) -> (String, String) {
    let mut cmd = Command::new(apprun);
    cmd.args(args).env_remove("APPIMAGE").env_remove("ARGV0");
    if let Some(appimage) = appimage {
        cmd.env("APPIMAGE", appimage);
    }
    let out = cmd.output().unwrap();
    assert!(out.status.success(), "{}", text(&out));
    let out = String::from_utf8(out.stdout).unwrap();
    let (name, args) = out.split_once('\n').unwrap();
    (name.to_owned(), args.to_owned())
}

#[test]
fn test_apprun_routes_client_by_argument_name_and_steamos() {
    covers!("F-PKG-03", "F-PKG-04");
    let dir = tempfile::tempdir().unwrap();
    let app = apprun(dir.path(), "ID=fedora\nID_LIKE=\"steamos\"\n");
    let cli = |args: &str| ("podstage".to_owned(), args.to_owned());
    let client = |args: &str| ("podstage-remote".to_owned(), args.to_owned());
    let plain = Some("/home/a/podstage-0.10.5-x86_64.AppImage");
    assert_eq!(ran(&app, plain, &[]), cli("[open]"));
    assert_eq!(ran(&app, None, &[]), cli("[open]"));
    assert_eq!(ran(&app, plain, &["--version"]), cli("[--version]"));
    assert_eq!(ran(&app, plain, &["--tray"]), cli("[--tray]"));
    assert_eq!(
        ran(&app, plain, &["sandbox", "create", "a b", ""]),
        cli("[sandbox][create][a b][]")
    );
    assert_eq!(
        ran(&app, plain, &["client", "--host", "a b"]),
        client("[--host][a b]")
    );
    assert_eq!(ran(&app, plain, &["client"]), client(""));
    // The update check reads the version from this.
    assert_eq!(
        ran(&app, plain, &["client", "--version"]),
        client("[--version]")
    );
    // The download's file name, also in a folder that names no client.
    let downloaded = Some("/home/a/podstage-client_podstage_47800_ABC234.AppImage");
    assert_eq!(ran(&app, downloaded, &[]), client(""));
    assert_eq!(ran(&app, downloaded, &["--version"]), cli("[--version]"));
    assert_eq!(
        ran(&app, Some("/home/client/podstage.AppImage"), &[]),
        cli("[open]")
    );
    for release in ["ID=steamos\n", "NAME=x\nID=\"steamos\"\n"] {
        let dir = tempfile::tempdir().unwrap();
        let app = apprun(dir.path(), release);
        assert_eq!(ran(&app, plain, &[]), client(""), "{release}");
        assert_eq!(ran(&app, plain, &["doctor"]), cli("[doctor]"), "{release}");
    }
}

#[test]
fn test_unit_points_at_the_installed_path() {
    covers!("F-PKG-03", "F-PKG-06");
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let appimage = root.join("home/Applications/podstage.AppImage");
    script(&appimage, "#!/bin/sh\n");
    script(&root.join("bin/systemctl"), "#!/bin/sh\nexit 0\n");
    let podstage = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_podstage"))
            .args(args)
            .env_clear()
            .env("PATH", root.join("bin"))
            .env("HOME", root.join("home"))
            .env("XDG_CONFIG_HOME", root.join("home/.config"))
            .env("XDG_DATA_HOME", root.join("home/.local/share"))
            .env("XDG_RUNTIME_DIR", root.join("runtime"))
            .env("PODSTAGE_INSTANCE", "dev")
            .env("APPIMAGE", &appimage)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {}", text(&out));
    };
    podstage(&["desktop", "menu", "on"]);
    podstage(&["desktop", "autostart", "tray"]);
    let shown = appimage.display();
    let unit =
        fs::read_to_string(root.join("home/.config/systemd/user/podstage-dev.service")).unwrap();
    assert!(
        unit.contains(&format!("\nExecStart=\"{shown}\" serve\n")),
        "{unit}"
    );
    let entry =
        fs::read_to_string(root.join("home/.local/share/applications/podstage-dev.desktop"))
            .unwrap();
    assert!(
        entry.contains(&format!(
            "\nExec=env PODSTAGE_INSTANCE=dev \"{shown}\" open\n"
        )),
        "{entry}"
    );
}

#[test]
fn test_the_image_holds_the_host_and_the_client_programs() {
    covers!("F-PKG-03", "F-PKG-06");
    let dir = tempfile::tempdir().unwrap();
    let appdir = dir.path().join("AppDir");
    let out = build()
        .arg("--binary")
        .arg(env!("CARGO_BIN_EXE_podstage"))
        .arg("--appdir-only")
        .arg(&appdir)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out));

    // No loose web folder: the binary serves what it was built with, so a
    // copy here would change nothing, silently.
    let mut want = vec![
        ".DirIcon".to_owned(),
        "AppRun".to_owned(),
        "podstage.desktop".to_owned(),
        "podstage.svg".to_owned(),
        "usr/bin/podstage".to_owned(),
        "usr/bin/podstage-play".to_owned(),
        "usr/bin/podstage-remote".to_owned(),
        "usr/share/icons/hicolor/scalable/apps/podstage.svg".to_owned(),
        "usr/share/icons/hicolor/symbolic/apps/podstage-badged-symbolic.svg".to_owned(),
        "usr/share/icons/hicolor/symbolic/apps/podstage-symbolic.svg".to_owned(),
        "usr/share/metainfo/io.github.slooock_dev.podstage.appdata.xml".to_owned(),
    ];
    let shipped = licenses().into_iter();
    for file in shipped.chain(["LICENSE".to_owned(), "NOTICE".to_owned()]) {
        want.push(format!("usr/share/licenses/podstage/{file}"));
    }
    want.sort();
    assert_eq!(files(&appdir), want);
    let executable: Vec<String> = files(&appdir)
        .into_iter()
        .filter(|f| {
            let meta = fs::symlink_metadata(appdir.join(f)).unwrap();
            meta.is_file() && meta.permissions().mode() & 0o111 != 0
        })
        .collect();
    assert_eq!(
        executable,
        [
            "AppRun",
            "usr/bin/podstage",
            "usr/bin/podstage-play",
            "usr/bin/podstage-remote"
        ]
    );
    // Readable by others: a mount that enforces modes fails otherwise.
    let mode = |f: &str| fs::metadata(appdir.join(f)).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode("AppRun"), 0o755);
    assert_eq!(mode("usr/bin/podstage"), 0o755);
    assert_eq!(mode("usr/share"), 0o755);
}

#[test]
fn test_the_metainfo_names_this_version_and_the_menu_entry() {
    covers!("T-PKG-01", "F-PKG-06");
    let meta = read("packaging/metainfo.xml");
    let newest = meta
        .split("<release ")
        .nth(1)
        .expect("a release")
        .split('>')
        .next()
        .unwrap();
    assert!(
        newest.contains(&format!("version=\"{VERSION}\"")),
        "{newest}"
    );
    assert!(newest.contains("date=\"20"), "{newest}");
    assert!(meta.contains("<id>io.github.slooock_dev.podstage</id>"));
    assert!(meta.contains("<launchable type=\"desktop-id\">podstage.desktop</launchable>"));
    let entry = read("packaging/podstage.desktop");
    assert!(entry.contains("\nIcon=podstage\n"), "{entry}");
    assert!(entry.contains("\nExec=podstage\n"), "{entry}");
    // The APK takes its version from the workspace manifest.
    let gradle = read("clients/android/app/build.gradle.kts");
    assert!(
        gradle.contains("rootProject.file(\"../../Cargo.toml\")"),
        "{gradle}"
    );
}

#[test]
fn test_the_build_fails_without_its_tools_or_a_zsync_file() {
    covers!("T-PKG-02", "F-PKG-03");
    let dir = tempfile::tempdir().unwrap();
    let tools = dir.path().join("tools");
    // Writes the AppImage (the last argument) and no .zsync.
    script(
        &tools.join("appimagetool"),
        "#!/bin/sh\nfor a in \"$@\"; do out=$a; done\n: >\"$out\"\n",
    );
    script(&tools.join("runtime"), "");
    let notices = notices(dir.path());
    let session = session(dir.path(), &source_hash());
    let run = |path: Option<&Path>| {
        let mut cmd = build();
        cmd.arg("--notices").arg(&notices);
        cmd.arg("--session").arg(&session);
        cmd.arg("--binary")
            .arg(env!("CARGO_BIN_EXE_podstage"))
            .arg("--out")
            .arg(dir.path().join("dist"))
            .env("APPIMAGETOOL", tools.join("appimagetool"))
            .env("APPIMAGE_RUNTIME", tools.join("runtime"));
        if let Some(path) = path {
            cmd.env("PATH", path);
        }
        cmd.output().unwrap()
    };
    let out = run(None);
    assert!(!out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("zsync"), "{}", text(&out));

    let empty = dir.path().join("empty");
    fs::create_dir(&empty).unwrap();
    let out = Command::new("/bin/bash")
        .arg(root().join("tools/build_appimage.sh"))
        .env_clear()
        .env("PATH", &empty)
        .output()
        .unwrap();
    assert!(!out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("missing tool"), "{}", text(&out));
}

#[test]
fn test_the_packaged_binary_names_no_home() {
    covers!("F-PKG-03");
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home/builder");
    // A given binary that holds the home or the login as a path part.
    // The login is made up: the real one may name a source folder.
    let as_builder = path_as(dir.path(), "builder");
    for (n, held) in [
        format!("{}/.cargo/registry/src/x.rs", home.display()),
        "/srv/builder/podstage/crates/core/src/x.rs".to_owned(),
    ]
    .iter()
    .enumerate()
    {
        let binary = dir.path().join(format!("given-{n}"));
        fs::write(&binary, format!("\x7fELF\0{held}\0")).unwrap();
        let mut cmd = build();
        cmd.env("HOME", &home)
            .env("PATH", &as_builder)
            .arg("--binary")
            .arg(&binary);
        refused(&mut cmd, &dir.path().join(format!("given-{n}.AppDir")));
    }
    // The real program passes for this builder.
    let mut cmd = build();
    cmd.env("HOME", &home)
        .arg("--binary")
        .arg(env!("CARGO_BIN_EXE_podstage"));
    let appdir = dir.path().join("real.AppDir");
    let out = cmd.arg("--appdir-only").arg(&appdir).output().unwrap();
    assert!(out.status.success(), "{}", text(&out));

    // The script's own build: here (the development container) it runs
    // cargo in place, with the registry and the checkout remapped; what it
    // built is judged as a given binary is.
    assert!(
        Path::new("/run/.containerenv").exists(),
        "the packaging tests run in the development container (tools/gate.sh)"
    );
    let bin = dir.path().join("bin");
    // `cargo xtask embedded` answers EMBEDDED (default 0) and builds nothing.
    script(
        &bin.join("cargo"),
        "#!/bin/sh\nprintf '%s\\n' \"$*\" >>\"$CALLS\"\n\
         if [ \"$2\" = notices ]; then\n\
         while [ $# -gt 0 ]; do case $1 in --out|--std) mkdir -p \"${2%/*}\" && : >\"$2\";; esac; shift; done\n\
         exit 0; fi\n\
         [ \"$1\" = xtask ] && exit \"${EMBEDDED:-0}\"\n\
         printf '%s' \"$CARGO_ENCODED_RUSTFLAGS\" >\"$FLAGS\"\n\
         out=$CARGO_TARGET_DIR/x86_64-unknown-linux-musl/release\n\
         mkdir -p \"$out\" && printf '%s' \"$HELD\" >\"$out/podstage\"\n",
    );
    // `file` as it describes the build: static unless LINKED says otherwise.
    script(
        &bin.join("file"),
        "#!/bin/sh\necho \"ELF 64-bit LSB executable, x86-64, ${LINKED:-static-pie linked}\"\n",
    );
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let flags = dir.path().join("flags");
    let calls = dir.path().join("calls");
    let own = |held: &str| {
        let mut cmd = build();
        cmd.env("HOME", &home)
            .env_remove("CARGO_HOME")
            .env("PATH", &path)
            .env("CARGO_TARGET_DIR", dir.path().join("target"))
            .env("FLAGS", &flags)
            .env("CALLS", &calls)
            .env("HELD", held);
        cmd
    };
    // An untracked file in an embedded folder stops the build before cargo
    // builds anything.
    let appdir = dir.path().join("own-untracked.AppDir");
    let out = own("/cargo/registry/src/x.rs")
        .env("EMBEDDED", "1")
        .arg("--appdir-only")
        .arg(&appdir)
        .output()
        .unwrap();
    assert!(!out.status.success(), "{}", text(&out));
    assert!(!appdir.exists());
    assert_eq!(fs::read_to_string(&calls).unwrap(), "xtask embedded\n");
    fs::remove_file(&calls).unwrap();
    let leak = format!("{}/.cargo/registry/src/x.rs", home.display());
    refused(&mut own(&leak), &dir.path().join("own-0.AppDir"));
    let out = own("/cargo/registry/src/x.rs")
        .arg("--appdir-only")
        .arg(dir.path().join("own-1.AppDir"))
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out));
    // A dynamic build runs only beside the builder's libc: not packaged.
    let appdir = dir.path().join("own-2.AppDir");
    let out = own("/cargo/registry/src/x.rs")
        .env("LINKED", "dynamically linked")
        .arg("--appdir-only")
        .arg(&appdir)
        .output()
        .unwrap();
    assert!(!out.status.success(), "{}", text(&out));
    assert!(
        text(&out).contains("not a static executable"),
        "{}",
        text(&out)
    );
    assert!(!appdir.exists());
    // Each build ran the check first.
    let calls = fs::read_to_string(&calls).unwrap();
    let calls: Vec<&str> = calls.lines().collect();
    assert_eq!(calls.len(), 9, "{calls:?}");
    for run in calls.chunks(3) {
        assert_eq!(run[0], "xtask embedded", "{calls:?}");
        assert!(run[1].starts_with("build --release --locked"), "{calls:?}");
        assert!(run[2].starts_with("xtask notices "), "{calls:?}");
    }
    let flags = fs::read_to_string(&flags).unwrap();
    let flags: Vec<&str> = flags.split('\x1f').collect();
    let checkout = fs::canonicalize(root()).unwrap();
    assert_eq!(
        flags,
        [
            format!("--remap-path-prefix={}/.cargo=/cargo", home.display()),
            format!("--remap-path-prefix={}=/podstage", checkout.display()),
        ]
    );
}

#[test]
fn test_a_login_that_names_a_source_folder_is_no_mark() {
    covers!("F-PKG-03");
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home/runner");
    assert!(source_folder("runner"));
    let as_runner = path_as(dir.path(), "runner");
    let given = |name: &str, held: &str| {
        let binary = dir.path().join(name);
        fs::write(&binary, format!("\x7fELF\0{held}\0")).unwrap();
        let mut cmd = build();
        cmd.env("HOME", &home)
            .env("PATH", &as_runner)
            .arg("--binary")
            .arg(&binary);
        cmd
    };
    let out = given("source", "/podstage/crates/core/src/runner/mod.rs")
        .arg("--appdir-only")
        .arg(dir.path().join("source.AppDir"))
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out));
    let leak = format!("{}/.cargo/registry/src/x.rs", home.display());
    refused(&mut given("home", &leak), &dir.path().join("home.AppDir"));
}

#[test]
#[ignore = "downloads the pinned AppImage tools and builds a release binary"]
fn test_the_appimage_builds_and_runs() {
    covers!("F-PKG-03", "T-PKG-02");
    let dir = tempfile::tempdir().unwrap();
    let out = build().arg("--out").arg(dir.path()).output().unwrap();
    assert!(out.status.success(), "{}", text(&out));
    let image = dir
        .path()
        .join(format!("podstage-{VERSION}-x86_64.AppImage"));
    let zsync = dir
        .path()
        .join(format!("podstage-{VERSION}-x86_64.AppImage.zsync"));
    assert!(zsync.is_file(), "{}", text(&out));
    let run = Command::new(&image)
        .args(["--appimage-extract-and-run", "--version"])
        .env("TMPDIR", dir.path())
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&run.stdout),
        format!("podstage {VERSION}\n"),
        "{}",
        text(&run)
    );
    let extracted = Command::new(&image)
        .arg("--appimage-extract")
        .current_dir(dir.path())
        .output()
        .unwrap();
    assert!(extracted.status.success(), "{}", text(&extracted));
    let binary = dir.path().join("squashfs-root/usr/bin/podstage");
    // The registry and the checkout are remapped: no path of this machine.
    let bytes = fs::read(&binary).unwrap();
    let holds = |mark: &str| bytes.windows(mark.len()).any(|w| w == mark.as_bytes());
    for mark in ["/cargo-home/", "/work/"] {
        assert!(!holds(mark), "the binary holds {mark}");
    }
    let login = login();
    if !source_folder(&login) {
        assert!(!holds(&format!("/{login}/")), "the binary holds /{login}/");
    }
    assert!(holds("/cargo/registry/src/"));
    let kind = Command::new("file").arg(&binary).output().unwrap();
    let kind = String::from_utf8_lossy(&kind.stdout);
    assert!(
        kind.contains("static-pie linked") || kind.contains("statically linked"),
        "{kind}"
    );
}
