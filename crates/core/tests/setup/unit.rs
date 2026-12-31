//! The user unit: its text, when it is enabled, and what a failure leaves.

use std::fs;

use podstage_core::locks;
use podstage_core::run::Outcome;
use podstage_core::served;
use podstage_core::setup::{self, desktop, unit};
use podstage_proto::Code;
use podstage_proto::api::LoginStart;
use podstage_testkit::{World, covers};

use super::{ctx, lines, read};

fn systemctl_ok(w: &World) {
    w.run().on("systemctl", ["--user"]).ok("");
}

#[test]
fn test_unit_enabled_exactly_for_lan_or_tray_start() {
    covers!("F-SVC-02", "F-SET-08");
    for lan in [None, Some(false), Some(true)] {
        for tray in [false, true] {
            let w = World::new();
            systemctl_ok(&w);
            if let Some(lan) = lan {
                w.config(&format!("schema = 1\n\n[web]\nlan = {lan}\n"));
            }
            let ctx = ctx(&w);
            if tray {
                desktop::autostart(&ctx, LoginStart::Tray).unwrap();
            } else {
                podstage_core::setup::install_unit(&ctx).unwrap();
            }
            let want = lan == Some(true) || tray;
            let calls = lines(&w);
            let enable = "systemctl --user enable --now podstage.service".to_owned();
            let disable = "systemctl --user disable podstage.service".to_owned();
            assert_eq!(calls.contains(&enable), want, "{lan:?} {tray}: {calls:?}");
            assert_eq!(calls.contains(&disable), !want, "{lan:?} {tray}: {calls:?}");
            assert_eq!(unit::wanted(&ctx).unwrap(), want);
            // Always installed, starting this install's program.
            let text = read(&unit::path(&ctx.paths).unwrap());
            let launcher = ctx.paths.appimage.clone().unwrap();
            assert!(
                text.contains(&format!("ExecStart=\"{}\" serve\n", launcher.display())),
                "{text}"
            );
            assert_eq!(unit::read(&ctx.paths).unwrap().unwrap().tray, tray);
            // Sync agrees with install and changes nothing else.
            assert_eq!(unit::sync(&ctx).unwrap(), want);
        }
    }
}

#[test]
fn test_a_failed_enable_restores_the_previous_unit() {
    covers!("F-SVC-02", "T-SVC-02");
    let w = World::new();
    w.config("schema = 1\n\n[web]\nlan = true\n");
    let ctx = ctx(&w);
    let path = unit::path(&ctx.paths).unwrap();

    // No unit before: a failed enable leaves none and no decision.
    w.run()
        .on("systemctl", ["--user", "enable"])
        .once()
        .ran(1, "", "Failed to enable unit");
    w.run().on("systemctl", ["--user"]).ok("");
    let err = podstage_core::setup::install_unit(&ctx).unwrap_err();
    assert_eq!(err.code, Code::UnitFailed);
    assert!(!path.exists());
    assert!(read(&ctx.paths.config_file()).contains("lan = true"));
    assert!(!lines(&w).iter().any(|l| l.contains("reset-failed")));

    // A unit before: it comes back byte for byte, and the failed state of
    // the existing unit was reset before the enable.
    let old = "[Unit]\nDescription=an older text\n";
    fs::write(&path, old).unwrap();
    w.run()
        .on("systemctl", ["--user", "enable", "--now"])
        .once()
        .ran(1, "", "Failed to enable unit");
    let err = podstage_core::setup::install_unit(&ctx).unwrap_err();
    assert_eq!(err.code, Code::UnitFailed);
    assert_eq!(read(&path), old);
    let calls = lines(&w);
    let reset = calls
        .iter()
        .rposition(|l| l == "systemctl --user reset-failed podstage.service")
        .unwrap();
    let enable = calls
        .iter()
        .rposition(|l| l == "systemctl --user enable --now podstage.service")
        .unwrap();
    assert!(reset < enable, "{calls:?}");
    // The manager reloads after the restore.
    assert_eq!(calls.last().unwrap(), "systemctl --user daemon-reload");

    // Then it works: the new text is in place.
    podstage_core::setup::install_unit(&ctx).unwrap();
    assert!(read(&path).contains(" serve\n"));
}

#[test]
fn test_sync_restarts_a_unit_that_serves_an_older_build() {
    covers!("F-SVC-02", "R-SVC-02");
    let w = World::new();
    w.config("schema = 1\n\n[web]\nlan = true\n");
    let ctx = ctx(&w);
    let launcher = ctx.paths.appimage.clone().unwrap().display().to_string();
    w.run().on("systemctl", ["--user", "show"]).ok(&format!(
        "MainPID=4242\nExecStart={{ path={launcher} ; argv[]={launcher} serve ; ignore_errors=no }}\n"
    ));
    systemctl_ok(&w);
    podstage_core::setup::install_unit(&ctx).unwrap();
    // The unit's process recorded another build of this install's file.
    let record = served::path(&ctx.paths);
    fs::create_dir_all(record.parent().unwrap()).unwrap();
    fs::write(&record, r#"{"identity": "an older build", "pid": 4242}"#).unwrap();
    let restart = "systemctl --user restart podstage.service".to_owned();
    let restarts = || lines(&w).iter().filter(|l| **l == restart).count();
    assert_eq!(restarts(), 0, "install restarts nothing");
    assert!(unit::sync(&ctx).unwrap());
    assert_eq!(restarts(), 1);
    // A job runs: the switch is done, the restart waits for a later sync.
    let job = locks::jobs_shared(&ctx);
    assert!(unit::sync(&ctx).unwrap());
    assert_eq!(restarts(), 1);
    drop(job);
}

#[test]
fn test_sync_rewrites_a_unit_of_this_install_with_other_text() {
    covers!("F-SVC-01", "F-SVC-02");
    let w = World::new();
    systemctl_ok(&w);
    let ctx = ctx(&w);
    let path = unit::path(&ctx.paths).unwrap();
    podstage_core::setup::install_unit(&ctx).unwrap();
    let current = read(&path);
    // A unit of this install written by an older build.
    let older = current.replace("KillMode=mixed\n", "");
    assert_ne!(older, current);
    fs::write(&path, &older).unwrap();
    assert!(!unit::sync(&ctx).unwrap());
    assert_eq!(read(&path), current);
    assert!(lines(&w).contains(&"systemctl --user daemon-reload".to_owned()));
    // The same for a unit that carries the tray mark: it is kept.
    desktop::autostart(&ctx, LoginStart::Tray).unwrap();
    let tray = read(&path);
    fs::write(&path, tray.replace("KillMode=mixed\n", "")).unwrap();
    assert!(unit::sync(&ctx).unwrap());
    assert_eq!(read(&path), tray);

    // A unit of another podstage that exists is left as it is.
    let other = w.root().join("elsewhere/podstage.AppImage");
    fs::create_dir_all(other.parent().unwrap()).unwrap();
    fs::write(&other, "").unwrap();
    let theirs = format!(
        "[Unit]\nDescription=podstage service\n\n[Service]\nExecStart=\"{}\" serve\n",
        other.display()
    );
    fs::write(&path, &theirs).unwrap();
    unit::sync(&ctx).unwrap();
    assert_eq!(read(&path), theirs);
}

/// A unit text written by another run for `launcher`, with this run's
/// environment lines.
fn unit_for(ctx: &podstage_core::run::Ctx, launcher: &std::path::Path, tray: bool) -> String {
    let path = unit::path(&ctx.paths).unwrap();
    let text = unit::text(&ctx.paths, launcher, tray).unwrap();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, &text).unwrap();
    text
}

/// The calls to the user manager so far.
fn systemctl_calls(w: &World) -> usize {
    lines(w)
        .iter()
        .filter(|l| l.starts_with("systemctl "))
        .count()
}

#[test]
fn test_two_copies_starting_at_once_leave_one_consistent_unit() {
    // Both read the gone launcher's unit as theirs; under the files lock
    // the second reads the first's unit, which starts a copy that exists,
    // and leaves it. Without it the second rewrites the first's.
    covers!("F-SVC-01", "R-LOC-09");
    for round in 0..20 {
        let w = World::new();
        systemctl_ok(&w);
        let a = ctx(&w);
        let mut b = ctx(&w);
        let other = w.root().join("opt/podstage-b.AppImage");
        fs::create_dir_all(other.parent().unwrap()).unwrap();
        fs::write(&other, "another copy").unwrap();
        b.paths.appimage = Some(other.clone());
        unit_for(&a, &w.root().join("gone/podstage.AppImage"), true);
        let barrier = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            for c in [&a, &b] {
                let barrier = &barrier;
                scope.spawn(move || {
                    barrier.wait();
                    setup::take_over(c)
                });
            }
        });
        let path = unit::path(&a.paths).unwrap();
        let launcher = unit::read(&a.paths).unwrap().unwrap().launcher.unwrap();
        assert!(
            launcher == other || Some(&launcher) == a.paths.appimage.as_ref(),
            "round {round}: {launcher:?}"
        );
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            unit::text(&a.paths, &launcher, true).unwrap(),
            "round {round}"
        );
        let reloads = lines(&w)
            .iter()
            .filter(|l| l.contains("daemon-reload"))
            .count();
        assert_eq!(reloads, 1, "round {round}: one copy takes it over");
    }
}

#[test]
fn test_unit_of_a_gone_launcher_is_taken_over() {
    // A moved or renamed AppImage leaves a unit that starts nothing: the
    // copy that starts next takes it over, its tray mark kept.
    covers!("F-SVC-01", "F-SVC-02");
    for tray in [false, true] {
        let w = World::new();
        systemctl_ok(&w);
        let ctx = ctx(&w);
        let path = unit::path(&ctx.paths).unwrap();
        let gone = w.root().join("old/podstage.AppImage");
        unit_for(&ctx, &gone, tray);
        let launcher = ctx.paths.appimage.clone().unwrap();
        let want = unit::text(&ctx.paths, &launcher, tray).unwrap();
        assert_eq!(unit::outdated(&ctx.paths).unwrap(), Some(launcher.clone()));
        assert_eq!(
            setup::take_over(&ctx),
            std::slice::from_ref(&path),
            "{tray}"
        );
        assert_eq!(read(&path), want, "{tray}");
        let switch = if tray {
            "systemctl --user enable --now podstage.service"
        } else {
            "systemctl --user disable podstage.service"
        };
        assert!(lines(&w).contains(&switch.to_owned()), "{:?}", lines(&w));
        // Taken over, it is this install's: the next start writes nothing.
        let calls = systemctl_calls(&w);
        assert!(setup::take_over(&ctx).is_empty());
        assert_eq!(systemctl_calls(&w), calls);

        // The settings' sync takes it over the same way.
        unit_for(&ctx, &gone, tray);
        assert_eq!(unit::sync(&ctx).unwrap(), tray);
        assert_eq!(read(&path), want, "{tray}");
    }
}

#[test]
fn test_unit_of_this_launcher_is_rewritten_when_outdated() {
    covers!("F-SVC-01", "F-SVC-02");
    let w = World::new();
    systemctl_ok(&w);
    let ctx = ctx(&w);
    let path = unit::path(&ctx.paths).unwrap();
    podstage_core::setup::install_unit(&ctx).unwrap();
    let current = read(&path);
    // A unit of this install written by an older build: the start brings
    // the stop rule to it.
    fs::write(&path, current.replace("KillMode=mixed\n", "")).unwrap();
    assert_eq!(setup::take_over(&ctx), std::slice::from_ref(&path));
    assert_eq!(read(&path), current);
    // A current unit is neither written nor switched.
    let calls = systemctl_calls(&w);
    assert!(setup::take_over(&ctx).is_empty());
    assert_eq!(systemctl_calls(&w), calls);
    // The tray mark stays through the rewrite.
    desktop::autostart(&ctx, LoginStart::Tray).unwrap();
    let tray = read(&path);
    fs::write(&path, tray.replace("ExitType=cgroup\n", "")).unwrap();
    assert_eq!(setup::take_over(&ctx), std::slice::from_ref(&path));
    assert_eq!(read(&path), tray);
    // No unit: the start installs none.
    fs::remove_file(&path).unwrap();
    assert!(setup::take_over(&ctx).is_empty());
    assert!(!path.exists());
}

/// `/home` is a link to `/var/home` on image-based systems: a unit may name
/// this install's file by the one path while the run knows it by the other.
#[test]
fn test_a_unit_that_names_this_launcher_through_a_link_is_current() {
    covers!("F-SVC-01", "F-SVC-02");
    let w = World::new();
    systemctl_ok(&w);
    let ctx = ctx(&w);
    let path = unit::path(&ctx.paths).unwrap();
    let launcher = ctx.paths.appimage.clone().unwrap();
    let link = w.root().join("linked");
    std::os::unix::fs::symlink(launcher.parent().unwrap(), &link).unwrap();
    let named = link.join(launcher.file_name().unwrap());
    let current = unit_for(&ctx, &named, true);
    let calls = systemctl_calls(&w);
    assert_eq!(unit::outdated(&ctx.paths).unwrap(), None);
    assert!(setup::take_over(&ctx).is_empty());
    assert_eq!(systemctl_calls(&w), calls);
    // An older text is still rewritten, and keeps the path it names.
    fs::write(&path, current.replace("KillMode=mixed\n", "")).unwrap();
    assert_eq!(setup::take_over(&ctx), std::slice::from_ref(&path));
    assert_eq!(read(&path), current);
}

#[test]
fn test_unit_of_another_existing_copy_is_never_touched() {
    covers!("F-SVC-01", "F-SVC-02");
    let w = World::new();
    systemctl_ok(&w);
    let ctx = ctx(&w);
    let path = unit::path(&ctx.paths).unwrap();
    let other = w.root().join("elsewhere/podstage.AppImage");
    fs::create_dir_all(other.parent().unwrap()).unwrap();
    fs::write(&other, "another copy").unwrap();
    // Another copy's unit with an older text, and one that names a bare
    // program (the search path decides, nothing here can judge it).
    let theirs = unit_for(&ctx, &other, true).replace("KillMode=mixed\n", "");
    let bare = theirs.replace(&format!("\"{}\"", other.display()), "podstage");
    for text in [theirs, bare] {
        fs::write(&path, &text).unwrap();
        let calls = systemctl_calls(&w);
        assert!(setup::take_over(&ctx).is_empty(), "{text}");
        assert_eq!(unit::outdated(&ctx.paths).unwrap(), None);
        assert!(!unit::ours(&ctx.paths).unwrap());
        assert_eq!(read(&path), text);
        assert_eq!(systemctl_calls(&w), calls, "{text}");
        unit::sync(&ctx).unwrap();
        assert_eq!(read(&path), text);
    }
}

#[test]
fn test_run_with_other_xdg_folders_never_takes_over_or_rewrites() {
    // The environment lines are the folders of the run that wrote the
    // unit, and the unit lies below HOME whatever the XDG folders are. A
    // run with a scratch config would point the installed service at the
    // scratch folders, silently, if it read the unit as its own.
    covers!("F-SVC-01", "F-SVC-02");
    let w = World::new();
    systemctl_ok(&w);
    w.run().on("update-desktop-database", [""; 0]).ok("");
    let ctx = ctx(&w);
    let path = unit::path(&ctx.paths).unwrap();
    podstage_core::setup::install_unit(&ctx).unwrap();
    let current = read(&path);
    assert!(
        current.contains("Environment=\"XDG_CONFIG_HOME="),
        "{current}"
    );
    let older = current.replace("KillMode=mixed\n", "");
    let gone = w.root().join("old/podstage.AppImage");
    let orphan = unit::text(&ctx.paths, &gone, false).unwrap();
    // The menu entry of this run's folders starts the gone file too.
    let menu = desktop::menu_path(&ctx.paths).unwrap();
    let entry = format!("[Desktop Entry]\nExec=\"{}\" open\n", gone.display());
    fs::create_dir_all(menu.parent().unwrap()).unwrap();
    fs::write(&menu, &entry).unwrap();

    let mut scratch = super::ctx(&w);
    scratch.paths.config_dir = w.root().join("scratch/config/podstage");
    scratch.paths.data_dir = w.root().join("scratch/data/podstage");
    for text in [&older, &orphan] {
        fs::write(&path, text).unwrap();
        let calls = systemctl_calls(&w);
        assert_eq!(unit::outdated(&scratch.paths).unwrap(), None);
        assert!(!unit::ours(&scratch.paths).unwrap());
        assert!(setup::take_over(&scratch).is_empty());
        unit::sync(&scratch).unwrap();
        assert_eq!(&read(&path), text);
        assert_eq!(read(&menu), entry);
        assert!(
            !lines(&w)[calls..]
                .iter()
                .any(|l| l.contains("daemon-reload")),
            "{:?}",
            lines(&w)
        );
    }
    // The run whose folders the unit names takes both over.
    assert_eq!(setup::take_over(&ctx), [path.clone(), menu.clone()]);
    assert_eq!(read(&path), current);
    fs::write(&path, &older).unwrap();
    assert!(unit::outdated(&ctx.paths).unwrap().is_some());
    unit::sync(&ctx).unwrap();
    assert_eq!(read(&path), current);
}

#[test]
fn test_a_silent_manager_is_no_success() {
    covers!("F-SVC-02");
    let w = World::new();
    w.run()
        .on("systemctl", ["--user", "daemon-reload"])
        .answer(Outcome::NoAnswer);
    w.run().on("systemctl", ["--user"]).ok("");
    let ctx = ctx(&w);
    let err = podstage_core::setup::install_unit(&ctx).unwrap_err();
    assert_eq!(err.code, Code::UnitFailed);
    assert!(!unit::path(&ctx.paths).unwrap().exists());
}

#[test]
fn test_the_unit_carries_the_instance_and_refuses_what_it_cannot_quote() {
    covers!("F-SVC-02");
    let w = World::new();
    let mut ctx = ctx(&w);
    ctx.paths.instance = "dev".into();
    let launcher = ctx.paths.appimage.clone().unwrap();
    let text = unit::text(&ctx.paths, &launcher, false).unwrap();
    assert!(
        text.contains("Environment=\"PODSTAGE_INSTANCE=dev\"\n"),
        "{text}"
    );
    // The XDG folders of this run differ from the home's defaults: the
    // service gets them, so it uses the folders the install used.
    let config_home = ctx.paths.config_dir.parent().unwrap();
    assert!(
        text.contains(&format!(
            "Environment=\"XDG_CONFIG_HOME={}\"\n",
            config_home.display()
        )),
        "{text}"
    );
    assert!(
        unit::path(&ctx.paths)
            .unwrap()
            .ends_with(".config/systemd/user/podstage-dev.service")
    );
    // A percent sign is a specifier to systemd, a quote ends the word.
    for bad in [
        "/opt/a\"b/podstage",
        "/opt/100%/podstage",
        "/opt/a\nb",
        "relative",
    ] {
        let err = unit::text(&ctx.paths, std::path::Path::new(bad), false).unwrap_err();
        assert_eq!(err.code, Code::Invalid, "{bad:?}");
    }
    // Without a known program file there is nothing to start.
    let mut bare = w.ctx();
    bare.paths.exe = None;
    let err = podstage_core::setup::install_unit(&bare).unwrap_err();
    assert_eq!(err.code, Code::NotFound);
}

#[test]
fn test_a_unit_stop_signals_only_the_service_and_waits_for_the_rest() {
    covers!("F-SVC-01", "F-PKG-03");
    // An AppImage runs `serve` from a FUSE mount whose server is a second
    // process of the unit: SIGTERM to the whole unit unmounts the image
    // while `serve` still pages in its shutdown code (SIGBUS). The stop
    // signals the main process only and then waits for the image's server
    // to unmount and exit, which a SIGKILL right after the main exit cuts
    // short, leaving a dead mount.
    let w = World::new();
    let ctx = ctx(&w);
    let launcher = w.root().join("apps/podstage.AppImage");
    for tray in [false, true] {
        let text = unit::text(&ctx.paths, &launcher, tray).unwrap();
        let service = text
            .split_once("\n[Service]\n")
            .and_then(|(_, rest)| rest.split_once("\n[Install]\n"))
            .map(|(service, _)| service)
            .unwrap_or_else(|| panic!("no [Service] section in {text}"));
        let lines: Vec<&str> = service.lines().collect();
        assert!(lines.contains(&"KillMode=mixed"), "{text}");
        assert!(lines.contains(&"ExitType=cgroup"), "{text}");
    }
}

#[test]
fn test_unit_text_keeps_a_launcher_with_spaces_literal() {
    covers!("F-SVC-01", "R-SVC-01", "T-SVC-01");
    let w = World::new();
    let ctx = ctx(&w);
    let launcher = w.root().join("my apps/pod stage/podstage.AppImage");
    let text = unit::text(&ctx.paths, &launcher, false).unwrap();
    let exec = format!("ExecStart=\"{}\" serve\n", launcher.display());
    assert!(text.contains(&exec), "{text}");
    for line in [
        "Restart=on-failure\n",
        "RestartSec=10\n",
        "StartLimitIntervalSec=300\n",
        "StartLimitBurst=5\n",
        "WantedBy=default.target\n",
    ] {
        assert!(text.contains(line), "{line:?} in {text}");
    }
    assert!(!text.contains("X-Podstage-LoginStart"), "{text}");
    // The tray form: the mark in the unit, the same command; the service
    // shows the tray itself.
    let tray = unit::text(&ctx.paths, &launcher, true).unwrap();
    assert!(tray.contains("\nX-Podstage-LoginStart=tray\n"), "{tray}");
    assert!(tray.contains(&exec), "{tray}");
    // Written and read back: the path with its spaces is one word.
    fs::create_dir_all(launcher.parent().unwrap()).unwrap();
    fs::write(&launcher, "").unwrap();
    let path = unit::path(&ctx.paths).unwrap();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, &tray).unwrap();
    let read_back = unit::read(&ctx.paths).unwrap().unwrap();
    assert_eq!(read_back.launcher.as_deref(), Some(launcher.as_path()));
    assert!(read_back.tray);
    // What systemd would read as a specifier, an escape, a variable or a
    // word end is refused, never written.
    for bad in ["%h", "$HOME", "a\"b", "a\\b", "a`b", "a'b", "a\tb"] {
        let odd = w.root().join(format!("opt/{bad}/podstage"));
        let err = unit::text(&ctx.paths, &odd, false).unwrap_err();
        assert_eq!(err.code, Code::Invalid, "{bad:?}");
    }
}
