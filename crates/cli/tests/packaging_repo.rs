//! The packaging files of the repository: the release workflow and CI, the
//! client recipe, the control container and the Android bridge.

use std::fs;
use std::path::Path;
use std::process::Command;

use podstage_core::paths::Paths;
use podstage_testkit::covers;

#[path = "support/packaging.rs"]
mod packaging;

use packaging::{read, root, text};

/// The folder name `runtime_dir/<name>` of an instance-less install.
fn runtime_names() -> [String; 2] {
    let paths = Paths::under(Path::new("/r"));
    let name = |p: &Path| p.file_name().unwrap().to_str().unwrap().to_owned();
    [
        name(paths.api_socket().parent().unwrap()),
        name(&paths.shares_dir()),
    ]
}

#[test]
fn test_the_control_container() {
    covers!("F-SVC-06");
    let file = read("containers/control-rs/Containerfile");
    assert!(file.contains("podman-remote"), "{file}");
    assert!(file.contains("/usr/local/bin/podman"), "{file}");
    assert!(
        file.contains(r#"ENTRYPOINT ["podstage", "serve", "--bind", "lan"]"#),
        "{file}"
    );
    assert!(!file.contains("python"), "{file}");
    // The builder's toolchain is the workspace's.
    let channel = read("rust-toolchain.toml");
    let channel = channel
        .lines()
        .find_map(|l| l.strip_prefix("channel = "))
        .unwrap()
        .trim_matches('"');
    assert!(
        file.contains(&format!("toolchain install {channel}")),
        "{file}"
    );

    let compose = read("containers/control-rs/compose.yaml");
    let quadlet = read("containers/control-rs/podstage-control.container");
    // Without the host network the local rule's peer check sees no
    // process of the host, and every local caller is judged as a device.
    assert!(compose.contains("network_mode: host"), "{compose}");
    assert!(quadlet.contains("\nNetwork=host\n"), "{quadlet}");
    assert!(compose.contains("pid: host"), "{compose}");
    assert!(quadlet.contains("--pid=host"), "{quadlet}");
    let [api, sessions] = runtime_names();
    let mut both = vec![
        (".config/podstage", "${HOME}", "%h"),
        (".local/share/podstage", "${HOME}", "%h"),
        (".local/share/Steam", "${HOME}", "%h"),
    ];
    both.push((&api, "${XDG_RUNTIME_DIR}", "%t"));
    both.push((&sessions, "${XDG_RUNTIME_DIR}", "%t"));
    for (dir, in_compose, in_quadlet) in both {
        let line = format!("- {in_compose}/{dir}:{in_compose}/{dir}");
        assert!(compose.contains(&line), "{line}: {compose}");
        let line = format!("\nVolume={in_quadlet}/{dir}:{in_quadlet}/{dir}\n");
        assert!(quadlet.contains(&line), "{line}: {quadlet}");
    }
    assert!(compose.contains("podman/podman.sock:/run/podman.sock"));
    assert!(quadlet.contains("\nVolume=%t/podman/podman.sock:/run/podman.sock\n"));
    // A missing bind source stops the start: every one that is podstage's
    // is made first.
    assert!(
        quadlet.contains(&format!(
            "mkdir -p %t/{api} %t/{sessions} %h/.config/podstage %h/.local/share/podstage\n"
        )),
        "{quadlet}"
    );
    let made = compose
        .lines()
        .skip_while(|l| !l.contains("mkdir -p"))
        .take_while(|l| l.starts_with('#'))
        .collect::<Vec<_>>()
        .join(" ");
    for dir in [
        format!("$XDG_RUNTIME_DIR/{api}"),
        format!("$XDG_RUNTIME_DIR/{sessions}"),
        "$HOME/.config/podstage".to_owned(),
        "$HOME/.local/share/podstage".to_owned(),
    ] {
        assert!(made.contains(&dir), "{dir}: {made}");
    }
}

#[test]
fn test_the_control_image_installs_ip() {
    covers!("R-SVC-03", "T-API-06");
    let file = read("containers/control-rs/Containerfile");
    // The stage that runs: `ip` in the build stage would not reach it.
    let run = &file[file.rfind("\nFROM ").unwrap()..];
    let install: String = run
        .lines()
        .filter(|l| !l.trim_start().starts_with('#'))
        .collect::<Vec<_>>()
        .join("\n")
        .replace("\\\n", " ");
    let line = install
        .lines()
        .find(|l| l.contains("apt-get install"))
        .unwrap();
    let step = &line[line.find("apt-get install").unwrap()..];
    let step = &step[..step.find("&&").unwrap_or(step.len())];
    assert!(step.split_whitespace().any(|p| p == "iproute2"), "{step}");
}

/// The workspace does not load without `vendor/src`, so the build stage
/// fetches it before cargo runs.
#[test]
fn test_the_control_image_fetches_the_vendored_sources_before_cargo() {
    covers!("F-SVC-06");
    let file = read("containers/control-rs/Containerfile");
    let at = |part: &str| file.find(part).unwrap_or_else(|| panic!("no {part:?}"));
    let fetch = at("RUN tools/fetch_vendor.sh --image");
    assert!(at("COPY vendor/pins.toml") < fetch);
    assert!(at("COPY vendor/patches") < fetch);
    assert!(at("COPY tools/fetch_vendor.sh") < fetch);
    assert!(fetch < at("cargo build"));
}

/// The stream host starts PipeWire and WirePlumber in each session, and
/// ALSA's default device is `pipewire-alsa`'s. `pulseaudio-alsa` makes it the
/// pulse plugin and competes for it.
#[test]
fn test_the_session_image_runs_its_sound_on_pipewire() {
    covers!("F-RUN-05");
    let file = read("containers/session/Containerfile");
    let at = file.rfind("\nFROM ").unwrap();
    let steps = |stage: &str| {
        stage
            .lines()
            .filter(|l| !l.trim_start().starts_with('#'))
            .collect::<Vec<_>>()
            .join("\n")
            .replace("\\\n", " ")
    };
    let packages = |stage: &str| -> Vec<String> {
        let line = stage.lines().find(|l| l.contains("pacman -Su")).unwrap();
        let step = &line[line.find("pacman -Su").unwrap()..];
        let step = &step[..step.find("&&").unwrap()];
        step.split_whitespace().map(str::to_owned).collect()
    };
    let (build, session) = (steps(&file[..at]), steps(&file[at..]));
    let has = packages(&session);
    for name in [
        "pipewire",
        "pipewire-audio",
        "pipewire-pulse",
        "pipewire-alsa",
        "wireplumber",
        "lib32-pipewire",
        // Pulse clients, 64- and 32-bit, stay.
        "libpulse",
        "lib32-libpulse",
    ] {
        assert!(has.iter().any(|p| p == name), "{name}: {has:?}");
    }
    for name in ["pulseaudio", "pulseaudio-alsa"] {
        assert!(!has.iter().any(|p| p == name), "{name}: {has:?}");
    }
    // The stream host's build needs the headers and .pc files.
    let has = packages(&build);
    assert!(has.iter().any(|p| p == "libpipewire"), "{has:?}");
    // A missing part is silence in a session: the build fails on it instead.
    for check in [
        "pipewire --version",
        "wireplumber --version",
        "test -e /usr/lib/pipewire-0.3/libpipewire-module-protocol-pulse.so",
        "test -e /etc/alsa/conf.d/99-pipewire-default.conf",
        // 32-bit titles that play through ALSA.
        "test -e /usr/lib32/alsa-lib/libasound_module_pcm_pipewire.so",
    ] {
        assert!(session.contains(check), "{check}");
    }
}

/// The comment lines of a file as one line of words.
fn comments(text: &str) -> String {
    text.lines()
        .filter_map(|l| l.trim_start().strip_prefix('#'))
        .flat_map(str::split_whitespace)
        .collect::<Vec<_>>()
        .join(" ")
}

#[test]
fn test_the_control_container_states_the_nvidia_limit() {
    covers!("F-SVC-06");
    for file in [
        "Containerfile",
        "compose.yaml",
        "podstage-control.container",
    ] {
        let said = comments(&read(&format!("containers/control-rs/{file}")));
        for part in [
            "NVIDIA",
            "degraded, silently",
            "no nvidia-ctk",
            "hook-free CDI spec",
            "32-bit GL",
            "GLX",
            "DLSS",
            "not mounted",
        ] {
            assert!(said.contains(part), "{file} lacks {part:?}: {said}");
        }
    }
}

/// The recipe that ships the two client programs; the run itself is a
/// local or release step (it needs podman and the network).
#[test]
fn test_appimage_recipe_bundles_play_and_remote() {
    covers!("F-PKG-04", "F-PKG-03");
    let appimage = read("tools/build_appimage.sh");
    assert!(appimage.contains("tools/build_play.sh"), "{appimage}");
    for name in ["podstage-play", "podstage-remote"] {
        assert!(
            appimage.contains(&format!("\"$appdir/usr/bin/{name}\"")),
            "{name}"
        );
    }
    let play = read("tools/build_play.sh");
    // A pinned base, the static libraries and the run-time libraries the
    // binaries may need.
    assert!(play.contains("docker.io/library/rust@sha256:"), "{play}");
    assert!(play.contains("PKG_CONFIG_ALL_STATIC=1"), "{play}");
    for part in [
        "-p podstage-play",
        "-p podstage-remote",
        "tools/fetch_vendor.sh",
    ] {
        assert!(play.contains(part), "{part}");
    }
    for lib in ["libva.so.2", "libva-drm.so.2", "libdrm.so.2"] {
        assert!(play.contains(lib), "{lib}");
    }
    let release = read(".github/workflows/release.yml");
    let at = |part: &str| release.find(part).unwrap_or_else(|| panic!("no {part}"));
    assert!(at("tools/fetch_vendor.sh") < at("tools/build_appimage.sh"));
    for part in [".sha256", ".zsync"] {
        assert!(release.contains(part), "{part}");
    }
    // The migration guide links the script as a release asset: it is
    // uploaded with its checksum.
    for part in [
        "tools/migrate/podstage_migrate.py",
        "dist/podstage_migrate.py.sha256",
        "gh release upload \"$TAG\" dist/podstage_migrate.py dist/podstage_migrate.py.sha256",
    ] {
        assert!(release.contains(part), "{part}");
    }
}

/// R-AND-01: the page reaches the app through one bridge, injected into the
/// stored origin only and heard from its main frame only. The stream page has
/// its own, bound to the app's asset origin.
#[test]
fn test_bridge_is_bound_to_one_origin() {
    covers!("R-AND-01");
    let dir = root().join("clients/android/app/src/main/java/io/github/slooock_dev/podstage");
    let main = fs::read_to_string(dir.join("MainActivity.kt")).unwrap();
    let flat = main.split_whitespace().collect::<Vec<_>>().join(" ");
    let call = "addWebMessageListener(";
    assert_eq!(flat.matches(call).count(), 1, "{flat}");
    // Injected into the frames of the stored origin only.
    assert!(flat.contains("origin = host val view"), "{flat}");
    let listener = &flat[flat.find(call).unwrap()..];
    let listener = &listener[..listener.find("root.addView").expect("the end")];
    assert!(
        listener.starts_with("addWebMessageListener(view, BRIDGE, setOf(host))"),
        "{listener}"
    );
    // A message of a sub-frame or of another origin opens nothing.
    assert!(
        listener.contains("if (isMainFrame && originOf(source) == origin) onMessage("),
        "{listener}"
    );
    // The script that adds canPlay and play runs on the stored origin only,
    // and leaves sub-frames alone.
    assert!(
        flat.contains("addDocumentStartJavaScript(view, playBridge(canPlay()), setOf(host))"),
        "{flat}"
    );
    assert!(flat.contains("window !== window.top) return;"), "{flat}");

    let play = fs::read_to_string(dir.join("PlayActivity.kt")).unwrap();
    assert!(play.contains("addWebMessageListener(view, APP, setOf(ORIGIN))"));
    assert!(play.contains("if (!isMainFrame) return@addWebMessageListener"));

    for source in [&main, &play] {
        assert!(!source.contains("\"*\""), "a wildcard origin rule");
        assert!(
            !source.contains("addJavascriptInterface"),
            "an unbound bridge"
        );
    }
}

/// CI is one job on the pinned development container: a checkout has no
/// `vendor/src`, so the fetch comes before the first cargo call.
#[test]
fn test_ci_runs_the_gate() {
    covers!("F-PKG-08");
    let ci = read(".github/workflows/ci.yml");
    let jobs = ci.split_once("\njobs:\n").expect("jobs").1;
    let jobs: Vec<&str> = jobs
        .lines()
        .filter(|l| l.starts_with("  ") && !l.starts_with("   ") && l.ends_with(':'))
        .collect();
    assert_eq!(jobs.len(), 1, "{jobs:?}");
    let runs: Vec<&str> = ci
        .lines()
        .filter_map(|l| l.trim().trim_start_matches("- ").strip_prefix("run: "))
        .collect();
    assert_eq!(runs.first(), Some(&"tools/fetch_vendor.sh"), "{runs:?}");
    for wanted in [
        "tools/gate.sh --run true",
        "tools/gate.sh",
        "tools/gate.sh --run python3 -m unittest discover -s tools/migrate",
    ] {
        assert!(runs.contains(&wanted), "{wanted}: {runs:?}");
    }
    // The gate container sets it: a browser test fails instead of skipping.
    assert!(read("tools/gate.sh").contains("PODSTAGE_REQUIRE_BROWSER=1"));
}

#[test]
fn test_the_apk_is_built_by_hand_with_a_key_outside_the_repo() {
    covers!("F-PKG-05");
    // Without the SDK the script stops before it makes a key.
    let dir = tempfile::tempdir().unwrap();
    let out = Command::new(root().join("tools/build_apk.sh"))
        .env("ANDROID_HOME", dir.path().join("no-sdk"))
        .env("XDG_CONFIG_HOME", dir.path())
        .env_remove("PS_DISTROBOX")
        .output()
        .unwrap();
    assert!(!out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("no Android SDK"), "{}", text(&out));
    assert!(!dir.path().join("podstage").exists());
    // The key lies in the config folder, and no workflow builds the APK.
    let script = read("tools/build_apk.sh");
    assert!(
        script.contains("KEYDIR=${XDG_CONFIG_HOME:-$HOME/.config}/podstage"),
        "{script}"
    );
    for flow in [".github/workflows/ci.yml", ".github/workflows/release.yml"] {
        assert!(!read(flow).contains("build_apk"), "{flow}");
    }
}

/// The core embeds packaging files into its source bundle: one the control
/// container does not copy fails its build.
#[test]
fn test_the_control_container_copies_every_embedded_packaging_file() {
    covers!("F-SVC-06");
    let file = read("containers/control-rs/Containerfile");
    let copied: Vec<&str> = file
        .lines()
        .filter_map(|l| l.strip_prefix("COPY "))
        .filter_map(|l| l.split_whitespace().next())
        .collect();
    let bundle = read("crates/core/src/podman/image/bundle.rs");
    let embedded: Vec<&str> = bundle
        .split("checkout_file!(\"")
        .skip(1)
        .filter_map(|s| s.split('"').next())
        .filter(|p| p.starts_with("packaging/"))
        .collect();
    assert!(!embedded.is_empty());
    for path in embedded {
        assert!(
            copied.iter().any(|c| *c == "packaging" || *c == path),
            "{path} is not copied"
        );
    }
}
