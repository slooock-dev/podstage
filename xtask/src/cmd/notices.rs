//! `cargo xtask notices --target T --package P... --out FILE [--std FILE]
//! [--manifest-path FILE]`: the third-party notice of the Rust crates a
//! shipped binary links.
//!
//! The crates come from `cargo tree` (normal dependencies of each package
//! with the features it builds with), their folders from `cargo metadata`;
//! each crate's name, version, licence and its own licence and copyright
//! files follow. A crate without such a file is listed with its authors.
//! Workspace members are podstage itself and are left out. `--manifest-path`
//! names another workspace, a vendored one: its members are listed too.
//! `--std` copies the copyright report of the Rust standard library, which
//! every binary links too.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

/// The permission text of a crate that names MIT and ships no file.
const MIT: &str = "\
Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the \"Software\"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED \"AS IS\", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
";

/// File names that carry a licence or a copyright, lower case prefixes.
const NOTICE_FILES: &[&str] = &[
    "license",
    "licence",
    "copying",
    "copyright",
    "notice",
    "unlicense",
];

struct Args {
    target: String,
    packages: Vec<String>,
    out: PathBuf,
    std: Option<PathBuf>,
    manifest: Option<String>,
}

fn parse(args: &[String]) -> Result<Args, String> {
    let (mut target, mut packages, mut out, mut std) = (None, Vec::new(), None, None);
    let mut manifest = None;
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        let mut value = || it.next().cloned().ok_or(format!("{arg} needs a value"));
        match arg.as_str() {
            "--target" => target = Some(value()?),
            "--package" => packages.push(value()?),
            "--out" => out = Some(PathBuf::from(value()?)),
            "--std" => std = Some(PathBuf::from(value()?)),
            "--manifest-path" => manifest = Some(value()?),
            other => return Err(format!("unknown option {other}")),
        }
    }
    if packages.is_empty() {
        return Err("no --package".to_owned());
    }
    Ok(Args {
        target: target.ok_or("no --target")?,
        packages,
        out: out.ok_or("no --out")?,
        std,
        manifest,
    })
}

fn output(program: &str, args: &[&str]) -> Result<String, String> {
    let out = Command::new(program)
        .args(args)
        .output()
        .map_err(|e| format!("{program}: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "{program} {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    String::from_utf8(out.stdout).map_err(|e| format!("{program}: {e}"))
}

/// `(name, version)` of every crate `package` links; `workspace` is what
/// names cargo another workspace than this one.
fn linked(
    cargo: &str,
    target: &str,
    package: &str,
    workspace: &[&str],
) -> Result<BTreeSet<(String, String)>, String> {
    let mut args = vec![
        "tree", "--locked", "-e", "normal", "--target", target, "--prefix", "none", "--format",
        "{p}", "-p", package,
    ];
    args.extend(workspace);
    let tree = output(cargo, &args)?;
    Ok(tree
        .lines()
        // A procedural macro runs in the compiler and is not linked.
        .filter(|l| !l.contains("(proc-macro)"))
        .filter_map(|l| {
            let mut words = l.split_whitespace();
            let name = words.next()?;
            let version = words.next()?.strip_prefix('v')?;
            Some((name.to_owned(), version.to_owned()))
        })
        .collect())
}

/// The licence and copyright files of the crate in `dir`, with those of its
/// folders of such a name, sorted.
fn notice_files(dir: &Path, named: Option<&str>) -> Result<Vec<PathBuf>, String> {
    let is_notice = |name: &str| {
        let name = name.to_ascii_lowercase();
        NOTICE_FILES.iter().any(|p| name.starts_with(p))
    };
    let entries = |d: &Path| -> Result<Vec<PathBuf>, String> {
        fs::read_dir(d)
            .and_then(|it| it.map(|e| e.map(|e| e.path())).collect())
            .map_err(|e| format!("{}: {e}", d.display()))
    };
    let mut files = BTreeSet::new();
    for path in entries(dir)? {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        if !is_notice(name) {
            continue;
        }
        if path.is_dir() {
            files.extend(entries(&path)?.into_iter().filter(|p| p.is_file()));
        } else {
            files.insert(path);
        }
    }
    if let Some(named) = named {
        let path = dir.join(named);
        if path.is_file() {
            files.insert(path);
        }
    }
    Ok(files.into_iter().collect())
}

/// One crate's entry.
fn entry(package: &Value) -> Result<String, String> {
    let text = |key: &str| package.get(key).and_then(Value::as_str);
    let name = text("name").ok_or("a package without a name")?;
    let version = text("version").unwrap_or_default();
    let manifest = text("manifest_path").ok_or(format!("{name}: no manifest_path"))?;
    let dir = Path::new(manifest)
        .parent()
        .ok_or(format!("{name}: no folder"))?;
    let mut out = format!(
        "{}\n{name} {version}\nLicense: {}\n",
        "=".repeat(72),
        text("license").unwrap_or("see the files below")
    );
    let files = notice_files(dir, text("license_file"))?;
    if files.is_empty() {
        let authors: Vec<&str> = package
            .get("authors")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        out.push_str(&format!(
            "The package ships no license file. Authors: {}\n",
            if authors.is_empty() {
                "not named".to_owned()
            } else {
                authors.join(", ")
            }
        ));
        if text("license").is_some_and(|l| l.contains("MIT")) {
            out.push_str(&format!("\n--- MIT ---\n{MIT}"));
        }
    }
    for file in files {
        let bytes = fs::read(&file).map_err(|e| format!("{}: {e}", file.display()))?;
        let shown = file.strip_prefix(dir).unwrap_or(&file);
        out.push_str(&format!(
            "\n--- {} ---\n{}\n",
            shown.display(),
            String::from_utf8_lossy(&bytes).trim_end()
        ));
    }
    Ok(out)
}

/// The notice of `packages` built for `target`, members of the workspace of
/// `manifest` or of this one.
fn render(target: &str, packages: &[String], manifest: Option<&str>) -> Result<String, String> {
    let workspace: Vec<&str> = manifest
        .into_iter()
        .flat_map(|path| ["--manifest-path", path])
        .collect();
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned());
    let mut wanted = BTreeSet::new();
    for package in packages {
        wanted.extend(linked(&cargo, target, package, &workspace)?);
    }
    let mut args = vec![
        "metadata",
        "--locked",
        "--format-version",
        "1",
        "--filter-platform",
        target,
    ];
    args.extend(&workspace);
    let meta = output(&cargo, &args)?;
    let meta: Value = serde_json::from_str(&meta).map_err(|e| format!("cargo metadata: {e}"))?;
    let list = |key: &str| {
        meta.get(key)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };
    let own: BTreeSet<String> = list("workspace_members")
        .iter()
        .filter_map(Value::as_str)
        .filter(|_| manifest.is_none())
        .map(str::to_owned)
        .collect();
    let mut entries = BTreeMap::new();
    for package in list("packages") {
        let text = |key: &str| package.get(key).and_then(Value::as_str).unwrap_or_default();
        let id = (text("name").to_owned(), text("version").to_owned());
        if !own.contains(text("id")) && wanted.contains(&id) {
            entries.insert(id, entry(&package)?);
        }
    }
    let mut out = format!(
        "Rust crates linked into {} ({target}), each with its license and\ncopyright files.\n",
        packages.join(", ")
    );
    for text in entries.values() {
        out.push_str(text);
    }
    Ok(out)
}

/// The copyright report of the standard library, from the toolchain.
fn copy_std(to: &Path) -> Result<(), String> {
    let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".to_owned());
    let sysroot = output(&rustc, &["--print", "sysroot"])?;
    let from = Path::new(sysroot.trim()).join("share/doc/rust/COPYRIGHT-library.html");
    fs::copy(&from, to)
        .map(drop)
        .map_err(|e| format!("{}: {e}", from.display()))
}

/// `cargo xtask notices`.
pub fn run(args: &[String]) -> Result<(), String> {
    let args = parse(args)?;
    let text = render(&args.target, &args.packages, args.manifest.as_deref())?;
    let write = |path: &Path, text: &str| {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        fs::write(path, text).map_err(|e| format!("{}: {e}", path.display()))
    };
    write(&args.out, &text)?;
    if let Some(std) = &args.std {
        copy_std(std)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use podstage_testkit::covers;

    use super::*;

    #[test]
    fn test_notices_hold_every_linked_crate_and_its_license() {
        covers!("F-PKG-04");
        let target = "x86_64-unknown-linux-gnu";
        let text = render(target, &["podstage-play".to_owned()], None).unwrap();
        for part in [
            "\nsdl3 ",
            "\nsdl3-sys ",
            "\nserde ",
            "\npng ",
            "\n--- LICENSE",
        ] {
            assert!(text.contains(part), "{part:?}");
        }
        // Workspace members and procedural macros are not listed.
        assert!(!text.contains("\npodstage-sdlui "), "{text:.400}");
        assert!(!text.contains("\nserde_derive "));
        let remote = render(target, &["podstage-remote".to_owned()], None).unwrap();
        assert!(
            remote.contains("\nrustls ") || remote.contains("\nregex "),
            "core deps"
        );
    }

    /// The session image's files: the stream host links the vendored stream
    /// library, the Vulkan layer comes from a workspace of its own whose
    /// members are third-party code.
    #[test]
    fn test_notices_cover_the_files_of_the_session_image() {
        covers!("F-PKG-03", "F-RUN-05");
        let target = "x86_64-unknown-linux-gnu";
        let packages = ["podstage-host".to_owned(), "podstage-launcher".to_owned()];
        let text = render(target, &packages, None).unwrap();
        for part in ["\ntokio-enet ", "\naws-lc-sys ", "\nsdl3-ttf-sys "] {
            assert!(text.contains(part), "{part:?}");
        }
        assert!(!text.contains("\npodstage-core "));
        let manifest = "../vendor/src/ferriscope/Cargo.toml";
        let text = render(target, &["ferriscope-wsi".to_owned()], Some(manifest)).unwrap();
        assert!(text.contains("\nferriscope-wsi "), "{text:.400}");
        assert!(!text.contains("\npodstage-"), "{text:.400}");
    }

    #[test]
    fn test_license_files_are_found_by_name_and_folder() {
        covers!("F-PKG-04");
        let dir = tempfile::tempdir().unwrap();
        for name in ["LICENSE-MIT", "Copyright", "NOTICE.md", "README.md"] {
            fs::write(dir.path().join(name), "x").unwrap();
        }
        fs::create_dir(dir.path().join("licenses")).unwrap();
        fs::write(dir.path().join("licenses/inner.txt"), "x").unwrap();
        fs::write(dir.path().join("other.txt"), "x").unwrap();
        let files = notice_files(dir.path(), Some("other.txt")).unwrap();
        let names: Vec<_> = files
            .iter()
            .map(|f| f.strip_prefix(dir.path()).unwrap().to_str().unwrap())
            .collect();
        assert_eq!(
            names,
            [
                "Copyright",
                "LICENSE-MIT",
                "NOTICE.md",
                "licenses/inner.txt",
                "other.txt"
            ]
        );
    }
}
