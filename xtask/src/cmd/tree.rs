//! A repository root in the temp dir for the checks' tests.

use std::fs;
use std::ops::Deref;
use std::path::Path;

use tempfile::TempDir;

/// A new empty folder named after `name`, removed on drop. Derefs to its
/// path.
pub struct Root(TempDir);

impl Root {
    pub fn new(name: &str) -> Root {
        let dir = tempfile::Builder::new()
            .prefix(&format!("podstage-{name}-"))
            .tempdir()
            .unwrap();
        Root(dir)
    }

    /// Writes `text` to `rel` below the root, its folders made.
    pub fn put(&self, rel: &str, text: &str) {
        let path = self.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
}

impl Deref for Root {
    type Target = Path;

    fn deref(&self) -> &Path {
        self.0.path()
    }
}
