//! The fake `podman build`, `tag` and the offline check of a built image.

use super::answers::{find_image, ok, refuse};
use super::*;

type Answer = Result<Outcome, String>;

/// What the builds and the checks to come answer.
pub(super) struct Builds {
    /// The exit status and the output of a build; 0 leaves an image.
    pub(super) build: (i32, String),
    /// The exit status and the report of the check.
    pub(super) check: (i32, String),
    /// The builds that left an image: the next one's id.
    made: u32,
}

/// The report of an image's `podstage-healthcheck` in a container without
/// a GPU.
pub const SOUND_REPORT: &str = "device\t0\tcpu\tnone\tllvmpipe\n\
    kcmp\twarn\tkcmp(2) is blocked by seccomp\n\
    sandbox\tok\tbwrap nests a sandbox in a sandbox\n\
    audio\tok\tpipewire and wireplumber start with D-Bus disabled\n\
    encoder\tvulkan-video\t{\"codecs\":0}\n";

impl Default for Builds {
    fn default() -> Builds {
        Builds {
            build: (0, "STEP 1/2: FROM scratch\n".to_owned()),
            check: (0, SOUND_REPORT.to_owned()),
            made: 0,
        }
    }
}

/// `build [--cpu-shares N] -t <tag> [--build-arg K=V | --label K=V]…
/// <folder>`: an image
/// with the labels given and the two the recipe makes of its build
/// arguments. The tag moves to it; an image that loses it stays, untagged.
pub(super) fn build(t: &mut Table, args: &[String]) -> Answer {
    const SHAPE: &str = "`build` is sent as `[--cpu-shares N] -t <tag> \
                         [--build-arg K=V | --label K=V]… <folder>`";
    let mut args: Vec<&str> = args.iter().map(String::as_str).collect();
    if args.get(1) == Some(&"--cpu-shares") {
        args.drain(1..3.min(args.len()));
    }
    let ["build", "-t", tag, options @ .., _folder] = args.as_slice() else {
        return Err(SHAPE.into());
    };
    let mut labels = Vec::new();
    for option in options.chunks(2) {
        let pair = option.get(1).and_then(|pair| pair.split_once('='));
        let Some((key, value)) = pair else {
            return Err(SHAPE.into());
        };
        let key = match (option[0], key) {
            ("--label", key) => key,
            ("--build-arg", "SRC_HASH") => SRC_HASH_LABEL,
            ("--build-arg", "HOST_BUILD") => HOST_BUILD_LABEL,
            _ => return Err(SHAPE.into()),
        };
        set_label(&mut labels, key, value);
    }
    set_label(&mut labels, CONTRACT_LABEL, &CONTRACT.to_string());
    let (status, out) = t.builds.build.clone();
    if status != 0 {
        return refuse(status, out);
    }
    t.builds.made += 1;
    let id = format!("b017d{:059x}", t.builds.made);
    take_tag(t, tag);
    t.images.push(ImageRow {
        id,
        names: vec![(*tag).to_owned()],
        labels,
        size: 2_000_000_000,
    });
    ok(out)
}

/// `tag <tag or id> <new tag>`.
pub(super) fn tag(t: &mut Table, args: &[String]) -> Answer {
    let [_, from, to] = args else {
        return Err("`tag` takes an image and one new tag".into());
    };
    let Some(n) = find_image(t, from) else {
        return refuse(125, format!("{from}: image not known"));
    };
    let id = t.images[n].id.clone();
    take_tag(t, to);
    if let Some(image) = t.images.iter_mut().find(|i| i.id == id) {
        image.names.push(to.clone());
    }
    ok("")
}

/// `run --rm --pull=never --entrypoint <the healthcheck script> … <image>`:
/// the check of a build, without a network and without a device.
pub(super) fn check(t: &mut Table, args: &[String]) -> Answer {
    let has = |flag: &str, value: &str| args.windows(2).any(|w| w[0] == flag && w[1] == value);
    if args.get(4).map(String::as_str) != Some("/usr/local/bin/podstage-healthcheck")
        || !has("--network", "none")
        || args.iter().any(|a| a == "--device" || a == "-v")
    {
        return Err("only the offline check of a build runs with an entrypoint".into());
    }
    let image = args.last().map_or("", String::as_str);
    if find_image(t, image).is_none() {
        return refuse(125, format!("{image}: image not known"));
    }
    let (status, out) = t.builds.check.clone();
    Ok(Outcome::Ran {
        status,
        out,
        err: String::new(),
        truncated: false,
    })
}

/// Takes `tag` from the image that has it.
fn take_tag(t: &mut Table, tag: &str) {
    for image in &mut t.images {
        image.names.retain(|name| name != tag);
    }
}
