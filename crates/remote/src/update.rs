//! The client's self-update from the host's client package (F-UPD-02,
//! F-UPD-03, R-CLT-03, R-CLT-04).
//!
//! Files in the data folder: `podstage.AppImage` (what `launch.sh` runs),
//! `podstage.AppImage.prev` (the one before the last update),
//! `podstage.AppImage.new` (a download under check), `update-pending` (the
//! rollback marker) and `launch.sh`.
//!
//! The running AppImage is never written: a write fails with ETXTBSY, and
//! the process keeps its mount of the old file anyway. The new file is
//! renamed over it on the same filesystem and the caller executes
//! `launch.sh` by path; an exec of `/proc/self/exe` would start the old,
//! deleted file again. `launch.sh` rolls back to `.prev` when the new client
//! never got to [`confirm_started`].
//!
//! The host is reached over plain HTTP in the LAN: what is installed must
//! match the size and sha256 the host's hello announced and print the
//! host's version, else it is never renamed into place.

use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use podstage_core::fsx;
use podstage_core::run::{Cmd, Outcome, Runner};
use podstage_proto::api::{ErrorBody, Hello};
use sha2::{Digest, Sha256};

use crate::launchsh;
use crate::state::ClientState;

/// The package's path on the host (`open.client_package`).
pub const PACKAGE_PATH: &str = "/client/podstage.AppImage";
pub const CURRENT: &str = "podstage.AppImage";
pub const PREV: &str = "podstage.AppImage.prev";
pub const NEW: &str = "podstage.AppImage.new";
pub const MARKER: &str = "update-pending";

/// The trial run starts the whole AppImage (its mount, then the program).
pub const TRIAL_TIMEOUT: Duration = Duration::from_secs(60);

/// Starts of the trial run while the package is a busy executable
/// (ETXTBSY), [`BUSY_PAUSE`] apart. A child another thread of this process
/// forked holds the package's write descriptor until its exec; this
/// client's flows start programs at any time.
pub const BUSY_TRIES: u32 = 5;
pub const BUSY_PAUSE: Duration = Duration::from_millis(200);

/// The connect to the host for a download.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// The longest a download may stall before it counts as no answer.
const STALL_TIMEOUT: Duration = Duration::from_secs(30);
/// The longest header line and the most headers read.
const LINE_MAX: u64 = 8 * 1024;
const HEADERS_MAX: usize = 100;
/// What is read of a refusal's body.
const REFUSAL_MAX: u64 = 64 * 1024;
const CHUNK: usize = 256 * 1024;
/// The temp file of a download beside its target: [`clean`] removes a
/// leftover.
const PART: &str = ".podstage.AppImage.part";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    None,
    /// Another version at the same API level: the user may postpone.
    Offer,
    /// Another API level: this client cannot talk to the host.
    Required,
}

/// What the host's `hello` means for this client. Any other version
/// counts, an older one too: the client runs its host's release. A version
/// whose update failed (a failed check, or a rollback seen by
/// [`note_start`]) is not offered again; a required one is. "Later" is not
/// stored here: the screens keep it for the running client only. Without a
/// package there is nothing to update to.
pub fn decide(own_version: &str, own_api: u32, hello: &Hello, state: &ClientState) -> Decision {
    if hello.client.is_none() || hello.version == own_version {
        return Decision::None;
    }
    if hello.api != own_api {
        return Decision::Required;
    }
    if state.declined_versions.contains(&hello.version) {
        return Decision::None;
    }
    Decision::Offer
}

/// The host's version for the menu's update entry: the versions [`decide`]
/// offers or requires, a postponed one included.
pub fn menu_version(
    own_version: &str,
    own_api: u32,
    hello: &Hello,
    state: &ClientState,
) -> Option<String> {
    (decide(own_version, own_api, hello, state) != Decision::None).then(|| hello.version.clone())
}

/// At start: a pending update that is not the running version did not come
/// up (`launch.sh` rolled back), so it is declined for good. True when
/// `state` changed and is to be saved. On the pending version itself the
/// field stays until [`confirm_started`]: a new client that crashes before
/// is rolled back, and the old one declines it here.
pub fn note_start(own_version: &str, state: &mut ClientState) -> bool {
    if state.pending_version.is_empty() || state.pending_version == own_version {
        return false;
    }
    let pending = std::mem::take(&mut state.pending_version);
    state.decline(&pending);
    true
}

/// The client runs and its hello call ended, answered or not: the update
/// came up, no rollback at the next start. A rollback for an absent host
/// would undo a working update. The pending version is cleared first: a
/// crash before the marker goes rolls back without declining, since this
/// version did come up.
pub fn confirm_started(state: &mut ClientState, state_path: &Path, dir: &Path) {
    if !state.pending_version.is_empty() {
        state.pending_version.clear();
        if let Err(e) = state.save(state_path) {
            log::warn!("client.json not saved: {e}");
        }
    }
    let marker = dir.join(MARKER);
    match fs::remove_file(&marker) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => {
            log::warn!("{} stays: {e}", marker.display());
        }
        _ => {}
    }
}

/// Removes a leftover `.new` and the temp files of a killed download.
pub fn clean(dir: &Path) {
    for name in [NEW, PART] {
        let _ = fs::remove_file(dir.join(name));
    }
}

/// Why an update was not installed. Every case leaves the current client as
/// it was.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateError {
    /// The host serves no package.
    NoPackage,
    /// `launch.sh` is missing: nothing could start the new client.
    NoLauncher(PathBuf),
    /// The download failed; the version stays offered.
    Download(String),
    /// The package failed its check; the version is declined for good.
    Check(String),
    /// The package stayed a busy executable through [`BUSY_TRIES`] starts:
    /// given up for this start, the version stays offered.
    Busy(String),
    /// A step of the install failed before the swap.
    Install(String),
}

impl std::fmt::Display for UpdateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            UpdateError::NoPackage => f.write_str("the host serves no client package"),
            UpdateError::NoLauncher(path) => write!(f, "{} is missing", path.display()),
            UpdateError::Download(e)
            | UpdateError::Check(e)
            | UpdateError::Busy(e)
            | UpdateError::Install(e) => f.write_str(e),
        }
    }
}

/// Where and how [`apply`] installs.
pub struct Install<'a> {
    /// The data folder.
    pub dir: &'a Path,
    /// `client.json`.
    pub state_path: &'a Path,
    /// Runs the trial `--version`.
    pub runner: &'a dyn Runner,
    /// Makes `.prev` a hard link of the current client: [`fs::hard_link`]
    /// outside tests. A failure copies instead.
    pub link: fn(&Path, &Path) -> io::Result<()>,
}

/// Downloads, checks and installs the host's package; the path of
/// `launch.sh` for the caller to execute. `fetch` writes the package to the
/// path it gets ([`download`] outside tests).
///
/// The package must match `hello.client` in size and sha256 and print
/// `hello.version` as the last word of `--version` within
/// [`TRIAL_TIMEOUT`]. A failed check deletes `.new`, declines the version
/// and saves the state. A failed download, or a package still busy after
/// [`BUSY_TRIES`] starts, deletes `.new` and declines nothing: the user may
/// retry. A busy executable is no fault of the package, and a decline is
/// for good: the user would stay on this client. On success the old client stays as
/// `.prev`, the marker holds `0` and `pending_version` the new version
/// (saved); both are written before the rename, since a failure after it
/// would leave the new client without a rollback. A failure before the
/// rename undoes both; the current client stays, undeclined.
pub fn apply(
    install: &Install<'_>,
    hello: &Hello,
    state: &mut ClientState,
    fetch: &mut dyn FnMut(&Path) -> Result<(), String>,
) -> Result<PathBuf, UpdateError> {
    let dir = install.dir;
    let Some(package) = &hello.client else {
        return Err(UpdateError::NoPackage);
    };
    let version = hello.version.as_str();
    if version.is_empty() {
        return Err(UpdateError::NoPackage);
    }
    let launcher = dir.join(launchsh::NAME);
    if !launcher.is_file() {
        return Err(UpdateError::NoLauncher(launcher));
    }
    let (current, prev, new) = (dir.join(CURRENT), dir.join(PREV), dir.join(NEW));
    clean(dir);
    if let Err(e) = fetch(&new) {
        let _ = fs::remove_file(&new);
        return Err(UpdateError::Download(e));
    }
    match check(&new, package.size, &package.sha256, version, install.runner) {
        Ok(()) => {}
        Err(Refused::Busy(e)) => {
            let _ = fs::remove_file(&new);
            return Err(UpdateError::Busy(e));
        }
        Err(Refused::Bad(e)) => {
            let _ = fs::remove_file(&new);
            state.decline(version);
            if let Err(e) = state.save(install.state_path) {
                log::warn!("client.json not saved: {e}");
            }
            return Err(UpdateError::Check(e));
        }
    }
    let marker = dir.join(MARKER);
    let before = state.pending_version.clone();
    let swapped = (|| -> Result<(), String> {
        if current.exists() {
            keep_prev(&current, &prev, install.link)
                .map_err(|e| format!("{}: {e}", prev.display()))?;
        }
        fsx::write_atomic(&marker, b"0\n").map_err(|e| e.to_string())?;
        state.pending_version = version.to_owned();
        state
            .save(install.state_path)
            .map_err(|e| format!("client.json: {e}"))?;
        fs::rename(&new, &current).map_err(|e| format!("{}: {e}", current.display()))
    })();
    if let Err(e) = swapped {
        let _ = fs::remove_file(&marker);
        let _ = fs::remove_file(&new);
        if state.pending_version != before {
            state.pending_version = before;
            // The first error matters more; the file is replaced
            // atomically, so a failed save leaves the one before.
            let _ = state.save(install.state_path);
        }
        return Err(UpdateError::Install(e));
    }
    Ok(launcher)
}

/// [`fs::hard_link`] as [`Install::link`] takes it.
pub fn hard_link(original: &Path, link: &Path) -> io::Result<()> {
    fs::hard_link(original, link)
}

/// `prev` holds the bytes of `current`, which stays in place throughout:
/// `launch.sh` always finds a client.
fn keep_prev(
    current: &Path,
    prev: &Path,
    link: fn(&Path, &Path) -> io::Result<()>,
) -> io::Result<()> {
    match fs::remove_file(prev) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    if link(current, prev).is_ok() {
        return Ok(());
    }
    // No hard links here: a copy, never a rename of the current client.
    fsx::copy_file_atomic(current, prev).map_err(|e| io::Error::other(e.to_string()))
}

fn sha256_hex(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut hash = Sha256::new();
    let mut buf = vec![0; CHUNK];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hash.update(buf.get(..n).unwrap_or_default());
    }
    Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Why [`check`] refused a package, as text.
enum Refused {
    /// Not the package announced, or it does not run: declined.
    Bad(String),
    /// A busy executable at every start: not declined.
    Busy(String),
}

impl From<String> for Refused {
    fn from(e: String) -> Refused {
        Refused::Bad(e)
    }
}

/// Size, sha256, then the trial run.
fn check(
    new: &Path,
    size: u64,
    sha256: &str,
    version: &str,
    runner: &dyn Runner,
) -> Result<(), Refused> {
    let got = fs::metadata(new).map_err(|e| e.to_string())?.len();
    if got != size {
        return Err(Refused::Bad(format!(
            "the package has {got} bytes, the host announced {size}"
        )));
    }
    if !sha256_hex(new)
        .map_err(|e| e.to_string())?
        .eq_ignore_ascii_case(sha256)
    {
        return Err(Refused::Bad(
            "the package does not match the host's sha256".to_owned(),
        ));
    }
    fs::set_permissions(new, fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
    let cmd = Cmd::new(new)
        .arg("--version")
        .timeout(TRIAL_TIMEOUT)
        .max_output(64 * 1024);
    let (status, out) = trial(runner, &cmd)?;
    // The last word, not a suffix: "podstage 10.9.1" is not version 0.9.1.
    let words: Vec<&str> = out.split_whitespace().collect();
    if status != 0 || words.last() != Some(&version) {
        let shown = words
            .get(words.len().saturating_sub(2)..)
            .unwrap_or_default()
            .join(" ");
        let shown = if shown.is_empty() { "nothing" } else { &shown };
        return Err(Refused::Bad(format!(
            "the package reports {shown} (exit {status}), not {version}"
        )));
    }
    Ok(())
}

/// The trial run's exit status and stdout. A busy executable (ETXTBSY,
/// and only that) is started again after [`BUSY_PAUSE`], up to
/// [`BUSY_TRIES`] starts; every other start error, a timeout included, is
/// a package that does not run.
fn trial(runner: &dyn Runner, cmd: &Cmd) -> Result<(i32, String), Refused> {
    let mut starts = 1;
    loop {
        match runner.run_started(cmd) {
            Ok(Outcome::Ran { status, out, .. }) => return Ok((status, out)),
            Err(e) if e.kind() == io::ErrorKind::ExecutableFileBusy => {
                if starts >= BUSY_TRIES {
                    return Err(Refused::Busy(format!(
                        "the package stayed busy through {starts} starts: {e}"
                    )));
                }
                log::info!("the package is busy, started again: {e}");
                starts += 1;
                thread::sleep(BUSY_PAUSE);
            }
            Ok(Outcome::NotFound | Outcome::NoAnswer) | Err(_) => {
                return Err(Refused::Bad("the package does not run".to_owned()));
            }
        }
    }
}

/// Fetches [`PACKAGE_PATH`] from the host at `base` (`http://host:port`)
/// into `dest`, through a temp file beside it renamed on success: a failed
/// or short download leaves no file. An answer of another length than the
/// announced `size` is refused before the first write: the check comes after
/// the download, and a huge one would fill the disk.
/// `on_progress(done, total)` after each chunk. The route is open: no token
/// goes out. No redirect is followed and no proxy is used: an answer other
/// than 200 is a failure, with the host's detail when it sent its error
/// body.
pub fn download(
    base: &str,
    dest: &Path,
    size: u64,
    on_progress: &mut dyn FnMut(u64, u64),
) -> Result<(), String> {
    let authority = base
        .strip_prefix("http://")
        .unwrap_or(base)
        .trim_end_matches('/');
    if authority.is_empty() || authority.contains(['/', '@']) {
        return Err(format!("{base:?} is not a host:port over http"));
    }
    let stream = connect(authority)?;
    stream
        .set_read_timeout(Some(STALL_TIMEOUT))
        .and_then(|()| stream.set_write_timeout(Some(STALL_TIMEOUT)))
        .map_err(|e| format!("{authority}: {e}"))?;
    let mut writer = &stream;
    let head = format!(
        "GET {PACKAGE_PATH} HTTP/1.1\r\nHost: {authority}\r\nConnection: close\r\nAccept: */*\r\n\r\n"
    );
    writer
        .write_all(head.as_bytes())
        .map_err(|e| format!("{authority}: {e}"))?;
    let mut reader = BufReader::new(&stream);
    let (status, length) = read_head(&mut reader)?;
    if status != 200 {
        let mut body = Vec::new();
        let _ = (&mut reader)
            .take(length.unwrap_or(0).min(REFUSAL_MAX))
            .read_to_end(&mut body);
        let detail = serde_json::from_slice::<ErrorBody>(&body)
            .map(|b| format!(": {}", b.error.detail))
            .unwrap_or_default();
        return Err(format!("the host answered {status}{detail}"));
    }
    let total = length.ok_or("the answer has no Content-Length")?;
    if total != size {
        return Err(format!(
            "the host announced {size} bytes and answers {total}"
        ));
    }
    let dir = dest.parent().ok_or("the target has no folder")?;
    fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let part = dir.join(PART);
    let written = receive(&mut reader, &part, total, on_progress)
        .and_then(|()| fs::rename(&part, dest).map_err(|e| format!("{}: {e}", dest.display())));
    if written.is_err() {
        let _ = fs::remove_file(&part);
    }
    written
}

fn connect(authority: &str) -> Result<TcpStream, String> {
    let addrs = authority
        .to_socket_addrs()
        .map_err(|e| format!("{authority}: {e}"))?;
    let mut last = format!("{authority}: no address");
    for addr in addrs {
        match TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT) {
            Ok(stream) => return Ok(stream),
            Err(e) => last = format!("{addr}: {e}"),
        }
    }
    Err(last)
}

/// The status and the `Content-Length` of an answer. A chunked answer
/// cannot be framed and is refused.
fn read_head(reader: &mut impl BufRead) -> Result<(u16, Option<u64>), String> {
    let line = |reader: &mut dyn BufRead| -> Result<String, String> {
        let mut raw = Vec::new();
        reader
            .take(LINE_MAX)
            .read_until(b'\n', &mut raw)
            .map_err(|e| format!("no answer: {e}"))?;
        if !raw.ends_with(b"\n") {
            return Err("the answer ended inside its head".to_owned());
        }
        Ok(String::from_utf8_lossy(&raw).trim_end().to_owned())
    };
    let status_line = line(reader)?;
    let status = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|c| c.parse::<u16>().ok())
        .filter(|_| status_line.starts_with("HTTP/1."))
        .ok_or_else(|| format!("not an HTTP answer: {status_line:?}"))?;
    let mut length = None;
    for _ in 0..HEADERS_MAX {
        let header = line(reader)?;
        if header.is_empty() {
            return Ok((status, length));
        }
        let Some((name, value)) = header.split_once(':') else {
            return Err(format!("not a header: {header:?}"));
        };
        if name.eq_ignore_ascii_case("transfer-encoding") {
            return Err("a chunked answer cannot be framed".to_owned());
        }
        if name.eq_ignore_ascii_case("content-length") {
            length = Some(
                value
                    .trim()
                    .parse::<u64>()
                    .map_err(|_| format!("bad Content-Length {value:?}"))?,
            );
        }
    }
    Err("too many headers".to_owned())
}

/// The body's `total` bytes into a new `part`, synced.
fn receive(
    reader: &mut impl Read,
    part: &Path,
    total: u64,
    on_progress: &mut dyn FnMut(u64, u64),
) -> Result<(), String> {
    let _ = fs::remove_file(part);
    // std opens with O_CLOEXEC, and the descriptor closes when this
    // returns, before the rename and the trial run: only a child forked
    // before its exec still holds it (see [`BUSY_TRIES`]).
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o644)
        .open(part)
        .map_err(|e| format!("{}: {e}", part.display()))?;
    let mut buf = vec![0; CHUNK];
    let mut done = 0u64;
    while done < total {
        let want = usize::try_from(total - done).unwrap_or(CHUNK).min(CHUNK);
        let n = reader
            .read(buf.get_mut(..want).unwrap_or_default())
            .map_err(|e| format!("no answer: {e}"))?;
        if n == 0 {
            return Err(format!("the download ended at {done} of {total} bytes"));
        }
        file.write_all(buf.get(..n).unwrap_or_default())
            .map_err(|e| format!("{}: {e}", part.display()))?;
        done += n as u64;
        on_progress(done, total);
    }
    file.sync_all()
        .map_err(|e| format!("{}: {e}", part.display()))
}
