//! `client.json`: the host, the device token, the per-sandbox choices in the
//! keys the 0.10 client wrote, and the stream settings per host. The token
//! is a secret like a password: the file is mode 0600 in a 0700 folder,
//! replaced atomically, and `Debug` leaves the token out (R-CLT-02). A
//! missing or unreadable file loads as defaults, so a damaged file costs a
//! new sign-in, never a failed start.

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use podstage_core::fsx;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::stream::StreamSettings;

/// How the pointer of a stream behaves: `Game` a relative mouse, `Desktop`
/// an absolute one, so taps and trackpad clicks hit windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Pointer {
    Game,
    Desktop,
}

#[derive(Clone, Default, PartialEq, Serialize)]
pub struct ClientState {
    /// Base URL with scheme, `http://192.168.1.50:47800`.
    pub host: String,
    pub token: String,
    pub device: String,
    /// Versions whose update failed: never offered again.
    pub declined_versions: Vec<String>,
    pub pending_version: String,
    pub pointer: BTreeMap<String, Pointer>,
    /// The stream settings of each host, by its base URL (F-RMT-09).
    pub stream: BTreeMap<String, StreamSettings>,
}

impl fmt::Debug for ClientState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ClientState")
            .field("host", &self.host)
            .field("device", &self.device)
            .finish_non_exhaustive()
    }
}

impl ClientState {
    /// The state in `path`; unknown keys are ignored, a field of the wrong
    /// type gives the defaults.
    pub fn load(path: &Path) -> ClientState {
        fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .and_then(|v| ClientState::of(&v))
            .unwrap_or_default()
    }

    fn of(data: &Value) -> Option<ClientState> {
        let data = data.as_object()?;
        let mut st = ClientState::default();
        for (key, slot) in [
            ("host", &mut st.host),
            ("token", &mut st.token),
            ("device", &mut st.device),
            ("pending_version", &mut st.pending_version),
        ] {
            if let Some(v) = data.get(key) {
                *slot = v.as_str()?.to_owned();
            }
        }
        if let Some(v) = data.get("declined_versions") {
            let list = v.as_array()?.iter().filter_map(Value::as_str);
            st.declined_versions = list.filter(|s| !s.is_empty()).map(str::to_owned).collect();
        }
        // 0.9.0 wrote one string under this key.
        if let Some(old) = data.get("declined_version").and_then(Value::as_str) {
            st.decline(old);
        }
        if let Some(v) = data.get("pointer") {
            st.pointer = v
                .as_object()?
                .iter()
                .filter_map(|(k, v)| {
                    let mode = match v.as_str()? {
                        "game" => Pointer::Game,
                        "desktop" => Pointer::Desktop,
                        _ => return None,
                    };
                    Some((k.clone(), mode))
                })
                .collect();
        }
        // A damaged entry costs its own host's settings, never the sign-in.
        if let Some(Value::Object(hosts)) = data.get("stream") {
            st.stream = hosts
                .iter()
                .filter_map(|(host, v)| Some((host.clone(), StreamSettings::deserialize(v).ok()?)))
                .collect();
        }
        Some(st)
    }

    /// Blocks `version` for good (not saved).
    pub fn decline(&mut self, version: &str) {
        if !version.is_empty() && !self.declined_versions.iter().any(|v| v == version) {
            self.declined_versions.push(version.to_owned());
        }
    }

    pub fn pointer_of(&self, sandbox: &str) -> Pointer {
        self.pointer.get(sandbox).copied().unwrap_or(Pointer::Game)
    }

    /// The stream settings of `host`, the defaults for one without.
    pub fn stream_of(&self, host: &str) -> StreamSettings {
        self.stream.get(host).cloned().unwrap_or_default()
    }

    /// The stream settings of `host` to change (not saved).
    pub fn stream_mut(&mut self, host: &str) -> &mut StreamSettings {
        self.stream.entry(host.to_owned()).or_default()
    }

    /// Replaces the file at `path` whole, mode 0600, its folder 0700.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        let bytes = serde_json::to_vec_pretty(self)?;
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
            fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
        }
        fsx::write_private(path, &bytes).map_err(|e| io::Error::other(e.to_string()))
    }
}
