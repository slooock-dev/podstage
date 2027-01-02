//! NVIDIA's graphics part on a host whose driver came without it: what is
//! missing, the fetch, the files it keeps, what a container gets of them,
//! a driver update, and that a host with its own part sees nothing of it.
//!
//! Nothing is downloaded and no container runs: a scripted curl answers
//! with a small installer, a scripted podman unpacks it to a fixture tree.

#[path = "nvidia_part/fetch.rs"]
mod fetch;
#[path = "nvidia_part/spec.rs"]
mod spec;

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use podstage_core::doctor::{self, Host, Report};
use podstage_core::podman::argv;
use podstage_core::podman::cdi;
use podstage_core::podman::nvidia::{self, Graphics, Lack, Stand, Version};
use podstage_core::run::{Caller, Cmd, Ctx};
use podstage_core::setup::fix;
use podstage_core::setup::nvidia as part;
use podstage_proto::Code;
use podstage_proto::api::CheckStatus;
use podstage_testkit::files::put;
use podstage_testkit::{Lines, Quiet, World, covers};
use serde_json::{Value, json};

const V: &str = "620.85.02";
const NEXT: &str = "625.10";
const ELF64: &[u8] = b"\x7fELF\x02\x01\x01";
const ELF32: &[u8] = b"\x7fELF\x01\x01\x01";
const RUN: &[u8] = b"the installer";

fn root(w: &World) -> PathBuf {
    w.root().join("host")
}

fn version(text: &str) -> Version {
    Version::parse(text).unwrap()
}

/// An NVIDIA card with the kernel module `v`, and the compute libraries.
fn compute_only(w: &World, v: &str) {
    let root = root(w);
    put(root.join("sys/class/drm/card0/device/vendor"), "0x10de\n");
    put(root.join("sys/module/nvidia/version"), format!("{v}\n"));
    for name in ["libcuda.so.", "libnvidia-ml.so.", "libnvidia-gpucomp.so."] {
        put(root.join(format!("usr/lib64/{name}{v}")), ELF64);
    }
}

fn own64(w: &World, dir: &str, v: &str) {
    for name in ["libGLX_nvidia.so.", "libEGL_nvidia.so."] {
        put(root(w).join(dir).join(format!("{name}{v}")), ELF64);
    }
}

fn own32(w: &World) {
    put(root(w).join("usr/lib/libGLX_nvidia.so.0"), ELF32);
}

fn full(w: &World) {
    compute_only(w, V);
    own64(w, "usr/lib64", V);
    own32(w);
}

fn look(w: &World) -> Graphics {
    nvidia::look(&w.ctx(), &root(w))
}

fn lacks(v: &str, lib64: bool, lib32: bool) -> Graphics {
    Graphics::Lacks(Lack {
        version: version(v),
        lib64,
        lib32,
    })
}

/// The libraries of the installer as it unpacks, below its top folder.
const TOP: [&str; 15] = [
    "libGLX_nvidia.so",
    "libEGL_nvidia.so",
    "libGLESv1_CM_nvidia.so",
    "libGLESv2_nvidia.so",
    "libnvidia-glcore.so",
    "libnvidia-eglcore.so",
    "libnvidia-glsi.so",
    "libnvidia-tls.so",
    "libnvidia-glvkspirv.so",
    "libnvidia-gpucomp.so",
    "libnvidia-allocator.so",
    "libnvidia-rtcore.so",
    "libnvidia-present.so",
    "libnvidia-ngx.so",
    "libnvoptix.so",
];

/// What NVIDIA's installer of `v` unpacks to: what is wanted, and some of
/// the thousand files that are not.
fn tree(at: &Path, v: &str) {
    for name in TOP {
        put(at.join(format!("{name}.{v}")), format!("64 {name} {v}"));
        put(at.join(format!("32/{name}.{v}")), format!("32 {name} {v}"));
    }
    put(at.join("libnvidia-egl-gbm.so.1.1.3"), "gbm");
    put(at.join("libnvidia-egl-wayland.so.1.1.20"), "wayland");
    put(at.join("libnvidia-egl-wayland2.so.1.0.2"), "wayland2");
    put(at.join(format!("libglxserver_nvidia.so.{v}")), "glx");
    for name in ["libcuda.so", "libnvidia-ml.so", "libnvidia-encode.so"] {
        put(at.join(format!("{name}.{v}")), "compute");
    }
    put(at.join("libnvidia-ngx-builtin-dlssd.so.310.9.0"), "builtin");
    put(at.join("libGL.so.1.7.0"), "glvnd");
    for name in [
        "nvidia_icd.json",
        "10_nvidia.json",
        "10_nvidia_wayland.json",
        "15_nvidia_gbm.json",
        "nvidia_layers.json",
        "LICENSE",
        "nvidia-installer",
        "nvngx.dll",
        "_nvngx.dll",
        "nvngx_dlssg.dll",
        "nvngx_update.exe",
        "ngx-builtins/nvngx_dlssd.dll",
        "kernel/nvidia.ko",
    ] {
        put(at.join(name), format!("{name} {v}"));
    }
}

fn sum(bytes: &[u8]) -> String {
    podstage_core::fsx::hex(&podstage_core::fsx::sha256(&mut io::Cursor::new(bytes)).unwrap())
}

fn arg<'a>(cmd: &'a Cmd, flag: &str) -> &'a str {
    let at = cmd.args.iter().position(|a| a == flag).unwrap() + 1;
    cmd.args[at].to_str().unwrap()
}

/// The session image is there, NVIDIA's server answers with an installer
/// and the sum of `summed`, and podman unpacks the tree of `v`.
fn offered(w: &World, v: &'static str, summed: &'static [u8]) {
    let podman = w.run().podman();
    podman
        .image("aaaaaaaaaaaa0001")
        .name(&w.paths().session_image())
        .add();
    w.run().on("curl", [""; 0]).answer_with(move |cmd| {
        let url = cmd.args.last().unwrap().to_str().unwrap();
        let bytes = if url.ends_with(".sha256sum") {
            format!("{}  NVIDIA-Linux-x86_64-{v}.run\n", sum(summed)).into_bytes()
        } else {
            RUN.to_vec()
        };
        put(arg(cmd, "--output"), bytes);
        podstage_testkit::fake_run::ran(0, "")
    });
    w.run().on("podman", ["run"]).answer_with(move |cmd| {
        let work = arg(cmd, "-v").strip_suffix(":/unpack").unwrap();
        assert_eq!(
            fs::read(Path::new(work).join("installer.run")).unwrap(),
            RUN
        );
        tree(&Path::new(work).join("unpacked"), v);
        podstage_testkit::fake_run::ran(0, "")
    });
}

fn plenty(_: &Path) -> io::Result<u64> {
    Ok(part::SPACE)
}

fn fetch(w: &World) -> podstage_core::error::Result<String> {
    part::fetch(&w.ctx(), &root(w), &plenty, &Quiet)
}

/// Every path below `dir`, a link with its target.
fn listing(dir: &Path) -> Vec<String> {
    fn walk(base: &Path, dir: &Path, out: &mut Vec<String>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let name = path.strip_prefix(base).unwrap().display().to_string();
            match fs::read_link(&path) {
                Ok(target) => out.push(format!("{name} -> {}", target.display())),
                Err(_) if path.is_dir() => walk(base, &path, out),
                Err(_) => out.push(name),
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out);
    out.sort();
    out
}

fn programs(w: &World) -> Vec<String> {
    let calls = w.run().calls();
    calls
        .iter()
        .map(|c| c.program.to_string_lossy().into_owned())
        .collect()
}

#[test]
fn a_driver_version_is_digits_and_dots_only() {
    covers!("F-SET-14");
    for good in ["620.85.02", "570.124", "1.2.3.4", "535.00001"] {
        assert_eq!(Version::parse(good).unwrap().as_str(), good);
    }
    for bad in [
        "",
        "620",
        ".",
        "620.",
        ".85",
        "620..02",
        "../../etc",
        "620.85/..",
        "620.85.02 ",
        "620.85.02\n",
        "620.85.02?x=1",
        "620.85.0a",
        "620.85.02.1.2",
        "620.123456",
        "٦٢٠.85",
        "620.85.02%2f",
        "-1.2",
    ] {
        assert_eq!(Version::parse(bad), None, "{bad:?}");
    }
    let w = World::new();
    let root = root(&w);
    assert_eq!(nvidia::module_version(&root), None);
    let line = "NVRM version: NVIDIA UNIX Open Kernel Module for x86_64  620.85.02  Release Build  \
                (build@host)  Sun Nov 29 2026\nGCC version:  gcc version 15.2.1\n";
    put(root.join("proc/driver/nvidia/version"), line);
    assert_eq!(nvidia::module_version(&root), Some(version(V)));
    put(root.join("sys/module/nvidia/version"), "625.10\n");
    assert_eq!(nvidia::module_version(&root), Some(version(NEXT)));
    // A module that names none: the other file answers, never the text.
    put(root.join("sys/module/nvidia/version"), "../620.1\n");
    assert_eq!(nvidia::module_version(&root), Some(version(V)));
}

#[test]
fn only_a_host_without_the_libraries_lacks_them() {
    covers!("F-SET-14");
    let w = World::new();
    assert_eq!(look(&w), Graphics::NotAsked, "no card");
    compute_only(&w, V);
    assert_eq!(look(&w), lacks(V, true, true));
    own64(&w, "usr/lib64", V);
    assert_eq!(look(&w), lacks(V, false, true));
    own32(&w);
    assert_eq!(look(&w), Graphics::Own);
    // An update that waits for the reboot: the libraries are the host's.
    put(root(&w).join("sys/module/nvidia/version"), "610.1\n");
    assert_eq!(look(&w), Graphics::Own);

    // A 32-bit file at the 64-bit place is no 64-bit library.
    let w = World::new();
    compute_only(&w, V);
    for name in ["libGLX_nvidia.so.0", "libEGL_nvidia.so.0"] {
        put(root(&w).join("usr/lib").join(name), ELF32);
    }
    assert_eq!(look(&w), lacks(V, true, false));

    // A distribution that keeps them elsewhere names them in the loader's
    // cache.
    let w = World::new();
    compute_only(&w, V);
    own32(&w);
    own64(&w, "opt/driver/lib", "0");
    assert_eq!(look(&w), lacks(V, true, false));
    let cache =
        b"glibc-ld.so.cache1.1\x00\x00\x07libGLX_nvidia.so.0\0/opt/driver/lib/libGLX_nvidia.so.0\0\
        libEGL_nvidia.so.0\0/opt/driver/lib/libEGL_nvidia.so.0\0";
    put(root(&w).join("etc/ld.so.cache"), cache);
    assert_eq!(look(&w), Graphics::Own);

    // NixOS has no such cache and keeps them in a folder of its own.
    let w = World::new();
    compute_only(&w, V);
    own64(&w, "run/opengl-driver/lib", V);
    assert_eq!(look(&w), lacks(V, false, true));
    put(
        root(&w).join("run/opengl-driver-32/lib/libGLX_nvidia.so.0"),
        ELF32,
    );
    assert_eq!(look(&w), Graphics::Own);

    // Another card, no module, a container.
    for (file, text) in [
        ("sys/class/drm/card0/device/vendor", "0x1002\n"),
        ("sys/module/nvidia/version", "none\n"),
        ("run/.containerenv", ""),
    ] {
        let w = World::new();
        compute_only(&w, V);
        put(root(&w).join(file), text);
        assert_eq!(look(&w), Graphics::NotAsked, "{file}");
    }
}

/// A part of `v` in the data folder, as a fetch leaves it.
fn fetched(w: &World, v: &str) -> PathBuf {
    let from = w.root().join("unpacked");
    let to = w.paths().data_dir.join("nvidia").join(v);
    tree(&from, v);
    part::pick(&from, &to).unwrap();
    fs::remove_dir_all(&from).unwrap();
    to
}

#[test]
fn a_part_gives_only_the_side_the_host_lacks() {
    covers!("F-SET-15");
    let w = World::new();
    compute_only(&w, V);
    let dir = fetched(&w, V);
    let used = nvidia::in_use(&w.ctx(), &root(&w)).unwrap();
    assert!(used.gives64());
    assert_eq!(used.lib32().len(), 16);
    assert!(
        used.lib32()
            .iter()
            .all(|p| p.starts_with(dir.join("lib32")))
    );
    assert_eq!(used.wine(), Some(dir.join("wine")));
    assert_eq!(
        used.glxserver(),
        Some(dir.join("xorg/libglxserver_nvidia.so"))
    );
    // Only 32 bit is missing: nothing else of it is used.
    own64(&w, "usr/lib64", V);
    let used = nvidia::in_use(&w.ctx(), &root(&w)).unwrap();
    assert!(!used.gives64());
    assert_eq!(used.lib32().len(), 16);
    assert_eq!((used.wine(), used.glxserver()), (None, None));
    assert!(used.mounts().is_empty());
    own32(&w);
    assert_eq!(nvidia::in_use(&w.ctx(), &root(&w)), None);
}

fn report(ctx: &Ctx, root: &Path, lines: &Lines) -> Report {
    doctor::run_all_on(ctx, &Host::under(root), lines)
}

/// The world's doctor may ask its programs: none is there.
fn no_programs(w: &World) {
    for program in [
        "podman",
        "pasta",
        "ip",
        "nsenter",
        "nvidia-ctk",
        "nvidia-smi",
        "modinfo",
        "systemctl",
        "loginctl",
        "firewall-cmd",
        "id",
    ] {
        w.run().on(program, [""; 0]).not_found();
    }
}

#[test]
fn the_doctor_names_the_missing_part_and_offers_the_one_fix() {
    covers!("F-DOC-15");
    let w = World::new();
    compute_only(&w, V);
    no_programs(&w);
    let host = Host::under(&root(&w));
    let row = || doctor::run_on(&w.ctx(), &host, "nvidia-graphics").unwrap();
    let found = row();
    assert_eq!(found.status, CheckStatus::Fail);
    assert!(found.detail.contains(V), "{}", found.detail);
    assert!(
        found.detail.contains("no session starts"),
        "{}",
        found.detail
    );
    let offered_fix = found.fix.unwrap();
    assert_eq!(offered_fix.id, "nvidia.fetch");
    assert!(!offered_fix.root && !offered_fix.all && !offered_fix.by_hand);
    // Fix all leaves it to the owner's own press.
    let all = fix::all(&w.ctx(), &host, Caller::Local, &Quiet).unwrap();
    assert_eq!(all.skipped["nvidia-graphics"], "single");
    assert!(!w.paths().data_dir.join("nvidia").exists());

    own64(&w, "usr/lib64", V);
    let found = row();
    assert_eq!(found.status, CheckStatus::Warn);
    assert!(found.detail.contains("32-bit"), "{}", found.detail);
    assert!(found.fix.is_some());

    fetched(&w, V);
    let found = row();
    assert_eq!(found.status, CheckStatus::Ok);
    assert!(found.fix.is_none());
    assert!(found.detail.contains("fetched"), "{}", found.detail);
}

#[test]
fn a_host_with_its_own_part_sees_nothing_of_it() {
    covers!("F-SET-14", "F-DOC-15");
    type Make = fn(&World);
    let amd: Make = |w| {
        put(
            root(w).join("sys/class/drm/card0/device/vendor"),
            "0x1002\n",
        )
    };
    let machines: [(&str, Make); 3] = [("full", full), ("amd", amd), ("no card", |_| {})];
    for (what, make) in machines {
        let w = World::new();
        make(&w);
        no_programs(&w);
        let (ctx, host) = (w.ctx(), Host::under(&root(&w)));
        let lines = Lines::default();
        let found = report(&ctx, &root(&w), &lines);
        // No row, no progress line, and every check of any host has both;
        // the host's own Steam library is not there either.
        let any_host = doctor::CHECKS.iter().filter(|c| c.only.is_none());
        assert_eq!(found.rows.len(), any_host.count(), "{what}");
        assert!(found.rows.iter().all(|r| r.id != "nvidia-graphics"));
        assert_eq!(lines.all().len(), found.rows.len(), "{what}");
        assert!(!lines.all().contains(&"nvidia graphics".to_owned()));
        // No step, and no way in by its name.
        let e = fix::check(&ctx, &host, &Caller::Local, "nvidia-graphics").unwrap_err();
        assert_eq!(e.code, Code::NothingToFix, "{what}");
        assert_eq!(fetch(&w).unwrap_err().code, Code::NothingToFix, "{what}");
        assert_eq!(part::due(&ctx, &root(&w)), None, "{what}");
        // No request and no file.
        assert!(!programs(&w).contains(&"curl".to_owned()), "{what}");
        assert!(!ctx.paths.data_dir.join("nvidia").exists(), "{what}");
        assert!(!ctx.paths.data_dir.join("setup/nvidia.lock").exists());
    }
}
