//! The unix socket: bound under the instance's socket lock, a stale file
//! of a dead service replaced, and removed at the stop only while it is
//! still the file this service bound.

use std::fs;
use std::io;
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener as StdUnixListener, UnixStream as StdUnixStream};
use std::path::Path;

use podstage_core::error::{Error, Result};
use podstage_core::locks;
use podstage_proto::Code;

use super::SOCKET_LOCK_WAIT;

/// Binds the API socket. Refuses `busy`, naming the socket, while another
/// service answers on it; replaces a socket nobody answers on; refuses a
/// file there that is no socket, which it never removes.
pub(super) fn bind_socket(path: &Path) -> Result<(StdUnixListener, (u64, u64))> {
    let dir = path
        .parent()
        .ok_or_else(|| Error::new(Code::Internal, "the socket path has no folder"))?;
    fs::create_dir_all(dir).map_err(|e| Error::io("create", dir, &e))?;
    let mode = fs::metadata(dir)
        .map_err(|e| Error::io("read", dir, &e))?
        .permissions()
        .mode();
    if mode & 0o077 != 0 {
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
            .map_err(|e| Error::io("restrict", dir, &e))?;
    }
    let _lock = locks::file_lock(&dir.join("api.sock.lock"), SOCKET_LOCK_WAIT)?;
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_socket() => match StdUnixStream::connect(path) {
            Ok(_) => {
                return Err(Error::new(
                    Code::Busy,
                    format!("another podstage serve answers on {}", path.display()),
                ));
            }
            Err(e) if e.kind() == io::ErrorKind::ConnectionRefused => {
                fs::remove_file(path)
                    .map_err(|e| Error::io("remove the stale socket", path, &e))?;
                log::info!("replaced the stale socket {}", path.display());
            }
            Err(e) => return Err(Error::io("probe", path, &e)),
        },
        Ok(_) => {
            return Err(Error::new(
                Code::Internal,
                format!("{} exists and is no socket", path.display()),
            ));
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(Error::io("read", path, &e)),
    }
    let listener = StdUnixListener::bind(path).map_err(|e| Error::io("listen on", path, &e))?;
    // The folder is 0700: nobody else reaches the socket before this.
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))
        .map_err(|e| Error::io("restrict", path, &e))?;
    let meta = fs::symlink_metadata(path).map_err(|e| Error::io("read", path, &e))?;
    listener
        .set_nonblocking(true)
        .map_err(|e| Error::io("set up", path, &e))?;
    Ok((listener, (meta.dev(), meta.ino())))
}

/// Removes the socket file if it is still the one bound as `inode`; a
/// newer service's socket stays.
pub(super) fn remove_socket(path: &Path, inode: (u64, u64)) {
    let Some(dir) = path.parent() else {
        return;
    };
    let _lock = match locks::file_lock(&dir.join("api.sock.lock"), SOCKET_LOCK_WAIT) {
        Ok(lock) => lock,
        Err(e) => {
            log::warn!("socket file left: {}", e.detail);
            return;
        }
    };
    if let Ok(meta) = fs::symlink_metadata(path)
        && (meta.dev(), meta.ino()) == inode
        && let Err(e) = fs::remove_file(path)
    {
        log::warn!("cannot remove {}: {e}", path.display());
    }
}
