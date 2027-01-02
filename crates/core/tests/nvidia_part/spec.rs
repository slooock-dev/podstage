//! The CDI spec with and without the part.

use super::*;

/// nvidia-ctk of a host with the compute libraries: what it writes goes to
/// `--output`, JSON for a name that ends so.
fn ctk(w: &World) {
    w.run().on("nvidia-ctk", ["cdi"]).answer_with(|cmd| {
        let out = cmd.args.last().unwrap().to_str().unwrap();
        let text = if out.ends_with(".json") {
            json!({
                "cdiVersion": "0.5.0",
                "kind": "nvidia.com/gpu",
                "devices": [{"name": "all"}],
                "containerEdits": {"mounts": [{
                    "hostPath": "/usr/lib64/libnvidia-gpucomp.so.620.85.02",
                    "containerPath": "/usr/lib64/libnvidia-gpucomp.so.620.85.02",
                    "options": ["ro", "nosuid", "nodev", "rbind", "rprivate"],
                }]},
            })
            .to_string()
        } else {
            "cdiVersion: 0.5.0 # as nvidia-ctk writes it\n".to_owned()
        };
        put(out, text);
        podstage_testkit::fake_run::ran(0, "")
    });
}

fn spec_file(w: &World) -> PathBuf {
    w.paths().data_dir.join("setup/cdi/nvidia.yaml")
}

#[test]
fn the_cdi_spec_carries_the_part_only_where_the_host_lacks_it() {
    covers!("F-SET-15", "R-RUN-16");
    let w = World::new();
    compute_only(&w, V);
    ctk(&w);
    let dir = fetched(&w, V);
    let args = argv::caps_at(&w.ctx(), &root(&w)).unwrap();
    assert!(args.contains(&"--cdi-spec-dir".to_owned()), "{args:?}");
    let spec: Value = serde_json::from_slice(&fs::read(spec_file(&w)).unwrap()).unwrap();
    assert_eq!(spec["kind"], "nvidia.com/gpu");
    assert_eq!(spec["devices"], json!([{"name": "all"}]));
    let mounts = spec["containerEdits"]["mounts"].as_array().unwrap();
    let at = |target: &str| -> Vec<&str> {
        mounts
            .iter()
            .filter(|m| m["containerPath"] == target)
            .map(|m| m["hostPath"].as_str().unwrap())
            .collect()
    };
    let of = |file: &str| dir.join(file).display().to_string();
    for (target, file) in [
        ("/usr/lib/libGLX_nvidia.so.0", "lib64/libGLX_nvidia.so.0"),
        ("/usr/lib/libEGL_nvidia.so.0", "lib64/libEGL_nvidia.so.0"),
        (
            "/usr/lib/libnvidia-eglcore.so.620.85.02",
            "lib64/libnvidia-eglcore.so.620.85.02",
        ),
        (
            "/usr/lib/gbm/nvidia-drm_gbm.so",
            "lib64/libnvidia-allocator.so.1",
        ),
        (
            "/usr/share/vulkan/icd.d/nvidia_icd.json",
            "share/vulkan/icd.d/nvidia_icd.json",
        ),
        (
            "/usr/share/glvnd/egl_vendor.d/10_nvidia.json",
            "share/glvnd/egl_vendor.d/10_nvidia.json",
        ),
        (
            "/usr/share/egl/egl_external_platform.d/15_nvidia_gbm.json",
            "share/egl/egl_external_platform.d/15_nvidia_gbm.json",
        ),
    ] {
        assert_eq!(at(target), [of(file)], "{target}");
    }
    // What the host has stays the host's, and nothing is mounted twice.
    let gpucomp: Vec<&str> = mounts
        .iter()
        .map(|m| m["hostPath"].as_str().unwrap())
        .filter(|h| h.contains("gpucomp"))
        .collect();
    assert_eq!(gpucomp, ["/usr/lib64/libnvidia-gpucomp.so.620.85.02"]);
    for mount in mounts {
        assert_eq!(
            mount["options"],
            json!(["ro", "nosuid", "nodev", "rbind", "rprivate"])
        );
        assert!(!mount.to_string().contains("lib32"), "{mount}");
    }

    // No spec with it is an error: the system's own would show nothing.
    let w = World::new();
    compute_only(&w, V);
    fetched(&w, V);
    w.run().on("nvidia-ctk", [""; 0]).not_found();
    let e = argv::caps_at(&w.ctx(), &root(&w)).unwrap_err();
    assert!(e.detail.contains("graphics part"), "{e}");

    // A full driver, even beside a part that is still there: nvidia-ctk's
    // spec byte for byte, from the command of a host without the part.
    let w = World::new();
    full(&w);
    ctk(&w);
    fetched(&w, V);
    argv::caps_at(&w.ctx(), &root(&w)).unwrap();
    let own = fs::read(spec_file(&w)).unwrap();
    assert_eq!(own, b"cdiVersion: 0.5.0 # as nvidia-ctk writes it\n");
    cdi::spec(&w.ctx(), None).unwrap();
    let calls = w.run().calls();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].args[..5], calls[1].args[..5]);
    for call in &calls {
        assert!(call.args[5].to_str().unwrap().ends_with("/nvidia.yaml"));
    }
}
