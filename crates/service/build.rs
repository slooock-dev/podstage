//! Embeds the web folder: one `include_bytes!` per file that
//! `static_files::walk` keeps, written to `$OUT_DIR/web_files.rs`.
//!
//! `rerun-if-changed` on the folder makes cargo rescan it, so an added,
//! changed or removed file rebuilds the list; without it a binary keeps
//! serving the old set of files, silently. `OUT_DIR` is the one variable
//! read: cargo names the folder a build script writes to only there.

#[path = "src/static_files/walk.rs"]
mod walk;

use std::error::Error;
use std::fs;
use std::path::PathBuf;

fn main() -> Result<(), Box<dyn Error>> {
    let web = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../web");
    println!("cargo::rerun-if-changed=../../web");
    let mut code = String::from("&[\n");
    for (name, path) in walk::files(&web)? {
        let path = path.canonicalize()?;
        let path = path.to_str().ok_or("a web file path that is no UTF-8")?;
        code.push_str(&format!(
            "    ({name:?}, include_bytes!({path:?}) as &[u8]),\n"
        ));
    }
    code.push_str("]\n");
    let out = PathBuf::from(std::env::var("OUT_DIR")?);
    fs::write(out.join("web_files.rs"), code)?;
    Ok(())
}
