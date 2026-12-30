//! The folder walk of the checks that read a subtree. The checks run on
//! scratch trees in their tests, so they walk the folder, not git's list.
//! Each check names what it leaves out ([`Skip`]): a folder left out is
//! code its check passes without reading, silently.

use std::fs;
use std::path::{Path, PathBuf};

/// What a walk leaves out.
#[derive(Debug, Clone, Copy)]
pub struct Skip {
    /// Folder names not entered, at any depth.
    pub names: &'static [&'static str],
    /// Folders whose name starts with `.`.
    pub hidden: bool,
    /// Symlinked folders; without this they are entered.
    pub linked_folders: bool,
    /// Symlinked files.
    pub linked_files: bool,
}

impl Skip {
    /// Every folder, symlinked ones entered, and every file.
    pub const NOTHING: Skip = Skip {
        names: &[],
        hidden: false,
        linked_folders: false,
        linked_files: false,
    };
}

/// The files below `dir` with one of the extensions `exts`, sorted; none
/// for a missing `dir`. What `skip` names is left out. A folder or entry
/// that cannot be read is an error: a walk that skipped it would let its
/// check pass on less code, silently.
pub fn files(dir: &Path, exts: &[&str], skip: Skip) -> Result<Vec<PathBuf>, String> {
    let mut out = Vec::new();
    if !dir.is_dir() {
        return Ok(out);
    }
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let list = |e: std::io::Error| format!("cannot list {}: {e}", d.display());
        for entry in fs::read_dir(&d).map_err(list)? {
            let entry = entry.map_err(list)?;
            let path = entry.path();
            let kind = entry
                .file_type()
                .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
            let linked = kind.is_symlink();
            if kind.is_dir() || (linked && path.is_dir()) {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                let left = (linked && skip.linked_folders)
                    || (skip.hidden && name.starts_with('.'))
                    || skip.names.contains(&name.as_ref());
                if !left {
                    stack.push(path);
                }
            } else if !(linked && skip.linked_files)
                && path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| exts.contains(&e))
            {
                out.push(path);
            }
        }
    }
    out.sort();
    Ok(out)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;
    use crate::cmd::tree::Root;

    /// A tree with a file in each kind of folder a [`Skip`] names, a
    /// symlinked folder and a symlinked file; what `skip` lets through,
    /// relative to the root.
    fn walked(skip: Skip) -> Vec<String> {
        let root = Root::new("walk");
        for rel in [
            "a.rs",
            "b.txt",
            "target/c.rs",
            "deep/node_modules/d.rs",
            ".hidden/e.rs",
            "elsewhere/f.rs",
        ] {
            root.put(rel, "");
        }
        std::os::unix::fs::symlink(root.join("elsewhere"), root.join("linked")).unwrap();
        std::os::unix::fs::symlink(root.join("a.rs"), root.join("g.rs")).unwrap();
        files(&root, &["rs"], skip)
            .unwrap()
            .iter()
            .map(|p| p.strip_prefix(&*root).unwrap().display().to_string())
            .collect()
    }

    #[test]
    fn test_the_walk_leaves_out_what_its_skip_names_and_nothing_else() {
        let all = [
            ".hidden/e.rs",
            "a.rs",
            "deep/node_modules/d.rs",
            "elsewhere/f.rs",
            "g.rs",
            "linked/f.rs",
            "target/c.rs",
        ];
        assert_eq!(walked(Skip::NOTHING), all);
        let without = |left: &[&str]| -> Vec<&str> {
            all.iter().copied().filter(|r| !left.contains(r)).collect()
        };
        let names = Skip {
            names: &["target", "node_modules"],
            ..Skip::NOTHING
        };
        assert_eq!(
            walked(names),
            without(&["target/c.rs", "deep/node_modules/d.rs"])
        );
        let hidden = Skip {
            hidden: true,
            ..Skip::NOTHING
        };
        assert_eq!(walked(hidden), without(&[".hidden/e.rs"]));
        let folders = Skip {
            linked_folders: true,
            ..Skip::NOTHING
        };
        assert_eq!(walked(folders), without(&["linked/f.rs"]));
        let links = Skip {
            linked_folders: true,
            linked_files: true,
            ..Skip::NOTHING
        };
        assert_eq!(walked(links), without(&["linked/f.rs", "g.rs"]));
        let root = Root::new("walk-missing");
        assert_eq!(
            files(&root.join("missing"), &["rs"], Skip::NOTHING).unwrap(),
            Vec::<PathBuf>::new()
        );
    }

    #[test]
    fn test_a_folder_that_cannot_be_listed_fails_the_walk() {
        let root = Root::new("walk-locked");
        root.put("locked/a.rs", "");
        let locked = root.join("locked");
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
        let listed = fs::read_dir(&locked).is_ok();
        let result = files(&root, &["rs"], Skip::NOTHING);
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
        if listed {
            // Root lists every folder whatever its mode.
            return;
        }
        let err = result.unwrap_err();
        assert!(
            err.starts_with("cannot list ") && err.contains("locked"),
            "{err}"
        );
    }
}
