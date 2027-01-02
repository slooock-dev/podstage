//! Steam's games at the place podstage installs them ([`Place`]): what is
//! there, and the writes an order makes while no Steam of the place runs.
//!
//! An install is asked for with a manifest: Steam takes an app whose
//! `StateFlags` say "update required" and has no files yet as one to
//! install, without a question, at its next start. Written while that
//! Steam runs, the manifest is not seen and is overwritten at its exit,
//! silently. An update of an installed app is asked for with the same flag.
//!
//! `steamapps` is a session place, in a HOME and in the shared folder: it is
//! opened below the HOME or the folder, and everything in it by name, no
//! link followed. In a HOME a game folder that is a link is a share of
//! provisioning, not an install of its own.

use std::ffi::OsStr;
use std::io::Write;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use podstage_proto::Code;

use crate::error::{Error, Result};
use crate::fsx::{self, Folder, Kind, Opened};
use crate::paths::steam_home;
use crate::steam::acf::{
    FULLY_INSTALLED, MANIFEST_BYTES_MAX, Manifest, UPDATE_PENDING, UPDATE_REQUIRED,
};
use crate::steam::libraries::{InstalledApp, is_tool};
use crate::steam::owned::is_folder_name;
use crate::steam::shared::Place;
use crate::steam::vdf::Doc;

mod desktop;

/// `StateFlags` of an app Steam took off its schedule.
const UPDATE_PAUSED: u32 = 512;
/// When Steam begins an update it put off.
const PUT_OFF: &str = "ScheduledAutoUpdate";
/// What a manifest knows of the download that runs, or of the time Steam
/// put it off to.
const DOWNLOAD: [&str; 9] = [
    PUT_OFF,
    "UpdateResult",
    "BytesToDownload",
    "BytesDownloaded",
    "BytesToStage",
    "BytesStaged",
    "StagingSize",
    "TargetBuildID",
    "StagedDepots",
];
/// The most folders deep a download is measured.
const MEASURE_DEPTH: usize = 64;

/// The `steamapps` of a place.
#[derive(Debug, Clone)]
pub struct Steamapps {
    base: PathBuf,
    rel: PathBuf,
}

/// An app's manifest as an order follows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub flags: u32,
    /// The build the manifest names.
    pub build: u64,
    /// The game folder is there.
    pub folder: bool,
    /// In its place is a share of provisioning.
    pub share: bool,
    /// What Steam writes to disk in this install or update.
    pub to_stage: Option<u64>,
    /// `UpdateResult`; 0 without a failure.
    pub result: u32,
}

impl Status {
    /// A game that is there, an update that waits or runs beside it or not.
    pub fn installed(&self) -> bool {
        self.folder && self.flags & FULLY_INSTALLED != 0
    }

    /// Installed and up to date.
    pub fn complete(&self) -> bool {
        self.installed() && self.flags & UPDATE_PENDING == 0
    }

    /// A share of which Steam has nothing left to do, as it says itself.
    pub fn current(&self) -> bool {
        self.share && self.flags == FULLY_INSTALLED
    }

    /// Steam gave the download up, for a full disk or files it misses. No
    /// later start goes on with it.
    pub fn stuck(&self) -> bool {
        self.flags & UPDATE_PAUSED != 0 && self.result != 0
    }
}

impl Steamapps {
    /// Those of `place` for the sandbox with the HOME `home`.
    pub fn of(place: &Place, home: &Path) -> Steamapps {
        match place {
            Place::Shared(folder) => Steamapps {
                base: folder.clone(),
                rel: PathBuf::from("steamapps"),
            },
            Place::Home => Steamapps {
                base: home.to_path_buf(),
                rel: PathBuf::from(steam_home::STEAMAPPS),
            },
        }
    }

    pub fn path(&self) -> PathBuf {
        self.base.join(&self.rel)
    }

    /// None when it is not there.
    fn find(&self, below: &str) -> Result<Option<Folder>> {
        fsx::beneath::find_dir(&self.base, &self.rel.join(below))
            .map_err(|e| Error::io("open", &self.path().join(below), &e))
    }

    fn open(&self, below: &str) -> Result<Folder> {
        fsx::beneath::open_dir(&self.base, &self.rel.join(below), true)
            .map_err(|e| Error::io("open", &self.path().join(below), &e))
    }

    /// The apps installed here: a manifest and a real game folder. Steam's
    /// tools among them, marked. A manifest that does not read is left out
    /// with a log line.
    pub fn apps(&self) -> Result<Vec<InstalledApp>> {
        let Some(dir) = self.find("")? else {
            return Ok(Vec::new());
        };
        let mut out = Vec::new();
        for appid in self.ids(&dir)? {
            let Some((manifest, _)) = self.read(&dir, appid) else {
                continue;
            };
            if !is_folder_name(&manifest.installdir) || !self.has_folder(&manifest.installdir) {
                continue;
            }
            out.push(InstalledApp {
                appid,
                is_tool: is_tool(appid, &manifest.installdir),
                name: manifest.name,
                installdir: manifest.installdir,
                manifest: self.path().join(manifest_name(appid)),
                state_flags: manifest.state_flags,
                buildid: manifest.buildid,
                public_branch: manifest.public_branch,
                size_on_disk: manifest.size_on_disk,
            });
        }
        Ok(out)
    }

    /// The app ids of the manifests here, ascending.
    fn ids(&self, dir: &Folder) -> Result<Vec<u32>> {
        let names = dir
            .names()
            .map_err(|e| Error::io("list", &self.path(), &e))?;
        let mut ids: Vec<u32> = names
            .iter()
            .filter_map(|n| n.to_str()?.strip_prefix("appmanifest_"))
            .filter_map(|n| n.strip_suffix(".acf")?.parse().ok())
            .collect();
        ids.sort_unstable();
        Ok(ids)
    }

    /// The manifest of `appid`; None, with a log line, for one that does
    /// not read too.
    fn read(&self, dir: &Folder, appid: u32) -> Option<(Manifest, Doc)> {
        self.manifest(dir, appid)
            .map_err(|e| log::warn!("{e}"))
            .ok()
            .flatten()
    }

    fn manifest(&self, dir: &Folder, appid: u32) -> Result<Option<(Manifest, Doc)>> {
        let name = manifest_name(appid);
        let path = self.path().join(&name);
        let bytes = dir
            .read_regular(OsStr::new(&name), MANIFEST_BYTES_MAX)
            .map_err(|e| Error::io("read", &path, &e))?;
        let Some(bytes) = bytes else {
            return Ok(None);
        };
        let read = Manifest::parse(&bytes).and_then(|m| Ok((m, Doc::parse(&bytes)?)));
        read.map(Some)
            .map_err(|e| Error::new(e.code, format!("{}: {}", path.display(), e.detail)))
    }

    /// The name of another app here whose manifest names the folder
    /// `installdir`: some games install into the folder of another one.
    /// Steam takes names that differ in case for one folder.
    pub fn user_of(&self, installdir: &str, except: u32) -> Option<String> {
        let wanted = folder_key(installdir)?;
        let dir = self.find("").ok().flatten()?;
        let others = self.ids(&dir).unwrap_or_default();
        others
            .into_iter()
            .filter(|id| *id != except)
            .filter_map(|id| Some(self.read(&dir, id)?.0))
            .find(|m| folder_key(&m.installdir).as_ref() == Some(&wanted))
            .map(|m| m.name)
    }

    /// A folder of the place itself, no share of provisioning.
    pub fn has_folder(&self, installdir: &str) -> bool {
        self.kind_of(installdir) == Some(Kind::Dir)
    }

    fn is_share(&self, installdir: &str) -> bool {
        self.kind_of(installdir) == Some(Kind::Link)
    }

    fn kind_of(&self, installdir: &str) -> Option<Kind> {
        let common = self.find("common").ok().flatten()?;
        Some(common.lstat(OsStr::new(installdir)).ok()??.kind)
    }

    /// True for an installed `appid`, a share of provisioning included.
    pub fn has(&self, appid: u32) -> bool {
        let read = || self.read(&self.find("").ok()??, appid);
        read().is_some_and(|(m, _)| {
            m.state_flags & FULLY_INSTALLED != 0
                && is_folder_name(&m.installdir)
                && matches!(self.kind_of(&m.installdir), Some(Kind::Dir | Kind::Link))
        })
    }

    /// What the manifest of `appid` says; None without one. Every step of
    /// an order asks here what its game is now.
    pub fn status(&self, appid: u32) -> Option<Status> {
        let dir = self.find("").ok().flatten()?;
        let (manifest, doc) = self.read(&dir, appid)?;
        Some(self.status_of(&manifest, &doc))
    }

    fn status_of(&self, manifest: &Manifest, doc: &Doc) -> Status {
        let number = |key: &str| doc.get(&["AppState", key])?.trim().parse::<u64>().ok();
        let named = is_folder_name(&manifest.installdir);
        Status {
            flags: manifest.state_flags,
            build: manifest.buildid,
            folder: named && self.has_folder(&manifest.installdir),
            share: named && self.is_share(&manifest.installdir),
            to_stage: number("BytesToStage").filter(|n| *n > 0),
            result: number("UpdateResult")
                .and_then(|n| u32::try_from(n).ok())
                .unwrap_or(0),
        }
    }

    /// The name and the folder of `appid` by its manifest, also of an
    /// install that was cut short. None for a share of provisioning.
    pub fn names(&self, appid: u32) -> Option<(String, String)> {
        let dir = self.find("").ok().flatten()?;
        let (manifest, _) = self.read(&dir, appid)?;
        (is_folder_name(&manifest.installdir) && !self.is_share(&manifest.installdir))
            .then_some((manifest.name, manifest.installdir))
    }

    /// True while Steam loads a tool here: Proton, a runtime or the
    /// redistributables, which an install brings along by itself.
    pub fn loads_tools(&self) -> bool {
        let Ok(Some(dir)) = self.find("") else {
            return false;
        };
        let ids = self.ids(&dir).unwrap_or_default();
        ids.iter()
            .filter_map(|id| Some((*id, self.read(&dir, *id)?)))
            .any(|(id, (m, doc))| {
                m.state_flags & UPDATE_PENDING != 0
                    && !self.status_of(&m, &doc).stuck()
                    && is_tool(id, &m.installdir)
                    && !self.is_share(&m.installdir)
            })
    }

    /// Asks the next Steam start for an install of `appid` into
    /// `installdir`. An order that was cut short has a manifest of Steam's
    /// own: it stays, with what it knows of the download, unless that is
    /// [`Status::stuck`].
    pub fn ask_install(&self, appid: u32, name: &str, installdir: &str) -> Result<()> {
        if !is_folder_name(installdir) {
            return Err(Error::new(Code::Invalid, "the game names no folder"));
        }
        let dir = self.open("")?;
        if let Some((manifest, doc)) = self.read(&dir, appid)
            && manifest.state_flags & UPDATE_PENDING != 0
        {
            return self.go_on(&dir, appid, &manifest, doc);
        }
        // A share of provisioning under that name: Steam would install
        // through the link, into the desktop's library.
        let common = self.open("common")?;
        let at = OsStr::new(installdir);
        if matches!(common.lstat(at), Ok(Some(meta)) if meta.kind == Kind::Link) {
            common
                .remove(at)
                .map_err(|e| Error::io("remove", &self.path().join("common").join(at), &e))?;
        }
        let quoted = |text: &str| text.replace('\\', "\\\\").replace('"', "\\\"");
        let text = format!(
            "\"AppState\"\n{{\n\t\"appid\"\t\t\"{appid}\"\n\t\"Universe\"\t\t\"1\"\n\
             \t\"name\"\t\t\"{}\"\n\t\"StateFlags\"\t\t\"{UPDATE_REQUIRED}\"\n\
             \t\"installdir\"\t\t\"{}\"\n}}\n",
            quoted(name),
            quoted(installdir)
        );
        self.write(&dir, appid, text.as_bytes())
    }

    /// Takes back an [`Steamapps::ask_install`] of which Steam loaded
    /// nothing: the next start asks for it no more.
    pub fn withdraw(&self, appid: u32) -> Result<()> {
        let fresh = |s: &Status| s.flags == UPDATE_REQUIRED && !s.folder;
        if !self.status(appid).as_ref().is_some_and(fresh) || self.loaded(appid) > 0 {
            return Ok(());
        }
        self.remove(appid, "")
    }

    /// Asks the next Steam start to bring `appid` up to date. What it has
    /// loaded for that stays.
    pub fn ask_update(&self, appid: u32) -> Result<()> {
        let dir = self.open("")?;
        let Some((manifest, doc)) = self.read(&dir, appid) else {
            return Err(Error::new(
                Code::NotFound,
                format!("app {appid} is not installed here"),
            ));
        };
        if manifest.state_flags & UPDATE_PENDING != 0 {
            return self.go_on(&dir, appid, &manifest, doc);
        }
        let flags = (manifest.state_flags | UPDATE_REQUIRED).to_string();
        self.write(&dir, appid, &doc.set(&["AppState", "StateFlags"], &flags)?)
    }

    /// Leaves a download that waits to Steam, for its next start and not
    /// for the time it put it off to; nor does a pause hold it, which Steam
    /// keeps over a start. One that is [`Status::stuck`] starts over: what
    /// was loaded goes, and what the manifest knows of it.
    fn go_on(&self, dir: &Folder, appid: u32, manifest: &Manifest, doc: Doc) -> Result<()> {
        if !self.status_of(manifest, &doc).stuck() {
            let flags = manifest.state_flags & !UPDATE_PAUSED;
            let put_off = ["AppState", PUT_OFF];
            if flags == manifest.state_flags && doc.get(&put_off).is_none() {
                return Ok(());
            }
            let doc = Doc::parse(&doc.remove(&put_off))?;
            let bytes = doc.set(&["AppState", "StateFlags"], &flags.to_string())?;
            return self.write(dir, appid, &bytes);
        }
        log::info!("app {appid}: Steam gave its download up, it starts over");
        self.start_over(dir, appid, manifest, doc)
    }

    fn start_over(
        &self,
        dir: &Folder,
        appid: u32,
        manifest: &Manifest,
        mut doc: Doc,
    ) -> Result<()> {
        self.drop_download(appid)?;
        for key in DOWNLOAD {
            doc = Doc::parse(&doc.remove(&["AppState", key]))?;
        }
        let flags = (manifest.state_flags & FULLY_INSTALLED | UPDATE_REQUIRED).to_string();
        self.write(dir, appid, &doc.set(&["AppState", "StateFlags"], &flags)?)
    }

    fn write(&self, dir: &Folder, appid: u32, bytes: &[u8]) -> Result<()> {
        let name = manifest_name(appid);
        dir.write_atomic(OsStr::new(&name), 0o644, |f| f.write_all(bytes))
            .map_err(|e| Error::io("write", &self.path().join(&name), &e))
    }

    /// Takes away what an install of `appid` that was cancelled left. A
    /// session may have finished it since: a game the manifest calls
    /// installed stays whole, with its update. An error for a manifest that
    /// does not read: what it says of the files is not known. The game's
    /// folder stays without `installdir`, it was there before, and without a
    /// manifest: Steam uninstalled the game itself and left it.
    pub fn undo(&self, appid: u32, installdir: Option<&str>) -> Result<()> {
        let Some(dir) = self.find("")? else {
            return Ok(());
        };
        let manifest = self.manifest(&dir, appid)?.map(|(manifest, _)| manifest);
        if let Some(manifest) = &manifest
            && manifest.state_flags & FULLY_INSTALLED != 0
        {
            log::info!("app {appid}: installed meanwhile, it stays");
            return Ok(());
        }
        let folder = installdir.filter(|_| manifest.is_some());
        self.remove(appid, folder.unwrap_or_default())
    }

    /// Takes `appid` away: its manifest first, so that a remove cut short
    /// leaves no game that looks installed, then what was loaded of it and
    /// the game folder `installdir`, a link only as a link, unless another
    /// app uses it ([`Steamapps::user_of`]).
    pub fn remove(&self, appid: u32, installdir: &str) -> Result<()> {
        let Some(dir) = self.find("")? else {
            return Ok(());
        };
        let name = manifest_name(appid);
        dir.remove(OsStr::new(&name))
            .map_err(|e| Error::io("remove", &self.path().join(&name), &e))?;
        self.drop_download(appid)?;
        if !is_folder_name(installdir) {
            return Ok(());
        }
        if let Some(other) = self.user_of(installdir, appid) {
            log::info!("app {appid}: its folder stays, {other} uses it");
            return Ok(());
        }
        self.remove_below("common", installdir)
    }

    /// Removes what was loaded of `appid`. Steam's record of the pieces it
    /// has lies beside them, one file per depot, and goes first: with the
    /// record alone Steam takes the pieces for loaded and then refuses the
    /// game for the files it misses.
    fn drop_download(&self, appid: u32) -> Result<()> {
        let record = format!("state_{appid}_");
        if let Some(dir) = self.find("downloading")? {
            let at = self.path().join("downloading");
            for name in dir.names().map_err(|e| Error::io("list", &at, &e))? {
                if name.to_str().is_some_and(|n| n.starts_with(&record)) {
                    dir.remove(&name)
                        .map_err(|e| Error::io("remove", &at.join(&name), &e))?;
                }
            }
        }
        self.remove_below("downloading", &appid.to_string())
    }

    fn remove_below(&self, folder: &str, name: &str) -> Result<()> {
        let Some(dir) = self.find(folder)? else {
            return Ok(());
        };
        let name = OsStr::new(name);
        match dir.lstat(name) {
            Ok(None) => Ok(()),
            Ok(Some(_)) => dir.remove_all_writable(name),
            Err(e) => Err(e),
        }
        .map_err(|e| Error::io("remove", &self.path().join(folder).join(name), &e))
    }

    /// The disk space of what Steam is loading for `appid`.
    pub fn loaded(&self, appid: u32) -> u64 {
        let Ok(Some(dir)) = self.find("downloading") else {
            return 0;
        };
        match dir.open_dir(OsStr::new(&appid.to_string())) {
            Ok(folder) => space(&folder, MEASURE_DEPTH),
            Err(_) => 0,
        }
    }

    /// A number that changes while Steam loads or writes anything here: the
    /// downloads' space and every manifest's content.
    pub fn pulse(&self) -> u64 {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut h = DefaultHasher::new();
        if let Ok(Some(dir)) = self.find("downloading") {
            space(&dir, MEASURE_DEPTH).hash(&mut h);
        }
        if let Ok(Some(dir)) = self.find("") {
            for id in self.ids(&dir).unwrap_or_default() {
                let name = manifest_name(id);
                let read = dir.read_regular(OsStr::new(&name), MANIFEST_BYTES_MAX);
                (id, read.ok().flatten()).hash(&mut h);
            }
        }
        h.finish()
    }

    /// The space left at the place, in bytes.
    pub fn free(&self) -> Option<u64> {
        let there = self.path();
        let there = there.ancestors().find(|p| p.is_dir())?;
        fsx::free(there).ok()
    }
}

/// The prefix of `appid` in the HOME `home`: games of every place keep
/// theirs there.
pub fn has_prefix(home: &Path, appid: u32) -> bool {
    let rel = Path::new(steam_home::STEAMAPPS).join(format!("compatdata/{appid}/pfx"));
    matches!(fsx::beneath::find_dir(home, &rel), Ok(Some(_)))
}

/// The disk space of what the Steam of `home` loads to update itself: it
/// does that before it signs in, and starts no game's download meanwhile.
pub fn own_update(home: &Path) -> u64 {
    let rel = Path::new(steam_home::ROOT).join("package");
    match fsx::beneath::find_dir(home, &rel) {
        Ok(Some(dir)) => space(&dir, 1),
        _ => 0,
    }
}

/// Removes the prefix of `appid` in the HOME `home`, with every save in it.
pub fn remove_prefix(home: &Path, appid: u32) -> Result<()> {
    let of_home = Steamapps::of(&Place::Home, home);
    of_home.remove_below("compatdata", &appid.to_string())
}

/// What two names of one folder have in common: `is_folder_name` takes a
/// trailing slash, and case does not count.
pub(crate) fn folder_key(installdir: &str) -> Option<String> {
    let name = Path::new(installdir).file_name()?;
    Some(name.to_str()?.to_lowercase())
}

fn manifest_name(appid: u32) -> String {
    format!("appmanifest_{appid}.acf")
}

/// The disk space of the files below `dir`, no link followed. Steam makes
/// them at their full length first and fills them: the length says nothing.
fn space(dir: &Folder, depth: usize) -> u64 {
    let mut sum = 0u64;
    for name in dir.names().unwrap_or_default() {
        let bytes = match dir.lstat(&name) {
            Ok(Some(meta)) if meta.kind == Kind::Dir && depth > 0 => dir
                .open_dir(&name)
                .map_or(0, |below| space(&below, depth - 1)),
            Ok(Some(meta)) if meta.kind == Kind::Regular => match dir.open_regular(&name) {
                Ok(Opened::Regular(_, meta)) => meta.blocks().saturating_mul(512),
                _ => 0,
            },
            _ => 0,
        };
        sum = sum.saturating_add(bytes);
    }
    sum
}
