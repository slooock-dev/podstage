//! `client.json`: the host used last, the device token there, the pointer
//! mode, the controller and the Steam button of this device, the stream settings per host, the
//! other hosts this device is signed in at with the name of each, the
//! certificate of each host that has one ([`crate::contact`]) and the address
//! that wakes it, if it said one ([`crate::wake`]). The tokens are
//! secrets like passwords: the file is mode 0600 in a 0700 folder, replaced
//! atomically, and `Debug` leaves them out (R-CLT-02). A missing or unreadable
//! file loads as defaults, so a damaged file costs a new sign-in, never a
//! failed start; a damaged host costs its own sign-in only.

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use podstage_client::{Fingerprint, normalize_host};
use podstage_core::fsx;
use podstage_proto::{Mac, mac};
use podstage_sdlui::controller::Controller;
use podstage_sdlui::steam_button::Setting;
use serde::{Deserialize, Serialize, Serializer};
use serde_json::Value;

use crate::stream::StreamSettings;

/// How the pointer of a stream behaves: `Games` a relative mouse, `Desktop`
/// an absolute one, so taps and trackpad clicks hit windows, `Automatic` one
/// or the other as the session shows its cursor.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Pointer {
    #[default]
    Automatic,
    Games,
    Desktop,
}

impl Pointer {
    pub fn next(self) -> Pointer {
        match self {
            Pointer::Automatic => Pointer::Games,
            Pointer::Games => Pointer::Desktop,
            Pointer::Desktop => Pointer::Automatic,
        }
    }

    fn is_default(&self) -> bool {
        *self == Pointer::default()
    }
}

/// A host this device is signed in at beside the one used last.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Known {
    /// Base URL as [`ClientState::host`].
    pub host: String,
    pub token: String,
    #[serde(default)]
    pub device: String,
    /// The PC's name as last seen; empty before its first answer.
    #[serde(default)]
    pub name: String,
    /// As [`ClientState::cert`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cert: Option<Fingerprint>,
    /// As [`ClientState::wake`].
    #[serde(
        default,
        deserialize_with = "mac::read",
        skip_serializing_if = "Option::is_none"
    )]
    pub wake: Option<Mac>,
}

impl fmt::Debug for Known {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Known")
            .field("host", &self.host)
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

impl Known {
    /// An address as [`normalize_host`] writes it, and a token.
    fn usable(&self) -> bool {
        !self.token.is_empty()
            && normalize_host(&self.host).is_ok_and(|address| address == self.host)
    }

    /// Both are sign-ins at one PC: a certificate names it, whatever its
    /// address is.
    fn same_pc(&self, other: &Known) -> bool {
        self.host == other.host || (self.cert.is_some() && self.cert == other.cert)
    }
}

#[derive(Clone, Default, PartialEq, Serialize)]
pub struct ClientState {
    /// The host used last: base URL with scheme, `http://192.168.1.50:47800`.
    pub host: String,
    pub token: String,
    pub device: String,
    /// The name of the host as last seen: its group shows it while the host
    /// is silent. Empty while there is no other host, and left out of the
    /// file then.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// The certificate of the host, once known: it is reached over TLS only
    /// then. Left out of the file before that.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cert: Option<Fingerprint>,
    /// The address that wakes the host, as it last said; left out of the file
    /// for a host that says none. One that does not read is none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wake: Option<Mac>,
    /// Versions whose update failed: never offered again.
    pub declined_versions: Vec<String>,
    pub pending_version: String,
    /// For every session; left out of the file while it is `Automatic`.
    #[serde(rename = "pointer_mode", skip_serializing_if = "Pointer::is_default")]
    pub pointer: Pointer,
    /// The buttons that open Steam in every session; left out of the file
    /// while it is the default.
    #[serde(skip_serializing_if = "Setting::is_default", serialize_with = "text")]
    pub steam_button: Setting,
    /// What every session sees this device's pads as; left out of the file
    /// while it is `Automatic`.
    #[serde(
        skip_serializing_if = "Controller::is_automatic",
        serialize_with = "named"
    )]
    pub controller: Controller,
    /// The stream settings of each host, by its base URL (F-RMT-09).
    pub stream: BTreeMap<String, StreamSettings>,
    /// The other hosts, the one used last first; no two and none of them at
    /// one address with `host`. Left out of the file while there is none:
    /// with one host it is the file 0.12 writes.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub hosts: Vec<Known>,
}

fn text<S: Serializer>(set: &Setting, to: S) -> Result<S::Ok, S::Error> {
    to.collect_str(set)
}

fn named<S: Serializer>(controller: &Controller, to: S) -> Result<S::Ok, S::Error> {
    to.serialize_str(controller.name())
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
    /// type gives the defaults, a damaged entry of `hosts` is left out. A
    /// damaged certificate costs the sign-in it belongs to: read as none, the
    /// token would go out over http. The first other host takes the place of
    /// a host used last without a sign-in.
    pub fn load(path: &Path) -> ClientState {
        let data = fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .unwrap_or_default();
        let mut st = ClientState::of(&data).unwrap_or_default();
        for entry in data["hosts"].as_array().into_iter().flatten() {
            let known = Known::deserialize(entry).ok().filter(Known::usable);
            let Some(known) = known.filter(|k| !st.signed_in_at(&k.host)) else {
                continue;
            };
            if st.token.is_empty() || st.host.is_empty() {
                st.set_first(known);
            } else {
                st.hosts.push(known);
            }
        }
        st.name_among_several();
        st
    }

    fn of(data: &Value) -> Option<ClientState> {
        let data = data.as_object()?;
        let mut st = ClientState::default();
        for (key, slot) in [
            ("host", &mut st.host),
            ("token", &mut st.token),
            ("device", &mut st.device),
            ("name", &mut st.name),
            ("pending_version", &mut st.pending_version),
        ] {
            if let Some(v) = data.get(key) {
                *slot = v.as_str()?.to_owned();
            }
        }
        if let Some(v) = data.get("cert") {
            match Fingerprint::deserialize(v) {
                Ok(cert) => st.cert = Some(cert),
                Err(_) => st.token.clear(),
            }
        }
        st.wake = data.get("wake").and_then(|v| mac::read(v).ok()).flatten();
        if let Some(v) = data.get("declined_versions") {
            let list = v.as_array()?.iter().filter_map(Value::as_str);
            st.declined_versions = list.filter(|s| !s.is_empty()).map(str::to_owned).collect();
        }
        // 0.9.0 wrote one string under this key.
        if let Some(old) = data.get("declined_version").and_then(Value::as_str) {
            st.decline(old);
        }
        // One that does not read costs the choice, never the sign-in.
        if let Some(v) = data.get("pointer_mode") {
            st.pointer = Pointer::deserialize(v).unwrap_or_default();
        }
        if let Some(text) = data.get("steam_button").and_then(Value::as_str) {
            st.steam_button = text.parse().unwrap_or_default();
        }
        if let Some(name) = data.get("controller").and_then(Value::as_str) {
            st.controller = Controller::of_name(name).unwrap_or_default();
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

    fn set_first(&mut self, known: Known) {
        (self.host, self.token, self.device) = (known.host, known.token, known.device);
        (self.name, self.cert, self.wake) = (known.name, known.cert, known.wake);
    }

    /// With one host its name is not kept: the file is the one 0.12 writes.
    fn name_among_several(&mut self) {
        if self.hosts.is_empty() {
            self.name.clear();
        }
    }

    /// The sign-in at `host`; the only one is without its name.
    pub fn known(&self, host: &str) -> Option<Known> {
        if self.host == host && !self.token.is_empty() {
            return Some(Known {
                host: self.host.clone(),
                token: self.token.clone(),
                device: self.device.clone(),
                name: self.name.clone(),
                cert: self.cert,
                wake: self.wake,
            });
        }
        self.hosts.iter().find(|k| k.host == host).cloned()
    }

    pub fn signed_in_at(&self, host: &str) -> bool {
        self.known(host).is_some()
    }

    /// `host` calls itself `name` now (not saved). True when the file
    /// changes with it.
    pub fn rename(&mut self, host: &str, name: &str) -> bool {
        let stored = if self.host == host {
            (!self.hosts.is_empty()).then_some(&mut self.name)
        } else {
            let mut others = self.hosts.iter_mut();
            others.find(|k| k.host == host).map(|k| &mut k.name)
        };
        let Some(stored) = stored.filter(|stored| *stored != name) else {
            return false;
        };
        name.clone_into(stored);
        true
    }

    /// The certificate of `host` is `cert` from now on (not saved).
    pub fn pin(&mut self, host: &str, cert: Fingerprint) {
        if self.host == host {
            self.cert = Some(cert);
        } else if let Some(known) = self.hosts.iter_mut().find(|k| k.host == host) {
            known.cert = Some(cert);
        }
    }

    /// What wakes `host`, if it said so.
    pub fn wake_of(&self, host: &str) -> Option<Mac> {
        if self.host == host {
            return self.wake;
        }
        self.hosts.iter().find(|k| k.host == host)?.wake
    }

    /// `wake` is what wakes `host` from now on, or nothing does (not saved).
    /// True when the file changes with it.
    pub fn set_wake(&mut self, host: &str, wake: Option<Mac>) -> bool {
        let stored = if self.host == host {
            &mut self.wake
        } else if let Some(known) = self.hosts.iter_mut().find(|k| k.host == host) {
            &mut known.wake
        } else {
            return false;
        };
        std::mem::replace(stored, wake) != wake
    }

    /// Makes `first` the host used last, in place of an earlier sign-in at
    /// this PC (not saved): at its address, or with its certificate at
    /// another one. The one before joins the others under the name `before`;
    /// with `None` it goes, as one without a sign-in does.
    pub fn use_first(&mut self, first: Known, before: Option<&str>) {
        let last = self.known(&self.host).filter(|k| !k.same_pc(&first));
        self.hosts.retain(|k| !k.same_pc(&first));
        if let (Some(last), Some(name)) = (last, before) {
            let name = name.to_owned();
            self.hosts.insert(0, Known { name, ..last });
        }
        self.set_first(first);
        self.name_among_several();
    }

    /// Drops the sign-in at `host` (not saved). The only host keeps its
    /// address for the next one.
    pub fn remove(&mut self, host: &str) {
        if self.host != host {
            self.hosts.retain(|k| k.host != host);
        } else if self.hosts.is_empty() {
            self.token.clear();
            (self.cert, self.wake) = (None, None);
        } else {
            let next = self.hosts.remove(0);
            self.set_first(next);
        }
        self.name_among_several();
    }

    /// Blocks `version` for good (not saved).
    pub fn decline(&mut self, version: &str) {
        if !version.is_empty() && !self.declined_versions.iter().any(|v| v == version) {
            self.declined_versions.push(version.to_owned());
        }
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
