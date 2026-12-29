//! Who is logged in to a Steam HOME: `config/loginusers.vdf` of its Steam
//! root, and whether Steam ran there at all. Read only.
//!
//! Every answer that a read can fail tells "nothing there" from "could not
//! read": a missing file is an empty answer, any other failure and a file
//! that does not parse completely are an error or [`Fact::Unknown`]. A
//! caller that guards a step on a login treats `Unknown` as logged in.
//! Errors name the file that failed and nothing from its content: no
//! account name, no SteamID.
//!
//! A sandbox HOME is a session place: the login file is read through
//! [`fsx::beneath`] from the HOME, a regular file only, no link followed.
//! Read through a link, a file outside would decide whether a step guarded
//! on a login runs; a fifo would hold the read.

use std::fs;
use std::io;
use std::path::Path;

use podstage_proto::Code;

use crate::error::{Error, Result};
use crate::fsx;
use crate::steam::Fact;
use crate::steam::vdf::Doc;

/// Steam's data folder below a HOME.
const STEAM_BELOW_HOME: &str = ".local/share/Steam";
/// The login file below a Steam root.
const LOGIN_FILE: &str = "config/loginusers.vdf";
/// The most the login file is read to.
const LOGIN_BYTES_MAX: u64 = 16 << 20;

/// One account of `loginusers.vdf`.
#[derive(Clone, PartialEq, Eq)]
pub struct Account {
    /// The 17 digit SteamID64, the block's key.
    pub steam_id: u64,
    /// `AccountName`; empty when the entry has none.
    pub name: String,
    /// `MostRecent` is 1: the account Steam logs in on its next start.
    pub most_recent: bool,
}

/// The name and id are the user's: they stay out of logs.
impl std::fmt::Debug for Account {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Account")
            .field("most_recent", &self.most_recent)
            .finish_non_exhaustive()
    }
}

impl Account {
    /// The 32 bit account id: the name of the `userdata/<id>` folder.
    pub fn account_id(&self) -> u64 {
        self.steam_id & 0xFFFF_FFFF
    }
}

/// The account that is the one in use, as far as the file says: the
/// `MostRecent` one, else the only one listed; None otherwise. Any other
/// pick may be an account that does not run, and its data another user's.
pub fn strict_active(accounts: &[Account]) -> Option<&Account> {
    match accounts {
        [only] => Some(only),
        _ => accounts.iter().find(|a| a.most_recent),
    }
}

/// The account in use ([`strict_active`]) of the Steam root
/// `steam_root`; None when its file cannot be read or names none.
pub(crate) fn desktop_active(steam_root: &Path) -> Option<Account> {
    let accounts = accounts_in_root(steam_root).ok()?;
    strict_active(&accounts).cloned()
}

/// The accounts a Steam with the login file `accounts` may log into: the
/// one in use when the file names it ([`strict_active`] among the named
/// ones), else every named one. The one rule for "the same account" of
/// the start gates and the host login; two spellings would let one of
/// them pass what the other refuses.
pub fn candidates(accounts: &[Account]) -> Vec<u64> {
    let named: Vec<Account> = accounts
        .iter()
        .filter(|a| !a.name.is_empty())
        .cloned()
        .collect();
    match strict_active(&named) {
        Some(active) => vec![active.steam_id],
        None => named.iter().map(|a| a.steam_id).collect(),
    }
}

/// The accounts of the Steam of `home` (`.local/share/Steam`), in file
/// order. Empty when it has no `loginusers.vdf`; `Err` when the file cannot
/// be read or does not parse completely.
pub fn accounts(home: &Path) -> Result<Vec<Account>> {
    read_accounts(home, &Path::new(STEAM_BELOW_HOME).join(LOGIN_FILE))
}

/// [`accounts`] for a Steam root itself (the desktop's).
pub fn accounts_in_root(steam_root: &Path) -> Result<Vec<Account>> {
    read_accounts(steam_root, Path::new(LOGIN_FILE))
}

/// The accounts of the login file `rel` below `base`, read through
/// [`fsx::beneath`]: a link on the way or at the file, and a file that is
/// no regular one, is an error.
fn read_accounts(base: &Path, rel: &Path) -> Result<Vec<Account>> {
    let path = base.join(rel);
    let bytes = match fsx::beneath::read(base, rel, LOGIN_BYTES_MAX) {
        Ok(Some(bytes)) => bytes,
        Ok(None) => return Ok(Vec::new()),
        Err(e) => return Err(Error::io("read", &path, &e)),
    };
    let doc = Doc::parse(&bytes).map_err(|e| {
        Error::new(
            Code::Invalid,
            format!("cannot parse {}: {}", path.display(), e.detail),
        )
        .with("path", path.to_string_lossy().into_owned())
    })?;
    let field = |id: &str, key: &str| doc.get(&["users", id, key]).unwrap_or_default();
    Ok(doc
        .keys(&["users"])
        .unwrap_or_default()
        .into_iter()
        .filter(|k| k.len() == 17 && k.bytes().all(|b| b.is_ascii_digit()))
        .filter_map(|id| {
            Some(Account {
                steam_id: id.parse().ok()?,
                name: field(id, "AccountName").to_owned(),
                most_recent: field(id, "MostRecent").trim() == "1",
            })
        })
        .collect())
}

/// Whether the Steam of `home` has a persisted login: some account with an
/// `AccountName`. `loginusers.vdf` appears with the first login; Steam
/// opened and closed without one does not create it. `Unknown` when the
/// file cannot be read or does not parse: that is not "logged out".
pub fn logged_in(home: &Path) -> Fact {
    match accounts(home) {
        Ok(list) if list.iter().any(|a| !a.name.is_empty()) => Fact::Yes,
        Ok(_) => Fact::No,
        Err(_) => Fact::Unknown,
    }
}

/// Whether Steam ran in `home` once: its `steamapps` folder exists. Any
/// failure of the lookup other than "not there" is `Unknown`.
pub fn bootstrapped(home: &Path) -> Fact {
    match fs::metadata(home.join(STEAM_BELOW_HOME).join("steamapps")) {
        Ok(_) => Fact::Yes,
        Err(e) if absent(&e) => Fact::No,
        Err(_) => Fact::Unknown,
    }
}

/// The path names nothing: a missing entry, or a parent that is no folder.
fn absent(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
    )
}
