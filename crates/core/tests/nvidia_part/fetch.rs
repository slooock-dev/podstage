//! The fetch: what is asked of NVIDIA, the unpacking, the files that stay,
//! what a failure leaves, and a driver update.

use super::*;

#[test]
fn a_fetch_asks_nvidia_only_and_unpacks_without_network() {
    covers!("F-SET-14");
    let w = World::new();
    compute_only(&w, V);
    offered(&w, V, RUN);
    let lines = Lines::default();
    let said = part::fetch(&w.ctx(), &root(&w), &plenty, &lines).unwrap();
    assert!(said.contains(V), "{said}");
    assert_eq!(
        lines.all(),
        [
            "Downloading NVIDIA's installer, this takes a few minutes …",
            "Checking the download …",
            "Unpacking NVIDIA's installer …",
        ]
    );

    let calls = w.run().calls();
    let gets: Vec<&Cmd> = calls.iter().filter(|c| c.program == "curl").collect();
    let base =
        format!("https://download.nvidia.com/XFree86/Linux-x86_64/{V}/NVIDIA-Linux-x86_64-{V}.run");
    let urls: Vec<&str> = gets
        .iter()
        .map(|c| c.args.last().unwrap().to_str().unwrap())
        .collect();
    assert_eq!(urls, [format!("{base}.sha256sum"), base]);
    for get in &gets {
        assert_eq!(get.args[0], "-q", "no config file of curl's");
        assert_eq!(arg(get, "--proto"), "=https");
        assert_eq!(arg(get, "--user-agent"), "podstage");
        assert!(get.env.is_empty() && get.stdin.is_none());
        for never in ["--location", "-L", "--header", "-H", "--data", "--cookie"] {
            assert!(!get.args.iter().any(|a| a == never), "{never}");
        }
    }

    let run = calls
        .iter()
        .find(|c| c.program == "podman" && c.args[0] == "run")
        .unwrap();
    let work = w.paths().data_dir.join("nvidia/.work");
    let args: Vec<&str> = run.args.iter().map(|a| a.to_str().unwrap()).collect();
    assert_eq!(
        args,
        [
            "run",
            "--rm",
            "--pull=never",
            "--log-driver=none",
            "--timeout",
            "1800",
            "--security-opt",
            "label=disable",
            "--userns=keep-id",
            "--security-opt",
            "no-new-privileges",
            "--cap-drop=all",
            "--network",
            "none",
            "--read-only",
            "-v",
            &format!("{}:/unpack", work.display()),
            "--workdir",
            "/unpack",
            "--entrypoint",
            "/bin/sh",
            "localhost/podstage-session:latest",
            "/unpack/installer.run",
            "--extract-only",
            "--target",
            "/unpack/unpacked",
        ]
    );
    // The version's folder and nothing else is left.
    assert!(!work.exists());
    let left: Vec<String> = fs::read_dir(work.parent().unwrap())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(left, [V]);
    // A second press has nothing to do and asks nobody.
    let before = programs(&w).len();
    assert_eq!(fetch(&w).unwrap_err().code, Code::NothingToFix);
    assert_eq!(programs(&w).len(), before);
}

#[test]
fn the_fetch_keeps_the_needed_files_unchanged_with_the_licence() {
    covers!("F-SET-14");
    let w = World::new();
    let (from, to) = (w.root().join("unpacked"), w.root().join("picked"));
    tree(&from, V);
    part::pick(&from, &to).unwrap();
    let both = |dir: &str| {
        vec![
            format!("{dir}/libEGL_nvidia.so.0 -> libEGL_nvidia.so.{V}"),
            format!("{dir}/libEGL_nvidia.so.{V}"),
            format!("{dir}/libGLESv1_CM_nvidia.so.1 -> libGLESv1_CM_nvidia.so.{V}"),
            format!("{dir}/libGLESv1_CM_nvidia.so.{V}"),
            format!("{dir}/libGLESv2_nvidia.so.2 -> libGLESv2_nvidia.so.{V}"),
            format!("{dir}/libGLESv2_nvidia.so.{V}"),
            format!("{dir}/libGLX_nvidia.so.0 -> libGLX_nvidia.so.{V}"),
            format!("{dir}/libGLX_nvidia.so.{V}"),
            format!("{dir}/libnvidia-allocator.so.1 -> libnvidia-allocator.so.{V}"),
            format!("{dir}/libnvidia-allocator.so.{V}"),
            format!("{dir}/libnvidia-eglcore.so.{V}"),
            format!("{dir}/libnvidia-glcore.so.{V}"),
            format!("{dir}/libnvidia-glsi.so.{V}"),
            format!("{dir}/libnvidia-glvkspirv.so.{V}"),
            format!("{dir}/libnvidia-gpucomp.so.{V}"),
            format!("{dir}/libnvidia-tls.so.{V}"),
        ]
    };
    let mut want = both("lib64");
    want.extend(both("lib32"));
    want.extend([
        format!("lib64/libnvidia-ngx.so.1 -> libnvidia-ngx.so.{V}"),
        format!("lib64/libnvidia-ngx.so.{V}"),
        format!("lib64/libnvidia-present.so.{V}"),
        format!("lib64/libnvidia-rtcore.so.{V}"),
        format!("lib64/libnvoptix.so.1 -> libnvoptix.so.{V}"),
        format!("lib64/libnvoptix.so.{V}"),
    ]);
    want.extend(
        [
            "LICENSE",
            "lib64/libnvidia-egl-gbm.so.1 -> libnvidia-egl-gbm.so.1.1.3",
            "lib64/libnvidia-egl-gbm.so.1.1.3",
            "lib64/libnvidia-egl-wayland.so.1 -> libnvidia-egl-wayland.so.1.1.20",
            "lib64/libnvidia-egl-wayland.so.1.1.20",
            "lib64/libnvidia-egl-wayland2.so.1 -> libnvidia-egl-wayland2.so.1.0.2",
            "lib64/libnvidia-egl-wayland2.so.1.0.2",
            "share/egl/egl_external_platform.d/10_nvidia_wayland.json",
            "share/egl/egl_external_platform.d/15_nvidia_gbm.json",
            "share/glvnd/egl_vendor.d/10_nvidia.json",
            "share/vulkan/icd.d/nvidia_icd.json",
            "wine/_nvngx.dll",
            "wine/ngx-builtins/nvngx_dlssd.dll",
            "wine/nvngx.dll",
            "wine/nvngx_dlssg.dll",
            "wine/nvngx_update.exe",
            "xorg/libglxserver_nvidia.so",
        ]
        .map(str::to_owned),
    );
    want.sort();
    assert_eq!(listing(&to), want);
    let text = |file: &str| fs::read_to_string(to.join(file)).unwrap();
    assert_eq!(text("LICENSE"), format!("LICENSE {V}"));
    assert_eq!(
        text("lib32/libGLX_nvidia.so.0"),
        format!("32 libGLX_nvidia.so {V}")
    );

    // A layout this build does not know is refused, and a link in it is no
    // file of NVIDIA's.
    for file in [
        format!("libGLX_nvidia.so.{V}"),
        format!("32/libnvidia-glcore.so.{V}"),
        "nvidia_icd.json".to_owned(),
        "LICENSE".to_owned(),
    ] {
        let w = World::new();
        let from = w.root().join("unpacked");
        tree(&from, V);
        fs::remove_file(from.join(&file)).unwrap();
        std::os::unix::fs::symlink("/etc/hostname", from.join(&file)).unwrap();
        let e = part::pick(&from, &w.root().join("picked")).unwrap_err();
        assert_eq!(e.code, Code::FixFailed, "{file}");
        assert!(e.detail.contains("installer holds no"), "{e}");
    }
}

#[test]
fn a_fetch_that_fails_says_why_and_leaves_nothing() {
    covers!("F-SET-14");
    // The sum of another file.
    let w = World::new();
    compute_only(&w, V);
    offered(&w, V, b"another file");
    let e = fetch(&w).unwrap_err();
    assert_eq!(e.code, Code::FixFailed);
    assert!(
        e.detail
            .contains("does not match NVIDIA's checksum and was deleted"),
        "{e}"
    );
    assert!(!w.paths().data_dir.join("nvidia").exists());
    let ran = programs(&w);
    assert_eq!(ran.iter().filter(|p| *p == "curl").count(), 2);
    assert!(
        !w.run().calls().iter().any(|c| c.args[0] == "run"),
        "an unproven installer ran"
    );

    // No room: nothing is asked of the network.
    let w = World::new();
    compute_only(&w, V);
    offered(&w, V, RUN);
    let little = |_: &Path| Ok(part::SPACE - 1);
    let e = part::fetch(&w.ctx(), &root(&w), &little, &Quiet).unwrap_err();
    assert!(e.detail.starts_with("not enough free disk space"), "{e}");
    assert!(!programs(&w).contains(&"curl".to_owned()));
    assert!(!w.paths().data_dir.join("nvidia").exists());

    // No image to unpack it in: the same.
    let w = World::new();
    compute_only(&w, V);
    w.run().podman();
    let e = fetch(&w).unwrap_err();
    assert!(e.detail.contains("session image"), "{e}");
    assert!(!programs(&w).contains(&"curl".to_owned()));

    // A version NVIDIA does not offer, no network, no curl.
    use podstage_testkit::fake_run::failed;
    for (answer, says) in [
        (
            failed(22, "curl: (22) The requested URL returned error: 404"),
            "does not offer",
        ),
        (failed(6, "curl: (6) Could not resolve host"), "curl exit 6"),
        (podstage_core::run::Outcome::NotFound, "not installed"),
    ] {
        let w = World::new();
        compute_only(&w, V);
        let podman = w.run().podman();
        podman
            .image("aaaaaaaaaaaa0001")
            .name(&w.paths().session_image())
            .add();
        w.run().on("curl", [""; 0]).answer(answer);
        let e = fetch(&w).unwrap_err();
        assert!(e.detail.contains(says), "{e}");
        assert!(!w.paths().data_dir.join("nvidia").exists());
    }
}

#[test]
fn a_driver_update_fetches_the_new_part_and_then_drops_the_old() {
    covers!("F-SET-16", "F-DOC-15");
    let w = World::new();
    compute_only(&w, V);
    let (ctx, root) = (w.ctx(), root(&w));
    // Never fetched: the service has no agreement and does nothing.
    assert_eq!(part::due(&ctx, &root), None);
    let no_picture = Some((version(V), false));
    assert_eq!(nvidia::no_picture(&ctx, &root), no_picture);
    fetched(&w, V);
    assert_eq!(part::due(&ctx, &root), None);
    assert_eq!(nvidia::no_picture(&ctx, &root), None);

    put(root.join("sys/module/nvidia/version"), "625.10\n");
    // What a fetch that was killed left goes at the service's start.
    put(
        ctx.paths.data_dir.join("nvidia/.work/installer.run"),
        "half",
    );
    assert_eq!(part::due(&ctx, &root), Some(version(NEXT)));
    assert!(!ctx.paths.data_dir.join("nvidia/.work").exists());
    assert_eq!(nvidia::no_picture(&ctx, &root), Some((version(NEXT), true)));
    assert_eq!(nvidia::in_use(&ctx, &root), None, "never the old one");

    // Without network: said, the old one stays and it stays due.
    let podman = w.run().podman();
    podman
        .image("aaaaaaaaaaaa0001")
        .name(&ctx.paths.session_image())
        .add();
    let online = Arc::new(AtomicBool::new(false));
    let on = online.clone();
    w.run().on("curl", [""; 0]).answer_with(move |cmd| {
        if !on.load(Ordering::Relaxed) {
            return podstage_testkit::fake_run::failed(6, "curl: (6) Could not resolve host");
        }
        let url = cmd.args.last().unwrap().to_str().unwrap();
        assert!(url.contains("/625.10/"), "{url}");
        let bytes = match url.ends_with(".sha256sum") {
            true => sum(RUN).into_bytes(),
            false => RUN.to_vec(),
        };
        put(arg(cmd, "--output"), bytes);
        podstage_testkit::fake_run::ran(0, "")
    });
    w.run().on("podman", ["run"]).answer_with(|cmd| {
        let work = arg(cmd, "-v").strip_suffix(":/unpack").unwrap();
        tree(&Path::new(work).join("unpacked"), NEXT);
        podstage_testkit::fake_run::ran(0, "")
    });
    w.run().on("id", ["-un"]).ok("player1\n");
    assert!(fetch(&w).is_err());
    assert_eq!(nvidia::fetched(&ctx.paths), [version(V)]);
    assert_eq!(part::due(&ctx, &root), Some(version(NEXT)));
    let host = Host::under(&root);
    let found = doctor::run_on(&ctx, &host, "nvidia-graphics").unwrap();
    assert_eq!(found.status, CheckStatus::Fail);
    for word in [V, NEXT, "curl exit 6"] {
        assert!(found.detail.contains(word), "{word}: {}", found.detail);
    }
    assert!(found.fix.is_some(), "the step tries again");

    online.store(true, Ordering::Relaxed);
    fetch(&w).unwrap();
    assert_eq!(nvidia::fetched(&ctx.paths), [version(NEXT)]);
    assert_eq!(nvidia::failure(&ctx.paths, &version(NEXT)), None);
    assert_eq!(part::due(&ctx, &root), None);
    assert_eq!(nvidia::no_picture(&ctx, &root), None);
    assert!(nvidia::in_use(&ctx, &root).is_some());

    // The host got its own libraries: the fetched part goes.
    own64(&w, "usr/lib64", NEXT);
    own32(&w);
    assert_eq!(part::due(&ctx, &root), None);
    assert!(!ctx.paths.data_dir.join("nvidia").exists());
}

#[test]
fn a_part_that_is_not_whole_is_fetched_again() {
    covers!("F-SET-16");
    let w = World::new();
    compute_only(&w, V);
    let dir = fetched(&w, V);
    fs::remove_file(dir.join("LICENSE")).unwrap();
    let Graphics::Lacks(lack) = look(&w) else {
        panic!("the host lacks the part")
    };
    assert_eq!(nvidia::stand(&w.paths(), &lack), Stand::Stale);
    offered(&w, V, RUN);
    fetch(&w).unwrap();
    assert!(matches!(nvidia::stand(&w.paths(), &lack), Stand::Ready(_)));
}
