//! Writing into a fifo another program reads, such as Steam's pipe.

use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, Write};

use rustix::fs as at;
use rustix::fs::{FileType, Mode, OFlags};

use super::{Folder, check_name};

impl Folder {
    /// Writes `bytes` into fifo `name`, whole or not at all
    /// (`bytes` at most `PIPE_BUF`). Never waits: a fifo nobody reads is an
    /// error, and so is a full one. A link at `name` is refused, and
    /// anything else that is no fifo.
    pub fn write_fifo(&self, name: &OsStr, bytes: &[u8]) -> io::Result<()> {
        check_name(name)?;
        let flags = OFlags::WRONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
        let mut file = File::from(at::openat(&self.fd, name, flags, Mode::empty())?);
        if FileType::from_raw_mode(at::fstat(&file)?.st_mode) != FileType::Fifo {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "not a fifo"));
        }
        file.write_all(bytes)
    }
}
