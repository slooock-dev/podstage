//! The source bundle the image's Rust stage compiles: exactly the build
//! inputs, every member manifest, stub targets for the members the image
//! does not build, and the recipe that builds from it.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, PathBuf};

use podstage_proto::host::CONTRACT;
use toml::{Table, Value};

use super::*;

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read(rel: &str) -> Vec<u8> {
    fs::read(repo().join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
}

fn table(rel: &str) -> Table {
    String::from_utf8(read(rel)).unwrap().parse().unwrap()
}

/// An editor or patch leftover: never staged (`xtask embedded` refuses it
/// in the checkout).
fn leftover(name: &str) -> bool {
    name.starts_with('.')
        || ["~", ".swp", ".swo", ".orig", ".rej"]
            .iter()
            .any(|e| name.ends_with(e))
}

/// Every file below `dir` as (path relative to `dir` with `/`, bytes),
/// leftovers out.
fn tree(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut out = BTreeMap::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(folder) = pending.pop() {
        for entry in fs::read_dir(&folder).unwrap() {
            let entry = entry.unwrap();
            if leftover(&entry.file_name().to_string_lossy()) {
                continue;
            }
            let kind = entry.file_type().unwrap();
            if kind.is_dir() {
                pending.push(entry.path());
            } else {
                assert!(kind.is_file(), "{:?}", entry.path());
                let rel = entry.path().strip_prefix(dir).unwrap().to_owned();
                out.insert(rel_str(&rel), fs::read(entry.path()).unwrap());
            }
        }
    }
    out
}

fn rel_str(path: &Path) -> String {
    let parts: Vec<String> = path
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    parts.join("/")
}

/// `base/rel` with `.` and `..` resolved, relative to the repository.
fn join(base: &str, rel: &str) -> String {
    let mut parts: Vec<String> = Vec::new();
    for c in Path::new(base).join(rel).components() {
        match c {
            Component::ParentDir => {
                parts.pop().expect("a path inside the repository");
            }
            Component::CurDir => {}
            other => parts.push(other.as_os_str().to_string_lossy().into_owned()),
        }
    }
    parts.join("/")
}

/// The workspace members, as folders relative to the repository.
fn members() -> Vec<String> {
    table("Cargo.toml")["workspace"]["members"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m.as_str().unwrap().to_owned())
        .collect()
}

/// The packages the recipe's `cargo build` names with `-p`.
fn built_packages(recipe: &str) -> Vec<String> {
    let line = recipe
        .lines()
        .filter(|l| !l.trim_start().starts_with('#'))
        .find(|l| l.contains("cargo build"))
        .expect("the recipe runs cargo build");
    let words: Vec<&str> = line.split_whitespace().collect();
    words
        .windows(2)
        .filter(|w| w[0] == "-p")
        .map(|w| w[1].to_owned())
        .collect()
}

/// The members the image builds: the packages the recipe names and their
/// path dependencies (normal and build), followed through the workspace's
/// own table. A path into `vendor/src` is fetched by the stage, not
/// bundled.
fn built_members(recipe: &str) -> BTreeSet<String> {
    let by_name: BTreeMap<String, String> = members()
        .into_iter()
        .map(|m| {
            let name = table(&format!("{m}/Cargo.toml"))["package"]["name"]
                .as_str()
                .unwrap()
                .to_owned();
            (name, m)
        })
        .collect();
    let root = table("Cargo.toml");
    let shared = root["workspace"]["dependencies"].as_table().unwrap();
    let mut pending: Vec<String> = built_packages(recipe)
        .iter()
        .map(|p| {
            by_name
                .get(p)
                .unwrap_or_else(|| panic!("no member {p}"))
                .clone()
        })
        .collect();
    assert!(!pending.is_empty());
    let mut built = BTreeSet::new();
    while let Some(member) = pending.pop() {
        if !built.insert(member.clone()) {
            continue;
        }
        let manifest = table(&format!("{member}/Cargo.toml"));
        for kind in ["dependencies", "build-dependencies"] {
            let Some(deps) = manifest.get(kind).and_then(Value::as_table) else {
                continue;
            };
            for (name, spec) in deps {
                let path = if let Some(p) = spec.get("path").and_then(Value::as_str) {
                    join(&member, p)
                } else if spec.get("workspace").and_then(Value::as_bool) == Some(true) {
                    match shared[name].get("path").and_then(Value::as_str) {
                        Some(p) => join("", p),
                        None => continue,
                    }
                } else {
                    continue;
                };
                if path.starts_with("vendor/src/") {
                    continue;
                }
                assert!(by_name.values().any(|m| *m == path), "{member}: {path}");
                pending.push(path);
            }
        }
    }
    built
}

/// The target files cargo needs of a member it loads but does not build:
/// a library root, and every target path and build script its manifest
/// names (an unnamed one at cargo's default place).
fn stub_targets(member: &str) -> BTreeSet<String> {
    let manifest = table(&format!("{member}/Cargo.toml"));
    let lib = manifest
        .get("lib")
        .and_then(|l| l.get("path"))
        .and_then(Value::as_str)
        .unwrap_or("src/lib.rs");
    let mut out = BTreeSet::from([format!("{member}/{lib}")]);
    for (kind, dir) in [
        ("bin", "src/bin"),
        ("test", "tests"),
        ("bench", "benches"),
        ("example", "examples"),
    ] {
        for target in manifest
            .get(kind)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let path = match target.get("path").and_then(Value::as_str) {
                Some(p) => p.to_owned(),
                None => format!("{dir}/{}.rs", target["name"].as_str().unwrap()),
            };
            out.insert(format!("{member}/{path}"));
        }
    }
    if let Some(build) = manifest["package"].get("build").and_then(Value::as_str) {
        out.insert(format!("{member}/{build}"));
    }
    out
}

/// Each file an `include_str!` or `include_bytes!` in `file` reads,
/// relative to the repository, and each folder an `include_dir!` of the
/// member embeds.
fn includes(member: &str, file: &str, text: &str) -> (Vec<String>, Vec<String>) {
    let dir = Path::new(file)
        .parent()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let (mut files, mut dirs) = (Vec::new(), Vec::new());
    for (macro_name, is_dir) in [
        ("include_str!(\"", false),
        ("include_bytes!(\"", false),
        ("include_dir!(\"", true),
    ] {
        for (at, _) in text.match_indices(macro_name) {
            let rest = &text[at + macro_name.len()..];
            let arg = &rest[..rest.find('"').unwrap()];
            if is_dir {
                let rel = arg.strip_prefix("$CARGO_MANIFEST_DIR/").expect(arg);
                dirs.push(join(member, rel));
            } else {
                files.push(join(&dir, arg));
            }
        }
    }
    (files, dirs)
}

/// The bundle a build stages, from a scripted podman.
fn staged_bundle() -> BTreeMap<String, Vec<u8>> {
    let s = scene();
    let stage = s.data().join("setup/image");
    let hash_arg = format!("SRC_HASH={}", image::source_hash());
    let label = format!("io.podstage.image={IMAGE}");
    let stage_s = stage.to_string_lossy().into_owned();
    around_build(&s.fake);
    s.fake.expect(
        &build_argv(IMAGE_NEXT, &hash_arg, &label, &stage_s),
        ran(0, ""),
    );
    renew::image(&s.ctx, &Lines(Mutex::new(Vec::new()))).unwrap();
    s.fake.finish();
    tree(&stage.join(image::BUNDLE_DIR))
}

#[test]
fn test_bundle_lists_exactly_the_build_inputs() {
    covers!("F-RUN-05", "F-CFG-12");
    let recipe = String::from_utf8(read("containers/session/Containerfile")).unwrap();
    assert_eq!(
        built_packages(&recipe),
        ["podstage-host", "podstage-launcher"]
    );
    let built = built_members(&recipe);
    assert!(built.contains("crates/host"), "{built:?}");

    // Some(bytes): a copy of the checkout's file; None: a stub target.
    let mut want: BTreeMap<String, Option<Vec<u8>>> = BTreeMap::new();
    for file in [
        "Cargo.toml",
        "Cargo.lock",
        "rust-toolchain.toml",
        "tools/fetch_vendor.sh",
        "vendor/pins.toml",
    ] {
        want.insert(file.into(), Some(read(file)));
    }
    for folder in ["vendor/patches", "i18n"] {
        for (rel, bytes) in tree(&repo().join(folder)) {
            want.insert(format!("{folder}/{rel}"), Some(bytes));
        }
    }
    let members = members();
    for member in &members {
        let manifest = format!("{member}/Cargo.toml");
        want.insert(manifest.clone(), Some(read(&manifest)));
        if built.contains(member) {
            for (rel, bytes) in tree(&repo().join(member).join("src")) {
                want.insert(format!("{member}/src/{rel}"), Some(bytes));
            }
            if repo().join(member).join("build.rs").exists() {
                let script = format!("{member}/build.rs");
                want.insert(script.clone(), Some(read(&script)));
            }
        } else {
            for stub in stub_targets(member) {
                want.insert(stub, None);
            }
        }
    }

    // Every file an `include_*` of a built crate reads, as in the checkout:
    // a built crate does not compile without it.
    for member in &built {
        let mut sources: Vec<(String, Vec<u8>)> = tree(&repo().join(member).join("src"))
            .into_iter()
            .map(|(rel, bytes)| (format!("{member}/src/{rel}"), bytes))
            .collect();
        if repo().join(member).join("build.rs").exists() {
            let script = format!("{member}/build.rs");
            sources.push((script.clone(), read(&script)));
        }
        for (file, bytes) in sources {
            let (files, dirs) = includes(member, &file, &String::from_utf8_lossy(&bytes));
            for read_file in files {
                let bytes = read(&read_file);
                want.insert(read_file, Some(bytes));
            }
            for dir in dirs {
                // The recipe folder stays out: the Rust stage creates it
                // empty (`test_bundle_holds_no_recipe_file`).
                if dir == RECIPE_DIR {
                    continue;
                }
                for (rel, bytes) in tree(&repo().join(&dir)) {
                    want.insert(format!("{dir}/{rel}"), Some(bytes));
                }
            }
        }
    }

    let staged = staged_bundle();
    let missing: Vec<&String> = want.keys().filter(|k| !staged.contains_key(*k)).collect();
    let extra: Vec<&String> = staged.keys().filter(|k| !want.contains_key(*k)).collect();
    assert!(missing.is_empty(), "missing from the bundle: {missing:?}");
    assert!(extra.is_empty(), "no build input: {extra:?}");
    for (path, expected) in &want {
        let got = &staged[path];
        match expected {
            Some(bytes) => assert!(got == bytes, "{path} differs from the checkout"),
            // A stub holds no code: the member's sources stay out.
            None => {
                let text = String::from_utf8(got.clone()).unwrap();
                let code: Vec<&str> = text
                    .lines()
                    .filter(|l| !l.trim_start().starts_with("//") && !l.trim().is_empty())
                    .collect();
                assert!(
                    code.is_empty() || code == ["fn main() {}"],
                    "{path} is no stub: {text}"
                );
            }
        }
    }
}

/// The session recipe's folder, embedded by the core.
const RECIPE_DIR: &str = "containers/session";

/// The non-comment lines of the recipe, continuations joined.
pub(super) fn recipe_code() -> Vec<String> {
    let text = String::from_utf8(read("containers/session/Containerfile")).unwrap();
    let mut out = Vec::new();
    let mut line = String::new();
    for raw in text.lines() {
        if raw.trim_start().starts_with('#') {
            continue;
        }
        match raw.strip_suffix('\\') {
            Some(part) => line.push_str(part),
            None => {
                line.push_str(raw);
                out.push(line.split_whitespace().collect::<Vec<_>>().join(" "));
                line.clear();
            }
        }
    }
    out
}

#[test]
fn test_recipe_builds_the_host_from_the_bundle() {
    covers!("F-RUN-05");
    let code = recipe_code();
    let all = code.join("\n");
    let at = |part: &str| {
        all.find(part)
            .unwrap_or_else(|| panic!("no {part:?}:\n{all}"))
    };
    // The bundle is the build context of the Rust stage; the vendored
    // sources come from its pins, the dependencies from its lock.
    let copy = at(&format!("COPY {}/ ", image::BUNDLE_DIR));
    let fetch = at("tools/fetch_vendor.sh --image");
    let build = at("cargo build --locked --release -p podstage-host -p podstage-launcher");
    assert!(copy < fetch && fetch < build, "{all}");
    assert!(all.contains("/usr/local/bin/podstage-host"), "{all}");
    // The podstage surface runs the launcher and its label says it is there
    // (launcher_image).
    assert!(all.contains("/usr/local/bin/podstage-launcher"), "{all}");
    assert!(
        code.contains(&"LABEL io.podstage.launcher=1".to_owned()),
        "{all}"
    );
    // The start gate reads the contract before any container runs.
    let label = format!("LABEL io.podstage.host-contract={CONTRACT}");
    assert!(code.contains(&label), "{all}");
    // ferriscope looks its overlay up by name; under another one the frame
    // rate of Steam's games is missing, silently.
    let probe = "COPY --chmod=755 mangoapp.sh /usr/local/bin/mangoapp";
    assert!(code.contains(&probe.to_owned()), "{all}");
    // A session publishes its own ports: the image exposes none.
    assert!(!code.iter().any(|l| l.starts_with("EXPOSE")), "{all}");
}

/// A game presents through ferriscope's Vulkan layer to the compositor the
/// stream host links. The two speak a private protocol: a layer of another
/// version leaves the games on Xwayland or black, silently. The linked one is
/// the patched tree: with the crate of the registry cargo only warns, and a
/// GTK dialog has no buttons in a session.
#[test]
fn test_recipe_builds_the_vulkan_layer_of_the_linked_compositor() {
    covers!("F-RUN-05");
    let lock = table("Cargo.lock");
    let (linked, sources): (Vec<&str>, Vec<Option<&Value>>) = lock["package"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p["name"].as_str() == Some("ferriscope"))
        .map(|p| (p["version"].as_str().unwrap(), p.get("source")))
        .unzip();
    assert_eq!(sources, [None], "the vendored tree, not the registry's");
    let pins = table("vendor/pins.toml");
    let pinned: Vec<&Value> = pins["pin"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p["name"].as_str() == Some("ferriscope"))
        .collect();
    assert_eq!((linked.len(), pinned.len()), (1, 1));
    assert_eq!(pinned[0]["rev"].as_str(), Some(&*format!("v{}", linked[0])));
    assert_eq!(pinned[0]["image"].as_bool(), Some(true));

    let code = recipe_code();
    let build = code
        .iter()
        .find(|l| l.contains("-p ferriscope-wsi"))
        .expect("the Rust stage builds the layer");
    for part in [
        "cd vendor/src/ferriscope",
        "cargo build --locked --release -p ferriscope-wsi",
        "DESTDIR=/out/wsi tools/install-wsi.sh --prefix /usr",
    ] {
        assert!(build.contains(part), "{part}: {build}");
    }
    let copy = code
        .iter()
        .position(|l| l == "COPY --from=host-bin /out/wsi/usr/ /usr/")
        .expect("the session stage takes the layer");
    let check = &code[copy + 1];
    for path in [
        "/usr/share/vulkan/implicit_layer.d/VkLayer_FERRISCOPE_wsi.x86_64.json",
        "/usr/lib/ferriscope/libferriscope_wsi.so",
    ] {
        assert!(check.contains(path), "{path}: {check}");
    }
}

#[test]
fn test_bundle_holds_no_recipe_file() {
    covers!("F-RUN-05");
    // An edit of the recipe or its scripts must not rerun the image's cargo
    // build: no file of the recipe folder, and no recipe at all, is in what
    // `COPY source/` reads.
    let staged = staged_bundle();
    let names: BTreeSet<String> = tree(&repo().join(RECIPE_DIR)).into_keys().collect();
    assert!(names.contains("entrypoint.sh"), "{names:?}");
    for path in staged.keys() {
        let name = path.rsplit('/').next().unwrap();
        assert!(!path.starts_with("containers/"), "{path}");
        assert!(!names.contains(name), "{path}");
        assert!(!name.starts_with("Containerfile"), "{path}");
    }
    // Every COPY of the Rust stage reads the bundle; the stage creates the
    // folder the core embeds before its build.
    let code = recipe_code();
    let stage: Vec<&String> = code
        .iter()
        .skip_while(|l| !l.ends_with(" AS host-source"))
        .skip(1)
        .take_while(|l| !l.starts_with("FROM "))
        .collect();
    let copies: Vec<&&String> = stage.iter().filter(|l| l.starts_with("COPY ")).collect();
    assert!(!copies.is_empty(), "{stage:?}");
    for copy in copies {
        let from = copy.split_whitespace().nth(1).unwrap();
        assert!(
            from.starts_with(&format!("{}/", image::BUNDLE_DIR)),
            "{copy}"
        );
    }
    let build = stage
        .iter()
        .find(|l| l.contains("cargo build"))
        .expect("the Rust stage builds");
    let mkdir = build
        .find(&format!("mkdir -p {RECIPE_DIR} "))
        .unwrap_or_else(|| panic!("no mkdir of {RECIPE_DIR}: {build}"));
    assert!(mkdir < build.find("cargo build").unwrap(), "{build}");
}
