//! The rules a config keeps before it is used or written.
//!
//! A message names what is expected and never repeats the value: details
//! and `fields` reach logs, the CLI and devices, and a folder or a name
//! from the file may hold anything. A list item is named by its index
//! (`app.game_dirs[1]`), another entry by its key (`sandbox[0]`).
//!
//! Every rule here depends on the file alone but the folder rules of the
//! sandbox root, the sandbox HOMEs and the Steam library
//! ([`Config::validate_for`]), which need the host home and podstage's folders and read their links. A refused
//! config stops every part of the program, so nothing else here reads a
//! folder or the machine: a target that is missing, a prefix that
//! resolves into a sandbox HOME, a tool that is not installed are facts of
//! one session start and leave a game out of it
//! (`games::model::left_out`).

use std::collections::{BTreeMap, BTreeSet};
use std::ops::RangeInclusive;

use podstage_proto::{Code, GameId};
use regex::Regex;
use serde_json::Value;

use crate::error::{Error, Result};
use crate::paths::Paths;

use super::folders;
use super::game_rules::duplicate_ids;
use super::schema::{Config, EXPERIMENTAL, RawGame, SandboxConfig};

/// A sandbox's stream ports as offsets from its base: TCP -5, 0, 21 and
/// UDP 9, 10, 11, 111, 211. Two blocks are compared port by port without
/// the protocol; a block without the UDP extras lets a base share the
/// audio port of the block below it.
/// The TCP half of a block.
pub const PORT_BLOCK_TCP: [i32; 3] = [-5, 0, 21];
/// The UDP half of a block.
pub const PORT_BLOCK_UDP: [i32; 5] = [9, 10, 11, 111, 211];

/// Port bases a block may start at, for sandboxes and the head: every
/// port of a block then lies within 1019 to 64211.
pub const PORT_BASES: RangeInclusive<u16> = 1024..=64000;

/// Moonlight's default base: `host.port_base`'s default, the seed
/// sandbox's base and the first automatic sandbox base (the head and the
/// first sandbox share it by design).
pub const PORT_BASE_DEFAULT: u16 = 47989;

const GUIDE_HOLD_MAX: u32 = 10_000;
const WEB_PORT_MIN: u16 = 1024;
/// A DNS label: the host name is published over mDNS.
const HOST_NAME_MAX: usize = 63;

impl Config {
    /// Refuses a config the program must not run on: unique sandbox names
    /// and port blocks, `web.port` outside every block, the value ranges,
    /// folder forms, known experimental keys, game ids that exist where a
    /// sandbox names one, unique game ids and the rules of every game
    /// entry ([`RawGame::problems`]). `Code::Invalid` with `fields`, one
    /// message per key (its path in the file), every problem at once. The
    /// rules of the file alone: the store runs [`Config::validate_for`].
    pub fn validate(&self) -> Result<()> {
        self.problems().into_result()
    }

    /// [`Config::validate`] plus the rules that need this machine: the
    /// folder rules of the sandbox root, of every sandbox HOME and of
    /// `host.steam_library` ([`super::folders`]). `config::load` and `config::update` run this
    /// one.
    pub fn validate_for(&self, paths: &Paths) -> Result<()> {
        let mut bad = self.problems();
        self.check_folders(paths, &mut bad);
        bad.into_result()
    }

    fn problems(&self) -> Problems {
        let mut bad = Problems::default();
        self.check_settings(&mut bad);
        self.check_sandboxes(&mut bad);
        self.check_games(&mut bad);
        bad
    }

    /// The folder rules ([`folders::root_problem`],
    /// [`folders::home_problem`]): the sandbox root under
    /// `app.sandbox_root`; a HOME under the keys that decide it
    /// ([`Config::home_keys`]): `sandbox[i].home` when the entry sets one,
    /// else `sandbox[i].name` and `app.sandbox_root`; the Steam library
    /// ([`folders::library_problem`], [`folders::library_over`]) under
    /// `host.steam_library`. A `~` form while no home is known is skipped
    /// here: the store has a home, and a config without one refuses at
    /// [`Config::home_dir`].
    fn check_folders(&self, paths: &Paths, bad: &mut Problems) {
        if let Ok(root) = self.sandbox_root(paths)
            && let Some(problem) = folders::root_problem(paths, &root)
        {
            bad.add("app.sandbox_root", problem);
        }
        for s in &self.sandboxes {
            let Ok(home) = self.home_path(paths, s) else {
                continue;
            };
            if let Some(problem) = folders::home_problem(paths, &home) {
                for key in self.home_keys(s) {
                    bad.add(key, problem);
                }
            }
        }
        self.check_library(paths, bad);
    }

    fn check_library(&self, paths: &Paths, bad: &mut Problems) {
        let Ok(Some(folder)) = self.steam_library(paths) else {
            return;
        };
        // A relative path is refused by its form.
        if !folder.is_absolute() {
            return;
        }
        let homes = self.sandboxes.iter().map(|s| self.home_path(paths, s));
        let problem = folders::library_problem(paths, &folder).or_else(|| {
            std::iter::once(self.sandbox_root(paths))
                .chain(homes)
                .flatten()
                .find_map(|dir| folders::library_over(&folder, &dir))
        });
        if let Some(problem) = problem {
            bad.add("host.steam_library", problem);
        }
    }

    /// Unique ids and the rules of each entry ([`RawGame::check`]), keyed
    /// `game[i].<key>`.
    fn check_games(&self, bad: &mut Problems) {
        for (key, message) in duplicate_ids(&self.games) {
            bad.add(key, message);
        }
        for (i, game) in self.games.iter().enumerate() {
            for (key, message) in game.problems() {
                bad.add(format!("game[{i}].{key}"), message);
            }
        }
    }

    fn check_settings(&self, bad: &mut Problems) {
        if let Some(problem) = self.host.name.as_deref().and_then(host_name_problem) {
            bad.add("host.name", problem);
        }
        if !PORT_BASES.contains(&self.host.port_base) {
            bad.add("host.port_base", "must be 1024 to 64000");
        }
        if self.host.max_sessions < 1 {
            bad.add("host.max_sessions", "must be at least 1");
        }
        if self.host.guide_hold_ms > GUIDE_HOLD_MAX {
            bad.add("host.guide_hold_ms", "must be 0 to 10000");
        }
        let library = self.host.steam_library.as_deref();
        if let Some(problem) = library.and_then(folder_problem) {
            bad.add("host.steam_library", problem);
        }
        if self.web.port < WEB_PORT_MIN {
            bad.add("web.port", "must be 1024 to 65535");
        }
        let root = &self.app.sandbox_root;
        if let Some(problem) = folder_problem(root).filter(|_| !root.is_empty()) {
            bad.add("app.sandbox_root", problem);
        }
        for (k, dir) in self.app.game_dirs.iter().enumerate() {
            if let Some(problem) = folder_problem(dir) {
                bad.add(format!("app.game_dirs[{k}]"), problem);
            }
        }
        for key in &self.experimental {
            if !EXPERIMENTAL.iter().any(|e| e.key == key) {
                bad.add(
                    format!("experimental.{key}"),
                    "unknown experimental feature",
                );
            }
        }
    }

    fn check_sandboxes(&self, bad: &mut Problems) {
        let games: BTreeSet<&GameId> = self.games.iter().map(|g| &g.id).collect();
        for (i, s) in self.sandboxes.iter().enumerate() {
            let key = |name: &str| format!("sandbox[{i}].{name}");
            let earlier = &self.sandboxes[..i];
            if let Some(j) = earlier.iter().position(|o| o.name == s.name) {
                bad.add(key("name"), format!("is also the name of sandbox[{j}]"));
            }
            if let Some(problem) = home_problem(&s.home) {
                bad.add(key("home"), problem);
            }
            if PORT_BASES.contains(&s.port_base) {
                let web = i32::from(self.web.port);
                if block(s.port_base).any(|p| p == web) {
                    bad.add(
                        "web.port",
                        format!("lies in the port block of sandbox[{i}]"),
                    );
                }
                let clash = earlier.iter().position(|o| {
                    PORT_BASES.contains(&o.port_base) && overlap(o.port_base, s.port_base)
                });
                if let Some(j) = clash {
                    bad.add(
                        key("port_base"),
                        format!("its port block overlaps the one of sandbox[{j}]"),
                    );
                }
            } else {
                bad.add(key("port_base"), "must be 1024 to 64000");
            }
            for (k, id) in s.hidden_games.iter().enumerate() {
                if !games.contains(id) {
                    bad.add(key(&format!("hidden_games[{k}]")), NO_GAME);
                }
            }
            if s.autostart_game
                .as_ref()
                .is_some_and(|id| !games.contains(id))
            {
                bad.add(key("autostart_game"), NO_GAME);
            }
            if let Some(problem) = autostart_app_problem(s) {
                bad.add(key("autostart_app"), problem);
            }
        }
    }
}

/// A session starts one game: the list entry or the Steam app.
fn autostart_app_problem(s: &SandboxConfig) -> Option<&'static str> {
    match s.autostart_app? {
        0 => Some("must be a Steam app id above 0"),
        _ if s.autostart_game.is_some() => Some("only one of autostart_game and autostart_app"),
        _ => None,
    }
}

/// What a check found, by key (a config key or a request field); a key
/// keeps its first message. The one form of `Code::Invalid` with
/// `fields`: the config's validation and the request checks of the
/// operations build it here.
#[derive(Default)]
pub struct Problems(BTreeMap<String, String>);

/// `Code::Invalid` for one key.
pub fn field(key: &str, message: impl Into<String>) -> Error {
    let mut bad = Problems::default();
    bad.add(key, message);
    match bad.into_result() {
        Err(e) => e,
        Ok(()) => Error::new(Code::Internal, "a field error without a field"),
    }
}

impl Problems {
    pub fn add(&mut self, key: impl Into<String>, message: impl Into<String>) {
        self.0.entry(key.into()).or_insert_with(|| message.into());
    }

    pub fn into_result(self) -> Result<()> {
        if self.0.is_empty() {
            return Ok(());
        }
        let detail = self
            .0
            .iter()
            .map(|(key, message)| format!("{key}: {message}"))
            .collect::<Vec<_>>()
            .join("; ");
        let fields = self
            .0
            .into_iter()
            .map(|(key, message)| (key, Value::String(message)))
            .collect();
        Err(Error::new(Code::Invalid, detail).with("fields", Value::Object(fields)))
    }
}

/// The ports of the block at `base`: the TCP half, then the UDP half.
pub(crate) fn block(base: u16) -> impl Iterator<Item = i32> {
    PORT_BLOCK_TCP
        .iter()
        .chain(&PORT_BLOCK_UDP)
        .map(move |offset| i32::from(base) + offset)
}

/// The TCP ports the head binds, as offsets from `host.port_base`:
/// HTTPS -5 and HTTP 0. A session publishes neither: the head serves them
/// for every sandbox.
pub const HEAD_PORTS: [i32; 2] = [-5, 0];
/// The ports a session publishes, as offsets from its `port_base`: RTSP
/// +21 over TCP; video +9, control +10, audio +11 and the browser stream
/// +111 over UDP (what `session::files::ports` lists).
pub const SESSION_PORTS: [i32; 5] = [21, 9, 10, 11, 111];

impl Config {
    /// `Code::Invalid` with the field `host.port_base` when a port the
    /// head binds ([`HEAD_PORTS`]) is `web.port` or a port a session
    /// publishes ([`SESSION_PORTS`]): two listeners on one port, the second
    /// of which fails to bind, or a stream that reaches the wrong one. Only
    /// the ports really bound count, compared without their protocol as
    /// the blocks are: the head and the first sandbox share their base. The
    /// file alone may hold a clash (an older config); the head's start
    /// refuses it.
    pub fn head_ports(&self) -> Result<()> {
        let base = i32::from(self.host.port_base);
        let head: Vec<i32> = HEAD_PORTS.iter().map(|o| base + o).collect();
        if head.contains(&i32::from(self.web.port)) {
            return Err(field("host.port_base", "one of its two ports is web.port"));
        }
        let published = |base: u16| SESSION_PORTS.iter().map(move |o| i32::from(base) + o);
        match self
            .sandboxes
            .iter()
            .position(|s| published(s.port_base).any(|p| head.contains(&p)))
        {
            Some(i) => Err(field(
                "host.port_base",
                format!("one of its two ports is published by sandbox[{i}]"),
            )),
            None => Ok(()),
        }
    }
}

fn overlap(a: u16, b: u16) -> bool {
    block(a).any(|p| block(b).any(|q| p == q))
}

fn has_control(s: &str) -> bool {
    s.chars().any(char::is_control)
}

fn host_name_problem(name: &str) -> Option<&'static str> {
    if name.is_empty() {
        Some("must not be empty")
    } else if name.contains('_') {
        Some("must not contain an underscore: Moonlight hides such a host")
    } else if name.len() > HOST_NAME_MAX || has_control(name) {
        Some("must be at most 63 bytes without control characters")
    } else {
        None
    }
}

/// The machine's name as a `host.name`: `_` becomes `-`, control
/// characters go, and it is cut to [`HOST_NAME_MAX`] bytes; "podstage" when
/// nothing is left.
pub(super) fn machine_host_name(hostname: &str) -> String {
    let mut name = String::new();
    for c in hostname.chars().filter(|c| !c.is_control()) {
        if name.len() + c.len_utf8() > HOST_NAME_MAX {
            break;
        }
        name.push(if c == '_' { '-' } else { c });
    }
    if name.is_empty() {
        "podstage".to_owned()
    } else {
        name
    }
}

const NO_GAME: &str = "names no game of [[game]]";
const CONTROL: &str = "must not contain control characters";
const RELATIVE: &str = "must be an absolute path, ~, or start with ~/";

/// A folder a key names: absolute, `~`, or `~/...` without a `..`
/// component (`~/..` leaves the home). A relative path is refused: it
/// would resolve against the folder each process starts in, and `~user`
/// is another user's home.
fn folder_problem(dir: &str) -> Option<&'static str> {
    if has_control(dir) {
        return Some(CONTROL);
    }
    if dir.starts_with('/') {
        return None;
    }
    match dir.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => rest
            .split('/')
            .any(|part| part == "..")
            .then_some("must not contain .. after ~/"),
        _ => Some(RELATIVE),
    }
}

/// Empty, one plain folder name under the sandbox root, or a folder as
/// [`folder_problem`] takes it.
fn home_problem(home: &str) -> Option<&'static str> {
    let plain = !home.contains('/') && !home.starts_with('~') && home != "." && home != "..";
    if home.is_empty() || (plain && !has_control(home)) {
        return None;
    }
    folder_problem(home).map(|problem| {
        if problem == RELATIVE {
            "must be an absolute path, ~, start with ~/, or be one folder name"
        } else {
            problem
        }
    })
}

impl RawGame {
    /// [`RawGame::problems`] as a refusal: `Code::Invalid` with `fields`.
    pub fn check(&self) -> Result<()> {
        self.checked().map(drop)
    }

    /// [`RawGame::check`], and on success the compiled `host_lock`: a
    /// parse compiles its pattern once.
    pub(crate) fn checked(&self) -> Result<Option<Regex>> {
        let (problems, host_lock) = self.examine();
        let mut bad = Problems::default();
        for (key, message) in problems {
            bad.add(key, message);
        }
        bad.into_result().map(|()| host_lock)
    }
}
