//! One snapshot per vendor and mode, and the recordings of 0.10: the
//! arguments of a spec built from a recorded case, and the rows `gather`
//! selects on a tree built from one.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use podstage_core::games::mounts::HomeLink;
use podstage_core::paths::Paths;
use podstage_core::podman::argv::{
    self, Bind, Devices, Folder, Host, LinkedHome, Mode, NvidiaFiles, Parts, RunSpec, Storage,
};
use podstage_core::podman::gpu::Vendor;
use podstage_core::run::Ctx;
use podstage_core::sandbox::overlay;
use podstage_core::sys::SystemClock;
use podstage_testkit::covers;
use regex::Regex;

use crate::fake_procs::FakeProcs;
use crate::recordings::{golden, json};
use crate::scene::{dir, joined, kind_of, put, scene, script, sid};
use crate::support::{self, FakeRunner};

/// `args` with the test root as `<root>` and the overlay hashes as tokens:
/// no path of this machine is committed.
fn normalized(args: &[String], root: &Path) -> String {
    let text = joined(args).replace(root.to_str().unwrap(), "<root>");
    let key = Regex::new(r"overlays/[0-9a-f]{12}/").unwrap();
    let slot = Regex::new(r"-[0-9a-f]{10}/(upper|work)").unwrap();
    let text = key.replace_all(&text, "overlays/<key>/");
    slot.replace_all(&text, "-<slot>/$1").into_owned() + "\n"
}

/// Compares `got` with `tests/snapshots/<name>.txt`. With
/// `PODSTAGE_BLESS=1` the file is written instead.
fn snapshot(name: &str, got: &str) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/snapshots")
        .join(format!("{name}.txt"));
    if std::env::var_os("PODSTAGE_BLESS").is_some() {
        put(&path, got.as_bytes());
        return;
    }
    let want = fs::read_to_string(&path).unwrap_or_else(|e| {
        panic!(
            "{}: {e}; run with PODSTAGE_BLESS=1 to write it",
            path.display()
        )
    });
    assert_eq!(got, want, "{name}: differs from {}", path.display());
}

#[test]
fn test_snapshot_per_vendor_and_mode() {
    covers!("F-RUN-01", "R-RUN-12", "R-RUN-14", "R-RUN-20");
    for vendor in ["nvidia", "amd", "intel"] {
        for mode in [Mode::Stream, Mode::Healthcheck, Mode::Shell] {
            let s = scene(vendor);
            let spec = s.gather(&sid("stream-a"), mode, s.parts()).unwrap();
            let args = argv::args(&spec);
            snapshot(
                &format!("argv_{vendor}_{}", mode.as_str()),
                &normalized(&args, s.root()),
            );
        }
    }
}

/// Copies every file below `from` to the same place below `to`.
fn copy_tree(from: &Path, to: &Path) {
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            fs::create_dir_all(&target).unwrap();
            copy_tree(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), &target).unwrap();
        }
    }
}

fn fix(path: &Path, root: &Path) -> PathBuf {
    Path::new("/fix").join(path.strip_prefix(root).unwrap())
}

/// Replaces the one occurrence of `from` (a run of arguments) by `to`.
fn differ(list: &mut Vec<String>, from: &[&str], to: &[&str], why: &str) {
    let from: Vec<String> = from.iter().map(|s| s.to_string()).collect();
    let at: Vec<usize> = (0..list.len())
        .filter(|&i| list[i..].starts_with(&from))
        .collect();
    assert_eq!(at.len(), 1, "{why}: {from:?} once in the recording");
    list.splice(at[0]..at[0] + from.len(), to.iter().map(|s| s.to_string()));
}

/// The recorded cases of the stream path 0.10.5 keeps: the whole `/dev`,
/// kcmp, the nested procfs. The narrow-`/dev` and input mirror cases
/// belong to a stream path this version does not carry.
const KEPT_CASES: [&str; 4] = [
    "full-dev-amd",
    "full-dev-intel-library-rw",
    "full-dev-nvidia-cdi",
    "full-dev-nvidia-library-rw",
];

fn vendor_of(a: &serde_json::Value) -> Vendor {
    match a["gpu_vendor"].as_str().unwrap() {
        "nvidia" => Vendor::Nvidia,
        "amd" => Vendor::Amd,
        _ => Vendor::Intel,
    }
}

fn str_of(v: &serde_json::Value) -> PathBuf {
    PathBuf::from(v.as_str().unwrap())
}

fn list_of(v: &serde_json::Value) -> Vec<String> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|e| e.as_str().unwrap().to_owned())
        .collect()
}

/// An `extra_mounts` entry of a recording: `/path` or `/path:rw`.
fn entry(entry: &str) -> (PathBuf, bool) {
    let (path, writable) = podstage_core::sandbox::extra_mount(entry).unwrap();
    (PathBuf::from(path), writable)
}

/// The recordings name every path below `/fix`, and the overlay key and
/// slots are hashes of those spellings: the spec is built by hand from the
/// recorded inputs at `/fix`, the host lookups (NVIDIA files) run on the
/// recorded tree, and `args` must spell what 0.10 spelled. Where the plan
/// changes a flag of 0.10, the expected list is changed by exactly that run
/// of arguments, each named below; nothing else is loosened.
#[test]
fn test_args_of_a_recorded_spec_match_the_recording() {
    covers!(
        "F-RUN-01", "R-RUN-14", "R-RUN-15", "R-RUN-20", "T-RUN-15", "R-RUN-12"
    );
    let fixed = Paths::under(Path::new("/fix"));
    let ctx = support::ctx(fixed.clone(), &FakeRunner::new());
    for name in KEPT_CASES {
        let case = golden().join("mount_rows").join(name);
        let tree = tempfile::tempdir().unwrap();
        let root = tree.path();
        // A case without a tree saw an empty host.
        if case.join("input/tree").is_dir() {
            copy_tree(&case.join("input/tree"), root);
        }
        let a = json(&case.join("input/args.json"));
        let home = str_of(&a["home_dir"]);
        let library_rw = a["library_rw"].as_bool().unwrap();
        let vendor = vendor_of(&a);
        let storage = |path: &Path, writable: bool| {
            if writable {
                Storage::Plain
            } else {
                Storage::Overlay(overlay::dirs(&ctx, &home, path))
            }
        };
        let libraries = list_of(&a["library_paths"])
            .iter()
            .map(|p| Folder {
                path: p.into(),
                storage: storage(Path::new(p), library_rw),
            })
            .collect();
        let folders = list_of(&a["extra_mounts"])
            .iter()
            .map(|e| {
                let (path, writable) = entry(e);
                Folder {
                    storage: storage(&path, writable),
                    path,
                }
            })
            .collect();
        let mut binds = Vec::new();
        let mut home_link = None;
        for b in a["binds"].as_array().unwrap() {
            let (h, d) = (str_of(&b[0]), str_of(&b[1]));
            if d == Path::new("/home") {
                home_link = Some(LinkedHome {
                    link: HomeLink {
                        user: "player1".into(),
                        home: "/fix/home/player1".into(),
                    },
                    dir: "/fix/data/setup/home-link".into(),
                });
            } else {
                binds.push(Bind {
                    host: h,
                    dest: d,
                    read_only: false,
                });
            }
        }
        let nvidia = if vendor == Vendor::Nvidia {
            let found = argv::nvidia_files(root);
            NvidiaFiles {
                lib32: found.lib32.iter().map(|p| fix(p, root)).collect(),
                glxserver: found.glxserver.as_deref().map(|p| fix(p, root)),
                wine: found.wine.as_deref().map(|p| fix(p, root)),
            }
        } else {
            NvidiaFiles::default()
        };
        let cdi = root.join("data/runtime/cdi/nvidia.yaml").exists();
        let spec = RunSpec {
            sid: sid("stream-a"),
            instance: String::new(),
            container: fixed.container_name(&sid("stream-a")),
            image: fixed.session_image(),
            mode: Mode::Stream,
            attach: false,
            vendor,
            cdi_dir: cdi.then(|| PathBuf::from("/fix/data/setup/cdi")),
            seccomp: "/fix/data/setup/seccomp-kcmp.json".into(),
            cgroup_parent: true,
            home: home.clone(),
            share_dir: fixed.share_dir(&sid("stream-a")),
            session_bin: fixed.session_binary(),
            data_dir: None,
            libraries,
            folders,
            binds,
            home_link,
            env: BTreeMap::new(),
            ports: Vec::new(),
            nvidia,
            devices: Devices::default(),
            left_out: Vec::new(),
        };

        // Ours without the -e pairs, the image and the mode, as recorded.
        let mut got = argv::args(&spec);
        got.truncate(got.len() - 2);
        while let Some(at) = got.iter().position(|a| a == "-e") {
            got.drain(at..at + 2);
        }

        let mut want: Vec<String> =
            serde_json::from_value(json(&case.join("expected/result.json"))).unwrap();
        if cdi {
            differ(
                &mut want,
                &["--cdi-spec-dir", "/fix/data/runtime/cdi"],
                &["--cdi-spec-dir", "/fix/data/setup/cdi"],
                "the start files live in data/setup (C6)",
            );
        }
        differ(
            &mut want,
            &["run", "--rm"],
            &["run", "--rm", "--pull=never"],
            "a missing image never pulls from a registry",
        );
        differ(
            &mut want,
            &["--name", "podstage-runtime", "-d"],
            &[
                "--name",
                "podstage-session-stream-a",
                "--label",
                "io.podstage.session=stream-a",
                "--label",
                "io.podstage.instance=",
                "-d",
                "--log-driver=journald",
            ],
            "name and labels per session, journald pinned (design 6.11)",
        );
        differ(
            &mut want,
            &["--log-driver=journald"],
            &[
                "--log-driver=journald",
                "--cgroups=enabled",
                "--cgroup-parent",
                "podstage.slice",
            ],
            "the stream's slice outweighs desktop load",
        );
        differ(
            &mut want,
            &["--network", "host"],
            &["--network", "pasta:--map-guest-addr,169.254.1.2"],
            "own network namespace per session, the map-guest address pinned",
        );
        differ(
            &mut want,
            &["seccomp=/fix/data/runtime/seccomp-kcmp.json"],
            &["seccomp=/fix/data/setup/seccomp-kcmp.json"],
            "the start files live in data/setup (C6)",
        );
        differ(
            &mut want,
            &["/fix/run/podstage:/run/podstage"],
            &["/fix/runtime/podstage-sessions/stream-a:/run/podstage"],
            "a share dir per session (design 6.11)",
        );
        differ(
            &mut want,
            &["/fix/runtime/podstage-sessions/stream-a:/run/podstage"],
            &[
                "/fix/runtime/podstage-sessions/stream-a:/run/podstage",
                "-v",
                "/fix/data/bin/podstage:/run/podstage-bin/podstage:ro",
            ],
            "the host binary read-only outside the HOME (plan decision 10)",
        );
        if spec.home_link.is_some() {
            differ(
                &mut want,
                &["/fix/data/runtime/home-root:/home"],
                &["/fix/data/setup/home-link:/home:ro"],
                "the /home link folder lives in data/setup, read-only",
            );
        }
        assert_eq!(got, want, "{name}");
    }
}

/// `/fix` moved to a test root: a path of a recording on this host.
fn moved(path: &Path, root: &Path) -> PathBuf {
    root.join(path.strip_prefix("/fix").unwrap())
}

/// `gather` on a tree built from each recorded case: the desktop Steam
/// lists the recorded libraries, the sandbox has the recorded extra mounts
/// and `library_rw`. The libraries it selects, and the overlay or plain
/// mount of each library and extra mount, are the recording's.
#[test]
fn test_gather_on_a_recorded_tree_selects_the_recorded_rows() {
    covers!("R-RUN-20", "R-RUN-12");
    for name in KEPT_CASES {
        let case = golden().join("mount_rows").join(name);
        let a = json(&case.join("input/args.json"));
        let tree = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
        let root = tree.path().canonicalize().unwrap();
        let fake = FakeRunner::new();
        let mut paths = Paths::under(&root);
        paths.home = Some(root.join("home/player1"));
        paths.gpu_vendor_override = Some(a["gpu_vendor"].as_str().unwrap().to_owned());
        let ctx = Ctx {
            paths,
            run: fake.clone(),
            procs: Arc::new(FakeProcs {
                procs: Vec::new(),
                listing_fails: false,
            }),
            clock: Arc::new(SystemClock),
        };
        let recorded: Vec<PathBuf> = list_of(&a["library_paths"])
            .iter()
            .map(|p| moved(Path::new(p), &root))
            .collect();
        // The Steam root lists every library but itself, as Steam does;
        // `compatibilitytools.d` is a folder of the root.
        let steam = root.join("home/player1/.local/share/Steam");
        let mut listed = String::new();
        for (i, lib) in recorded
            .iter()
            .filter(|l| !l.starts_with(&steam))
            .enumerate()
        {
            let library = lib.parent().unwrap();
            crate::scene::library(library);
            listed.push_str(&format!(
                "\t\"{i}\"\n\t{{\n\t\t\"path\"\t\t{library:?}\n\t}}\n"
            ));
        }
        put(
            &steam.join("steamapps/libraryfolders.vdf"),
            format!("\"libraryfolders\"\n{{\n{listed}}}\n").as_bytes(),
        );
        dir(&steam.join("compatibilitytools.d"));
        let home = moved(&str_of(&a["home_dir"]), &root);
        dir(&home);
        let extra = list_of(&a["extra_mounts"]);
        let mut entries = Vec::new();
        for e in &extra {
            let (path, writable) = entry(e);
            let path = moved(&path, &root);
            dir(&path);
            let rw = if writable { ":rw" } else { "" };
            entries.push(format!("{:?}", format!("{}{rw}", path.display())));
        }
        fs::create_dir_all(&ctx.paths.config_dir).unwrap();
        fs::write(
            ctx.paths.config_file(),
            format!(
                "schema = 1\n[[sandbox]]\nname = \"stream-a\"\nport_base = 52000\n\
                 home = {:?}\nlibrary_rw = {}\nextra_mounts = [{}]\n",
                home.to_str().unwrap(),
                a["library_rw"].as_bool().unwrap(),
                entries.join(", ")
            ),
        )
        .unwrap();
        dir(&ctx.paths.share_dir(&sid("stream-a")));
        script(&fake, &root, a["gpu_vendor"] == "nvidia");
        let cfg = podstage_core::config::load(&ctx).unwrap();
        // The service creates the lock folder before any start.
        dir(&ctx.paths.locks_dir());
        let spec = argv::gather_at(
            &ctx,
            &cfg,
            &sid("stream-a"),
            Mode::Stream,
            Parts::default(),
            &Host {
                root: root.join("host"),
                link: None,
            },
        )
        .unwrap();
        assert!(spec.left_out.is_empty(), "{name}: {:?}", spec.left_out);

        // The Steam root is a library of its own, first (0.10 put it
        // first too); the recorded input names the others.
        let got: Vec<PathBuf> = spec.libraries.iter().map(|l| l.path.clone()).collect();
        let mut want = vec![steam.join("steamapps")];
        want.extend(recorded.iter().filter(|l| !l.starts_with(&steam)).cloned());
        want.push(steam.join("compatibilitytools.d"));
        assert_eq!(got, want, "{name}");

        // The recorded flag of each row: overlay or plain.
        let ours = argv::args(&spec);
        let theirs: Vec<String> =
            serde_json::from_value(json(&case.join("expected/result.json"))).unwrap();
        let rows = list_of(&a["library_paths"])
            .into_iter()
            .map(PathBuf::from)
            .chain(extra.iter().map(|e| entry(e).0));
        for row in rows {
            assert_eq!(
                kind_of(&ours, &moved(&row, &root)),
                kind_of(&theirs, &row),
                "{name}: {}",
                row.display()
            );
        }
    }
}
