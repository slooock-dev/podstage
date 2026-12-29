//! The one gate every write of the testkit passes: a name that can climb
//! out of the world, and a path that leaves it, fail the test before
//! anything is written. Without it a fixture name such as an absolute path
//! would write into the developer's real home.

use std::fs;
use std::path::{Component, Path, PathBuf};

use crate::{fail, must};

/// `name` as one normal path component: not empty, no `/`, no NUL, not `.`
/// or `..`. `kind` names what it is called in the failure.
pub(crate) fn component<'a>(kind: &str, name: &'a str) -> &'a str {
    if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\0']) {
        fail(format!(
            "{kind} {name:?} is no single path component; fixture names stay inside the world"
        ));
    }
    name
}

/// File writes below one root.
#[derive(Clone)]
pub(crate) struct Jail {
    root: PathBuf,
}

impl Jail {
    /// `root` must already exist; it is resolved once.
    pub(crate) fn new(root: &Path) -> Jail {
        Jail {
            root: must(root.canonicalize(), format!("resolve {}", root.display())),
        }
    }

    /// Fails the test unless `path` is absolute, has no `..` component and,
    /// with its longest existing part resolved (links followed), lies under
    /// the root. A link inside the root that points outside is refused.
    pub(crate) fn check(&self, path: &Path) {
        let refuse = |why: &str| -> ! {
            fail(format!(
                "{} {why}: the testkit writes only below {}",
                path.display(),
                self.root.display()
            ))
        };
        if !path.is_absolute() {
            refuse("is not absolute");
        }
        if path.components().any(|c| c == Component::ParentDir) {
            refuse("has a `..` component");
        }
        let Some(existing) = path.ancestors().find(|a| fs::symlink_metadata(a).is_ok()) else {
            refuse("has no existing parent");
        };
        match existing.canonicalize() {
            Ok(real) if real.starts_with(&self.root) => {}
            Ok(_) => refuse("resolves outside the root"),
            Err(_) => refuse("cannot be resolved (a link that leads nowhere)"),
        }
    }

    pub(crate) fn create_dir_all(&self, dir: &Path) {
        self.check(dir);
        must(fs::create_dir_all(dir), format!("create {}", dir.display()));
    }

    /// Writes `content`, creating the parent folders.
    pub(crate) fn write(&self, file: &Path, content: &str) {
        self.check(file);
        if let Some(dir) = file.parent() {
            self.create_dir_all(dir);
        }
        must(
            fs::write(file, content),
            format!("write {}", file.display()),
        );
    }
}
