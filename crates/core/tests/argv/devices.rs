//! The GPU and the device nodes: the NVIDIA files, ntsync, the vendor, and
//! what the healthcheck mode requests.

use std::fs;
use std::os::unix::fs::PermissionsExt;

use podstage_core::podman::argv::{self, Mode, Parts};
use podstage_core::podman::gpu::Vendor;
use podstage_proto::Code;
use podstage_testkit::covers;
use podstage_testkit::fake_run::ran;

use super::scene::{ELF32, ELF64, INFO, Scene, dests, put, scene, sid, values};

#[test]
fn test_64bit_file_in_lib32_is_not_bound() {
    covers!("R-RUN-15", "T-RUN-15");
    let tree = tempfile::tempdir().unwrap();
    let host = tree.path();
    // /usr/lib32 holds a 64-bit file of the name; the multiarch copy is
    // 32-bit and wins. A non-ELF and a short file are no candidates.
    put(host.join("usr/lib32/libGLX_nvidia.so.0"), ELF64);
    put(
        host.join("usr/lib/i386-linux-gnu/libGLX_nvidia.so.0"),
        ELF32,
    );
    put(host.join("usr/lib32/libEGL_nvidia.so.0"), ELF32);
    put(host.join("usr/lib/libEGL_nvidia.so.0"), ELF32);
    put(host.join("usr/lib32/libnvidia-tls.so.555.1"), b"not elf");
    put(host.join("usr/lib32/libnvidia-glsi.so.555.1"), b"\x7fEL");
    let found = argv::nvidia_files(host);
    assert_eq!(
        found.lib32,
        [
            host.join("usr/lib32/libEGL_nvidia.so.0"),
            host.join("usr/lib/i386-linux-gnu/libGLX_nvidia.so.0"),
        ]
    );
    assert_eq!(found.glxserver, None);
    assert_eq!(found.wine, None);
    assert_eq!(argv::nvidia_wine_dir(host), None);

    // Each is bound read-only at /usr/lib32/<name>.
    let s = scene("nvidia");
    let v = values(&argv::args(&s.stream(Parts::default())), "-v");
    let lib = s.host.join("usr/lib32/libGLX_nvidia.so.0");
    assert!(v.contains(&format!(
        "{}:/usr/lib32/libGLX_nvidia.so.0:ro",
        lib.display()
    )));
    let wine = s.host.join("usr/lib/nvidia/wine");
    assert_eq!(argv::nvidia_wine_dir(&s.host), Some(wine.clone()));
    assert!(v.contains(&format!("{}:/usr/lib/nvidia/wine:ro", wine.display())));
}

/// A host whose driver came without graphics libraries: the 32-bit ones,
/// Xwayland's GLX module and the Wine files are bound from the part
/// podstage fetched. The host's own win where there are any.
#[test]
fn test_the_fetched_nvidia_part_is_bound_where_the_host_has_none() {
    covers!("F-SET-15");
    let s = scene("nvidia");
    let part = s.w.ctx.paths.data_dir.join("nvidia/620.85.02");
    for file in [
        "LICENSE",
        "lib64/libGLX_nvidia.so.0",
        "lib32/libGLX_nvidia.so.0",
        "lib32/libnvidia-allocator.so.1",
        "xorg/libglxserver_nvidia.so",
        "wine/nvngx.dll",
    ] {
        put(part.join(file), b"");
    }
    let bound = |s: &Scene| -> Vec<String> {
        values(&argv::args(&s.stream(Parts::default())), "-v")
            .into_iter()
            .filter(|v| v.contains("nvidia"))
            .collect()
    };
    // No kernel module is seen, then one beside the host's own libraries.
    let own = bound(&s);
    assert_eq!(own.len(), 4, "{own:?}");
    assert!(own.iter().all(|v| !v.contains("/620.85.02/")), "{own:?}");
    put(s.host.join("sys/module/nvidia/version"), b"620.85.02\n");
    put(s.host.join("usr/lib64/libGLX_nvidia.so.0"), ELF64);
    put(s.host.join("usr/lib64/libEGL_nvidia.so.0"), ELF64);
    assert_eq!(bound(&s), own);

    // Without its 32-bit side: that one, and nothing else, is the part's.
    fs::remove_dir_all(s.host.join("usr/lib32")).unwrap();
    let from = |file: &str, to: &str| format!("{}:{to}:ro", part.join(file).display());
    let lib32 = [
        from("lib32/libGLX_nvidia.so.0", "/usr/lib32/libGLX_nvidia.so.0"),
        from(
            "lib32/libnvidia-allocator.so.1",
            "/usr/lib32/libnvidia-allocator.so.1",
        ),
    ];
    let mixed = bound(&s);
    assert_eq!(mixed[..2], lib32);
    assert_eq!(mixed[2..], own[2..]);
}

#[test]
fn test_ntsync_only_when_the_node_is_writable() {
    covers!("R-RUN-13", "T-RUN-17");
    let devices = |s: &Scene, mode| {
        let spec = s.gather(&sid("stream-a"), mode, Parts::default()).unwrap();
        values(&argv::args(&spec), "--device")
    };
    let s = scene("amd");
    assert!(devices(&s, Mode::Healthcheck).contains(&"/dev/ntsync".to_owned()));
    // The whole /dev holds the node already: no flag of its own.
    assert!(!devices(&s, Mode::Stream).contains(&"/dev/ntsync".to_owned()));

    let node = s.host.join("dev/ntsync");
    fs::set_permissions(&node, fs::Permissions::from_mode(0o444)).unwrap();
    assert!(!devices(&s, Mode::Healthcheck).contains(&"/dev/ntsync".to_owned()));
    fs::remove_file(&node).unwrap();
    assert!(!devices(&s, Mode::Healthcheck).contains(&"/dev/ntsync".to_owned()));
}

#[test]
fn test_unknown_vendor_refuses_with_gpu_unknown() {
    covers!("R-RUN-14");
    // No override and no card of a known vendor below the host's /sys.
    let s = scene("");
    let e = s.refused(s.parts());
    assert_eq!(e.code, Code::GpuUnknown, "{e}");
    assert!(e.detail.contains("PODSTAGE_GPU_VENDOR"), "{e}");

    // A card is found below the host's /sys.
    put(
        s.host.join("sys/class/drm/card0/device/vendor"),
        b"0x1002\n",
    );
    assert_eq!(s.stream(Parts::default()).vendor, Vendor::Amd);
}

/// R-DOC-05 as podstage requests it. Mesa: the `renderD*` nodes only, no
/// card node. NVIDIA: the CDI devices and nothing of `/dev` beside them
/// (no `/dev` bind, no `--device /dev/nvidia-modeset`, no card node). The
/// display nodes the CDI spec lists stay in the container; the image's
/// `healthcheck.sh` masks them for the one program that enumerates
/// displays, which `image_scripts`'
/// `test_vulkan_report_hides_display_nodes_from_vulkaninfo` proves.
#[test]
fn test_healthcheck_mode_requests_no_display_node() {
    covers!("R-DOC-05");
    for vendor in ["amd", "intel", "nvidia"] {
        let s = scene(vendor);
        let stream = argv::args(&s.stream(Parts::default()));
        let check = argv::args(
            &s.gather(&sid("stream-a"), Mode::Healthcheck, Parts::default())
                .unwrap(),
        );
        let devices = values(&check, "--device");
        assert!(
            !dests(&check).iter().any(|d| d.starts_with("/dev")),
            "{vendor}: {check:?}"
        );
        assert!(
            !devices
                .iter()
                .any(|d| d == "/dev/dri" || d.contains("card"))
        );
        assert!(!devices.contains(&"/dev/nvidia-modeset".to_owned()));
        let gpu: Vec<&String> = devices
            .iter()
            .filter(|d| !["/dev/uinput", "/dev/uhid", "/dev/ntsync"].contains(&d.as_str()))
            .collect();
        if vendor == "nvidia" {
            assert_eq!(gpu, ["nvidia.com/gpu=all"]);
        } else {
            assert_eq!(gpu, ["/dev/dri/renderD128", "/dev/dri/renderD129"]);
        }
        // The input nodes the check looks at.
        assert!(devices.contains(&"/dev/uinput".to_owned()));
        assert!(devices.contains(&"/dev/uhid".to_owned()));
        // The session's security options, unchanged: the check proves the
        // session's wiring.
        assert_eq!(
            values(&check, "--security-opt"),
            values(&stream, "--security-opt"),
            "{vendor}"
        );
        assert!(check.contains(&"--userns=keep-id".to_owned()));
    }
}

#[test]
fn test_every_mode_joins_the_group_that_opens_input_devices() {
    covers!("F-SET-12", "F-RUN-01");
    for mode in [Mode::Stream, Mode::Healthcheck, Mode::Shell] {
        let s = scene("amd");
        let spec = s.gather(&sid("stream-a"), mode, Parts::default()).unwrap();
        assert_eq!(values(&argv::args(&spec), "--group-add"), ["2900"]);

        // A user podman maps no range for: podman would refuse the start.
        let mut info = podstage_testkit::fake_podman::info();
        info["host"]["idMappings"] = serde_json::Value::Null;
        let profile = s.root().join("seccomp.json");
        info["host"]["security"] = serde_json::json!({"seccompProfilePath": profile});
        s.w.fake.expect(INFO, ran(0, &info.to_string()));
        let spec = s
            .gather_bare(&sid("stream-a"), mode, Parts::default())
            .unwrap();
        assert!(values(&argv::args(&spec), "--group-add").is_empty());
    }
}
