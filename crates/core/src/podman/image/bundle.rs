//! The source bundle the session image's Rust stage compiles (plan
//! decision 11): the workspace manifests and lock, the toolchain file, the
//! sources of the crates the image builds (`podstage-host` and
//! `podstage-launcher` with their path dependencies `podstage-core`,
//! `podstage-proto` and `podstage-sdlui`) with every file their
//! `include_*` reads, and the vendoring pins, patches and script. The build
//! stages it below [`super::BUNDLE_DIR`]; the recipe copies it into its Rust
//! stage, which runs `tools/fetch_vendor.sh --image` and `cargo build
//! --locked`.
//!
//! No file of the session recipe is in the bundle: an edit of the
//! entrypoint, the healthcheck or the recipe must not rerun that cargo
//! build. The core's `include_dir!` of the recipe folder reads an empty
//! folder the stage creates; the core in the image never stages an image.
//!
//! `--locked` resolves the whole workspace, so every member's manifest is
//! in the bundle. A member the image does not build gets stub targets in
//! place of its sources: an empty library root and an empty `fn main` at
//! each target path and build script its manifest names. A manifest or a
//! named target missing makes cargo refuse to load the workspace, and the
//! image build fails.
//!
//! Everything is embedded at compile time, so the bundle is the binary's
//! own; the folders go through [`super::walk`], which leaves editor and
//! patch leftovers out. `build.rs` reruns the crate when a file is added to
//! or removed from an embedded folder; without that a binary keeps
//! bundling the old set of files, silently.

use std::path::PathBuf;

use include_dir::{Dir, include_dir};
use toml::{Table, Value};

/// A file of the checkout, embedded under its path from the repository.
macro_rules! checkout_file {
    ($path:literal) => {
        (
            $path,
            include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../", $path)) as &[u8],
        )
    };
}

/// A member the image does not build: its manifest, for the stubs.
macro_rules! member {
    ($dir:literal) => {
        (
            $dir,
            include_bytes!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../",
                $dir,
                "/Cargo.toml"
            )) as &[u8],
        )
    };
}

static CORE_SRC: Dir<'static> = include_dir!("$CARGO_MANIFEST_DIR/src");
static CORE_LAN: Dir<'static> = include_dir!("$CARGO_MANIFEST_DIR/assets/lan");
static HOST_SRC: Dir<'static> = include_dir!("$CARGO_MANIFEST_DIR/../host/src");
static PROTO_SRC: Dir<'static> = include_dir!("$CARGO_MANIFEST_DIR/../proto/src");
static SDLUI_SRC: Dir<'static> = include_dir!("$CARGO_MANIFEST_DIR/../sdlui/src");
static SDLUI_ASSETS: Dir<'static> = include_dir!("$CARGO_MANIFEST_DIR/../sdlui/assets");
static LAUNCHER_SRC: Dir<'static> = include_dir!("$CARGO_MANIFEST_DIR/../launcher/src");
static PATCHES: Dir<'static> = include_dir!("$CARGO_MANIFEST_DIR/../../vendor/patches");
static CATALOG: Dir<'static> = include_dir!("$CARGO_MANIFEST_DIR/../../i18n");

/// Folders in the bundle whole: the sources of the crates the image
/// builds, the patch series, and the catalog a built crate reads. A crate
/// added to the image build comes here with its sources and every file an
/// `include_*` of it reads, and leaves [`STUBBED`]. Every change of a file
/// here marks the image stale.
const FOLDERS: &[(&str, &Dir<'static>)] = &[
    ("crates/core/src", &CORE_SRC),
    ("crates/core/assets/lan", &CORE_LAN),
    ("crates/host/src", &HOST_SRC),
    ("crates/proto/src", &PROTO_SRC),
    ("crates/sdlui/src", &SDLUI_SRC),
    ("crates/sdlui/assets", &SDLUI_ASSETS),
    ("crates/launcher/src", &LAUNCHER_SRC),
    ("vendor/patches", &PATCHES),
    ("i18n", &CATALOG),
];

/// Single files in the bundle as they are in the checkout.
const FILES: &[(&str, &[u8])] = &[
    checkout_file!("Cargo.toml"),
    checkout_file!("Cargo.lock"),
    checkout_file!("rust-toolchain.toml"),
    checkout_file!("tools/fetch_vendor.sh"),
    checkout_file!("vendor/pins.toml"),
    checkout_file!("crates/core/Cargo.toml"),
    checkout_file!("crates/core/build.rs"),
    checkout_file!("crates/host/Cargo.toml"),
    checkout_file!("crates/proto/Cargo.toml"),
    checkout_file!("crates/sdlui/Cargo.toml"),
    checkout_file!("crates/launcher/Cargo.toml"),
    checkout_file!("packaging/podstage.svg"),
    checkout_file!("packaging/podstage-symbolic.svg"),
    checkout_file!("packaging/podstage-badged-symbolic.svg"),
];

/// The workspace members the image does not build. Their manifests go into
/// the bundle as they are, their targets as stubs.
const STUBBED: &[(&str, &[u8])] = &[
    member!("crates/service"),
    member!("crates/cli"),
    member!("crates/client"),
    member!("crates/testkit"),
    member!("crates/play"),
    member!("crates/remote"),
    member!("xtask"),
];

/// A stub library root: no item, so nothing of it compiles into a build.
const LIB_STUB: &[u8] = b"//! Stub: the session image does not build this crate.\n";

/// A stub binary, test, bench, example or build script.
const MAIN_STUB: &[u8] = b"//! Stub: the session image does not build this crate.\nfn main() {}\n";

/// Every file of the bundle as (path relative to the bundle folder, bytes),
/// unsorted.
pub(super) fn files() -> Vec<(PathBuf, &'static [u8])> {
    let mut out: Vec<(PathBuf, &'static [u8])> = FILES
        .iter()
        .map(|(path, bytes)| (PathBuf::from(path), *bytes))
        .collect();
    for (base, dir) in FOLDERS {
        out.extend(
            super::walk(dir)
                .into_iter()
                .map(|(path, bytes)| (PathBuf::from(base).join(path), bytes)),
        );
    }
    for (member, manifest) in STUBBED {
        out.push((PathBuf::from(member).join("Cargo.toml"), *manifest));
        out.extend(
            stub_targets(manifest)
                .into_iter()
                .map(|(path, bytes)| (PathBuf::from(member).join(path), bytes)),
        );
    }
    out
}

/// The stub targets of a member, relative to its folder: the library root
/// (`[lib] path`, else `src/lib.rs`), every path a `[[bin]]`, `[[test]]`,
/// `[[bench]]` or `[[example]]` names (one without a path at cargo's
/// default place for its name), and a `build` script the package names. A
/// manifest that does not parse gets the library root only; the tests read
/// every member's manifest, so that never ships.
fn stub_targets(manifest: &[u8]) -> Vec<(String, &'static [u8])> {
    let parsed: Option<Table> = std::str::from_utf8(manifest)
        .ok()
        .and_then(|text| text.parse().ok());
    let Some(manifest) = parsed else {
        return vec![("src/lib.rs".to_owned(), LIB_STUB)];
    };
    let text = |v: Option<&Value>| v.and_then(Value::as_str).map(str::to_owned);
    let lib = text(manifest.get("lib").and_then(|l| l.get("path")));
    let mut out = vec![(lib.unwrap_or_else(|| "src/lib.rs".to_owned()), LIB_STUB)];
    for (kind, dir) in [
        ("bin", "src/bin"),
        ("test", "tests"),
        ("bench", "benches"),
        ("example", "examples"),
    ] {
        let targets = manifest.get(kind).and_then(Value::as_array);
        for target in targets.into_iter().flatten() {
            let path = text(target.get("path"))
                .or_else(|| text(target.get("name")).map(|name| format!("{dir}/{name}.rs")));
            out.extend(path.map(|p| (p, MAIN_STUB)));
        }
    }
    let build = manifest.get("package").and_then(|p| p.get("build"));
    out.extend(text(build).map(|p| (p, MAIN_STUB)));
    out.sort();
    out.dedup_by(|a, b| a.0 == b.0);
    out
}
