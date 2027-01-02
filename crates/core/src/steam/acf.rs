//! App manifests, `steamapps/appmanifest_<appid>.acf`: the fields podstage
//! reads to share an installed app into a sandbox.

use crate::error::Result;
use crate::steam::vdf::Doc;

/// `StateFlags`: the app is installed and up to date.
pub(crate) const FULLY_INSTALLED: u32 = 4;
/// `StateFlags`: an update is required; without files, an install.
pub(crate) const UPDATE_REQUIRED: u32 = 2;
/// `StateFlags`: an update is required, running, paused or started.
pub(crate) const UPDATE_PENDING: u32 = 2 | 256 | 512 | 1024;
/// The branch of an app every player gets.
pub(crate) const PUBLIC_BRANCH: &str = "public";
/// The most an app manifest is read to.
pub(crate) const MANIFEST_BYTES_MAX: u64 = 16 << 20;

/// The fields of an app manifest under `AppState`. None is required: a
/// missing one takes its default, and callers decide from `installdir`
/// and `state_flags` whether the app is usable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    /// `appid`; None when missing or no number. Callers name an app by its
    /// file name `appmanifest_<appid>.acf`, not by this field.
    pub appid: Option<u32>,
    /// `name`; the install folder when missing or empty.
    pub name: String,
    /// `installdir`; empty when missing. An app without one is skipped by
    /// every caller.
    pub installdir: String,
    /// `buildid`; 0 when missing or no number.
    pub buildid: u64,
    /// The app is on the branch every player gets: no `BetaKey` names
    /// another one, neither as chosen (`UserConfig`) nor as installed
    /// (`MountedConfig`).
    pub public_branch: bool,
    /// `StateFlags`; 0 when missing or no number, which reads as "not
    /// fully installed": staging of such an app counts as a live download.
    pub state_flags: u32,
    /// `SizeOnDisk` in bytes; None when missing, no number or 0.
    pub size_on_disk: Option<u64>,
}

impl Manifest {
    /// Parses a manifest through [`Doc::parse`]: input that does not parse
    /// completely is `Code::Invalid` with its offset.
    pub fn parse(bytes: &[u8]) -> Result<Manifest> {
        let doc = Doc::parse(bytes)?;
        let field = |key: &str| doc.get(&["AppState", key]).filter(|v| !v.is_empty());
        let installdir = field("installdir").unwrap_or_default().to_owned();
        let on_public = |config: &str| {
            let branch = doc.get(&["AppState", config, "BetaKey"]);
            branch.is_none_or(|b| b.is_empty() || b.eq_ignore_ascii_case(PUBLIC_BRANCH))
        };
        Ok(Manifest {
            appid: field("appid").and_then(number),
            name: field("name").map_or_else(|| installdir.clone(), str::to_owned),
            buildid: field("buildid").and_then(number).unwrap_or(0),
            public_branch: on_public("UserConfig") && on_public("MountedConfig"),
            state_flags: field("StateFlags").and_then(number).unwrap_or(0),
            size_on_disk: field("SizeOnDisk").and_then(number).filter(|&n| n > 0),
            installdir,
        })
    }
}

/// A decimal number; blanks around it are read past.
fn number<T: std::str::FromStr>(text: &str) -> Option<T> {
    text.trim().parse().ok()
}
