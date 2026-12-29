//! The web folder, embedded at build time ([`walk`] decides which files),
//! and the body that sends a file from disk.
//!
//! A static route looks its captures up by name in [`Files`]; no request
//! value is ever joined to a path. A name outside the embedded list is
//! `not_found`, whatever the disk holds.

pub mod walk;

use std::collections::HashMap;
use std::fs::File;
use std::io;
use std::pin::Pin;
use std::task::{Context, Poll};

use hyper::body::{Body, Bytes, Frame, SizeHint};
use podstage_proto::api::limits::FILE_CHUNK_BYTES;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, ReadBuf};

/// `(name, bytes)` of every embedded file, sorted by name.
static EMBEDDED: &[(&str, &[u8])] = include!(concat!(env!("OUT_DIR"), "/web_files.rs"));

/// One embedded file.
pub struct WebFile {
    pub bytes: &'static [u8],
    pub content_type: &'static str,
    /// A strong validator: a quoted prefix of the content's SHA-256.
    pub etag: String,
}

/// The embedded files by name, `css/base.css` for `/static/css/base.css`.
pub struct Files {
    by_name: HashMap<&'static str, WebFile>,
}

impl Files {
    /// The files built into this binary; hashes each once.
    pub fn embedded() -> Files {
        Files::of(EMBEDDED)
    }

    pub fn of(files: &[(&'static str, &'static [u8])]) -> Files {
        let by_name = files
            .iter()
            .map(|&(name, bytes)| {
                let digest = Sha256::digest(bytes);
                let hex: String = digest[..8].iter().map(|b| format!("{b:02x}")).collect();
                let file = WebFile {
                    bytes,
                    content_type: content_type(name),
                    etag: format!("\"{hex}\""),
                };
                (name, file)
            })
            .collect();
        Files { by_name }
    }

    pub fn get(&self, name: &str) -> Option<&WebFile> {
        self.by_name.get(name)
    }

    /// Names, for a test that checks what is served.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.by_name.keys().copied()
    }
}

/// The type a file is sent with, by its extension; the extensions are
/// those [`walk::EXTENSIONS`] lets in.
pub fn content_type(name: &str) -> &'static str {
    match name.rsplit_once('.').map_or("", |(_, ext)| ext) {
        "html" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "mjs" => "text/javascript; charset=utf-8",
        "png" => "image/png",
        "svg" => "image/svg+xml",
        "ico" => "image/x-icon",
        "json" => "application/json",
        _ => "application/octet-stream",
    }
}

/// True when `If-None-Match` names `etag` (or is `*`).
pub fn matches_etag(if_none_match: &str, etag: &str) -> bool {
    if_none_match
        .split(',')
        .map(str::trim)
        .any(|tag| tag == "*" || tag == etag || tag.strip_prefix("W/") == Some(etag))
}

/// A file from disk as a response body of exactly the length it had when
/// it was opened, read in chunks of `FILE_CHUNK_BYTES`.
///
/// The length is taken once, from the open file, and sent as
/// `Content-Length`. A file that grows meanwhile sends that many bytes
/// and no more; one that shrinks fails the body, which aborts the
/// connection: the client sees a short answer and never a well-formed one
/// with bytes from another state of the file.
pub struct FileBody {
    file: tokio::fs::File,
    remaining: u64,
    buf: Vec<u8>,
}

impl FileBody {
    pub fn open(file: File) -> io::Result<FileBody> {
        let len = file.metadata()?.len();
        Ok(FileBody {
            file: tokio::fs::File::from_std(file),
            remaining: len,
            buf: Vec::new(),
        })
    }

    pub fn len(&self) -> u64 {
        self.remaining
    }

    pub fn is_empty(&self) -> bool {
        self.remaining == 0
    }
}

impl Body for FileBody {
    type Data = Bytes;
    type Error = io::Error;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, io::Error>>> {
        let this = self.get_mut();
        if this.remaining == 0 {
            return Poll::Ready(None);
        }
        // Never ask for more than is left: the read stops at the length.
        let want = usize::try_from(this.remaining.min(FILE_CHUNK_BYTES)).unwrap_or(4096);
        this.buf.resize(want, 0);
        let mut read = ReadBuf::new(&mut this.buf[..want]);
        match Pin::new(&mut this.file).poll_read(cx, &mut read) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(Err(e)) => Poll::Ready(Some(Err(e))),
            Poll::Ready(Ok(())) => {
                let got = read.filled();
                if got.is_empty() {
                    return Poll::Ready(Some(Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "the file shrank while it was sent",
                    ))));
                }
                this.remaining -= got.len() as u64;
                Poll::Ready(Some(Ok(Frame::data(Bytes::copy_from_slice(got)))))
            }
        }
    }

    fn is_end_stream(&self) -> bool {
        self.remaining == 0
    }

    fn size_hint(&self) -> SizeHint {
        SizeHint::with_exact(self.remaining)
    }
}
