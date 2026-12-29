//! Rebuilds the crate when a file is added to or removed from a folder the
//! session image embeds: its recipe and the folders of its source bundle
//! (`podman/image/bundle.rs`). `include_dir!` reads each file through
//! `include_bytes!`, which tracks a changed file but not a new or deleted
//! one: without these lines a binary keeps staging and hashing the old set
//! of files, silently.

fn main() {
    for dir in [
        "src",
        "../../containers/session",
        "../host/src",
        "../proto/src",
        "../sdlui/src",
        "../sdlui/assets",
        "../launcher/src",
        "../../vendor/patches",
        "../../i18n",
    ] {
        println!("cargo::rerun-if-changed={dir}");
    }
}
