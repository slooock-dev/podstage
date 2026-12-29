//! A desktop Steam with non-Steam shortcuts, the `desktop-steam` source:
//! `player_one` logged in, the custom tool GE-Proton9-20 installed, each
//! shortcut a Windows game below the host home.

#![allow(dead_code)] // each test module uses a part of it

use std::fs;
use std::path::{Path, PathBuf};

use podstage_core::steam::binvdf::{BinDoc, Field, Value};
use podstage_proto::api::{BatchAdd, SourceRef, SourceRow};
use podstage_testkit::{ACCOUNTS, HostSteamFix};
use serde_json::json;

use crate::pfx::{Fix, make_prefix, put};

/// One shortcut of the desktop Steam.
#[derive(Clone)]
pub struct Shortcut {
    pub appid: u32,
    pub name: String,
    /// The start file, below the host home.
    pub exe: String,
    /// The start folder below the host home; "" the start file's folder.
    pub start: String,
    pub options: String,
    /// The tool the desktop maps the shortcut to; "" for none.
    pub tool: String,
    /// The icon picture below the host home; "" for none.
    pub icon: String,
}

pub const EXAMPLE_ID: u32 = 3_000_000_001;
pub const RACER_ID: u32 = 3_000_000_002;
pub const QUEST_ID: u32 = 3_000_000_003;

/// A shortcut of `name` starting `exe` (below the home) on `tool`.
pub fn shortcut(appid: u32, name: &str, exe: &str, tool: &str) -> Shortcut {
    Shortcut {
        appid,
        name: name.to_owned(),
        exe: exe.to_owned(),
        start: String::new(),
        options: String::new(),
        tool: tool.to_owned(),
        icon: String::new(),
    }
}

/// Example Game on the custom tool.
pub fn example() -> Shortcut {
    shortcut(
        EXAMPLE_ID,
        "Example Game",
        "games/example/Example.exe",
        "GE-Proton9-20",
    )
}

/// Demo Racer on Steam's own Proton.
pub fn racer() -> Shortcut {
    shortcut(
        RACER_ID,
        "Demo Racer",
        "games/racer/Racer.exe",
        "proton_experimental",
    )
}

/// Sample Quest on the custom tool.
pub fn quest() -> Shortcut {
    shortcut(
        QUEST_ID,
        "Sample Quest",
        "games/quest/Quest.exe",
        "GE-Proton9-20",
    )
}

pub struct Desk {
    steam: Option<HostSteamFix>,
    pub home: PathBuf,
    pub root: PathBuf,
}

impl Desk {
    pub fn new(f: &Fix) -> Desk {
        let steam =
            f.w.host_steam()
                .logged_in("player_one")
                .compat_tool("GE-Proton9-20");
        let root = steam.steam().to_path_buf();
        Desk {
            steam: Some(steam),
            home: f.w.paths().home.unwrap(),
            root,
        }
    }

    /// The shortcuts.vdf of the logged-in account.
    pub fn file(&self) -> PathBuf {
        self.root
            .join(format!("userdata/{}/config", ACCOUNTS[0].account_id()))
            .join("shortcuts.vdf")
    }

    /// `rel` below the host home.
    pub fn path(&self, rel: &str) -> PathBuf {
        self.home.join(rel)
    }

    /// The desktop's compat data folder of `appid`.
    pub fn compatdata(&self, appid: u32) -> PathBuf {
        self.root
            .join("steamapps/compatdata")
            .join(appid.to_string())
    }

    /// The shortcut ran on the desktop: its compat data folder holds a
    /// Wine prefix.
    pub fn started(&self, appid: u32) {
        make_prefix(&self.compatdata(appid), "desktop");
    }

    /// A save of the desktop's prefix of `appid`, below its Wine user.
    pub fn save(&self, appid: u32, rel: &str) {
        put(
            &self
                .compatdata(appid)
                .join("pfx/drive_c/users/steamuser")
                .join(rel),
            "save",
        );
    }

    /// Writes `list` as the account's shortcuts.vdf, each start file and
    /// each tool mapping.
    pub fn set(&mut self, list: &[Shortcut]) {
        let mut records = Vec::new();
        for (i, s) in list.iter().enumerate() {
            let exe = self.path(&s.exe);
            if !exe.exists() {
                put(&exe, "MZ");
            }
            let start = if s.start.is_empty() {
                exe.parent().unwrap().to_path_buf()
            } else {
                self.path(&s.start)
            };
            let icon = if s.icon.is_empty() {
                String::new()
            } else {
                let pic = self.path(&s.icon);
                put(&pic, "png");
                pic.display().to_string()
            };
            if !s.tool.is_empty() {
                let steam = self.steam.take().unwrap();
                self.steam = Some(steam.compat_mapping(s.appid, &s.tool));
            }
            records.push(Field {
                key: i.to_string().into_bytes(),
                value: Value::Map(vec![
                    Field {
                        key: b"appid".to_vec(),
                        value: Value::Int32(s.appid),
                    },
                    text("AppName", &s.name),
                    text("Exe", &format!("\"{}\"", exe.display())),
                    text("StartDir", &format!("\"{}\"", start.display())),
                    text("icon", &icon),
                    text("LaunchOptions", &s.options),
                    text("flatpakappid", ""),
                ]),
            });
        }
        let doc = BinDoc {
            root: vec![Field {
                key: b"shortcuts".to_vec(),
                value: Value::Map(records),
            }],
        };
        fs::write(self.file(), doc.to_bytes().unwrap()).unwrap();
    }
}

fn text(key: &str, value: &str) -> Field {
    Field {
        key: key.as_bytes().to_vec(),
        value: Value::Str(value.as_bytes().to_vec()),
    }
}

/// The reference of a desktop-steam row.
pub fn key(appid: u32) -> SourceRef {
    SourceRef {
        key: Some(appid.to_string()),
        folder: None,
        target: None,
    }
}

/// A batch of desktop-steam items, each `(appid, prefix)` ("" the row's
/// default).
pub fn batch(items: &[(u32, &str)], confirm: &[&str]) -> BatchAdd {
    let items: Vec<serde_json::Value> = items
        .iter()
        .map(|(appid, prefix)| {
            let mut item = json!({"source": "desktop-steam", "ref": {"key": appid.to_string()}});
            if !prefix.is_empty() {
                item["prefix"] = json!(prefix);
            }
            item
        })
        .collect();
    let mut req = json!({ "items": items });
    if !confirm.is_empty() {
        req["confirm"] = json!(confirm);
    }
    serde_json::from_value(req).unwrap()
}

/// The row named `name`.
pub fn row<'a>(rows: &'a [SourceRow], name: &str) -> &'a SourceRow {
    rows.iter()
        .find(|r| r.name == name)
        .unwrap_or_else(|| panic!("no row {name} in {rows:?}"))
}

/// Every file below `dir` with its bytes, relative and sorted.
pub fn tree(dir: &Path) -> Vec<(String, Vec<u8>)> {
    crate::common::files(dir)
        .into_iter()
        .map(|rel| {
            let bytes = fs::read(dir.join(&rel)).unwrap();
            (rel, bytes)
        })
        .collect()
}
