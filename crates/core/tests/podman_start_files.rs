//! The start files podman reads: the seccomp profile and the CDI spec.
//!
//! podman and nvidia-ctk never run here: a scripted runner (`support`)
//! answers in their place.

#[path = "support/podman.rs"]
mod fixtures;
mod support;

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use fixtures::{code, ino, scene};
use podstage_core::error::Result;
use podstage_core::podman::{cdi, seccomp};
use podstage_core::run::{Cmd, Outcome};
use podstage_proto::Code;
use podstage_testkit::covers;
use serde_json::{Value, json};
use support::{ANY, failed, ran};

// ---- seccomp and CDI -------------------------------------------------------------

fn golden(area: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/golden")
        .join(area)
}

/// The derived profile's path, derived as a session start derives it.
fn profile(s: &fixtures::Scene) -> Result<PathBuf> {
    seccomp::profile_and_manager(&s.ctx, s.root()).map(|(path, _)| path)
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

fn podman_info(profile: &Path) -> String {
    json!({
        "host": {
            "arch": "amd64",
            "security": {
                "rootless": true,
                "seccompEnabled": true,
                "seccompProfilePath": profile,
            },
        },
        "version": { "Version": "5.0.0" },
    })
    .to_string()
}

/// `podman info` of podman-remote: the service's own profile path, which
/// names a file on the service's side.
fn remote_info(profile: Option<&str>) -> String {
    let mut security = json!({"rootless": true, "seccompEnabled": true});
    if let Some(profile) = profile {
        security["seccompProfilePath"] = json!(profile);
    }
    json!({
        "host": {"serviceIsRemote": true, "security": security},
        "version": {"Version": "5.0.0"},
    })
    .to_string()
}

const INFO: &[&str] = &["podman", "info", "--format", "json"];

/// The read of `source` through the service: a throwaway container of the
/// session image that binds it read-only and prints it.
fn remote_read(image: &str, source: &str) -> Vec<String> {
    let bind = format!("{source}:/run/podstage-seccomp-default.json:ro");
    [
        "podman",
        "run",
        "--rm",
        "--pull=never",
        "--network=none",
        "--security-opt",
        "label=disable",
        "--volume",
        &bind,
        "--entrypoint",
        "cat",
        image,
        "/run/podstage-seccomp-default.json",
    ]
    .map(str::to_owned)
    .to_vec()
}

fn words(argv: &[String]) -> Vec<&str> {
    argv.iter().map(String::as_str).collect()
}

/// No temp file of an atomic write is left in `dir`.
fn no_temp_in(dir: &Path) {
    for entry in fs::read_dir(dir).unwrap() {
        let name = entry.unwrap().file_name().to_string_lossy().into_owned();
        assert!(!name.ends_with(".tmp"), "{name} left in {}", dir.display());
    }
}

#[test]
fn test_seccomp_matches_the_recording_and_is_rewritten_only_on_change() {
    covers!("R-RUN-17", "T-RUN-16");
    let mut cases: Vec<PathBuf> = fs::read_dir(golden("seccomp"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    cases.sort();
    assert!(cases.len() >= 7, "{cases:?}");
    for case in cases {
        let name = case.file_name().unwrap().to_string_lossy().into_owned();
        let s = scene();
        copy_tree(&case.join("input/tree"), s.root());
        let args: Value =
            serde_json::from_slice(&fs::read(case.join("input/args.json")).unwrap()).unwrap();
        let default = args["default_profile"].as_str().unwrap();
        let default = s.root().join(default.strip_prefix("/fix/").unwrap());
        let result: Value =
            serde_json::from_slice(&fs::read(case.join("expected/result.json")).unwrap()).unwrap();
        let ours = s.data().join("setup/seccomp-kcmp.json");

        s.fake.expect(INFO, ran(0, &podman_info(&default)));
        let got = profile(&s);
        if result["returned"].is_null() {
            assert!(got.is_err(), "{name}");
            assert!(!ours.exists(), "{name}: nothing is written");
            s.fake.finish();
            continue;
        }
        assert_eq!(got.unwrap(), ours, "{name}");
        let want = fs::read(case.join("expected/tree/data/runtime/seccomp-kcmp.json")).unwrap();
        assert_eq!(
            String::from_utf8_lossy(&fs::read(&ours).unwrap()),
            String::from_utf8_lossy(&want),
            "{name}"
        );

        // Unchanged: the file is not written again.
        let before = fs::metadata(&ours).unwrap();
        s.fake.expect(INFO, ran(0, &podman_info(&default)));
        profile(&s).unwrap();
        let after = fs::metadata(&ours).unwrap();
        assert_eq!(after.ino(), before.ino(), "{name}");
        assert_eq!(after.mtime_nsec(), before.mtime_nsec(), "{name}");

        // Changed by hand: written again.
        fs::write(&ours, "{}").unwrap();
        s.fake.expect(INFO, ran(0, &podman_info(&default)));
        profile(&s).unwrap();
        assert_eq!(fs::read(&ours).unwrap(), want, "{name}");
        s.fake.finish();
    }

    // Without an answer from podman nothing is derived.
    let s = scene();
    s.fake.expect(INFO, Outcome::NoAnswer);
    assert_eq!(code(profile(&s).unwrap_err()), Code::NoAnswer);
    s.fake.finish();
}

#[test]
fn test_seccomp_of_a_remote_service_is_read_where_podman_reads_it() {
    covers!("R-RUN-17", "F-SVC-06");
    let case = golden("seccomp").join("default-shape");
    let input = fs::read_to_string(case.join("input/tree/share/containers/seccomp.json")).unwrap();
    let want = fs::read(case.join("expected/tree/data/runtime/seccomp-kcmp.json")).unwrap();
    // A path of the service's host, absent in this file system.
    let named = "/host-only/containers/seccomp.json";
    let s = scene();
    let image = s.ctx.paths.session_image();
    let ours = s.data().join("setup/seccomp-kcmp.json");

    s.fake.expect(INFO, ran(0, &remote_info(Some(named))));
    s.fake
        .expect(&words(&remote_read(&image, named)), ran(0, &input));
    assert_eq!(profile(&s).unwrap(), ours);
    assert_eq!(fs::read(&ours).unwrap(), want);
    s.fake.finish();

    // No path named: podman's built-in one, on the service's side too.
    s.fake.expect(INFO, ran(0, &remote_info(None)));
    let builtin = "/usr/share/containers/seccomp.json";
    s.fake
        .expect(&words(&remote_read(&image, builtin)), ran(0, &input));
    assert_eq!(profile(&s).unwrap(), ours);
    s.fake.finish();

    // The service cannot read it: refused, the derived file untouched.
    s.fake.expect(INFO, ran(0, &remote_info(Some(named))));
    s.fake.expect(
        &words(&remote_read(&image, named)),
        failed(
            125,
            "Error: statfs /host-only/containers/seccomp.json: no such file or directory",
        ),
    );
    let e = profile(&s).unwrap_err();
    assert_eq!(e.code, Code::Internal, "{e}");
    assert!(e.detail.contains(named), "{e}");
    assert!(e.detail.contains("no such file"), "{e}");
    assert_eq!(fs::read(&ours).unwrap(), want);
    s.fake.finish();

    // The service silent on the read: no answer, the file untouched.
    s.fake.expect(INFO, ran(0, &remote_info(Some(named))));
    s.fake
        .expect(&words(&remote_read(&image, named)), Outcome::NoAnswer);
    assert_eq!(code(profile(&s).unwrap_err()), Code::NoAnswer);
    assert_eq!(fs::read(&ours).unwrap(), want);
    s.fake.finish();

    // A path a bind cannot spell is refused before any container runs,
    // as the derived file's own path is.
    s.fake
        .expect(INFO, ran(0, &remote_info(Some("/odd:dir/seccomp.json"))));
    let e = profile(&s).unwrap_err();
    assert_eq!(e.code, Code::Invalid, "{e}");
    assert!(e.detail.contains("/odd:dir/seccomp.json"), "{e}");
    s.fake.finish();
}

#[test]
fn test_seccomp_of_a_local_podman_needs_the_file_here() {
    covers!("R-RUN-17");
    // A local podman reads this file system: a named profile that is not
    // here is never read through a container. Without podman's built-in
    // file either, the start is refused.
    let s = scene();
    let missing = s.root().join("gone/seccomp.json");
    let ours = s.data().join("setup/seccomp-kcmp.json");
    s.fake.expect(INFO, ran(0, &podman_info(&missing)));
    let e = profile(&s).unwrap_err();
    assert_eq!(e.code, Code::Internal, "{e}");
    assert!(e.detail.contains("no seccomp profile that exists"), "{e}");
    assert!(!ours.exists());
    s.fake.finish();
    // podman's built-in file below the host root is read in its place.
    let builtin = s.root().join("usr/share/containers/seccomp.json");
    fs::create_dir_all(builtin.parent().unwrap()).unwrap();
    fs::write(&builtin, r#"{"defaultAction": "SCMP_ACT_ERRNO"}"#).unwrap();
    s.fake.expect(INFO, ran(0, &podman_info(&missing)));
    assert_eq!(profile(&s).unwrap(), ours);
    s.fake.finish();
}

#[test]
fn test_seccomp_keeps_a_rule_with_the_legacy_name() {
    covers!("R-RUN-17");
    let s = scene();
    let default = s.root().join("seccomp.json");
    fs::write(
        &default,
        r#"{"defaultAction": "SCMP_ACT_ERRNO", "syscalls": [
            {"name": "getpid", "action": "SCMP_ACT_ALLOW"},
            {"name": "kcmp", "action": "SCMP_ACT_ERRNO"},
            {"names": ["kcmp", "read"], "action": "SCMP_ACT_ALLOW"}]}"#,
    )
    .unwrap();
    s.fake.expect(INFO, ran(0, &podman_info(&default)));
    let ours = profile(&s).unwrap();
    s.fake.finish();
    assert_eq!(
        fs::read_to_string(ours).unwrap(),
        r#"{"defaultAction": "SCMP_ACT_ERRNO", "syscalls": [{"action": "SCMP_ACT_ALLOW", "name": "getpid"}, {"action": "SCMP_ACT_ALLOW", "names": ["read"]}, {"action": "SCMP_ACT_ALLOW", "names": ["kcmp"]}]}"#
    );
}

const CDI: &[&str] = &[
    "nvidia-ctk",
    "cdi",
    "generate",
    "--disable-hook",
    "disable-device-node-modification",
    "--output",
    ANY,
];

/// nvidia-ctk writing `content` to its `--output`.
fn generates(content: &'static str) -> impl Fn(&Cmd) + Send + Sync {
    move |cmd| {
        let out = cmd.args.iter().position(|a| a == "--output").unwrap() + 1;
        fs::write(&cmd.args[out], content).unwrap();
    }
}

#[test]
fn test_cdi_failure_removes_the_old_spec() {
    covers!("R-RUN-16", "T-RUN-16");
    let s = scene();
    let dir = s.data().join("setup/cdi");
    let spec = dir.join("nvidia.yaml");
    let failures = [
        failed(
            1,
            "ERRO[0000] failed to initialize NVML: Driver/library version mismatch",
        ),
        Outcome::NoAnswer,
        Outcome::NotFound,
        // Exit 0 but no spec written.
        ran(0, ""),
    ];
    for failure in failures {
        s.fake
            .expect_with(CDI, ran(0, ""), generates("cdiVersion: 0.5.0\n"));
        assert_eq!(cdi::spec(&s.ctx).unwrap(), Some(dir.clone()));
        assert_eq!(fs::read_to_string(&spec).unwrap(), "cdiVersion: 0.5.0\n");
        assert_eq!(s.fake.calls()[0].timeout, Duration::from_secs(60));
        s.fake.finish();

        s.fake.expect(CDI, failure.clone());
        assert_eq!(cdi::spec(&s.ctx).unwrap(), None, "{failure:?}");
        assert!(!spec.exists(), "{failure:?}: the old spec is gone");
        s.fake.finish();
    }
    // Nothing of a generation stays beside the spec folder.
    let left: Vec<String> = fs::read_dir(s.data().join("setup"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(left, ["cdi"]);
}

#[test]
fn test_temp_sibling_and_rename_for_shared_start_files() {
    covers!("R-RUN-16", "R-RUN-17");
    let s = scene();

    // seccomp: a new content replaces the file by rename; a reader that
    // opened the old one reads it whole.
    let default = s.root().join("seccomp.json");
    fs::write(
        &default,
        r#"{"defaultAction": "SCMP_ACT_ERRNO", "syscalls": []}"#,
    )
    .unwrap();
    s.fake.expect(INFO, ran(0, &podman_info(&default)));
    let path = profile(&s).unwrap();
    let first = fs::read(&path).unwrap();
    let reader = fs::File::open(&path).unwrap();
    let first_ino = ino(&path);
    fs::write(
        &default,
        r#"{"defaultAction": "SCMP_ACT_ERRNO", "syscalls": [{"names": ["getpid"], "action": "SCMP_ACT_ALLOW"}]}"#,
    )
    .unwrap();
    s.fake.expect(INFO, ran(0, &podman_info(&default)));
    profile(&s).unwrap();
    assert_ne!(ino(&path), first_ino, "replaced by a rename");
    assert_ne!(fs::read(&path).unwrap(), first);
    let mut seen = Vec::new();
    std::io::Read::read_to_end(&mut &reader, &mut seen).unwrap();
    assert_eq!(seen, first, "the old file is untouched");
    no_temp_in(path.parent().unwrap());
    let same = ino(&path);
    s.fake.expect(INFO, ran(0, &podman_info(&default)));
    profile(&s).unwrap();
    assert_eq!(ino(&path), same, "unchanged content is not rewritten");
    s.fake.finish();

    // CDI: the same, and the spec folder (podman reads every spec in it)
    // never holds anything but the spec.
    s.fake
        .expect_with(CDI, ran(0, ""), generates("driver: 1\n"));
    let dir = cdi::spec(&s.ctx).unwrap().unwrap();
    let spec = dir.join("nvidia.yaml");
    let reader = fs::File::open(&spec).unwrap();
    let first_ino = ino(&spec);
    s.fake
        .expect_with(CDI, ran(0, ""), generates("driver: 1\n"));
    cdi::spec(&s.ctx).unwrap();
    assert_eq!(ino(&spec), first_ino, "unchanged content is not rewritten");
    s.fake
        .expect_with(CDI, ran(0, ""), generates("driver: 2\n"));
    cdi::spec(&s.ctx).unwrap();
    assert_ne!(ino(&spec), first_ino, "replaced by a rename");
    assert_eq!(fs::read_to_string(&spec).unwrap(), "driver: 2\n");
    let mut seen = String::new();
    std::io::Read::read_to_string(&mut &reader, &mut seen).unwrap();
    assert_eq!(seen, "driver: 1\n");
    let names: Vec<String> = fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, ["nvidia.yaml"]);
    // nvidia-ctk wrote its spec somewhere else than the spec folder.
    let calls = s.fake.calls();
    let out = Path::new(&calls[0].args[5]);
    assert!(!out.starts_with(&dir), "{out:?}");
    s.fake.finish();
}
