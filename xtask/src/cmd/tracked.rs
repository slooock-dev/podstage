//! The file list of git, shared by the checks that walk the tree.

use std::path::Path;
use std::process::Command;

/// The files git tracks below `root`, as git prints them; with `others`,
/// also the untracked files git does not ignore.
pub fn files(root: &Path, others: bool) -> Result<Vec<String>, String> {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(root).args(["ls-files", "-z", "--cached"]);
    if others {
        cmd.args(["--others", "--exclude-standard"]);
    }
    let out = cmd.output().map_err(|e| format!("cannot start git: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git ls-files failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(out
        .stdout
        .split(|b| *b == 0)
        .filter(|p| !p.is_empty())
        .map(|p| String::from_utf8_lossy(p).into_owned())
        .collect())
}
