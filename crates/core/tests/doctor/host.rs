//! The host checks: podman, pasta, the GPU and its encoder, ntsync, Steam,
//! the configured games and the desktop entries.

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};

use podstage_core::steam::shared;
use podstage_proto::api::CheckStatus::{Fail, Info, Ok, Warn};
use podstage_testkit::{Lines, covers};

use super::world::{World, failed, ran};

const SMI: &str = "nvidia-smi --query-gpu=name,driver_version --format=csv,noheader";

fn card(w: &World, vendor: &str) {
    w.system_file("/sys/class/drm/card0/device/vendor", &format!("{vendor}\n"));
}

#[test]
fn test_podman_verdicts() {
    covers!("F-DOC-02");
    let w = World::new();
    // Not installed.
    let row = w.row("podman");
    assert_eq!(
        (row.status, row.detail.as_str()),
        (Fail, "podman not found, sessions run in podman containers")
    );
    // Too old: the overlay volume options need podman 4, the image build
    // 4.2.
    for version in ["3.4.4", "4.0.3", "4.1.1-dev"] {
        let line = format!("podman version {version}\n");
        w.sim.on("podman --version", ran(0, &line));
        let row = w.row("podman");
        assert_eq!(row.status, Fail, "{version}");
        assert!(row.detail.contains("podman 4.2 or newer"), "{}", row.detail);
    }
    // Fine.
    for version in ["4.2.0", "4.10.1", "5.0.0", "5.3.1"] {
        let line = format!("podman version {version}");
        w.sim.on("podman --version", ran(0, &format!("{line}\n")));
        let row = w.row("podman");
        assert_eq!((row.status, row.detail.as_str()), (Ok, line.as_str()));
    }
    // Failing, and silent.
    w.sim.on("podman --version", failed(125, "boom"));
    assert_eq!(w.row("podman").status, Fail);
    w.sim
        .on("podman --version", podstage_core::run::Outcome::NoAnswer);
    let row = w.row("podman");
    assert_eq!(row.status, Warn);
    assert!(
        row.detail
            .starts_with("could not look: podman gave no answer"),
        "{}",
        row.detail
    );
}

#[test]
fn test_pasta_is_what_sessions_publish_their_ports_through() {
    covers!("F-DOC-02");
    let w = World::new();
    let row = w.row("pasta");
    assert_eq!(row.status, Fail);
    assert!(row.detail.contains("pasta not found"), "{}", row.detail);
    assert!(row.fix.is_none(), "a package is not a podstage fix");
    w.sim.on("pasta --version", ran(0, "pasta 2025_01_08\n"));
    assert_eq!(w.row("pasta").status, Ok);
}

/// `ip` and `nsenter` put a session on the LAN: named with their packages,
/// never a blocker, and a warning only while a session would join.
#[test]
fn test_the_session_lan_check_names_what_is_missing_and_never_blocks() {
    covers!("F-SES-10", "F-DOC-02");
    let w = World::new();
    w.bases(&[47989, 48989]);
    let both = "ip (package iproute2) and nsenter (package util-linux) not found";
    let row = w.row("session-lan");
    assert_eq!(row.status, Warn);
    assert!(row.detail.starts_with(both), "{}", row.detail);
    assert!(row.fix.is_none(), "a package is not a podstage fix");
    w.sim.on("ip -V", ran(0, "ip utility, iproute2-6.17.0\n"));
    let row = w.row("session-lan");
    assert_eq!(row.status, Warn);
    assert!(
        row.detail
            .starts_with("nsenter (package util-linux) not found")
    );
    // No session would join: worth a note, no warning.
    w.config(|c| c.host.session_lan = false);
    assert_eq!(w.row("session-lan").status, Info);
    w.config(|c| c.host.session_lan = true);
    w.bases(&[47989]);
    assert_eq!(w.row("session-lan").status, Info);
    w.bases(&[47989, 48989]);
    w.sim
        .on("nsenter --version", podstage_core::run::Outcome::NoAnswer);
    assert_eq!(w.row("session-lan").status, Info);
    w.sim.on(
        "nsenter --version",
        ran(0, "nsenter from util-linux 2.41\n"),
    );
    assert_eq!(w.row("session-lan").status, Ok);
}

#[test]
fn test_gpu_vendor_unknown_is_a_failure_that_names_the_override() {
    covers!("F-DOC-02");
    let mut w = World::new();
    let row = w.row("gpu-vendor");
    assert_eq!(row.status, Fail);
    assert!(row.detail.contains("PODSTAGE_GPU_VENDOR"), "{}", row.detail);
    assert!(row.fix.is_none());
    // A card of a known vendor.
    card(&w, "0x1002");
    let host = w.host.clone();
    assert_eq!(
        podstage_core::doctor::run_on(&w.ctx, &host, "gpu-vendor")
            .unwrap()
            .detail,
        "AMD"
    );
    // The override wins and says so.
    w.ctx.paths.gpu_vendor_override = Some("intel".into());
    let row = w.row("gpu-vendor");
    assert_eq!(row.status, Ok);
    assert_eq!(row.detail, "Intel (PODSTAGE_GPU_VENDOR)");
}

#[test]
fn test_gpu_encoder_by_vendor() {
    covers!("F-DOC-02");
    let mut w = World::new();
    // Unknown vendor: nothing to say about an encoder.
    assert_eq!(w.row("gpu-encoder").status, Info);

    // Mesa vendors need a render node.
    card(&w, "0x1002");
    let row = w.row("gpu-encoder");
    assert_eq!(row.status, Fail);
    assert!(row.detail.contains("no render node"), "{}", row.detail);
    w.system_file("/dev/dri/renderD128", "");
    let row = w.row("gpu-encoder");
    assert_eq!(row.status, Ok);
    assert!(
        row.detail.starts_with("AMD GPU, render node"),
        "{}",
        row.detail
    );
    w.ctx.paths.gpu_vendor_override = Some("intel".into());
    assert!(
        w.row("gpu-encoder")
            .detail
            .starts_with("Intel GPU, render node")
    );

    // NVIDIA asks the driver.
    w.ctx.paths.gpu_vendor_override = Some("nvidia".into());
    assert_eq!(w.row("gpu-encoder").status, Warn);
    w.sim.on(SMI, ran(0, "Example GPU, 570.1\n"));
    let row = w.row("gpu-encoder");
    assert_eq!(
        (row.status, row.detail.as_str()),
        (Ok, "Example GPU, 570.1")
    );
    w.sim.on(SMI, ran(9, ""));
    assert_eq!(w.row("gpu-encoder").status, Warn);
    w.sim.on(SMI, podstage_core::run::Outcome::NoAnswer);
    let row = w.row("gpu-encoder");
    assert_eq!(row.status, Warn);
    assert!(row.detail.starts_with("could not look"), "{}", row.detail);
}

#[test]
fn test_nvidia_cdi_needs_the_tool_that_generates_the_spec() {
    covers!("F-DOC-02");
    let mut w = World::new();
    card(&w, "0x1002");
    let row = w.row("nvidia-cdi");
    assert_eq!(row.status, Ok);
    assert!(row.detail.starts_with("not needed"), "{}", row.detail);

    w.ctx.paths.gpu_vendor_override = Some("nvidia".into());
    let row = w.row("nvidia-cdi");
    assert_eq!(row.status, Fail);
    assert!(
        row.detail.contains("nvidia-ctk not found"),
        "{}",
        row.detail
    );
    // Only the system's spec: it carries the hook that breaks nested sandboxes.
    w.system_file("/etc/cdi/nvidia.yaml", "cdiVersion: 0.5.0\n");
    let row = w.row("nvidia-cdi");
    assert_eq!(row.status, Warn);
    assert!(row.detail.contains("device-node hook"), "{}", row.detail);
    w.sim.on(
        "nvidia-ctk --version",
        ran(0, "NVIDIA Container Toolkit CLI version 1.17\n"),
    );
    let row = w.row("nvidia-cdi");
    assert_eq!(row.status, Ok);
    assert!(
        row.detail.contains("generates its own spec"),
        "{}",
        row.detail
    );
}

#[test]
fn test_ntsync_is_information_only() {
    covers!("F-DOC-02");
    let w = World::new();
    // No modinfo at all is not "no ntsync": nothing could be asked.
    let row = w.row("ntsync");
    assert_eq!(row.status, Info);
    assert_eq!(row.detail, "could not look: modinfo is not installed");
    w.sim.on(
        "modinfo -n ntsync",
        podstage_core::run::Outcome::Ran {
            status: 1,
            out: String::new(),
            err: "modinfo: ERROR: Module ntsync not found.\n".into(),
            truncated: false,
        },
    );
    let row = w.row("ntsync");
    assert_eq!(row.status, Info);
    assert!(
        row.detail.contains("no ntsync in this kernel"),
        "{}",
        row.detail
    );
    assert!(row.fix.is_none());
    w.sim
        .on("modinfo -n ntsync", ran(0, "/lib/modules/x/ntsync.ko\n"));
    let row = w.row("ntsync");
    assert_eq!(row.status, Info);
    assert_eq!(row.fix.unwrap().id, "ntsync.load");
    w.system_file("/dev/ntsync", "");
    let row = w.row("ntsync");
    assert_eq!(row.status, Ok);
    assert!(row.fix.is_none());
    let w2 = World::new();
    w2.sim
        .on("modinfo -n ntsync", podstage_core::run::Outcome::NoAnswer);
    let row = w2.row("ntsync");
    assert_eq!(
        row.status, Info,
        "an optional feature never raises a warning"
    );
    assert!(row.detail.starts_with("could not look"), "{}", row.detail);
}

#[test]
fn test_steam_install_and_unreadable_libraries() {
    covers!("F-DOC-02");
    let w = World::new();
    w.system_file("/usr/share/wayland-sessions/desk.desktop", "");
    // No Steam while the seeded sandbox uses Steam.
    let row = w.row("steam");
    assert_eq!(row.status, Fail);
    assert_eq!(row.detail, "no Steam install found");
    // A sandbox without Steam only: nothing is missing.
    w.config(|c| c.sandboxes[0].steam = false);
    assert_eq!(w.row("steam").status, Info);
    w.config(|c| c.sandboxes[0].steam = true);

    w.home_file(
        ".local/share/Steam/steamapps/libraryfolders.vdf",
        "\"libraryfolders\"\n{\n}\n",
    );
    let row = w.row("steam");
    assert_eq!(row.status, Ok);
    assert_eq!(row.detail, "~/.local/share/Steam (1 library)");
    // A listed library that is not there is missing, whatever mounts it.
    let gone = w.root().join("gone-library");
    w.home_file(
        ".local/share/Steam/steamapps/libraryfolders.vdf",
        &format!(
            "\"libraryfolders\"\n{{\n\"1\"\n{{\n\"path\" \"{}\"\n}}\n}}\n",
            gone.display()
        ),
    );
    let row = w.row("steam");
    assert_eq!(row.status, Ok);
    assert!(row.detail.ends_with(", 1 missing"), "{}", row.detail);

    // A listing that does not parse is not a short list.
    w.home_file(
        ".local/share/Steam/steamapps/libraryfolders.vdf",
        "\"libraryfolders\"\n{\n\"0\"\n",
    );
    let row = w.row("steam");
    assert_eq!(row.status, Warn);
    assert!(row.detail.starts_with("could not look"), "{}", row.detail);
}

/// The host's own Steam library: a row only where there is one, and never
/// counted as the desktop's.
#[test]
fn test_the_shared_steam_library_has_a_row_of_its_own() {
    covers!("F-DOC-02", "F-PRV-12");
    let w = World::new();
    w.system_file("/usr/share/wayland-sessions/desk.desktop", "");
    let listed = |w: &World| {
        let report = podstage_core::doctor::run_all_on(&w.ctx, &w.host, &Lines::default());
        report.rows.iter().any(|r| r.id == "steam-library")
    };
    assert!(!listed(&w));
    assert_eq!(w.row("steam").status, Fail);

    let folder = w.ctx.paths.default_steam_library();
    shared::ready(&w.ctx, &folder).unwrap();
    assert!(listed(&w));
    let row = w.row("steam-library");
    assert_eq!(row.status, Ok, "{}", row.detail);
    assert!(row.detail.contains("(0 games, "), "{}", row.detail);
    let row = w.row("steam");
    assert_eq!(row.status, Info);
    assert_eq!(
        row.detail,
        "no desktop Steam; the sandboxes share this host's own Steam library"
    );
    // Beside a desktop Steam its row counts the desktop's libraries.
    w.home_file(
        ".local/share/Steam/steamapps/libraryfolders.vdf",
        "\"libraryfolders\"\n{\n}\n",
    );
    assert_eq!(w.row("steam").detail, "~/.local/share/Steam (1 library)");

    // Not writable: no game can be installed.
    let steamapps = folder.join("steamapps");
    fs::set_permissions(&steamapps, fs::Permissions::from_mode(0o555)).unwrap();
    let row = w.row("steam-library");
    fs::set_permissions(&steamapps, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(row.status, Fail, "{}", row.detail);
    assert!(row.detail.contains("cannot be written"), "{}", row.detail);

    // Away: its games are missing, nothing else is.
    fs::remove_file(folder.join(".podstage-library")).unwrap();
    let row = w.row("steam-library");
    assert_eq!(row.status, Warn);
    assert!(row.detail.contains("is missing"), "{}", row.detail);
    assert_eq!(w.row("steam").detail, "~/.local/share/Steam (1 library)");

    // A folder of the desktop Steam.
    fs::remove_dir_all(&folder).unwrap();
    symlink(w.home().join(".local/share/Steam"), &folder).unwrap();
    let row = w.row("steam-library");
    assert_eq!(row.status, Fail);
    assert!(row.detail.contains("desktop Steam"), "{}", row.detail);
}

#[test]
fn test_a_host_without_a_desktop_misses_no_steam() {
    covers!("F-DOC-16");
    let w = World::new();
    // A server may have the empty folder of a package.
    fs::create_dir_all(w.host.path("/usr/share/xsessions")).unwrap();
    let row = w.row("steam");
    assert_eq!(row.status, Info);
    assert_eq!(
        row.detail,
        "no desktop on this host, so no desktop Steam to share games with"
    );
    w.system_file("/usr/share/xsessions/desk.desktop", "");
    assert_eq!(w.row("steam").status, Fail);
}

#[test]
fn test_desktop_entries_that_start_a_missing_launcher_have_a_fix() {
    covers!("F-DOC-09");
    let w = World::new();
    let autostart = w.root().join("autostart/podstage.desktop");
    let menu = w.root().join("applications/podstage.desktop");
    let row = w.row("desktop-entries");
    assert_eq!(
        (row.status, row.detail.as_str()),
        (Ok, "no entries installed")
    );

    let launcher = w.root().join("Applications/podstage.AppImage");
    fs::create_dir_all(autostart.parent().unwrap()).unwrap();
    fs::create_dir_all(menu.parent().unwrap()).unwrap();
    let entry =
        |exec: &str| format!("[Desktop Entry]\nType=Application\nExec={exec}\nIcon=podstage\n");
    fs::write(
        &autostart,
        entry(&format!("\"{}\" --tray", launcher.display())),
    )
    .unwrap();
    fs::write(&menu, entry(&format!("\"{}\"", launcher.display()))).unwrap();

    // The launcher moved: both entries point at nothing.
    let row = w.row("desktop-entries");
    assert_eq!(row.status, Warn);
    assert!(row.detail.starts_with("autostart starts"), "{}", row.detail);
    assert!(row.detail.ends_with("which is gone"), "{}", row.detail);
    let fix = row.fix.unwrap();
    assert_eq!(fix.id, "desktop.refresh");
    assert!(!fix.root);

    // Present again: fine, and a launcher on the search path is not judged.
    fs::create_dir_all(launcher.parent().unwrap()).unwrap();
    fs::write(&launcher, "").unwrap();
    assert_eq!(w.row("desktop-entries").status, Ok);
    fs::write(&menu, entry("podstage-app")).unwrap();
    assert_eq!(w.row("desktop-entries").status, Ok);
    // The menu entry alone can be the dead one.
    fs::write(&menu, entry("/nowhere/podstage")).unwrap();
    let row = w.row("desktop-entries");
    assert_eq!(row.status, Warn);
    assert!(row.detail.starts_with("menu starts"), "{}", row.detail);
}

#[test]
fn test_capacity_warns_above_twelve_on_geforce() {
    covers!("F-DOC-11");
    const MEM: &str = "nvidia-smi --query-gpu=name,memory.total --format=csv,noheader";
    let w = World::new();
    card(&w, "0x10de");
    w.sim
        .on(MEM, ran(0, "NVIDIA GeForce RTX 4070, 12282 MiB\n"));
    // GPU, VRAM and the limit, as information.
    let row = w.row("session-capacity");
    assert_eq!(row.status, Info, "{}", row.detail);
    assert_eq!(
        row.detail,
        "NVIDIA GeForce RTX 4070, 12282 MiB VRAM, max_sessions 3"
    );
    assert!(row.fix.is_none());
    // Twelve is the driver's limit and still fits; thirteen does not.
    w.config(|c| c.host.max_sessions = 12);
    assert_eq!(w.row("session-capacity").status, Info);
    w.config(|c| c.host.max_sessions = 13);
    let row = w.row("session-capacity");
    assert_eq!(row.status, Warn, "{}", row.detail);
    assert!(row.detail.contains("at most 12 streams"), "{}", row.detail);
    assert!(row.detail.contains("max_sessions 13"), "{}", row.detail);
    assert!(row.fix.is_none(), "a setting, no fix");
    // A workstation card has no such limit.
    w.sim.on(MEM, ran(0, "NVIDIA RTX A4000, 16376 MiB\n"));
    assert_eq!(w.row("session-capacity").status, Info);
    // Silent or unusable: could not look, never a verdict.
    w.sim.on(MEM, podstage_core::run::Outcome::NoAnswer);
    let row = w.row("session-capacity");
    assert_eq!(row.status, Info);
    assert!(row.detail.starts_with("could not look"), "{}", row.detail);
    w.sim.on(MEM, ran(0, "\n"));
    assert!(
        w.row("session-capacity")
            .detail
            .starts_with("could not look")
    );

    // AMD: the VRAM from sysfs, no GeForce limit.
    let w = World::new();
    card(&w, "0x1002");
    w.system_file(
        "/sys/class/drm/card0/device/mem_info_vram_total",
        "17163091968\n",
    );
    w.config(|c| c.host.max_sessions = 20);
    let row = w.row("session-capacity");
    assert_eq!(
        (row.status, row.detail.as_str()),
        (Info, "AMD GPU, 16368 MiB VRAM, max_sessions 20")
    );
    assert!(w.sim.calls().is_empty(), "{:?}", w.sim.unscripted());
}

#[test]
fn test_cpu_weight_verdicts() {
    covers!("F-DOC-02");
    const MANAGER: &str = "podman info --format {{.Host.CgroupManager}}";
    const SHOW: &str = "systemctl --user show --property=ControlGroup";
    const USER: &str = "/user.slice/user-1000.slice/user@1000.service";
    let control = format!("/sys/fs/cgroup{USER}/cgroup.controllers");
    let w = World::new();
    w.sim.on(SHOW, ran(0, &format!("ControlGroup={USER}\n")));
    w.system_file(&control, "cpu io memory pids\n");
    // podman not answering.
    let row = w.row("cpu-weight");
    assert_eq!(row.status, Warn, "{}", row.detail);
    assert!(row.detail.starts_with("could not look"), "{}", row.detail);
    w.sim.on(MANAGER, ran(0, "systemd\n"));
    let row = w.row("cpu-weight");
    assert_eq!(row.status, Ok, "{}", row.detail);
    assert!(row.detail.contains("systemd"), "{}", row.detail);
    // cgroupfs: no slice for the containers.
    w.sim.on(MANAGER, ran(0, "cgroupfs\n"));
    let row = w.row("cpu-weight");
    assert_eq!(row.status, Warn, "{}", row.detail);
    assert!(row.detail.contains("cgroupfs"), "{}", row.detail);
    assert!(
        row.detail.contains("without its CPU weight"),
        "{}",
        row.detail
    );
    assert!(row.fix.is_none());
    // Not delegated: set-property succeeds and does nothing.
    w.sim.on(MANAGER, ran(0, "systemd\n"));
    w.system_file(&control, "memory pids cpuset\n");
    let row = w.row("cpu-weight");
    assert_eq!(row.status, Warn, "{}", row.detail);
    assert!(
        row.detail
            .contains("the user manager has no cpu controller delegated"),
        "{}",
        row.detail
    );
    assert!(
        row.detail.contains("without its CPU weight"),
        "{}",
        row.detail
    );
    // Not readable is no verdict.
    w.sim.on(SHOW, failed(1, "Failed to connect to bus"));
    let row = w.row("cpu-weight");
    assert!(row.detail.starts_with("could not look"), "{}", row.detail);
}
