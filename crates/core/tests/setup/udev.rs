//! The udev rule for session devices, its staging and its root steps.

use std::fs;
use std::path::PathBuf;

use podstage_core::doctor::{self, UDEV_INSTALL};
use podstage_core::podman::group;
use podstage_core::run::Caller;
use podstage_core::setup::udev::OldRule;
use podstage_core::setup::{fix, shell, udev, uninstall};
use podstage_proto::Code;
use podstage_proto::api::{CheckStatus, UninstallRequest};
use podstage_testkit::fake_podman::DEVICE_GID;
use podstage_testkit::{World, covers, golden};

use super::{confirmed, ctx, group as group_map, host, report, row, system_file};

const STATIC_RULE: &str = "/etc/udev/rules.d/99-podstage-virtual-inputs.rules";

/// The owner rule 0.10 installed for the user `player1` as recorded, with
/// the names of the stream implementations the recorder replaced put back.
fn recorded() -> String {
    let path = golden::path("udev/player1/expected/tree/data/setup/71-podstage-input-owner.rules");
    fs::read_to_string(&path)
        .unwrap()
        .replace("Impl-A", "Sunshine")
        .replace("impl-a", "sunshine")
        .replace("impl-b", "moonshine")
}

/// The four lines 0.11 appended to it.
const APPENDED: &str = r#"SUBSYSTEMS=="input", ATTRS{name}=="Moonshine * (sandbox)*", OWNER="player1"
SUBSYSTEM=="hidraw", ATTRS{uevent}=="*HID_PHYS=moonshine/*", OWNER="player1"
# The desktop compositor skips session pads.
SUBSYSTEM=="input", ATTRS{name}=="Moonshine * (sandbox)*", ENV{ID_INPUT_JOYSTICK}="", ENV{ID_INPUT_ACCELEROMETER}="", ENV{ID_CLASS}="podstage-session", ENV{LIBINPUT_IGNORE_DEVICE}="1"
SUBSYSTEM=="input", ATTRS{phys}=="moonshine/*", ENV{ID_INPUT_JOYSTICK}="", ENV{ID_INPUT_ACCELEROMETER}="", ENV{ID_CLASS}="podstage-session", ENV{LIBINPUT_IGNORE_DEVICE}="1"
"#;

/// Whether `text` matches the udev glob `pattern` (`*` any run, `?` one
/// byte; the rule uses no class).
fn glob(pattern: &str, text: &str) -> bool {
    fn at(p: &[u8], t: &[u8]) -> bool {
        match p.split_first() {
            None => t.is_empty(),
            Some((b'*', rest)) => (0..=t.len()).any(|i| at(rest, &t[i..])),
            Some((c, rest)) => t
                .split_first()
                .is_some_and(|(x, more)| (*c == b'?' || c == x) && at(rest, more)),
        }
    }
    at(pattern.as_bytes(), text.as_bytes())
}

/// The quoted value behind `key==` in `line`.
fn value<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let (_, rest) = line.split_once(&format!("{key}==\""))?;
    rest.split('"').next()
}

/// The rule lines that mark a device as a session's.
fn marks(text: &str) -> Vec<&str> {
    udev::rule_lines(text)
        .into_iter()
        .filter(|l| l.contains("ENV{PODSTAGE_SESSION}=\"1\""))
        .collect()
}

#[test]
fn test_the_rule_file_is_the_recorded_one() {
    covers!("F-SET-01", "R-SET-05");
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/snapshots/session_rules.txt");
    let got = udev::rule(DEVICE_GID);
    if std::env::var_os("PODSTAGE_BLESS").is_some() {
        fs::write(&path, &got).unwrap();
    }
    assert_eq!(got, fs::read_to_string(&path).unwrap());
    assert_eq!(udev::gid_of(&got), Some(DEVICE_GID));
    assert_eq!(udev::gid_of("# setfacl -m g:1:rw\n"), None);
}

#[test]
fn test_no_line_grants_by_owner_or_group_but_root() {
    covers!("F-SET-12");
    let text = udev::rule(DEVICE_GID);
    let lines = udev::rule_lines(&text);
    // udev drops an owner or group that is no system account, silently on
    // some versions: only root stands there, the access comes by setfacl.
    for key in ["OWNER", "GROUP"] {
        for line in &lines {
            for part in line.split(", ").filter(|p| p.starts_with(key)) {
                assert!(part.ends_with("=\"root\""), "{line}");
            }
        }
    }
    let grant = format!("RUN+=\"{} -m g:{DEVICE_GID}:rw $devnode\"", udev::SETFACL);
    let granted: Vec<&&str> = lines.iter().filter(|l| l.contains("RUN")).collect();
    assert_eq!(granted.len(), 2, "{granted:?}");
    assert!(granted.iter().all(|l| l.contains(&grant)), "{granted:?}");
    // The three makers keep what the distribution grants on them.
    let makers = granted[0];
    assert!(makers.contains("KERNEL==\"uinput|uhid|cuse\""), "{makers}");
    for word in ["MODE", "GROUP", "TAG", ":="] {
        assert!(!makers.contains(word), "{makers}");
    }
    // A pad is final where a later file must not open it again.
    let pads = granted[1];
    for word in ["OWNER:=\"root\"", "MODE:=\"0660\"", "GROUP=\"root\""] {
        assert!(pads.contains(word), "{pads} lacks {word}");
    }
    // The file sorts behind the old rule and the distributions' grants,
    // before udev hands out the access of the seat.
    let name = |p: &str| p.rsplit('/').next().unwrap().to_owned();
    let ours = name(udev::SESSION_RULE);
    assert!(name(udev::OLD_RULE) < ours && *"70-uaccess.rules" < *ours);
    assert!(*ours < *"73-seat-late.rules");
}

#[test]
fn test_every_pad_kind_is_marked_and_no_other_device() {
    covers!("F-SET-12");
    let text = udev::rule(DEVICE_GID);
    let marks = marks(&text);
    let marked = |subsystem: &str, key: &str, text: &str| {
        marks
            .iter()
            .filter(|l| value(l, "SUBSYSTEM") == Some(subsystem))
            .filter_map(|l| value(l, key))
            .any(|pattern| glob(pattern, text))
    };
    let hid = |id: &str, name: &str| {
        format!("DRIVER=x\nHID_ID={id}\nHID_NAME={name}\nHID_PHYS=moonshine/stream-a/0\n")
    };
    // Every kind the streamer makes, by its hidraw node. The Steam
    // Controller has no other, and a distribution's rule for vendor 28de
    // tags it for the seat.
    for (id, name) in [
        (
            "0003:0000045E:000002EA",
            "Moonshine XOne controller (sandbox)",
        ),
        (
            "0003:0000054C:00000CE6",
            "Moonshine PS5 controller (sandbox)",
        ),
        (
            "0003:0000054C:000005C4",
            "Moonshine PS4 controller (sandbox)",
        ),
        (
            "0003:0000057E:00002009",
            "Moonshine Switch controller (sandbox)",
        ),
        (
            "0003:000028DE:00001302",
            "Moonshine Steam controller (sandbox)",
        ),
    ] {
        assert!(marked("hidraw", "ATTRS{uevent}", &hid(id, name)), "{name}");
        assert!(marked("input", "ATTRS{uevent}", &hid(id, name)), "{name}");
        for part in ["", " Touchpad", " Motion Sensors", " (IMU)"] {
            assert!(marked("input", "ATTRS{name}", &format!("{name}{part}")));
        }
    }
    // What an app makes, and the proxy it makes it through.
    assert!(marked("input", "ATTRS{phys}", "moonshine/stream-a/uinput0"));
    assert!(marked("cuse", "KERNEL", "moonshine-uinput-stream-a"));
    // The desktop's own.
    for name in ["Xbox Wireless Controller", "Moonshine XOne controller"] {
        assert!(!marked("input", "ATTRS{name}", name), "{name}");
    }
    for kind in ["hidraw", "input"] {
        let usb = "HID_ID=0003:000028DE:00001102\nHID_PHYS=usb-0000:00:14.0-1/input3\n";
        assert!(!marked(kind, "ATTRS{uevent}", usb));
    }
    assert!(!marked("input", "ATTRS{phys}", "usb-0000:00:14.0-1/input0"));

    // Marked, it is nobody's at the desktop: not the seat's, not
    // libinput's, no joystick for who reads udev.
    for word in [
        "TAG=\"podstage-session\"",
        "ENV{ID_SEAT}=\"seat-podstage\"",
        "ENV{LIBINPUT_IGNORE_DEVICE}=\"1\"",
        "ENV{ID_INPUT_JOYSTICK}=\"\"",
        "ENV{ID_INPUT_ACCELEROMETER}=\"\"",
    ] {
        assert!(text.contains(word), "{word}");
    }
    // Up to systemd 260 a removed tag still matches in the first event of a
    // udev worker, and udev then opens the pad to the seat.
    assert!(!text.contains("TAG-="), "{text}");
}

#[test]
fn test_staged_files_are_outside_the_asset_root() {
    covers!("F-SET-01", "R-SET-05");
    let w = World::new();
    group_map(&w);
    let ctx = ctx(&w);
    let mount = ctx.paths.exe.clone().unwrap();
    let mount = mount.parent().unwrap().parent().unwrap();
    let setup = ctx.paths.data_dir.join("setup");
    let staged = udev::stage(&ctx, &host(&w)).unwrap();
    assert_eq!(
        fs::read_to_string(&staged.rule).unwrap(),
        udev::rule(DEVICE_GID)
    );
    assert_eq!(
        fs::read_to_string(&staged.modules).unwrap(),
        udev::modules()
    );
    for file in [&staged.rule, &staged.modules] {
        assert!(file.starts_with(&setup), "{}", file.display());
    }
    // Every file a root step reads is a staged one; nothing names the
    // program's mount or the AppImage.
    for step in staged.install_steps() {
        for arg in &step {
            assert!(!arg.starts_with(mount.to_str().unwrap()), "{step:?}");
            assert!(!arg.contains(".AppImage"), "{step:?}");
            if arg.starts_with('/') && !arg.starts_with("/etc/") {
                assert!(PathBuf::from(arg).starts_with(&setup), "{step:?}");
            }
        }
    }
    // Staging again leaves the files as they are.
    let written = || fs::metadata(&staged.rule).unwrap().modified().unwrap();
    let before = written();
    udev::stage(&ctx, &host(&w)).unwrap();
    assert_eq!(written(), before);
}

#[test]
fn test_the_root_step_as_a_person_reads_it() {
    covers!("F-SET-01", "F-SET-12");
    let w = World::new();
    group_map(&w);
    let ctx = ctx(&w);
    let staged = udev::stage(&ctx, &host(&w)).unwrap();
    let setup = ctx.paths.data_dir.join("setup");
    let setup = setup.to_str().unwrap();
    let install = [
        format!(
            "sudo install -m 644 {setup}/71-podstage-session.rules /etc/udev/rules.d/71-podstage-session.rules"
        ),
        format!("sudo install -m 644 {setup}/podstage.conf /etc/modules-load.d/podstage.conf"),
    ];
    let apply = [
        "sudo udevadm control --reload".to_owned(),
        "sudo sh -c 'modprobe -a uinput uhid cuse || true'".to_owned(),
        "sudo udevadm trigger --settle --sysname-match=uinput --sysname-match=uhid --sysname-match=cuse".to_owned(),
    ];
    let commands = shell::sudo(&staged.install_steps());
    assert_eq!(commands, [&install[..], &apply[..]].concat());

    // With the rule of 0.11 or older: it goes, before the reload.
    system_file(&w, udev::OLD_RULE, &recorded());
    let staged = udev::stage(&ctx, &host(&w)).unwrap();
    let rm = ["sudo rm -f -- /etc/udev/rules.d/71-podstage-input-owner.rules".to_owned()];
    let commands = shell::sudo(&staged.install_steps());
    assert_eq!(commands, [&install[..], &rm[..], &apply[..]].concat());
}

#[test]
fn test_no_rule_is_staged_without_a_group() {
    covers!("F-SET-12");
    let staged_with = |info: &str| {
        let w = World::new();
        w.run().on("podman", ["info", "--format", "json"]).ok(info);
        let ctx = ctx(&w);
        let err = udev::stage(&ctx, &host(&w)).unwrap_err();
        assert!(!ctx.paths.data_dir.join("setup").exists());
        err
    };
    // No range in /etc/subgid: one entry, the user's own group.
    let err = staged_with(
        r#"{"host":{"idMappings":{"gidmap":[{"container_id":0,"host_id":1000,"size":1}]}}}"#,
    );
    assert_eq!(err.code, Code::Invalid);
    assert!(err.detail.contains("subgid"), "{err}");
    assert_eq!(staged_with(r#"{"host":{}}"#).code, Code::Invalid);
    assert_eq!(staged_with("no json").code, Code::Internal);
    let w = World::new();
    w.run().on("podman", ["info"]).no_answer();
    let err = udev::stage(&ctx(&w), &host(&w)).unwrap_err();
    assert_eq!(err.code, Code::NoAnswer);
}

#[test]
fn test_the_old_rule_goes_only_when_podstage_wrote_it() {
    covers!("F-SET-12", "F-DOC-03");
    let w = World::new();
    group_map(&w);
    let ctx = ctx(&w);
    let host = host(&w);
    assert_eq!(udev::old_rule(&host).unwrap(), OldRule::Absent);
    let old = recorded();
    let of_011 = format!("{old}{APPENDED}");
    // Both versions' text, for any user, with other notes or none.
    for text in [
        old.clone(),
        of_011.clone(),
        of_011.replace("player1", "some.one-2"),
        of_011
            .lines()
            .filter(|l| !l.starts_with('#'))
            .fold(String::new(), |t, l| t + l + "\n"),
        "SUBSYSTEMS==\"input\", ATTRS{name}==\"Wolf*\", OWNER=\"player1\"\n".to_owned(),
    ] {
        system_file(&w, udev::OLD_RULE, &text);
        assert_eq!(udev::old_rule(&host).unwrap(), OldRule::Ours, "{text}");
        assert!(udev::stage(&ctx, &host).unwrap().drop_old);
    }
    // A line of a person, or one of podstage changed by one: it stays, at
    // the install and at the removal.
    system_file(&w, udev::SESSION_RULE, &udev::rule(DEVICE_GID));
    for line in [
        "KERNEL==\"hidraw9\", OWNER=\"player1\"",
        "KERNEL==\"uhid\", SUBSYSTEM==\"misc\", OPTIONS+=\"static_node=uhid\", OWNER=\"player1\", MODE=\"0600\"",
        "KERNEL==\"uhid\", SUBSYSTEM==\"misc\", OPTIONS+=\"static_node=uhid\", OWNER=\"\"",
    ] {
        let text = format!("{of_011}{line}\n");
        let installed = system_file(&w, udev::OLD_RULE, &text);
        assert_eq!(udev::old_rule(&host).unwrap(), OldRule::Kept(1), "{line}");
        let staged = udev::stage(&ctx, &host).unwrap();
        assert!(!format!("{:?}", staged.install_steps()).contains(udev::OLD_RULE));
        assert!(!format!("{:?}", udev::removal_steps(&host)).contains(udev::OLD_RULE));
        assert_eq!(fs::read_to_string(&installed).unwrap(), text);
    }
    // One that cannot be read is no reason to remove it.
    if !rustix::process::getuid().is_root() {
        use std::os::unix::fs::PermissionsExt;
        let installed = system_file(&w, udev::OLD_RULE, &old);
        fs::set_permissions(&installed, fs::Permissions::from_mode(0o000)).unwrap();
        assert!(udev::stage(&ctx, &host).is_err());
        assert!(!udev::removed_files(&host).contains(&udev::OLD_RULE));
        fs::set_permissions(&installed, fs::Permissions::from_mode(0o644)).unwrap();
    }
}

#[test]
fn test_removal_is_the_install_undone() {
    covers!("F-SET-01", "F-SET-07");
    let w = World::new();
    let host = host(&w);
    system_file(&w, udev::SESSION_RULE, &udev::rule(DEVICE_GID));
    system_file(&w, udev::OLD_RULE, &recorded());
    assert_eq!(
        shell::sudo(&udev::removal_steps(&host)),
        [
            "sudo rm -f -- /etc/udev/rules.d/71-podstage-session.rules /etc/modules-load.d/podstage.conf /etc/udev/rules.d/71-podstage-input-owner.rules",
            "sudo sh -c '/usr/bin/setfacl -x g:12899 /dev/uinput /dev/uhid /dev/cuse || true'",
            "sudo udevadm control --reload",
            "sudo udevadm trigger --settle --sysname-match=uinput --sysname-match=uhid --sysname-match=cuse",
        ]
    );
    // Without the new rule no group is known, and none was granted.
    fs::remove_file(host.path(udev::SESSION_RULE)).unwrap();
    assert!(!format!("{:?}", udev::removal_steps(&host)).contains("setfacl"));
}

#[test]
fn test_static_seat_rules_are_left_alone() {
    covers!("F-SET-01", "F-SET-07");
    let w = World::new();
    group_map(&w);
    let ctx = ctx(&w);
    let host = host(&w);
    let seat = system_file(&w, STATIC_RULE, "# the seat rule of 0.9\n");
    let staged = udev::stage(&ctx, &host).unwrap();
    let steps = staged.install_steps();
    assert!(!format!("{steps:?}").contains("99-podstage"), "{steps:?}");
    // Not required and not in the way: the doctor passes with it.
    system_file(&w, udev::SESSION_RULE, &udev::rule(DEVICE_GID));
    system_file(&w, udev::MODULES_FILE, udev::modules());
    let row = doctor::run_on(&ctx, &host, "udev-rules").unwrap();
    assert_eq!(row.status, CheckStatus::Ok, "{}", row.detail);
    // Not removed.
    w.run().on("firewall-cmd", [""; 0]).not_found();
    w.run().podman();
    let shared = UninstallRequest {
        sandboxes: false,
        shared: true,
        sandbox_ids: confirmed(),
    };
    let root = uninstall::inventory(&ctx, &host, &shared)
        .unwrap()
        .root_steps();
    let text = format!("{root:?}");
    assert!(!text.contains("99-podstage"), "{text}");
    assert!(text.contains(udev::SESSION_RULE), "{text}");
    assert!(text.contains(udev::MODULES_FILE), "{text}");
    assert!(seat.exists());
}

#[test]
fn test_fix_all_moves_a_host_from_the_owner_rule() {
    covers!("F-SET-12", "F-DOC-03");
    let w = World::new();
    group_map(&w);
    let ctx = ctx(&w);
    let host = host(&w);
    system_file(&w, udev::OLD_RULE, &format!("{}{APPENDED}", recorded()));
    system_file(&w, udev::MODULES_FILE, "cuse\n");
    let found = doctor::run_on(&ctx, &host, "udev-rules").unwrap();
    assert_eq!(found.status, CheckStatus::Warn, "{}", found.detail);
    assert_eq!(found.fix, Some(UDEV_INSTALL));

    let rows = report(vec![row("udev-rules", UDEV_INSTALL, found.status)]);
    let all = fix::all_of(&ctx, &host, Caller::Local, &rows).unwrap();
    let line = all.root_shell.clone().unwrap();
    for step in [
        "71-podstage-session.rules /etc/udev/rules.d/71-podstage-session.rules && ",
        " && rm -f -- /etc/udev/rules.d/71-podstage-input-owner.rules && ",
        "udevadm control --reload && ",
    ] {
        assert!(line.contains(step), "{line} lacks {step}");
    }

    // What the line does, done here: the check passes.
    let staged = udev::stage(&ctx, &host).unwrap();
    system_file(&w, udev::SESSION_RULE, &super::read(&staged.rule));
    system_file(&w, udev::MODULES_FILE, &super::read(&staged.modules));
    let left = doctor::run_on(&ctx, &host, "udev-rules").unwrap();
    assert_eq!(left.status, CheckStatus::Warn, "{}", left.detail);
    assert_eq!(left.fix, Some(UDEV_INSTALL));
    fs::remove_file(host.path(udev::OLD_RULE)).unwrap();
    let done = doctor::run_on(&ctx, &host, "udev-rules").unwrap();
    assert_eq!(done.status, CheckStatus::Ok, "{}", done.detail);
}

#[test]
fn test_the_group_is_the_one_keep_id_maps() {
    covers!("F-SET-12");
    use group::{CONTAINER_GID, Range, host_gid};
    let range = |container_id, host_id, size| Range {
        container_id,
        host_id,
        size,
    };
    let map = [range(0, 1000, 1), range(1, 524_288, 65_536)];
    assert_eq!(CONTAINER_GID, 2900);
    // Above the user's own group the numbers stand, below it they move up.
    assert_eq!(host_gid(&map, 1000), Some(527_187));
    assert_eq!(host_gid(&map, 100), Some(527_187));
    assert_eq!(host_gid(&map, 5000), Some(527_188));
    // The user's own group would open the devices to the desktop.
    assert_eq!(host_gid(&map, CONTAINER_GID), None);
    // No range, a range too short, two ranges.
    assert_eq!(host_gid(&[], 1000), None);
    assert_eq!(host_gid(&map[..1], 1000), None);
    let short = [range(0, 1000, 1), range(1, 524_288, 2899)];
    assert_eq!(host_gid(&short, 1000), None);
    let two = [short[0], short[1], range(2900, 700_000, 1000)];
    assert_eq!(host_gid(&two, 1000), Some(700_000));
}
