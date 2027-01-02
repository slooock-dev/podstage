//! Releases: where they are fetched and what a download has to match
//! (F-UPD-04).
//!
//! What is trusted is the project's release page: GitHub, reached over
//! https, and the maintainer's account there. The checksum beside an
//! AppImage comes from the same page. It shows a download that is damaged
//! or of another file, and no more: whoever can replace the file there
//! replaces the checksum too.
//!
//! The address is fixed when this program is built. No environment
//! variable, config key or argument reaches it: one that did would hand
//! the install to whoever can set it. A trial build changes `api!` and
//! `web!` in its tree; the tests refuse such a tree.

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::Path;
use std::time::Duration;

use podstage_proto::Code;

use crate::error::{Error, Result};
use crate::fsx;
use crate::run::{Cmd, Ctx, Outcome};

macro_rules! api {
    () => {
        "https://api.github.com"
    };
}
macro_rules! web {
    () => {
        "https://github.com"
    };
}

/// The project's latest release, as the GitHub API answers it.
pub const RELEASES_API: &str = concat!(api!(), "/repos/slooock-dev/podstage/releases/latest");
/// What every release page's address starts with.
pub const RELEASE_PAGES: &str = concat!(web!(), "/slooock-dev/podstage/releases/");
/// What the address of every release asset starts with.
pub const DOWNLOADS: &str = concat!(web!(), "/slooock-dev/podstage/releases/download/");

/// The one protocol curl may speak, redirects included: https, and http only
/// in a trial build whose address says so.
pub(crate) const PROTO: &str = match DOWNLOADS.as_bytes() {
    [b'h', b't', b't', b'p', b':', ..] => "=http",
    _ => "=https",
};

/// What is read of a `.sha256`.
pub(crate) const SUM_MAX: u64 = 4096;
/// More than any AppImage of podstage has.
pub(crate) const PACKAGE_MAX: u64 = 1 << 30;

/// A whole release download over a slow line.
const FETCH_TIMEOUT: Duration = Duration::from_secs(900);

/// A server slower than this, in bytes a second, for this many seconds ends
/// a download: it holds the lane of the updates, which nobody can cancel.
const SLOW: &str = "10240";
const SLOW_FOR: &str = "60";

/// What a build that takes its releases from elsewhere than podstage's own
/// pages has to say at every start of its service: it prints the same version
/// as a shipped one. None for a shipped one.
pub fn trial(downloads: &str) -> Option<String> {
    let own = downloads.starts_with("https://github.com/slooock-dev/podstage/");
    (!own).then(|| format!("a trial build: it takes its releases from {downloads}"))
}

/// The release asset of `version`.
pub fn asset_name(version: &str) -> String {
    format!("podstage-{version}-x86_64.AppImage")
}

/// The address of `file`, an asset of the release `version`.
pub(crate) fn asset_url(version: &str, file: &str) -> String {
    format!("{DOWNLOADS}v{version}/{file}")
}

/// Fetches `url` into `to` with curl, at most `max` bytes. What a failed
/// download wrote is left to the caller, who owns the folder.
pub(crate) fn download(ctx: &Ctx, url: &str, to: &Path, max: u64) -> Result<()> {
    let cmd = Cmd::new("curl")
        .args([
            // First, or curl reads its config file: one could turn the
            // certificate check off or add a header.
            "-q",
            "--fail",
            "--silent",
            "--show-error",
            "--location",
            "--proto",
            PROTO,
            "--proto-redir",
            PROTO,
            "--connect-timeout",
            "30",
            "--speed-limit",
            SLOW,
            "--speed-time",
            SLOW_FOR,
            "--max-filesize",
            &max.to_string(),
            "--output",
        ])
        .arg(to)
        .arg(url)
        .timeout(FETCH_TIMEOUT);
    let failed = |detail: String| Error::new(Code::Internal, detail);
    match ctx.run.run(&cmd) {
        Outcome::Ran { status: 0, .. } => {}
        Outcome::Ran { status, err, .. } => {
            return Err(failed(format!(
                "cannot download {url}: curl exit {status}: {}",
                err.trim()
            )));
        }
        Outcome::NoAnswer => {
            return Err(Error::new(
                Code::NoAnswer,
                format!("cannot download {url}: curl did not answer in time"),
            ));
        }
        Outcome::NotFound => return Err(failed(NO_CURL.to_owned())),
    }
    // A curl before 8.4 holds the limit only against an announced length.
    let size = fs::metadata(to)
        .map_err(|e| Error::io("read", to, &e))?
        .len();
    if size > max {
        return Err(failed(format!("{url} is longer than {max} bytes")));
    }
    Ok(())
}

/// What a person reads of a release that was not taken.
pub const NO_CURL: &str = crate::tr_key!("curl is not installed.");
pub const NO_DOWNLOAD: &str = crate::tr_key!("The download failed. Nothing was changed.");
pub const NO_MATCH: &str =
    crate::tr_key!("The file does not match the checksum of its release. Nothing was changed.");

/// `cause` goes to the log; an internal error would reach no page.
fn not_taken(cause: &str, said: &str) -> Error {
    log::warn!("{cause}");
    Error::new(Code::UpdateFailed, said)
}

/// [`download`] of a release's file.
fn fetch(ctx: &Ctx, version: &str, file: &str, to: &Path, max: u64) -> Result<()> {
    download(ctx, &asset_url(version, file), to, max).map_err(|e| match e.code {
        Code::Internal if e.detail == NO_CURL => Error::new(Code::UpdateFailed, NO_CURL),
        Code::Internal => not_taken(&e.detail, NO_DOWNLOAD),
        _ => e,
    })
}

/// Fetches the AppImage of the release `version` into `to` and returns its
/// sha256 in hex once it matches the checksum beside it, which goes through
/// `side` and is fetched first: a release without one is refused before the
/// large download. On an error `to` may hold a file nothing vouches for: the
/// caller removes both files on every way out and gives `to` its real name
/// only after an `Ok`.
pub(crate) fn verified(ctx: &Ctx, version: &str, to: &Path, side: &Path) -> Result<String> {
    let asset = asset_name(version);
    let sum = format!("{asset}.sha256");
    fetch(ctx, version, &sum, side, SUM_MAX)?;
    let want = sum_of(side, &asset).map_err(|_| {
        not_taken(
            &format!("{sum} holds no sha256 of this file alone"),
            NO_MATCH,
        )
    })?;
    fetch(ctx, version, &asset, to, PACKAGE_MAX)?;
    let got = File::open(to)
        .and_then(|mut file| fsx::sha256(&mut file))
        .map(|sum| fsx::hex(&sum))
        .map_err(|e| Error::io("read", to, &e))?;
    if got != want {
        return Err(not_taken(
            &format!("{asset}: sha256 {got} does not match the release's {want}"),
            NO_MATCH,
        ));
    }
    Ok(got)
}

/// The sha256 a release's `.sha256` holds for `asset`, lower case: the bare
/// hash, as `release.yml` writes it, or one line of sha256sum that names
/// this file. Another file's name, or more than one hash, is an error.
fn sum_of(path: &Path, asset: &str) -> io::Result<String> {
    let text = sum_text(path)?;
    let mut rest = text.split_whitespace().skip(1);
    let this = rest
        .next()
        .is_none_or(|name| name.strip_prefix('*').unwrap_or(name) == asset);
    if !this || rest.next().is_some() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    first_sum(&text)
}

/// The first word of a checksum file, lower case; an error when it is no
/// sha256.
pub(crate) fn read_sum(path: &Path) -> io::Result<String> {
    first_sum(&sum_text(path)?)
}

fn sum_text(path: &Path) -> io::Result<String> {
    let mut text = String::new();
    File::open(path)?.take(SUM_MAX).read_to_string(&mut text)?;
    Ok(text)
}

fn first_sum(text: &str) -> io::Result<String> {
    let word = text
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    if word.len() == 64 && word.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(word)
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "no sha256 checksum",
        ))
    }
}
