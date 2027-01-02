//! The stream host that came compiled with the program: taken only with a
//! stamp of this program's own sources and every file as the stamp names
//! it, compiled in the image build otherwise, with the reason said.

use std::collections::BTreeMap;

use sha2::{Digest, Sha256};

use super::*;
use crate::fixtures::Scene;

/// The files of the recipe's `host-source` stage, below `/out`.
const FILES: [&str; 4] = [
    "podstage-host",
    "podstage-launcher",
    "wsi/usr/lib/ferriscope/libferriscope_wsi.so",
    "wsi/usr/share/vulkan/implicit_layer.d/VkLayer_FERRISCOPE_wsi.x86_64.json",
];

fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// A program at `<root>/usr/bin/podstage` whose `lib/podstage` holds the
/// files and their stamp, as an AppImage has them.
fn packaged() -> (Scene, std::path::PathBuf) {
    let mut s = scene();
    s.ctx.paths.exe = Some(s.root().join("usr/bin/podstage"));
    let lib = s.root().join("usr/lib/podstage");
    let mut stamp = format!("{}\n", image::source_hash());
    for name in FILES {
        let bytes = format!("built {name}");
        let path = lib.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, &bytes).unwrap();
        stamp.push_str(&format!("{}  {name}\n", sha256(bytes.as_bytes())));
    }
    fs::write(lib.join("stamp"), stamp).unwrap();
    (s, lib)
}

/// Builds with a podman that succeeds: the `HOST_BUILD` it got, the first
/// progress line, and the staged `prebuilt/` files.
fn built(s: &Scene) -> (String, String, BTreeMap<String, Vec<u8>>) {
    let stage = s.data().join("setup/image");
    around_build(&s.fake);
    s.fake.on("podman", ["build"]).answer(ran(0, ""));
    let lines = Lines(Mutex::new(Vec::new()));
    renew::image(&s.ctx, &lines).unwrap();
    let calls = s.fake.calls();
    let call = calls
        .iter()
        .rfind(|c| c.args[0] == "build")
        .unwrap()
        .display();
    let host = call
        .split_whitespace()
        .find_map(|w| w.strip_prefix("HOST_BUILD="))
        .unwrap_or_else(|| panic!("no HOST_BUILD: {call}"))
        .to_owned();
    let mut files = BTreeMap::new();
    for name in FILES {
        if let Ok(bytes) = fs::read(stage.join("prebuilt").join(name)) {
            files.insert(name.to_owned(), bytes);
        }
    }
    let first = lines.take().into_iter().next().unwrap_or_default();
    (host, first, files)
}

#[test]
fn test_a_build_takes_the_files_that_came_with_the_program() {
    covers!("F-RUN-05");
    let (s, _lib) = packaged();
    let (host, said, staged) = built(&s);
    assert_eq!(host, "prebuilt");
    assert!(said.contains("nothing is compiled"), "{said}");
    assert_eq!(staged.len(), FILES.len());
    for (name, bytes) in &staged {
        assert_eq!(*bytes, format!("built {name}").into_bytes());
    }
    // The next build of a program without them stages none.
    let mut s = s;
    s.ctx.paths.exe = None;
    let (host, _, staged) = built(&s);
    assert_eq!(host, "source");
    assert!(staged.is_empty(), "{staged:?}");
}

#[test]
fn test_any_doubt_about_the_prebuilt_files_compiles_and_says_why() {
    covers!("F-RUN-05");
    type Harm = fn(&Path);
    let cases: [(&str, Harm, &str); 11] = [
        (
            "no folder",
            |lib| fs::remove_dir_all(lib).unwrap(),
            "none came with",
        ),
        (
            "no stamp",
            |lib| fs::remove_file(lib.join("stamp")).unwrap(),
            "none came with",
        ),
        (
            "an empty stamp",
            |lib| fs::write(lib.join("stamp"), "").unwrap(),
            "other sources",
        ),
        (
            "a stamp of other sources",
            |lib| {
                let text = fs::read_to_string(lib.join("stamp")).unwrap();
                let rest = text.split_once('\n').unwrap().1;
                fs::write(lib.join("stamp"), format!("{}\n{rest}", "0".repeat(64))).unwrap();
            },
            "other sources",
        ),
        (
            "a stamp that is no text",
            |lib| fs::write(lib.join("stamp"), b"\xff\xfe\n").unwrap(),
            "other sources",
        ),
        (
            "a stamp that is a link",
            |lib| {
                fs::rename(lib.join("stamp"), lib.join("real")).unwrap();
                symlink("real", lib.join("stamp")).unwrap();
            },
            "stamp",
        ),
        (
            "a changed file",
            |lib| fs::write(lib.join(FILES[0]), "other").unwrap(),
            "podstage-host is damaged",
        ),
        (
            "a cut layer",
            |lib| fs::write(lib.join(FILES[2]), "").unwrap(),
            "libferriscope_wsi.so is damaged",
        ),
        (
            "a missing file",
            |lib| fs::remove_file(lib.join(FILES[1])).unwrap(),
            "podstage-launcher is missing",
        ),
        (
            "a file the stamp does not name",
            |lib| {
                let text = fs::read_to_string(lib.join("stamp")).unwrap();
                let kept: Vec<&str> = text.lines().take(4).collect();
                fs::write(lib.join("stamp"), kept.join("\n")).unwrap();
            },
            "other files",
        ),
        (
            "a file the recipe does not know",
            |lib| {
                let text = fs::read_to_string(lib.join("stamp")).unwrap();
                fs::write(
                    lib.join("stamp"),
                    format!("{text}{}  more\n", "0".repeat(64)),
                )
                .unwrap();
            },
            "other files",
        ),
    ];
    for (what, harm, why) in cases {
        let (s, lib) = packaged();
        harm(&lib);
        let (host, said, staged) = built(&s);
        assert_eq!(host, "source", "{what}");
        assert!(said.contains(why), "{what}: {said}");
        assert_eq!(said.lines().count(), 1, "{what}: {said}");
        assert!(staged.is_empty(), "{what}: {staged:?}");
    }
}

/// The stage of `host-prebuilt` takes each file by name, and the session
/// stage copies from whichever stage `HOST_BUILD` names.
#[test]
fn test_the_recipe_takes_either_producer() {
    covers!("F-RUN-05");
    let code = bundle::recipe_code();
    let stages: Vec<&String> = code.iter().filter(|l| l.starts_with("FROM ")).collect();
    assert_eq!(
        stages,
        [
            "FROM ${BASE} AS arch",
            "FROM arch AS host-source",
            "FROM scratch AS host-prebuilt",
            "FROM host-${HOST_BUILD} AS host-bin",
            "FROM arch",
        ]
    );
    // A build by hand compiles.
    assert!(code.contains(&"ARG HOST_BUILD=source".to_owned()));
    let stage: Vec<&String> = code
        .iter()
        .skip_while(|l| !l.contains(" AS host-prebuilt"))
        .skip(1)
        .take_while(|l| !l.starts_with("FROM "))
        .filter(|l| !l.is_empty())
        .collect();
    let mut taken = Vec::new();
    for line in &stage {
        let words: Vec<&str> = line.split_whitespace().collect();
        assert_eq!(words[0], "COPY", "{line}");
        let mode = words[1].strip_prefix("--chmod=").expect("a mode");
        let to = words.last().unwrap();
        for from in &words[2..words.len() - 1] {
            let name = from.strip_prefix("prebuilt/").expect(from);
            let base = name.rsplit('/').next().unwrap();
            // The same place below /out as in the stage that compiles.
            assert_eq!(format!("{to}{base}"), format!("/out/{name}"), "{line}");
            assert_eq!(
                mode,
                if name.ends_with(".json") {
                    "644"
                } else {
                    "755"
                }
            );
            taken.push(name);
        }
    }
    taken.sort_unstable();
    assert_eq!(taken, FILES);
    // The session stage takes nothing from a stage by its own name.
    for line in code.iter().filter(|l| l.contains("COPY --from=")) {
        assert!(line.contains("--from=host-bin "), "{line}");
    }
    // Both ways pass the check for a library the image lacks.
    let last = code.iter().rposition(|l| l.starts_with("FROM ")).unwrap();
    assert!(
        code[last..]
            .iter()
            .any(|l| l.contains("ldd \"/usr/local/bin/$bin\""))
    );
    assert!(code[last..].contains(&"LABEL io.podstage.host-build=${HOST_BUILD}".to_owned()));
}

/// The first step of stage `arch`, run on a root of its own for a base image
/// of `base` and the recipe's day or `day`: whether it passed, what it said,
/// and what it left in the mirrorlist and in gpg's options.
fn arch_step(base: &str, day: Option<&str>) -> (bool, String, String, String) {
    let code = bundle::recipe_code();
    let stage = code.iter().position(|l| l == "FROM ${BASE} AS arch");
    let stage = &code[stage.expect("the stage")..];
    let end = stage.iter().position(|l| l == "FROM arch AS host-source");
    let runs: Vec<&str> = stage[..end.expect("the next stage")]
        .iter()
        .filter_map(|l| l.strip_prefix("RUN "))
        .collect();
    // Nothing of the stage asks pacman before the clock is set.
    assert_eq!(runs.len(), 1, "{runs:?}");
    let recipe = code.iter().find_map(|l| l.strip_prefix("ARG ARCH_DATE="));
    let dir = tempfile::tempdir().unwrap();
    let etc = dir.path().join("etc");
    fs::create_dir_all(etc.join("pacman.d/gnupg")).unwrap();
    fs::write(etc.join("os-release"), format!("ID=arch\n{base}\n")).unwrap();
    fs::write(etc.join("pacman.d/gnupg/gpg.conf"), "no-greeting\n").unwrap();
    let out = std::process::Command::new("sh")
        .args([
            "-c",
            &runs[0].replace("/etc/", &format!("{}/", etc.display())),
        ])
        .env("ARCH_DATE", day.or(recipe).expect("a day"))
        .output()
        .unwrap();
    let left = |name: &str| fs::read_to_string(etc.join(name)).unwrap_or_default();
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
        left("pacman.d/mirrorlist"),
        left("pacman.d/gnupg/gpg.conf"),
    )
}

/// gpg judges the signatures as of the archive's day: with today's clock the
/// build fails for good once the first key of that day's keyring expires.
/// The server is the archive of the same day.
#[test]
fn test_archive_and_signature_clock_follow_the_day() {
    covers!("F-RUN-05");
    let (passed, said, mirrors, gpg) = arch_step("VERSION_ID=20300214.0.1", Some("2030/02/14"));
    assert!(passed, "{said}");
    assert_eq!(
        mirrors,
        "Server = https://archive.archlinux.org/repos/2030/02/14/$repo/os/$arch\n"
    );
    assert_eq!(gpg, "no-greeting\nfaked-system-time 20300214T235959!\n");
}

/// An archive older than the base mixes the base's newer packages with
/// older ones; podman goes by the digest, so the tag beside it proves no day.
#[test]
fn test_a_base_newer_than_the_archive_fails_the_build() {
    covers!("F-RUN-05");
    for base in ["VERSION_ID=20300215.0.1", "VERSION_ID=rolling", "NAME=x"] {
        let (passed, said, mirrors, _) = arch_step(base, Some("2030/02/14"));
        assert!(!passed, "{base}");
        assert!(said.contains("podstage: the base image"), "{base}: {said}");
        assert_eq!(mirrors, "", "{base}");
    }
    let (passed, said, ..) = arch_step("VERSION_ID=20300201.0.1", Some("2030/02/14"));
    assert!(passed, "{said}");
}

/// One installer, and it asks the archive only: a live mirror gives another
/// image each day.
#[test]
fn test_every_package_comes_from_the_archive() {
    covers!("F-RUN-05");
    let code = bundle::recipe_code();
    let base = code.iter().find_map(|l| l.strip_prefix("ARG BASE="));
    assert!(base.unwrap().contains("@sha256:"), "{base:?}");
    for line in &code {
        for word in ["pacman -S", "mirror.", "pkgbuild.com"] {
            assert!(!line.contains(word), "{word}: {line}");
        }
    }
}

/// The recipe's installer says in one line what the person can do; the
/// error starts with it, podman's own lines follow.
#[test]
fn test_a_failed_build_starts_with_what_the_recipe_said() {
    covers!("F-RUN-05");
    let s = scene();
    let out = "[1/3] STEP 1/2: FROM x\n\
               error: failed retrieving file 'extra.db' from archive.archlinux.org\n\
               podstage: the packages did not arrive.\n\
               Error: building at STEP \"RUN arch-install\": exit status 1\n";
    around_build(&s.fake);
    s.fake.on("podman", ["build"]).answer(ran(1, out));
    let e = renew::image(&s.ctx, &Lines(Mutex::new(Vec::new()))).unwrap_err();
    let lines: Vec<&str> = e.detail.lines().collect();
    assert_eq!(lines[0], "the packages did not arrive.", "{}", e.detail);
    assert!(lines[1].contains("failed (exit 1):"), "{}", e.detail);
    assert!(e.detail.contains("failed retrieving file"), "{}", e.detail);
}
