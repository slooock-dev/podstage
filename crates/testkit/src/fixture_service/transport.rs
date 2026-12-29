//! The HTTP side: one request per connection on a unix socket, and the
//! service's life (bind, serve, stop).

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use super::{Scenario, error};

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        431 => "Request Header Fields Too Large",
        _ => "Internal Server Error",
    }
}

const BODY_MAX: usize = 1 << 20;
/// Longest header line, and most header lines, before the answer is 431.
const LINE_MAX: usize = 8 * 1024;
const HEADERS_MAX: usize = 64;

/// One line of at most [`LINE_MAX`] bytes; None at the end of input, an
/// error for a longer line.
fn read_line(reader: &mut impl BufRead) -> Result<Option<String>, ()> {
    let mut line = String::new();
    match reader.take(LINE_MAX as u64 + 1).read_line(&mut line) {
        Ok(0) | Err(_) => Ok(None),
        Ok(_) if line.len() > LINE_MAX => Err(()),
        Ok(_) => Ok(Some(line)),
    }
}

/// Reads one request, answers it and closes. A client that sends nothing
/// sensible gets nothing: the connection just ends.
fn handle(stream: UnixStream, scenario: &Scenario) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
    let Ok(read_half) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(read_half);
    let too_big = || {
        error(
            431,
            "too_many_headers",
            "a header line or the header count is over the limit",
            None,
        )
    };
    let answer = match read_line(&mut reader) {
        Ok(None) => return,
        Err(()) => too_big(),
        Ok(Some(line)) => {
            let mut parts = line.split_whitespace();
            let (Some(method), Some(target)) = (parts.next(), parts.next()) else {
                return;
            };
            let path = target.split('?').next().unwrap_or(target).to_owned();
            let method = method.to_owned();
            let mut length = 0usize;
            let mut count = 0usize;
            let overflow = loop {
                let header = match read_line(&mut reader) {
                    Ok(None) => return,
                    Err(()) => break true,
                    Ok(Some(h)) => h,
                };
                if header.trim().is_empty() {
                    break false;
                }
                count += 1;
                if count > HEADERS_MAX {
                    break true;
                }
                if let Some((name, value)) = header.split_once(':')
                    && name.eq_ignore_ascii_case("content-length")
                {
                    length = value.trim().parse().unwrap_or(0);
                }
            };
            if overflow {
                too_big()
            } else {
                let mut body = Vec::new();
                let _ = reader
                    .take(length.min(BODY_MAX) as u64)
                    .read_to_end(&mut body);
                scenario.answer(&method, &path, &body)
            }
        }
    };
    let allow = answer
        .allow
        .as_deref()
        .map_or_else(String::new, |a| format!("Allow: {a}\r\n"));
    let head = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\n{allow}Cache-Control: no-store\r\nConnection: close\r\n\r\n",
        answer.status,
        reason(answer.status),
        answer.content_type,
        answer.body.len()
    );
    let mut out = stream;
    let _ = out.write_all(head.as_bytes());
    let _ = out.write_all(&answer.body);
}

/// Binds `socket` for `scenario`. Refuses a path that exists and is no
/// socket, and a socket another process still answers on; a stale socket
/// is replaced.
fn bind(socket: &Path) -> Result<UnixListener, String> {
    match fs::symlink_metadata(socket) {
        Ok(meta) if !meta.file_type().is_socket() => {
            return Err(format!("{} exists and is no socket", socket.display()));
        }
        Ok(_) => {
            if UnixStream::connect(socket).is_ok() {
                return Err(format!("{} is in use", socket.display()));
            }
            fs::remove_file(socket)
                .map_err(|e| format!("cannot remove {}: {e}", socket.display()))?;
        }
        Err(_) => {}
    }
    if let Some(dir) = socket.parent() {
        fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    }
    let listener =
        UnixListener::bind(socket).map_err(|e| format!("cannot bind {}: {e}", socket.display()))?;
    // Only the owner reaches it, as with the real API socket.
    if let Err(e) = fs::set_permissions(socket, fs::Permissions::from_mode(0o600)) {
        let _ = fs::remove_file(socket);
        return Err(format!("cannot restrict {}: {e}", socket.display()));
    }
    Ok(listener)
}

/// Serves `scenario` on `socket` until `stop` is set, then removes the
/// socket. Blocks.
pub fn serve(socket: &Path, scenario: &str, stop: &Arc<AtomicBool>) -> Result<(), String> {
    let scenario = Scenario::new(scenario)?;
    let listener = bind(socket)?;
    accept_loop(&listener, socket, Arc::new(scenario), stop)
}

fn accept_loop(
    listener: &UnixListener,
    socket: &Path,
    scenario: Arc<Scenario>,
    stop: &AtomicBool,
) -> Result<(), String> {
    let result = poll(listener, &scenario, stop)
        .map_err(|e| format!("accept on {} failed: {e}", socket.display()));
    let _ = fs::remove_file(socket);
    result
}

fn poll(
    listener: &UnixListener,
    scenario: &Arc<Scenario>,
    stop: &AtomicBool,
) -> std::io::Result<()> {
    listener.set_nonblocking(true)?;
    while !stop.load(Ordering::SeqCst) {
        match listener.accept() {
            Ok((stream, _)) => {
                stream.set_nonblocking(false)?;
                let scenario = scenario.clone();
                thread::spawn(move || handle(stream, &scenario));
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(10));
            }
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// A service running on a thread of the test; dropping it stops it and
/// removes the socket.
pub struct Running {
    pub socket: PathBuf,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<Result<(), String>>>,
}

impl Running {
    /// Binds `socket` for `scenario` and serves it on a thread; the socket
    /// answers when this returns.
    pub fn start(socket: &Path, scenario: &str) -> Result<Running, String> {
        let scenario = Arc::new(Scenario::new(scenario)?);
        let listener = bind(socket)?;
        let stop = Arc::new(AtomicBool::new(false));
        let (path, flag) = (socket.to_path_buf(), stop.clone());
        let handle = thread::spawn(move || accept_loop(&listener, &path, scenario, &flag));
        Ok(Running {
            socket: socket.to_path_buf(),
            stop,
            handle: Some(handle),
        })
    }

    /// Stops the service and returns what `serve` returned.
    pub fn finish(mut self) -> Result<(), String> {
        self.stop_and_join()
    }

    fn stop_and_join(&mut self) -> Result<(), String> {
        self.stop.store(true, Ordering::SeqCst);
        match self.handle.take() {
            Some(h) => h
                .join()
                .unwrap_or_else(|_| Err("the service thread panicked".into())),
            None => Ok(()),
        }
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.stop_and_join();
    }
}

/// `--socket PATH --scenario NAME`, in either order.
pub fn parse_args(args: &[String]) -> Result<(PathBuf, String), String> {
    let (mut socket, mut scenario) = (None, None);
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        let slot = match arg.as_str() {
            "--socket" => &mut socket,
            "--scenario" => &mut scenario,
            other => return Err(format!("unknown argument {other:?}")),
        };
        *slot = Some(
            it.next()
                .ok_or_else(|| format!("{arg} needs a value"))?
                .clone(),
        );
    }
    match (socket, scenario) {
        (Some(s), Some(n)) => Ok((PathBuf::from(s), n)),
        _ => Err("usage: fixture-service --socket PATH --scenario NAME".to_owned()),
    }
}
