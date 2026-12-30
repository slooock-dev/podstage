//! Files a test plants: plain files, executable stand-ins, and folders a
//! test closes (the last two are the helpers whose naive form fails some
//! runs only).

use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use podstage_core::sys::spawn_own;

use crate::{fail, must};

/// Writes `bytes` to `path`, creating the parent folders.
pub fn put(path: impl AsRef<Path>, bytes: impl AsRef<[u8]>) {
    let path = path.as_ref();
    if let Some(dir) = path.parent() {
        must(fs::create_dir_all(dir), format!("create {}", dir.display()));
    }
    must(fs::write(path, bytes), format!("write {}", path.display()));
}

/// Writes `body` to `path` with mode 0755, creating the parent folders. A
/// child process writes it: a write descriptor of this process is
/// inherited by every child another test thread forks at that moment, and
/// keeps the file's write count up until that child's exec. Running the
/// file meanwhile fails with "Text file busy" (ETXTBSY), which a runner
/// reads as a missing program. A rename does not help: the count belongs
/// to the file, not to its name.
pub fn script(path: &Path, body: impl AsRef<[u8]>) {
    if let Some(dir) = path.parent() {
        must(fs::create_dir_all(dir), format!("create {}", dir.display()));
    }
    // `spawn_own`: a flow of this process may reap ended children, and
    // would take the status of a plain one.
    let (mut child, _own) = must(
        spawn_own(
            Command::new("/bin/sh")
                .args(["-c", "cat >\"$0\" && chmod 755 \"$0\""])
                .arg(path)
                .stdin(Stdio::piped()),
        ),
        "start /bin/sh",
    );
    let mut stdin = child.stdin.take().unwrap_or_else(|| fail("no stdin"));
    must(
        stdin.write_all(body.as_ref()),
        format!("write {}", path.display()),
    );
    drop(stdin);
    let status = must(child.wait(), "wait for /bin/sh");
    if !status.success() {
        fail(format!("cannot write {}: {status}", path.display()));
    }
}

/// A folder set to a mode of the test (a closed one, 0500 or 0000): the
/// mode it had is set back on drop, also when the test fails while it is
/// closed. Without it a failed assertion leaves the folder closed, the
/// temporary folder around it cannot be removed and lies in the target
/// folder's `tmp` (under tools/gate.sh on the shared volume) until a person
/// opens it.
#[must_use = "the mode is set back when this drops"]
pub struct Chmod {
    path: PathBuf,
    mode: u32,
}

impl Chmod {
    /// Sets `path` to `mode`.
    pub fn set(path: &Path, mode: u32) -> Chmod {
        let was = must(fs::metadata(path), format!("stat {}", path.display()))
            .permissions()
            .mode()
            & 0o7777;
        must(
            fs::set_permissions(path, fs::Permissions::from_mode(mode)),
            format!("chmod {}", path.display()),
        );
        Chmod {
            path: path.to_path_buf(),
            mode: was,
        }
    }
}

impl Drop for Chmod {
    fn drop(&mut self) {
        let _ = fs::set_permissions(&self.path, fs::Permissions::from_mode(self.mode));
    }
}
