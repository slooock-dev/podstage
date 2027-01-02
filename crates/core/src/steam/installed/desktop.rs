//! An update of a game of the desktop's Steam by the Steam of a sandbox
//! that writes the desktop's libraries (`library_rw`). The game's folder is
//! the desktop's, by way of the share in the HOME; the manifest the update
//! is noted in is the HOME's copy. The desktop's own manifest would go on
//! naming the old version: [`Steamapps::take_version`] tells it.

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};

use podstage_proto::Code;

use super::{DOWNLOAD, MEASURE_DEPTH, PUT_OFF, Steamapps, UPDATE_PAUSED};
use crate::error::{Error, Result};
use crate::fsx::{Folder, Kind};
use crate::steam::acf::{FULLY_INSTALLED, UPDATE_PENDING, UPDATE_REQUIRED};
use crate::steam::libraries::InstalledApp;
use crate::steam::vdf::Doc;

/// What a manifest says of the version whose files are there.
const VERSION: [&str; 7] = [
    "buildid",
    "LastUpdated",
    "SizeOnDisk",
    "InstalledDepots",
    "SharedDepots",
    "InstallScripts",
    "MountedConfig",
];

fn missing(appid: u32) -> Error {
    Error::new(
        Code::NotFound,
        format!("app {appid} has no manifest to update it by"),
    )
}

impl Steamapps {
    /// The `steamapps` of the library that holds `app`.
    pub fn holding(app: &InstalledApp) -> Steamapps {
        let base = app.manifest.parent().unwrap_or(Path::new(""));
        Steamapps {
            base: base.to_path_buf(),
            rel: PathBuf::new(),
        }
    }

    /// Steam has loaded something for `appid` here that is not installed
    /// yet. True also when that cannot be told.
    pub fn begun(&self, appid: u32) -> bool {
        let dir = match self.find("downloading") {
            Ok(Some(dir)) => dir,
            Ok(None) => return false,
            Err(_) => return true,
        };
        let name = appid.to_string();
        match dir.lstat(OsStr::new(&name)) {
            Ok(None) => false,
            Ok(Some(_)) => dir
                .open_dir(OsStr::new(&name))
                .and_then(|below| below.names())
                .map_or(true, |names| !names.is_empty()),
            Err(_) => true,
        }
    }

    /// The DLCs of which `appid` has files here; None without a manifest
    /// that says it.
    pub fn dlcs(&self, appid: u32) -> Option<BTreeSet<u32>> {
        let dir = self.find("").ok().flatten()?;
        let (_, doc) = self.read(&dir, appid)?;
        let depots = doc.pairs(&["AppState", "InstalledDepots"])?;
        let fields = depots.iter().filter_map(|depot| depot.pairs()).flatten();
        fields
            .filter(|f| f.key().eq_ignore_ascii_case("dlcappid"))
            .map(|f| f.text()?.trim().parse().ok())
            .collect()
    }

    /// The build Steam loads or waits to load for `appid`, by its manifest.
    pub fn target(&self, appid: u32) -> Option<u64> {
        let dir = self.find("").ok().flatten()?;
        let (_, doc) = self.read(&dir, appid)?;
        doc.get(&["AppState", "TargetBuildID"])?.trim().parse().ok()
    }

    /// Notes that `appid` needs an update; one that waits for it already
    /// stays as it is, with the time Steam put it off to.
    pub fn flag(&self, appid: u32) -> Result<()> {
        let dir = self.find("")?.ok_or_else(|| missing(appid))?;
        let (manifest, doc) = self.manifest(&dir, appid)?.ok_or_else(|| missing(appid))?;
        if manifest.state_flags & UPDATE_PENDING != 0 {
            return Ok(());
        }
        let flags = (manifest.state_flags | UPDATE_REQUIRED).to_string();
        self.write(&dir, appid, &doc.set(&["AppState", "StateFlags"], &flags)?)
    }

    /// A number that changes while Steam writes the game folder
    /// `installdir`. Reads every name in it.
    pub fn touched(&self, installdir: &str) -> u64 {
        let mut h = DefaultHasher::new();
        if let Ok(Some(common)) = self.find("common")
            && let Ok(dir) = common.open_dir(OsStr::new(installdir))
        {
            touched(&dir, MEASURE_DEPTH, &mut h);
        }
        h.finish()
    }

    /// The shares whose update is paused.
    pub fn paused(&self) -> BTreeSet<u32> {
        let Ok(Some(dir)) = self.find("") else {
            return BTreeSet::new();
        };
        let ids = self.ids(&dir).unwrap_or_default();
        let paused = |id: &u32| {
            self.read(&dir, *id).is_some_and(|(manifest, _)| {
                manifest.state_flags & UPDATE_PAUSED != 0 && self.is_share(&manifest.installdir)
            })
        };
        ids.into_iter().filter(paused).collect()
    }

    /// The shares whose update Steam gave up in a run wait for it again,
    /// until `at` (seconds since 1970). A run has the desktop's libraries
    /// read-only but for what is ordered, and Steam tries what else it finds
    /// outdated: no later start would go on with that by itself, and without
    /// a time the next run would load it again for nothing. `before`: those
    /// paused when the run began, by the user perhaps, which stay so. Steam
    /// names no reason for a folder it cannot write; without `before` only
    /// those count that have one ([`super::Status::stuck`]).
    pub fn release(&self, at: u64, before: Option<&BTreeSet<u32>>) -> Result<()> {
        let paused = self.paused();
        let Some(dir) = self.find("")? else {
            return Ok(());
        };
        for appid in self.ids(&dir)? {
            let Some((manifest, doc)) = self.read(&dir, appid) else {
                continue;
            };
            let gave_up = before.is_some_and(|before| !before.contains(&appid));
            if !paused.contains(&appid) || !gave_up && !self.status_of(&manifest, &doc).stuck() {
                continue;
            }
            self.start_over(&dir, appid, &manifest, doc)?;
            let time = format!("\t\"{PUT_OFF}\"\t\t\"{at}\"\n");
            let doc = self.manifest(&dir, appid)?.map(|(_, doc)| doc);
            let put_off =
                doc.and_then(|doc| doc.insert_before_close(&["AppState"], time.as_bytes()));
            if let Some(bytes) = put_off {
                self.write(&dir, appid, &bytes)?;
            }
        }
        Ok(())
    }

    /// Asks the next Steam start to update `appid` from the version its
    /// manifest names. What was loaded for another one goes.
    pub fn ask_afresh(&self, appid: u32) -> Result<()> {
        let dir = self.find("")?.ok_or_else(|| missing(appid))?;
        let (manifest, doc) = self.manifest(&dir, appid)?.ok_or_else(|| missing(appid))?;
        self.start_over(&dir, appid, &manifest, doc)
    }

    /// The manifest of `appid` here names the version the one in `from`
    /// names, as installed with no update pending; every other field stays.
    /// For the game's library with no Steam of it open, which would write
    /// its own word over this at its exit. An error, and nothing written,
    /// unless both manifests name one folder and the other one a version.
    /// After [`Steamapps::flush`].
    pub fn take_version(&self, appid: u32, from: &Steamapps) -> Result<()> {
        let none = || missing(appid);
        let dir = self.find("")?.ok_or_else(none)?;
        let (old, doc) = self.manifest(&dir, appid)?.ok_or_else(none)?;
        let other = from.find("")?.ok_or_else(none)?;
        let (new, of) = from.manifest(&other, appid)?.ok_or_else(none)?;
        let depots = of.keys(&["AppState", "InstalledDepots"]);
        let named = new.buildid != 0 && depots.is_some_and(|d| !d.is_empty());
        if !named || old.installdir != new.installdir || new.state_flags != FULLY_INSTALLED {
            return Err(Error::new(
                Code::Invalid,
                format!("app {appid}: the sandbox's manifest names no version of this game"),
            ));
        }
        self.write(&dir, appid, &with_version(doc, &of)?)
    }

    /// Everything Steam wrote here is on disk after it: after a power cut
    /// nothing looks at files whose manifest calls them whole.
    pub fn flush(&self) -> Result<()> {
        let Some(dir) = self.find("")? else {
            return Ok(());
        };
        dir.sync_fs()
            .map_err(|e| Error::io("flush", &self.path(), &e))
    }

    /// The manifests of the shares go: the next start copies the desktop's.
    /// For when their overlay went, and with it the files of a version the
    /// desktop does not have: Steam would take the old ones for those,
    /// silently.
    pub fn forget_shares(&self) -> Result<()> {
        let Some(dir) = self.find("")? else {
            return Ok(());
        };
        for appid in self.ids(&dir)? {
            if let Some((manifest, _)) = self.read(&dir, appid)
                && self.is_share(&manifest.installdir)
            {
                self.remove(appid, "")?;
            }
        }
        Ok(())
    }
}

fn touched(dir: &Folder, depth: usize, h: &mut DefaultHasher) {
    for name in dir.names().unwrap_or_default() {
        let Ok(Some(meta)) = dir.lstat(&name) else {
            continue;
        };
        (&name, meta.mtime, meta.changed).hash(h);
        if meta.kind == Kind::Dir
            && depth > 0
            && let Ok(below) = dir.open_dir(&name)
        {
            touched(&below, depth - 1, h);
        }
    }
}

/// `doc` with the version of `of`, whose values go in as they are.
fn with_version(mut doc: Doc, of: &Doc) -> Result<Vec<u8>> {
    let mut version = Vec::new();
    for pair in of.pairs(&["AppState"]).unwrap_or_default() {
        let same = |key: &&&str| key.eq_ignore_ascii_case(pair.key());
        let Some(key) = VERSION.iter().find(same) else {
            continue;
        };
        let between = if pair.text().is_some() {
            "\t\t"
        } else {
            "\n\t"
        };
        version.extend(format!("\t\"{key}\"{between}").into_bytes());
        version.extend(&of.bytes()[pair.span()]);
        version.push(b'\n');
    }
    for key in VERSION.iter().chain(&DOWNLOAD) {
        doc = Doc::parse(&doc.remove(&["AppState", key]))?;
    }
    let bytes = doc
        .insert_before_close(&["AppState"], &version)
        .ok_or_else(|| Error::new(Code::Invalid, "the manifest has no AppState"))?;
    let flags = FULLY_INSTALLED.to_string();
    Doc::parse(&bytes)?.set(&["AppState", "StateFlags"], &flags)
}
