//! `podstage healthcheck`: one line per check, any failure fails it.

use std::fs;
use std::path::Path;

use podstage_core::runner::{self, Check, Inside, Status};
use podstage_testkit::{World, covers};

fn rows(checks: &[Check]) -> Vec<(&'static str, &'static str)> {
    checks.iter().map(|c| (c.name, c.status.word())).collect()
}

fn detail<'a>(checks: &'a [Check], name: &str) -> &'a str {
    &checks.iter().find(|c| c.name == name).unwrap().detail
}

fn inside(root: &Path) -> Inside {
    Inside {
        share: root.join("run/podstage"),
        pv_rw: None,
        pv_ro: None,
        libraries: vec![root.join("library")],
        root: root.to_path_buf(),
        session: None,
        vaults: Vec::new(),
        data: None,
    }
}

/// The probe lines of an image whose probes all pass.
const PROBES: &str = "kcmp\tok\tkcmp(2) answers\n\
     sandbox\tok\tbwrap nests a sandbox in a sandbox\n\
     audio\tok\tpipewire and wireplumber start with D-Bus disabled\n\
     encoder\tvulkan-video\t{\"codecs\":65793,\"hdr\":true,\"pyrowave\":false}\n";

/// Every check reports in its order; the healthcheck passes without a
/// failure and fails on one.
#[test]
fn test_healthcheck_reports_each_check() {
    covers!("F-DOC-07");
    let world = World::new();
    let root = world.root().join("container");
    for dir in [
        "dev",
        "run/podstage",
        "library",
        "run/podstage-saves/example-game/0",
    ] {
        fs::create_dir_all(root.join(dir)).unwrap();
    }
    fs::write(root.join("dev/uinput"), "").unwrap();
    fs::write(root.join("dev/cuse"), "").unwrap();
    world.run().on(runner::PROBE, [""; 0]).once().ok(&format!(
        "device\t0\tdiscrete\th264,h265\tExample GPU\twith a tab\n\
             device\t1\tcpu\tnone\tllvmpipe\n{PROBES}"
    ));
    let ctx = world.ctx();
    let checks = runner::checks(&ctx, &inside(&root));
    assert_eq!(
        rows(&checks),
        vec![
            ("vulkan", "ok"),
            ("video encode", "ok"),
            ("stream encoder", "ok"),
            ("kcmp", "ok"),
            ("nested sandbox", "ok"),
            ("sound daemons", "ok"),
            ("uinput", "ok"),
            ("uhid", "warn"),
            ("cuse", "ok"),
            ("ntsync", "info"),
            ("libraries", "ok"),
            ("save binds", "ok"),
            ("share dir", "ok"),
        ]
    );
    // The name keeps its tab: a line splits into at most five fields.
    assert_eq!(
        detail(&checks, "vulkan"),
        "2 device(s): 0 discrete Example GPU\twith a tab, 1 cpu llvmpipe"
    );
    assert_eq!(detail(&checks, "video encode"), "device 0: h264,h265");
    assert_eq!(
        detail(&checks, "stream encoder"),
        "Vulkan Video: H.264, HEVC, AV1; HDR"
    );
    assert_eq!(detail(&checks, "kcmp"), "kcmp(2) answers");
    assert!(detail(&checks, "uhid").starts_with("/dev/uhid missing"));
    world
        .run()
        .on(runner::PROBE, [""; 0])
        .once()
        .ok(&format!("device\t0\tdiscrete\th264\tExample GPU\n{PROBES}"));
    assert_eq!(runner::healthcheck(&ctx, &inside(&root)), 0);

    // No encoder, a lost library, no uinput: each fails, the check fails.
    fs::remove_file(root.join("dev/uinput")).unwrap();
    fs::remove_dir(root.join("library")).unwrap();
    world.run().on(runner::PROBE, [""; 0]).once().ok(&format!(
        "device\t0\tintegrated\tnone\tExample GPU\n{PROBES}"
    ));
    let checks = runner::checks(&ctx, &inside(&root));
    let failed: Vec<&str> = checks
        .iter()
        .filter(|c| c.status == Status::Fail)
        .map(|c| c.name)
        .collect();
    assert_eq!(failed, ["video encode", "uinput", "libraries"]);
    world.run().on(runner::PROBE, [""; 0]).once().ok("");
    assert_eq!(runner::healthcheck(&ctx, &inside(&root)), 1);

    // The report's own error, and a missing report, fail Vulkan and encode;
    // the probe lines after the error still count.
    world.run().on(runner::PROBE, [""; 0]).once().ran(
        1,
        &format!("error\tvulkaninfo found no device\n{PROBES}"),
        "",
    );
    let checks = runner::checks(&ctx, &inside(&root));
    assert_eq!(detail(&checks, "vulkan"), "vulkaninfo found no device");
    assert_eq!(checks[1].status, Status::Fail);
    assert_eq!(checks[3].status, Status::Ok, "{checks:?}");
    world.run().on(runner::PROBE, [""; 0]).not_found();
    let checks = runner::checks(&ctx, &inside(&root));
    assert_eq!(checks[0].status, Status::Fail);
    assert!(detail(&checks, "vulkan").contains("not installed"));
    for probe in ["stream encoder", "kcmp", "nested sandbox", "sound daemons"] {
        assert!(detail(&checks, probe).contains("not installed"), "{probe}");
    }
}

/// The probes' lines carry their own verdict; a line the image does not
/// print, or cannot be read, fails its check.
#[test]
fn test_healthcheck_reads_the_probe_lines_of_the_image() {
    covers!("F-DOC-07");
    let world = World::new();
    let root = world.root().join("container");
    fs::create_dir_all(root.join("run/podstage")).unwrap();
    let ctx = world.ctx();
    let device = "device\t0\tdiscrete\th264\tExample GPU\n";
    let row = |out: &str, name: &str| -> (Status, String) {
        world
            .run()
            .on(runner::PROBE, [""; 0])
            .once()
            .ok(&format!("{device}{out}"));
        let checks = runner::checks(&ctx, &inside(&root));
        let c = checks.iter().find(|c| c.name == name).unwrap();
        (c.status, c.detail.clone())
    };
    // (probe output, check, status, a part of the detail)
    let cases = [
        (
            "kcmp\twarn\tkcmp(2) is blocked by seccomp\n",
            "kcmp",
            Status::Warn,
            "blocked by seccomp",
        ),
        (
            "kcmp\tinfo\tnot checked on aarch64\n",
            "kcmp",
            Status::Info,
            "aarch64",
        ),
        ("kcmp\tmaybe\tsomething\n", "kcmp", Status::Fail, "maybe"),
        (
            "sandbox\tfail\tbwrap: setting up uid map: Permission denied\n",
            "nested sandbox",
            Status::Fail,
            "uid map",
        ),
        ("", "kcmp", Status::Fail, "rebuild"),
        ("", "nested sandbox", Status::Fail, "rebuild"),
        (
            "audio\tfail\twireplumber exited: cannot connect\n",
            "sound daemons",
            Status::Fail,
            "cannot connect",
        ),
        ("", "sound daemons", Status::Fail, "rebuild"),
        ("", "stream encoder", Status::Fail, "rebuild"),
        (
            "encoder\tvulkan-video\t{\"codecs\":0,\"hdr\":false,\"pyrowave\":false}\n",
            "stream encoder",
            Status::Fail,
            "no codec",
        ),
        (
            "encoder\tvulkan-video\t{\"codecs\":513,\"hdr\":false,\"pyrowave\":true}\n",
            "stream encoder",
            Status::Ok,
            "Vulkan Video: H.264, HEVC Main10",
        ),
        (
            "encoder\tvulkan-video\t{\"codecs\":16777216,\"hdr\":false,\"pyrowave\":false}\n",
            "stream encoder",
            Status::Ok,
            "0x01000000",
        ),
        (
            "encoder\tvulkan-video\t{not json\n",
            "stream encoder",
            Status::Fail,
            "{not json",
        ),
        (
            "encoder\terror\tpodstage-host caps exited with 3: no device\n",
            "stream encoder",
            Status::Fail,
            "exited with 3",
        ),
        (
            "encoder\tother-api\t{}\n",
            "stream encoder",
            Status::Fail,
            "other-api",
        ),
    ];
    for (out, name, status, part) in cases {
        let (got, detail) = row(out, name);
        assert_eq!(got, status, "{out:?}: {detail}");
        assert!(detail.contains(part), "{out:?}: {detail}");
    }
}
