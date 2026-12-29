//! The compat tool mappings the last sync wrote into the sandbox Steam, per
//! appid. A mapping that differs from its record was picked in Steam's
//! menu and stays. Without a record, only a mapping equal to the one the
//! sync would write counts as its own.

use std::collections::BTreeMap;
use std::path::Path;

use podstage_proto::Code;

use crate::error::{Error, Result};
use crate::games::carry::{read_home_file, write_home_file};
use crate::saves::text::json_indent1;

/// Below the sandbox HOME, beside its other records.
const FILE: &str = ".local/share/podstage/compat-written.json";
const MAX_BYTES: u64 = 1 << 20;

/// The record of `home`; None when the file is missing or does not read.
pub(super) fn read(home: &Path) -> Option<BTreeMap<u32, String>> {
    read_home_file(home, FILE, MAX_BYTES).and_then(|bytes| serde_json::from_slice(&bytes).ok())
}

/// Replaces the record `last` of `home` with `now`. An empty one is written
/// too: with no record, a picked mapping equal to a later default would be
/// taken as the sync's own.
pub(super) fn write(
    home: &Path,
    last: Option<&BTreeMap<u32, String>>,
    now: &BTreeMap<u32, String>,
) -> Result<()> {
    if last == Some(now) {
        return Ok(());
    }
    let mut bytes = json_indent1(now)
        .map_err(|e| Error::new(Code::Internal, format!("cannot write JSON: {e}")))?;
    bytes.push(b'\n');
    write_home_file(home, FILE, &bytes)
}
