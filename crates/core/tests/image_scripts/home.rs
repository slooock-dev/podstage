//! `entrypoint.sh`'s HOME for the stream host: a folder of the image that
//! no session writes, so no program of the stream host (the Vulkan loader of
//! its probe, compositor and encoder above all) reads a file a game wrote
//! into the sandbox HOME. The sandbox HOME goes on to the app in its own
//! variable; the save watcher keeps it.

use super::*;

/// The stream host: records its HOME, the app HOME it was handed and the
/// XDG base folders it sees; with `watcher` waits up to 5 s for the
/// watcher's note; exits 0.
fn home_host(scene: &Scene, watcher: bool) {
    let rec = scene.path("record");
    let wait = if watcher {
        format!(
            "i=0\nwhile [ ! -s '{}/watcher.home' ] && [ $i -lt 100 ]; do sleep 0.05; i=$((i + 1)); done\n",
            rec.display()
        )
    } else {
        String::new()
    };
    scene.exe(
        HOST,
        &format!(
            "{wait}{{ echo \"HOME=$HOME\"\n\
             echo \"PS_APP_HOME=${{PS_APP_HOME-unset}}\"\n\
             echo \"XDG_CONFIG_HOME=${{XDG_CONFIG_HOME-unset}}\"\n\
             echo \"XDG_DATA_HOME=${{XDG_DATA_HOME-unset}}\"\n\
             echo \"XDG_CACHE_HOME=${{XDG_CACHE_HOME-unset}}\"\n\
             echo \"XDG_STATE_HOME=${{XDG_STATE_HOME-unset}}\"\n\
             echo \"XDG_RUNTIME_DIR=${{XDG_RUNTIME_DIR-unset}}\"\n\
             }} > '{rec}/host.env'\n\
             exit 0\n",
            rec = rec.display()
        ),
    );
}

/// The XDG base folders of the sandbox HOME, as a caller may set them.
fn xdg_of_home(scene: &Scene) -> Vec<(&'static str, PathBuf)> {
    vec![
        ("XDG_CONFIG_HOME", scene.path("home/.config")),
        ("XDG_DATA_HOME", scene.path("home/.local/share")),
        ("XDG_CACHE_HOME", scene.path("home/.cache")),
        ("XDG_STATE_HOME", scene.path("home/.local/state")),
    ]
}

#[test]
fn test_stream_host_runs_with_the_image_home_and_hands_the_sandbox_home_on() {
    podstage_testkit::covers!("F-IMG-03");
    for given in [false, true] {
        let scene = Scene::new();
        let rec = scene.path("record");
        // The watcher notes the HOME it runs with.
        scene.exe(
            EXEC,
            &format!(
                "echo \"$HOME ${{XDG_DATA_HOME-unset}}\" >> '{}/watcher.home'\nsleep 5\n",
                rec.display()
            ),
        );
        home_host(&scene, true);
        let _sock = scene.fill_share();
        let env = if given {
            xdg_of_home(&scene)
        } else {
            Vec::new()
        };
        let run = scene.run_env("entrypoint.sh", &["stream"], &env);
        assert_eq!(run.code, Some(0), "{given}: {}", run.stderr);
        let seen = fs::read_to_string(scene.path("record/host.env")).expect("host env");
        let want = format!(
            "HOME={}\n\
             PS_APP_HOME={}\n\
             XDG_CONFIG_HOME=unset\n\
             XDG_DATA_HOME=unset\n\
             XDG_CACHE_HOME=unset\n\
             XDG_STATE_HOME=unset\n\
             XDG_RUNTIME_DIR={}\n",
            scene.path(HOST_HOME).display(),
            scene.path("home").display(),
            scene.path("runtime").display(),
        );
        assert_eq!(seen, want, "{given}: the stream host's environment");
        // The save watcher reads the saves in the sandbox HOME.
        let watcher = fs::read_to_string(scene.path("record/watcher.home")).expect("watcher ran");
        let data = if given {
            scene.path("home/.local/share").display().to_string()
        } else {
            "unset".to_owned()
        };
        assert_eq!(
            watcher.lines().next(),
            Some(format!("{} {data}", scene.path("home").display()).as_str()),
            "{given}: the watcher's HOME"
        );
    }
}

/// The modes of the stream host without a session run with the image HOME
/// as well: no `podstage-host` reads a file of a HOME.
#[test]
fn test_every_stream_host_mode_runs_with_the_image_home() {
    podstage_testkit::covers!("F-IMG-03");
    for mode in ["caps", "head", "identity"] {
        let scene = Scene::new();
        home_host(&scene, false);
        fs::create_dir_all(scene.path(HEAD).join("identity")).expect("identity mount");
        fs::create_dir_all(scene.path(HEAD).join("sock")).expect("socket folder mount");
        let run = scene.run_env("entrypoint.sh", &[mode], &xdg_of_home(&scene));
        assert_eq!(run.code, Some(0), "{mode}: {}", run.stderr);
        let seen = fs::read_to_string(scene.path("record/host.env")).expect("host env");
        let home = format!("HOME={}\n", scene.path(HOST_HOME).display());
        assert!(seen.starts_with(&home), "{mode}: {seen}");
        assert!(seen.contains("XDG_CONFIG_HOME=unset\n"), "{mode}: {seen}");
        assert!(seen.contains("XDG_DATA_HOME=unset\n"), "{mode}: {seen}");
    }
}

/// The image's stream host HOME is a folder the image makes as root before
/// it switches to the session user: the user, and so every game, cannot
/// write it. Outside `/home` and `/run`, which the app sandbox binds
/// writable, and a system path, which no mount row of a session may cover.
#[test]
fn test_stream_host_home_is_a_root_folder_of_the_image() {
    podstage_testkit::covers!("F-IMG-03");
    let entry = fs::read_to_string(script("entrypoint.sh")).expect("entrypoint.sh");
    let home = super::dbus::default_of(&entry, "PS_HOST_HOME");
    assert!(home.starts_with('/'), "{home}");
    for writable in ["/home", "/run", "/tmp", "/dev"] {
        assert!(!Path::new(&home).starts_with(writable), "{home}");
    }
    assert!(
        podstage_core::config::is_system_path(Path::new(&home)),
        "{home}: a mount row could replace it"
    );
    let recipe = fs::read_to_string(script("Containerfile")).expect("Containerfile");
    let made = recipe
        .lines()
        .position(|l| l.starts_with("RUN install -d -m 0755 ") && l.ends_with(&format!(" {home}")))
        .unwrap_or_else(|| panic!("the Containerfile makes {home}"));
    let user = recipe
        .lines()
        .position(|l| l == "USER player")
        .expect("USER player");
    assert!(made < user, "{home} is made as root");
}
