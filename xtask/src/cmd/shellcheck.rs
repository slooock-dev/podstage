use std::path::{Path, PathBuf};
use std::process::Command;

/// The folders whose `*.sh` files are linted: the session image's scripts,
/// those of the session LAN, and the tools the gate, the image and the
/// packages run.
const SCRIPT_DIRS: &[&str] = &["containers/session", "crates/core/assets/lan", "tools"];

/// Scripts without the `.sh` suffix or outside those folders: the
/// AppImage's entry and the client's launcher script.
const SCRIPTS: &[&str] = &["packaging/AppRun", "crates/remote/assets/launch.sh"];

/// shellcheck on every script of [`SCRIPT_DIRS`] and [`SCRIPTS`]. A named
/// script that is missing fails: a moved file would leave the lint
/// silently.
pub fn run() -> Result<(), String> {
    let files = scripts(Path::new("."))?;
    let status = Command::new("shellcheck")
        .args(&files)
        .status()
        .map_err(|e| format!("cannot start shellcheck: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("shellcheck exited with {status}"))
    }
}

/// The scripts below `root`, sorted.
fn scripts(root: &Path) -> Result<Vec<PathBuf>, String> {
    let mut files = Vec::new();
    for dir in SCRIPT_DIRS {
        let rd = std::fs::read_dir(root.join(dir)).map_err(|e| format!("{dir}: {e}"))?;
        files.extend(
            rd.filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.extension().is_some_and(|x| x == "sh")),
        );
    }
    for script in SCRIPTS {
        let path = root.join(script);
        if !path.is_file() {
            return Err(format!("{script} is missing"));
        }
        files.push(path);
    }
    files.sort();
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_shellcheck_covers_the_tools_and_the_package_scripts() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let files = scripts(&root).unwrap();
        let has = |rel: &str| files.contains(&root.join(rel));
        assert!(has("containers/session/entrypoint.sh"));
        assert!(has("crates/core/assets/lan/nic.sh"));
        assert!(has("tools/fetch_vendor.sh"));
        assert!(has("tools/gate.sh"));
        assert!(has("tools/build_play.sh"));
        assert!(has("packaging/AppRun"));
        assert!(has("crates/remote/assets/launch.sh"));
    }
}
