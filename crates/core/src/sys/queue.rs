//! A System V message queue, read without blocking.

use std::ffi::CStr;
use std::io;

/// The most of a message [`MessageQueue::take`] keeps.
const TEXT: usize = 256;

/// The kernel's message: its type, then its bytes.
#[repr(C)]
struct Message {
    kind: libc::c_long,
    text: [u8; TEXT],
}

/// A queue of this IPC namespace. It outlives every process that opened
/// it, with the messages nobody took.
pub struct MessageQueue(libc::c_int);

impl MessageQueue {
    /// The queue whose key is `ftok(path, id)`, made when there is none.
    /// For a missing file the key is -1, a valid one: every program that
    /// names the same missing file gets the same queue.
    pub fn of_file(path: &CStr, id: i32) -> io::Result<MessageQueue> {
        // SAFETY: `path` is a live NUL-terminated string.
        MessageQueue::open(unsafe { libc::ftok(path.as_ptr(), id) })
    }

    /// The queue of `key`, made when there is none.
    pub fn open(key: i32) -> io::Result<MessageQueue> {
        // SAFETY: a plain system call, no pointer.
        match unsafe { libc::msgget(key, 0o600 | libc::IPC_CREAT) } {
            -1 => Err(io::Error::last_os_error()),
            id => Ok(MessageQueue(id)),
        }
    }

    /// Adds a message of type 1; one longer than 256 bytes is cut. A full
    /// queue refuses it (`WouldBlock`). The session only reads: this is the
    /// compositor's side, for a test that stands in for it.
    pub fn put(&self, text: &[u8]) -> io::Result<()> {
        let n = text.len().min(TEXT);
        let mut message = Message {
            kind: 1,
            text: [0; TEXT],
        };
        message.text[..n].copy_from_slice(&text[..n]);
        // SAFETY: `message` is a live `repr(C)` value that starts with the
        // type, and the size, at most TEXT, leaves that out.
        match unsafe { libc::msgsnd(self.0, (&raw const message).cast(), n, libc::IPC_NOWAIT) } {
            0 => Ok(()),
            _ => Err(io::Error::last_os_error()),
        }
    }

    /// Takes the oldest message: its bytes, the first 256 of a longer one;
    /// None when there is none.
    pub fn take(&self) -> io::Result<Option<Vec<u8>>> {
        let mut message = Message {
            kind: 0,
            text: [0; TEXT],
        };
        // SAFETY: `message` is a live `repr(C)` value that starts with the
        // type the kernel writes, and TEXT is the room after it.
        let read = unsafe {
            libc::msgrcv(
                self.0,
                (&raw mut message).cast(),
                TEXT,
                0,
                libc::IPC_NOWAIT | libc::MSG_NOERROR,
            )
        };
        match usize::try_from(read) {
            Ok(n) => Ok(Some(message.text[..n.min(TEXT)].to_vec())),
            Err(_) => match io::Error::last_os_error() {
                e if e.raw_os_error() == Some(libc::ENOMSG) => Ok(None),
                e => Err(e),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    use super::*;

    #[test]
    fn test_messages_come_out_in_order_and_never_block() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let path = CString::new(file.path().as_os_str().as_bytes()).unwrap();
        let queue = MessageQueue::of_file(&path, 65).unwrap();
        assert_eq!(queue.take().unwrap(), None, "empty");
        queue.put(b"first").unwrap();
        queue.put(&[7; 300]).unwrap();
        // The same file and id: the same queue.
        let reader = MessageQueue::of_file(&path, 65).unwrap();
        assert_eq!(reader.take().unwrap().unwrap(), b"first");
        assert_eq!(reader.take().unwrap().unwrap(), [7; TEXT]);
        assert_eq!(reader.take().unwrap(), None);
    }

    #[test]
    fn test_a_missing_file_names_one_queue_for_everyone() {
        let missing = c"/nonexistent/podstage-queue";
        let (a, b) = (
            MessageQueue::of_file(missing, 1).unwrap(),
            MessageQueue::of_file(missing, 2).unwrap(),
        );
        assert_eq!(a.0, b.0);
    }
}
