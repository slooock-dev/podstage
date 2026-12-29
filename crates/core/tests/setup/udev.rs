//! The owner rule, its staging and its root steps.

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

use podstage_core::doctor::{self, UDEV_INSTALL};
use podstage_core::run::Caller;
use podstage_core::setup::udev::Need;
use podstage_core::setup::{fix, udev, uninstall};
use podstage_proto::api::{CheckStatus, UninstallRequest};
use podstage_testkit::{World, covers};

use crate::{confirmed, ctx, host, login, report, row, system_file};

const STATIC_RULE: &str = "/etc/udev/rules.d/99-podstage-virtual-inputs.rules";

/// The recording of 0.10 for the user `player1`, with the names of the
/// stream implementations the recorder replaced put back.
fn recorded(name: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/golden/udev/player1/expected/tree/data/setup")
        .join(name);
    fs::read_to_string(&path)
        .unwrap()
        .replace("Impl-A", "Sunshine")
        .replace("impl-a", "sunshine")
        .replace("impl-b", "moonshine")
}

fn recorded_commands() -> Vec<String> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/golden/udev/player1/expected/result.json");
    let result: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap();
    result["install_commands"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c.as_str().unwrap().to_owned())
        .collect()
}

/// This version's lines for `user`: the ones the recording lacks.
fn appended(user: &str) -> BTreeSet<String> {
    udev::rules()
        .filter(|r| r.need == Need::Appended)
        .map(|r| udev::line_for(r, user))
        .collect()
}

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

#[test]
fn test_rules_match_the_recording() {
    covers!("F-SET-01", "R-SET-05");
    let rules = udev::generate("player1").unwrap();
    let old = recorded("71-podstage-input-owner.rules");
    assert!(rules.owner_rule.starts_with(&old), "{}", rules.owner_rule);
    assert_eq!(rules.modules, recorded("podstage.conf"));

    // Staged, the files hold the same bytes, and the root steps are the
    // recorded ones in their order, without the static seat rule.
    let w = World::new();
    w.run().on("id", ["-un"]).ok("player1\n");
    let ctx = w.ctx();
    let staged = udev::stage(&ctx, &host(&w)).unwrap();
    assert_eq!(
        fs::read_to_string(&staged.owner_rule).unwrap(),
        rules.owner_rule
    );
    assert_eq!(fs::read_to_string(&staged.modules).unwrap(), rules.modules);
    let setup = ctx.paths.data_dir.join("setup");
    let expected: Vec<String> = recorded_commands()
        .into_iter()
        .filter(|c| !c.contains("99-podstage-virtual-inputs"))
        .map(|c| c.replace("/fix/data/setup", setup.to_str().unwrap()))
        .collect();
    let commands: Vec<String> = staged
        .install_steps()
        .iter()
        .map(|step| format!("sudo {}", podstage_core::setup::shell::line(step)))
        .collect();
    assert_eq!(commands, expected);
}

#[test]
fn test_a_user_name_that_would_break_the_rule_is_refused() {
    covers!("F-SET-01");
    for bad in ["", "a\"b", "a b", "-x", "a\nb", "ä"] {
        let err = udev::generate(bad).unwrap_err();
        assert_eq!(err.code, podstage_proto::Code::Invalid, "{bad:?}");
    }
    assert!(udev::generate("player.one_2-x").is_ok());
}

#[test]
fn test_staged_files_are_outside_the_asset_root() {
    covers!("F-SET-01", "R-SET-05");
    let w = World::new();
    login(&w);
    let ctx = ctx(&w);
    let mount = ctx.paths.exe.clone().unwrap();
    let mount = mount.parent().unwrap().parent().unwrap();
    let setup = ctx.paths.data_dir.join("setup");
    let staged = udev::stage(&ctx, &host(&w)).unwrap();
    for file in [&staged.owner_rule, &staged.modules] {
        assert!(file.starts_with(&setup), "{}", file.display());
        assert!(file.is_file());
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
    let before = fs::metadata(&staged.owner_rule)
        .unwrap()
        .modified()
        .unwrap();
    udev::stage(&ctx, &host(&w)).unwrap();
    assert_eq!(
        fs::metadata(&staged.owner_rule)
            .unwrap()
            .modified()
            .unwrap(),
        before
    );
}

#[test]
fn test_static_seat_rules_are_left_alone() {
    covers!("F-SET-01", "F-SET-07");
    let w = World::new();
    login(&w);
    let ctx = ctx(&w);
    let host = host(&w);
    let seat = system_file(&w, STATIC_RULE, "# the seat rule of 0.10\n");
    let staged = udev::stage(&ctx, &host).unwrap();
    // Not staged, not installed.
    let names: Vec<_> = fs::read_dir(ctx.paths.data_dir.join("setup"))
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert!(
        !names.iter().any(|n| n.contains("99-podstage")),
        "{names:?}"
    );
    let steps = staged.install_steps();
    assert!(!format!("{steps:?}").contains("99-podstage"), "{steps:?}");

    // Not required: the doctor takes the owner rule and the modules file
    // without it, and with it gone as well.
    let rules = udev::generate(crate::USER).unwrap();
    system_file(&w, udev::OWNER_RULE, &rules.owner_rule);
    system_file(&w, udev::MODULES_FILE, &rules.modules);
    let row = doctor::run_on(&ctx, &host, "udev-rules").unwrap();
    assert_eq!(row.status, CheckStatus::Ok, "{}", row.detail);
    fs::remove_file(&seat).unwrap();
    let row = doctor::run_on(&ctx, &host, "udev-rules").unwrap();
    assert_eq!(row.status, CheckStatus::Ok, "{}", row.detail);

    // Not removed: the uninstall removes the two files of this version.
    fs::write(&seat, "# the seat rule of 0.10\n").unwrap();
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
    assert!(text.contains("71-podstage-input-owner.rules"), "{text}");
    assert!(text.contains("/etc/modules-load.d/podstage.conf"), "{text}");
    assert!(seat.exists());
}

#[test]
fn test_rule_appends_and_keeps_old_lines_byte_for_byte() {
    covers!("F-SET-12", "F-SET-01");
    let old = recorded("71-podstage-input-owner.rules");
    let rules = udev::generate("player1").unwrap();
    // The file is the recording of the version before, byte for byte, then
    // exactly this version's lines under their notes.
    let tail = rules.owner_rule.strip_prefix(&old).unwrap();
    assert_eq!(udev::rule_lines(tail), appended("player1"));
    assert_eq!(appended("player1").len(), 4);
    assert!(
        !tail.contains('\u{2014}') && !tail.contains('\u{2013}'),
        "{tail}"
    );

    // Over the recording: the generated file. Over the whole file: the
    // same bytes, nothing appended twice.
    let over_old = udev::appended(old.as_bytes(), "player1").unwrap();
    assert_eq!(over_old, rules.owner_rule.as_bytes());
    let again = udev::appended(rules.owner_rule.as_bytes(), "player1").unwrap();
    assert_eq!(again, rules.owner_rule.as_bytes());

    // A file with a line of a person, a byte that is no UTF-8 and no
    // newline at its end: kept as it is, the lines after a newline.
    let mut odd = old.clone().into_bytes();
    odd.extend_from_slice(b"# \xff a note\nKERNEL==\"hidraw9\", OWNER=\"player1\"");
    let out = udev::appended(&odd, "player1").unwrap();
    assert!(out.starts_with(&odd));
    assert_eq!(out[odd.len()], b'\n');
    let rest = String::from_utf8(out[odd.len()..].to_vec()).unwrap();
    assert_eq!(udev::rule_lines(&rest), appended("player1"));

    // One line of this version already there: only the others follow.
    let one = udev::rules().find(|r| r.need == Need::Appended).unwrap();
    let partial = format!("{old}{}\n", udev::line_for(one, "player1"));
    let out = udev::appended(partial.as_bytes(), "player1").unwrap();
    let rest = std::str::from_utf8(&out[partial.len()..]).unwrap();
    let mut wanted = appended("player1");
    wanted.remove(&udev::line_for(one, "player1"));
    assert_eq!(udev::rule_lines(rest), wanted);

    // Staged over an installed file: its bytes, then the lines it lacks;
    // the installed file itself is not touched.
    let w = World::new();
    w.run().on("id", ["-un"]).ok("player1\n");
    let ctx = w.ctx();
    let host = host(&w);
    let installed = system_file(&w, udev::OWNER_RULE, &old);
    let staged = udev::stage(&ctx, &host).unwrap();
    assert_eq!(
        fs::read(&staged.owner_rule).unwrap(),
        rules.owner_rule.as_bytes()
    );
    assert_eq!(fs::read_to_string(&installed).unwrap(), old);
    // The root step copies the staged file under the old name.
    let steps = format!("{:?}", staged.install_steps());
    assert!(steps.contains(udev::OWNER_RULE), "{steps}");
    assert!(
        steps.contains(staged.owner_rule.to_str().unwrap()),
        "{steps}"
    );
    assert_eq!(
        staged.owner_rule.file_name().unwrap(),
        "71-podstage-input-owner.rules"
    );

    // An installed file that cannot be read is no reason to write a new one.
    if !rustix::process::getuid().is_root() {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&installed, fs::Permissions::from_mode(0o000)).unwrap();
        assert!(udev::stage(&ctx, &host).is_err());
        fs::set_permissions(&installed, fs::Permissions::from_mode(0o644)).unwrap();
    }
}

#[test]
fn test_fix_all_never_rewrites_an_older_rule() {
    covers!("F-SET-12", "F-DOC-03");
    let w = World::new();
    w.run().on("id", ["-un"]).ok("player1\n");
    let ctx = ctx(&w);
    let host = host(&w);
    let old = recorded("71-podstage-input-owner.rules");
    // The version before's file with a line of a person below it.
    let kept = format!("{old}# a line of the person\nKERNEL==\"hidraw9\", OWNER=\"player1\"\n");
    let installed = system_file(&w, udev::OWNER_RULE, &kept);
    system_file(&w, udev::MODULES_FILE, &recorded("podstage.conf"));
    let found = doctor::run_on(&ctx, &host, "udev-rules").unwrap();
    assert_eq!(found.status, CheckStatus::Fail, "{}", found.detail);
    assert_eq!(found.fix, Some(UDEV_INSTALL));

    let rows = report(vec![row("udev-rules", UDEV_INSTALL, CheckStatus::Fail)]);
    let all = fix::all_of(&ctx, &host, Caller::Local, &rows).unwrap();
    let line = all.root_shell.clone().unwrap();
    let staged = ctx
        .paths
        .data_dir
        .join("setup/71-podstage-input-owner.rules");
    assert!(line.contains(staged.to_str().unwrap()), "{line}");
    // What the root step installs: every installed byte, then the lines.
    let text = fs::read_to_string(&staged).unwrap();
    let tail = text.strip_prefix(&kept).unwrap();
    assert_eq!(udev::rule_lines(tail), appended("player1"));
    assert_eq!(fs::read_to_string(&installed).unwrap(), kept);

    // Once it is installed the check passes with the line of the person
    // kept, and the next fix all stages the same bytes.
    fs::write(&installed, &text).unwrap();
    let row_now = doctor::run_on(&ctx, &host, "udev-rules").unwrap();
    assert_eq!(row_now.status, CheckStatus::Ok, "{}", row_now.detail);
    assert!(
        row_now.detail.contains("1 further line(s) kept"),
        "{}",
        row_now.detail
    );
    assert!(row_now.detail.contains("deprecated"), "{}", row_now.detail);
    fix::all_of(&ctx, &host, Caller::Local, &rows).unwrap();
    assert_eq!(fs::read_to_string(&staged).unwrap(), text);

    // A rule of another user: its lines stay, this user's follow them.
    let theirs = old.replace("player1", "someone-else");
    fs::write(&installed, &theirs).unwrap();
    let found = doctor::run_on(&ctx, &host, "udev-rules").unwrap();
    assert_eq!(found.status, CheckStatus::Fail);
    fix::all_of(&ctx, &host, Caller::Local, &rows).unwrap();
    let text = fs::read_to_string(&staged).unwrap();
    let tail = text.strip_prefix(&theirs).unwrap();
    let mine: BTreeSet<String> = udev::rules()
        .map(|r| udev::line_for(r, "player1"))
        .collect();
    assert_eq!(udev::rule_lines(tail), mine);
}

#[test]
fn test_rule_marks_the_pad_kinds_s_i2_proved() {
    covers!("F-SET-12");
    let rules = udev::generate("player1").unwrap();
    let lines = udev::rule_lines(&rules.owner_rule);
    // The session's pads (every kind the streamer names: Xbox, DualSense
    // with its touchpad and motion devices, Switch) and the devices an app
    // makes through the session's proxy: libinput skips them, nothing that
    // reads udev takes them for a joystick or an accelerometer. The ignore
    // stays in the line that clears the joystick tag.
    let name = "Moonshine * (sandbox)*";
    for matcher in [
        format!("ATTRS{{name}}==\"{name}\""),
        "ATTRS{phys}==\"moonshine/*\"".to_owned(),
    ] {
        let line = lines
            .iter()
            .find(|l| l.contains(&matcher) && l.contains("LIBINPUT_IGNORE_DEVICE"))
            .unwrap_or_else(|| panic!("no libinput line for {matcher}"));
        assert!(line.starts_with("SUBSYSTEM==\"input\", "), "{line}");
        for property in [
            "ENV{ID_INPUT_JOYSTICK}=\"\"",
            "ENV{ID_INPUT_ACCELEROMETER}=\"\"",
            "ENV{ID_CLASS}=\"podstage-session\"",
            "ENV{LIBINPUT_IGNORE_DEVICE}=\"1\"",
        ] {
            assert!(line.contains(property), "{line} lacks {property}");
        }
        assert!(!line.contains("OWNER"), "{line}");
    }
    // The pads and a session DualSense's hidraw node belong to the user.
    assert!(lines.contains(&format!(
        "SUBSYSTEMS==\"input\", ATTRS{{name}}==\"{name}\", OWNER=\"player1\""
    )));
    assert!(lines.contains(
        "SUBSYSTEM==\"hidraw\", ATTRS{uevent}==\"*HID_PHYS=moonshine/*\", OWNER=\"player1\""
    ));
    // The streamer's names for each kind, and the extra devices of a
    // DualSense, match; a desktop pad does not.
    for pad in [
        "Moonshine XOne controller (sandbox)",
        "Moonshine Switch controller (sandbox)",
        "Moonshine PS5 controller (sandbox)",
        "Moonshine PS5 controller (sandbox) Touchpad",
        "Moonshine PS5 controller (sandbox) Motion Sensors",
    ] {
        assert!(glob(name, pad), "{pad}");
    }
    for pad in ["Xbox Wireless Controller", "Moonshine XOne controller"] {
        assert!(!glob(name, pad), "{pad}");
    }
    assert!(glob("moonshine/*", "moonshine/stream-a/uinput0"));
    assert!(glob(
        "*HID_PHYS=moonshine/*",
        "HID_ID=0003:0000054C:00000CE6\nHID_PHYS=moonshine/stream-a/0\n"
    ));
    assert!(!glob(
        "*HID_PHYS=moonshine/*",
        "HID_PHYS=usb-0000:00:14.0-1/input3\n"
    ));
    // Every appended line, and only those, fail the doctor until installed.
    let kinds: Vec<Need> = udev::rules().map(|r| r.need).collect();
    assert_eq!(kinds.iter().filter(|n| **n == Need::Appended).count(), 4);
}
