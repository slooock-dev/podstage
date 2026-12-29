//! `cargo xtask dev-image [--base IMAGE] [--tag IMAGE]`: builds the
//! development variant of the session image from
//! `containers/session/Containerfile.fake`, the main image plus the
//! testkit's `fake-streamer` as its streamer and the host contract label.
//! Needs podman and the main image, so it runs on the host, never in the
//! gate; the binary itself is built in the development container.

use std::path::Path;
use std::process::Command;

/// Default base and tag: the session image of the development instance
/// (`dev`). The image name carries the instance, so the variant never lands
/// on the tag an installation runs.
const IMAGE: &str = "localhost/podstage-session-dev:latest";
const TARGET: &str = "x86_64-unknown-linux-musl";
const CONTRACT_LABEL: &str = "io.podstage.host-contract";
/// Set to 1 on the variant only.
const VARIANT_LABEL: &str = "io.podstage.dev-variant";
/// Build context: only the binary, not the repository.
const STAGE: &str = "target/dev-image";
/// Where the build leaves the binary: the target directory it is built in is
/// shared by all worktrees and not visible outside the container.
const BUILT: &str = "target/dev-image-bin/fake-streamer";
const CONTAINERFILE: &str = "containers/session/Containerfile.fake";

/// The label value: the host contract's version as the host build has it.
/// Another value makes every start against the variant fail with
/// `image_missing` before any container runs.
fn host_contract() -> String {
    podstage_proto::host::CONTRACT.to_string()
}

#[derive(Debug, PartialEq)]
struct Opts {
    base: String,
    tag: String,
}

pub fn run(args: &[String]) -> Result<(), String> {
    let opts = parse(args)?;
    // A variant built on a variant hides that the main image is gone from
    // the base tag.
    if base_label(&opts.base, VARIANT_LABEL)?.is_some() {
        return Err(format!(
            "{} is a development variant already (label {VARIANT_LABEL}); \
             build the main image first: {}",
            opts.base,
            main_image_hint(&opts.base)
        ));
    }
    let bin = build_fake_streamer()?;
    let stage = Path::new(STAGE);
    if stage.exists() {
        std::fs::remove_dir_all(stage).map_err(|e| format!("cannot clear {STAGE}: {e}"))?;
    }
    std::fs::create_dir_all(stage).map_err(|e| format!("cannot create {STAGE}: {e}"))?;
    std::fs::copy(&bin, stage.join("fake-streamer"))
        .map_err(|e| format!("cannot stage {bin}: {e}"))?;
    let status = Command::new("podman")
        .args(["build", "--pull=never", "--file", CONTAINERFILE])
        .args(["--build-arg", &format!("BASE_IMAGE={}", opts.base)])
        .args(["--build-arg", "FAKE_STREAMER=fake-streamer"])
        .args(["--build-arg", &format!("HOST_CONTRACT={}", host_contract())])
        .args(["--tag", &opts.tag, STAGE])
        .status()
        .map_err(|e| format!("cannot start podman: {e}"))?;
    if !status.success() {
        return Err(format!("podman build exited with {status}"));
    }
    println!(
        "dev-image: {} (from {}, {CONTRACT_LABEL}={})",
        opts.tag,
        opts.base,
        host_contract()
    );
    Ok(())
}

/// The command that builds the main image under `base`. The recipe builds
/// only from the folder `podstage runtime build` stages (the recipe and the
/// source bundle of its Rust stage), never from the checkout's folder.
fn main_image_hint(base: &str) -> String {
    format!(
        "podstage runtime build, under the instance whose session image is {base} \
         (PODSTAGE_INSTANCE=dev for {IMAGE})"
    )
}

fn parse(args: &[String]) -> Result<Opts, String> {
    let mut opts = Opts {
        base: IMAGE.to_string(),
        tag: IMAGE.to_string(),
    };
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        let slot = match arg.as_str() {
            "--base" => &mut opts.base,
            "--tag" => &mut opts.tag,
            other => {
                return Err(format!(
                    "dev-image: unknown argument {other:?}; usage: dev-image [--base IMAGE] [--tag IMAGE]"
                ));
            }
        };
        match it.next() {
            Some(value) if !value.is_empty() && !value.starts_with("--") => *slot = value.clone(),
            _ => return Err(format!("dev-image: {arg} needs an image name")),
        }
    }
    Ok(opts)
}

/// The base image's `label`: None when it carries none. A missing base is
/// an error that names the build that makes it.
fn base_label(base: &str, label: &str) -> Result<Option<String>, String> {
    let format = format!("{{{{index .Config.Labels \"{label}\"}}}}");
    let out = Command::new("podman")
        .args(["image", "inspect", "--format", &format, base])
        .output()
        .map_err(|e| format!("cannot start podman: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "cannot inspect {base}: {}; build the main image first: {}",
            String::from_utf8_lossy(&out.stderr).trim(),
            main_image_hint(base)
        ));
    }
    Ok(label_value(&String::from_utf8_lossy(&out.stdout)))
}

/// podman prints `<no value>` for a label the image does not carry.
fn label_value(printed: &str) -> Option<String> {
    let value = printed.trim();
    (!value.is_empty() && value != "<no value>").then(|| value.to_string())
}

/// Builds the static `fake-streamer` in the development container, with the
/// gate's toolchain and musl tools, and returns its path.
fn build_fake_streamer() -> Result<String, String> {
    let status = Command::new("tools/gate.sh")
        .args(["--run", "sh", "-c", &fake_streamer_build()])
        .status()
        .map_err(|e| format!("cannot start tools/gate.sh: {e}"))?;
    if !status.success() {
        return Err(format!("cargo build of fake-streamer exited with {status}"));
    }
    Ok(BUILT.to_string())
}

/// The build and the copy out of the shared target, in one run: another
/// worktree's run may replace the binary afterwards.
fn fake_streamer_build() -> String {
    format!(
        "cargo build --release --package podstage-testkit --bin fake-streamer \
         --target {TARGET} && \
         install -D \"$CARGO_TARGET_DIR/{TARGET}/release/fake-streamer\" {BUILT}"
    )
}

#[cfg(test)]
mod tests {
    use super::{Opts, label_value, main_image_hint, parse};

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn test_defaults_build_on_the_dev_instance_tag() {
        let want = Opts {
            base: "localhost/podstage-session-dev:latest".into(),
            tag: "localhost/podstage-session-dev:latest".into(),
        };
        assert_eq!(parse(&[]), Ok(want));
    }

    #[test]
    fn test_base_and_tag_are_taken() {
        let got = parse(&args(&[
            "--tag",
            "localhost/x:dev",
            "--base",
            "localhost/y:1",
        ]));
        let want = Opts {
            base: "localhost/y:1".into(),
            tag: "localhost/x:dev".into(),
        };
        assert_eq!(got, Ok(want));
    }

    #[test]
    fn test_unknown_or_incomplete_arguments_are_refused() {
        assert!(parse(&args(&["--force"])).is_err());
        assert!(parse(&args(&["--tag"])).is_err());
        assert!(parse(&args(&["--tag", "--base", "localhost/y:1"])).is_err());
    }

    #[test]
    fn test_label_value_reads_no_value_as_none() {
        assert_eq!(label_value("<no value>\n"), None);
        assert_eq!(label_value("\n"), None);
        assert_eq!(label_value("1\n"), Some("1".into()));
    }

    /// The label the variant carries is what a start compares with the
    /// host's contract version; another value refuses every start against
    /// the variant with `image_missing`.
    #[test]
    fn test_host_contract_label_equals_the_contract_version() {
        let file: serde_json::Value =
            serde_json::from_str(include_str!("../../../contracts/host-v2.json")).unwrap();
        let version = file["version"].as_u64().unwrap();
        assert_eq!(u64::from(podstage_proto::host::CONTRACT), version);
        assert_eq!(super::host_contract(), version.to_string());
    }

    #[test]
    fn test_the_fake_streamer_is_copied_out_of_the_shared_target() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        // A cargo that leaves its binary where the real one would.
        let cargo = dir.path().join("bin/cargo");
        std::fs::create_dir_all(cargo.parent().unwrap()).unwrap();
        std::fs::write(
            &cargo,
            "#!/bin/sh\nout=$CARGO_TARGET_DIR/x86_64-unknown-linux-musl/release\n\
             mkdir -p \"$out\" && echo built >\"$out/fake-streamer\"\n",
        )
        .unwrap();
        std::fs::set_permissions(&cargo, std::fs::Permissions::from_mode(0o755)).unwrap();
        let path = std::env::var("PATH").unwrap();
        let status = std::process::Command::new("sh")
            .args(["-c", &super::fake_streamer_build()])
            .current_dir(dir.path())
            .env(
                "PATH",
                format!("{}:{path}", dir.path().join("bin").display()),
            )
            .env("CARGO_TARGET_DIR", dir.path().join("shared"))
            .status()
            .unwrap();
        assert!(status.success());
        let copy = std::fs::read_to_string(dir.path().join(super::BUILT)).unwrap();
        assert_eq!(copy, "built\n");
    }

    #[test]
    fn test_main_image_hint_is_the_runtime_build_of_the_base() {
        let hint = main_image_hint("localhost/y:1");
        assert_eq!(
            hint,
            "podstage runtime build, under the instance whose session image is \
             localhost/y:1 (PODSTAGE_INSTANCE=dev for localhost/podstage-session-dev:latest)"
        );
    }
}
