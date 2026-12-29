//! A game's shared folder `DATA_DIR/games/<game>`, the root of
//! `switch.json`, the journals, `backups.json` and its lock, the Proton
//! records and the shared prefix. A session of a game on the shared
//! prefix can write this folder: every file is opened beneath it by name,
//! no link followed, and read up to its size limit.

use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

use podstage_proto::session_files::paths::{GAMES_DIR, JOURNALS};
use podstage_proto::{Code, GameId};

use crate::error::{Error, Result};
use crate::fsx::{Folder, Opened};
use crate::run::Ctx;

/// How a file of the folder read.
pub(crate) enum Got {
    Missing,
    /// Not a regular file (a link, a fifo, a folder), over its limit, or
    /// unreadable: what the opening rule refuses.
    Refused(String),
    Bytes(Vec<u8>),
}

pub(crate) struct GameDir {
    folder: Folder,
    path: PathBuf,
}

impl GameDir {
    /// The folder of `game`; None when it does not exist and `create` is
    /// false. `DATA_DIR` itself is followed, `games` and `<game>` are not.
    pub fn open(ctx: &Ctx, game: &GameId, create: bool) -> Result<Option<GameDir>> {
        let path = super::games_dir(ctx).join(game.as_str());
        let parts = [OsStr::new(GAMES_DIR), OsStr::new(game.as_str())];
        if create {
            Folder::own(&ctx.paths.data_dir)
                .map_err(|e| Error::io("create", &ctx.paths.data_dir, &e))?;
        }
        match Folder::open_beneath(&ctx.paths.data_dir, &parts, create) {
            Ok(folder) => Ok(Some(GameDir { folder, path })),
            Err(e) if e.kind() == io::ErrorKind::NotFound && !create => Ok(None),
            Err(e) => Err(Error::io("open", &path, &e)),
        }
    }

    pub fn folder(&self) -> &Folder {
        &self.folder
    }

    pub fn path(&self) -> PathBuf {
        self.path.clone()
    }

    /// The journals folder; None when absent and not `create`.
    pub fn journals(&self, create: bool) -> Result<Option<Folder>> {
        match self.folder.open_below(&[OsStr::new(JOURNALS)], create) {
            Ok(f) => Ok(Some(f)),
            Err(e) if e.kind() == io::ErrorKind::NotFound && !create => Ok(None),
            Err(e) => Err(Error::io("open", &self.path.join(JOURNALS), &e)),
        }
    }

    pub fn read(&self, name: &str, limit: u64) -> Got {
        read_in(&self.folder, name, limit)
    }

    /// Writes `bytes` as file `name`, atomically, mode 0644.
    pub fn write(&self, name: &str, bytes: &[u8]) -> Result<()> {
        write_in(&self.folder, name, bytes)
            .map_err(|e| Error::io("write", &self.path.join(name), &e))
    }

    /// The lock file `name` of the folder (created, never removed),
    /// taken exclusive, polled until `wait` has passed: `Code::Busy`
    /// after it.
    pub fn lock(&self, name: &str, wait: Duration) -> Result<File> {
        let path = self.path.join(name);
        let file = self
            .folder
            .open_lock(OsStr::new(name), true)
            .map_err(|e| Error::io("open", &path, &e))?
            .ok_or_else(|| {
                Error::new(Code::Internal, format!("{} was not made", path.display()))
            })?;
        poll_lock(&file, wait).map_err(|e| match e.kind() {
            io::ErrorKind::WouldBlock => Error::new(
                Code::Busy,
                format!("{} is held by another process", path.display()),
            ),
            _ => Error::io("lock", &path, &e),
        })?;
        Ok(file)
    }

    /// The `flock` of the folder itself, exclusive, polled every 50 ms
    /// until `wait` has passed (`Code::Busy` after it). Held until the
    /// returned folder is dropped.
    pub fn lock_folder(&self, wait: Duration) -> Result<Folder> {
        let own = self
            .folder
            .open_below(&[], false)
            .map_err(|e| Error::io("open", &self.path, &e))?;
        match poll(wait, || own.try_lock()) {
            Ok(true) => Ok(own),
            Ok(false) => Err(Error::new(
                Code::Busy,
                format!("{} is locked by another process", self.path.display()),
            )),
            Err(e) => Err(Error::io("lock", &self.path, &e)),
        }
    }
}

/// Takes `file` exclusive, polling every 50 ms until `wait` has passed;
/// `Code::Busy` as a `WouldBlock` error after it.
pub(crate) fn poll_lock(file: &File, wait: Duration) -> io::Result<()> {
    let taken = poll(wait, || match file.try_lock() {
        Ok(()) => Ok(true),
        Err(std::fs::TryLockError::WouldBlock) => Ok(false),
        Err(std::fs::TryLockError::Error(e)) => Err(e),
    })?;
    if taken {
        return Ok(());
    }
    Err(io::Error::new(
        io::ErrorKind::WouldBlock,
        "held by another process",
    ))
}

/// Asks `take` every 50 ms until it says true or `wait` has passed, the
/// last wait cut to the deadline; false after it, an error at once. The
/// one poll of a lock held by another process: on the real clock, as the
/// holder is another process too.
fn poll(wait: Duration, mut take: impl FnMut() -> io::Result<bool>) -> io::Result<bool> {
    let deadline = Instant::now() + wait;
    loop {
        if take()? {
            return Ok(true);
        }
        let now = Instant::now();
        if now >= deadline {
            return Ok(false);
        }
        thread::sleep(Duration::from_millis(50).min(deadline - now));
    }
}

/// File `name` of `folder`, up to `limit` bytes.
pub(crate) fn read_in(folder: &Folder, name: &str, limit: u64) -> Got {
    match folder.open_regular(OsStr::new(name)) {
        Ok(Opened::Missing) => Got::Missing,
        Ok(Opened::NotRegular) => Got::Refused("is no regular file".into()),
        Ok(Opened::Regular(file, meta)) => {
            if meta.len() > limit {
                return Got::Refused(format!("is larger than {limit} bytes"));
            }
            let mut bytes = Vec::new();
            match file.take(limit + 1).read_to_end(&mut bytes) {
                Ok(_) if bytes.len() as u64 > limit => {
                    Got::Refused(format!("is larger than {limit} bytes"))
                }
                Ok(_) => Got::Bytes(bytes),
                Err(e) => Got::Refused(format!("cannot be read ({e})")),
            }
        }
        Err(e) => Got::Refused(format!("cannot be opened ({e})")),
    }
}

pub(crate) fn write_in(folder: &Folder, name: &str, bytes: &[u8]) -> io::Result<()> {
    folder.write_atomic(OsStr::new(name), 0o644, |f| f.write_all(bytes))
}
