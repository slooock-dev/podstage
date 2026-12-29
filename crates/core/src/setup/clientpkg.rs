//! The client package: the AppImage this host hands to its clients, always
//! of its own version, so a client never runs another release than the host
//! it talks to. Candidates in order: the running AppImage when it is named
//! as this version's release asset, `dist/` of a checkout, the release
//! `podstage web fetch-client` stored. [`fetch`] is the only code here that
//! reaches the network.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use podstage_proto::Code;
use sha2::{Digest, Sha256};

use crate::error::{Error, Result};
use crate::fsx;
use crate::paths::Paths;
use crate::run::{Cmd, Ctx, Outcome};
use crate::setup::appimage;

/// The browser download's name; AppRun starts the client for a file name
/// that contains `client`.
pub const DOWNLOAD_NAME: &str = "podstage-client.AppImage";

const RELEASE_URL: &str = "https://github.com/slooock-dev/podstage/releases/download";
/// A whole release download over a slow line.
const FETCH_TIMEOUT: Duration = Duration::from_secs(900);
/// What is read of a `.sha256` file.
const SUM_MAX: u64 = 4096;
/// The characters of an invite code (`auth::invite`): the name of an
/// invite download carries no other, so the client reads it back.
const CODE_ALPHABET: &str = "ABCDEFGHJKMNPQRSTUVWXYZ23456789";
const CODE_LEN: usize = 6;

/// The release asset of `version`.
pub fn asset_name(version: &str) -> String {
    format!("podstage-{version}-x86_64.AppImage")
}

/// Where [`fetch`] stores the release.
pub fn fetch_dir(paths: &Paths) -> PathBuf {
    paths.data_dir.join("web").join("client")
}

/// Where a package came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Running,
    Checkout,
    Fetched,
}

/// The `dist/` of the checkout `exe` was built in: the folder beside the
/// `target` folder that holds it, when that holds the workspace manifest.
fn checkout_dist(exe: &Path) -> Option<PathBuf> {
    let target = exe
        .ancestors()
        .find(|a| a.file_name().is_some_and(|n| n == "target"))?;
    let root = target.parent()?;
    root.join("Cargo.toml").is_file().then(|| root.join("dist"))
}

/// `(source, path)` in lookup order. `$APPIMAGE` counts only under this
/// version's asset name: a program started from another AppImage inherits
/// the variable, and the open download route would serve that program.
pub fn candidates(paths: &Paths) -> Vec<(Source, PathBuf)> {
    let name = asset_name(env!("CARGO_PKG_VERSION"));
    let mut out = Vec::new();
    // Where the service moved its own file, so the package follows it.
    if let Some(running) = appimage::current(paths)
        && running.file_name().is_some_and(|n| n == name.as_str())
    {
        out.push((Source::Running, running));
    }
    if let Some(dist) = paths.exe.as_deref().and_then(checkout_dist) {
        out.push((Source::Checkout, dist.join(&name)));
    }
    out.push((Source::Fetched, fetch_dir(paths).join(&name)));
    out
}

/// A package ready to send: the open file is the one that was hashed.
pub struct Package {
    pub source: Source,
    pub path: PathBuf,
    pub file: File,
    pub size: u64,
    pub sha256: String,
}

#[derive(Clone, PartialEq, Eq)]
struct Stamp {
    mtime: (i64, i64),
    size: u64,
}

fn stamp(meta: &fs::Metadata) -> Stamp {
    Stamp {
        mtime: (meta.mtime(), meta.mtime_nsec()),
        size: meta.len(),
    }
}

/// The hashes of the packages looked at: one entry per path, taken again
/// only when the file's mtime or size changed.
#[derive(Default)]
pub struct Packages {
    cache: Mutex<HashMap<PathBuf, (Stamp, String)>>,
}

impl Packages {
    /// The first candidate that is a readable file, None without one. A
    /// fetched release whose `.sha256` does not match is skipped.
    pub fn locate(&self, paths: &Paths) -> Option<Package> {
        candidates(paths).into_iter().find_map(|(source, path)| {
            let (file, size, sha256) = match self.digest(&path) {
                Ok(found) => found?,
                Err(e) => {
                    if e.kind() != io::ErrorKind::NotFound {
                        log::warn!("the client package {} is unreadable: {e}", path.display());
                    }
                    return None;
                }
            };
            if source == Source::Fetched && read_sum(&sum_path(&path)).ok()? != sha256 {
                log::warn!(
                    "the fetched client package does not match its checksum, run web fetch-client"
                );
                return None;
            }
            Some(Package {
                source,
                path,
                file,
                size,
                sha256,
            })
        })
    }

    /// None when the file changed while it was hashed (a build writing
    /// it): a hash of a half-written file would be cached and served as
    /// valid.
    fn digest(&self, path: &Path) -> io::Result<Option<(File, u64, String)>> {
        // A fifo would block the open.
        if !fs::metadata(path)?.is_file() {
            return Ok(None);
        }
        let mut file = File::open(path)?;
        let before = stamp(&file.metadata()?);
        let cached = self
            .cache
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(path)
            .filter(|(s, _)| *s == before)
            .map(|(_, sha)| sha.clone());
        let sha = match cached {
            Some(sha) => sha,
            None => {
                let sha = hash(&mut file)?;
                if stamp(&file.metadata()?) != before {
                    return Ok(None);
                }
                self.cache
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .insert(path.to_path_buf(), (before.clone(), sha.clone()));
                file.seek(SeekFrom::Start(0))?;
                sha
            }
        };
        Ok(Some((file, before.size, sha)))
    }
}

fn hash(file: &mut File) -> io::Result<String> {
    let mut h = Sha256::new();
    let mut buf = vec![0; 1 << 20];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

fn sum_path(package: &Path) -> PathBuf {
    let mut name = package.as_os_str().to_owned();
    name.push(".sha256");
    PathBuf::from(name)
}

/// The first word of a `.sha256` file, lower case; an error when it is no
/// sha256.
fn read_sum(path: &Path) -> io::Result<String> {
    let mut text = String::new();
    File::open(path)?.take(SUM_MAX).read_to_string(&mut text)?;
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

fn download(ctx: &Ctx, url: &str, to: &Path) -> Result<()> {
    let cmd = Cmd::new("curl")
        .args([
            "--fail",
            "--silent",
            "--show-error",
            "--location",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--connect-timeout",
            "30",
            "--output",
        ])
        .arg(to)
        .arg(url)
        .timeout(FETCH_TIMEOUT);
    let failed = |detail: String| Error::new(Code::Internal, detail);
    match ctx.run.run(&cmd) {
        Outcome::Ran { status: 0, .. } => Ok(()),
        Outcome::Ran { status, err, .. } => Err(failed(format!(
            "cannot download {url}: curl exit {status}: {}",
            err.trim()
        ))),
        Outcome::NoAnswer => Err(Error::new(
            Code::NoAnswer,
            format!("cannot download {url}: curl did not answer in time"),
        )),
        Outcome::NotFound => Err(failed("curl is not installed".to_owned())),
    }
}

/// Downloads the release asset of `version` and its `.sha256` into
/// [`fetch_dir`] and verifies it. Both arrive under temporary names and are
/// renamed only once the checksum matches: on a failure nothing new stays.
/// Releases of other versions are removed after a success, the host serves
/// its own version only. Returns the stored AppImage.
pub fn fetch(ctx: &Ctx, version: &str) -> Result<PathBuf> {
    let asset = asset_name(version);
    let url = format!("{RELEASE_URL}/v{version}/{asset}");
    let dir = fetch_dir(&ctx.paths);
    fs::create_dir_all(&dir).map_err(|e| Error::io("create", &dir, &e))?;
    // Temporary files of a fetch that was killed; nothing else removes them.
    for name in names(&dir) {
        if name.starts_with(".podstage-") && name.ends_with(".part") {
            let _ = fs::remove_file(dir.join(&name));
        }
    }
    let part = dir.join(format!(".{asset}.{}.part", std::process::id()));
    let sum_part = dir.join(format!(".{asset}.sha256.{}.part", std::process::id()));
    let done = dir.join(&asset);
    let result = (|| {
        download(ctx, &format!("{url}.sha256"), &sum_part)?;
        let want = read_sum(&sum_part)
            .map_err(|_| Error::new(Code::Internal, format!("{asset}.sha256 holds no sha256")))?;
        download(ctx, &url, &part)?;
        let got = File::open(&part)
            .and_then(|mut f| hash(&mut f))
            .map_err(|e| Error::io("read", &part, &e))?;
        if got != want {
            return Err(Error::new(
                Code::Internal,
                format!("{asset}: sha256 {got} does not match the release's {want}"),
            ));
        }
        fs::rename(&part, &done).map_err(|e| Error::io("rename", &part, &e))?;
        fsx::write_atomic(&sum_path(&done), format!("{want}\n").as_bytes())
    })();
    let _ = fs::remove_file(&part);
    let _ = fs::remove_file(&sum_part);
    result?;
    for name in names(&dir) {
        if name.starts_with("podstage-") && name != asset && name != format!("{asset}.sha256") {
            let _ = fs::remove_file(dir.join(&name));
        }
    }
    Ok(done)
}

fn names(dir: &Path) -> Vec<String> {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .collect()
}

/// Whether `code` has the shape of an invite code, upper case. Only such a
/// code is looked up, and only a looked-up code spends a try.
pub fn code_shape(code: &str) -> bool {
    code.len() == CODE_LEN
        && code
            .bytes()
            .all(|b| b.is_ascii_uppercase() || (b'2'..=b'9').contains(&b))
}

/// `name:port` or `[v6]:port` of lower case letters, digits, dots and
/// dashes: nothing that ends or changes a single-quoted shell string.
fn host_shape(host: &str) -> bool {
    let Some((name, port)) = host.rsplit_once(':') else {
        return false;
    };
    if port.is_empty() || port.len() > 5 || !port.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    if let Some(v6) = name.strip_prefix('[').and_then(|n| n.strip_suffix(']')) {
        return !v6.is_empty()
            && v6
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f' | b':' | b'.'));
    }
    let edge = |b: &u8| b.is_ascii_lowercase() || b.is_ascii_digit();
    let bytes = name.as_bytes();
    bytes.first().is_some_and(edge)
        && bytes.last().is_some_and(edge)
        && bytes.iter().all(|b| edge(b) || *b == b'.' || *b == b'-')
}

/// `podstage-client_<host>_<port>_<CODE>.AppImage`, the download of an
/// invite: the client fills in host and code from its own file name.
/// [`DOWNLOAD_NAME`] for a host or code it cannot read back (IPv6, `_`):
/// the user types them.
pub fn invite_name(host: &str, port: u16, code: &str) -> String {
    let host_ok = !host.is_empty()
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-');
    let code_ok = code.len() == CODE_LEN && code.chars().all(|c| CODE_ALPHABET.contains(c));
    if host_ok && code_ok && port != 0 {
        format!("podstage-client_{host}_{port}_{code}.AppImage")
    } else {
        DOWNLOAD_NAME.to_owned()
    }
}

/// `install.sh` for a code that is not the live invite. Served with 200: a
/// 404 under `curl -fsSL ... | sh` hands sh an empty script, which ends
/// with 0 and nothing printed. Holds neither the code nor the host.
pub const DEAD_SCRIPT: &str = "#!/bin/sh\n\
    echo 'podstage: this invite code expired or was used. \
    Create a new invite on the host (Add device).' >&2\n\
    exit 1\n";

/// `install.sh` for the live invite on a host without a package. Served
/// with 200 for the reason of [`DEAD_SCRIPT`]; the invite stays usable.
pub const NO_PACKAGE_SCRIPT: &str = "#!/bin/sh\n\
    echo 'podstage: this host has no client package to install. \
    Run \"podstage web fetch-client\" on the host, then run this command again.' >&2\n\
    exit 1\n";

/// `install.sh` for the live invite on a Host whose name cannot go into
/// the command, such as one with `_` (the Host guard admits it). Served
/// with 200 for the reason of [`DEAD_SCRIPT`]; holds neither the code nor
/// the host.
pub const HOST_SCRIPT: &str = "#!/bin/sh\n\
    echo 'podstage: this host name cannot go into the install command. \
    Run the command with the IP address of the host the invite shows.' >&2\n\
    exit 1\n";

const INSTALL_SCRIPT: &str = r#"#!/bin/sh
# Installs the podstage client from the host that served this script and
# starts it with the host and invite code filled in.
set -eu
host='{{host}}'
code='{{code}}'
# The client's data dir: XDG_DATA_HOME only when absolute, as the client reads it.
case ${XDG_DATA_HOME:-} in
    /*) dir=$XDG_DATA_HOME/podstage-client ;;
    *) dir=$HOME/.local/share/podstage-client ;;
esac
mkdir -p "$dir"
curl -fLg -o "$dir/podstage.AppImage.part" "http://$host/client/podstage.AppImage"
# A rename, never a copy: a running client keeps its file, the next start gets this one.
mv -f "$dir/podstage.AppImage.part" "$dir/podstage.AppImage"
chmod +x "$dir/podstage.AppImage"
exec "$dir/podstage.AppImage" client --host "$host" --code "$code" </dev/null
"#;

/// `install.sh` for the live invite `code` at `host` (`name:port`). None
/// when either is not of its shape: both go into single-quoted shell.
pub fn install_script(host: &str, code: &str) -> Option<String> {
    (host_shape(host) && code_shape(code)).then(|| {
        INSTALL_SCRIPT
            .replacen("{{host}}", host, 1)
            .replacen("{{code}}", code, 1)
    })
}

/// `install.sh` for the live invite `code` at `host`: [`install_script`],
/// [`HOST_SCRIPT`] for a host outside its shape, [`DEAD_SCRIPT`] for a
/// code outside its shape (no live invite has one).
pub fn live_script(host: &str, code: &str) -> String {
    if !code_shape(code) {
        return DEAD_SCRIPT.to_owned();
    }
    install_script(host, code).unwrap_or_else(|| HOST_SCRIPT.to_owned())
}
