//! Steam-shaped folders with neutral data: a sandbox HOME and the host's
//! Steam. The files are real (`loginusers.vdf`, `libraryfolders.vdf`,
//! `appmanifest_<id>.acf`, `config.vdf`, `compatibilitytool.vdf`) and parse
//! with the core's own readers. Each method writes at once and rewrites the
//! one file it changes, so the folder is valid after every call.
//!
//! Accounts, ids and names are made up: the ids are 17 digits but belong
//! to no real account.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::fail;
use crate::safe::{Jail, component};

/// A Steam login that exists only in fixtures.
#[derive(Debug, PartialEq, Eq)]
pub struct Account {
    pub name: &'static str,
    pub persona: &'static str,
    pub steam_id: u64,
}

impl Account {
    /// The `userdata/<id>` folder name: the low 32 bits of the Steam id.
    pub fn account_id(&self) -> u32 {
        (self.steam_id & 0xFFFF_FFFF) as u32
    }
}

pub const ACCOUNTS: [Account; 2] = [
    Account {
        name: "player_one",
        persona: "Player One",
        steam_id: 76_561_190_000_000_001,
    },
    Account {
        name: "player_two",
        persona: "Player Two",
        steam_id: 76_561_190_000_000_002,
    },
];

/// The Steam app id of the official Proton Experimental tool.
const PROTON_EXPERIMENTAL_APPID: u32 = 1_493_710;

/// A VDF string: quotes and backslashes escaped.
fn q(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

struct Library {
    path: PathBuf,
    apps: Vec<u32>,
}

/// The state both fixtures share: one Steam root and what is written in it.
struct SteamDir {
    jail: Jail,
    root: PathBuf,
    /// Indexes into [`ACCOUNTS`]; the last one is the most recent login.
    logins: Vec<usize>,
    mappings: BTreeMap<u32, String>,
    /// Library 0 is the root itself.
    libraries: Vec<Library>,
    /// Where extra libraries go; None for a sandbox, which has none.
    library_base: Option<PathBuf>,
}

impl SteamDir {
    fn new(jail: Jail, root: PathBuf, library_base: Option<PathBuf>) -> SteamDir {
        let dir = SteamDir {
            jail,
            libraries: vec![Library {
                path: root.clone(),
                apps: Vec::new(),
            }],
            root,
            logins: Vec::new(),
            mappings: BTreeMap::new(),
            library_base,
        };
        dir.jail.create_dir_all(&dir.root.join("steamapps/common"));
        dir.write_libraries();
        dir.write_config();
        dir
    }

    fn login(&mut self, account: &str) {
        let Some(i) = ACCOUNTS.iter().position(|a| a.name == account) else {
            fail(format!(
                "unknown fixture account {account:?}; the accounts are player_one and player_two"
            ));
        };
        self.logins.retain(|l| *l != i);
        self.logins.push(i);
        let mut text = String::from("\"users\"\n{\n");
        for (n, i) in self.logins.iter().enumerate() {
            let a = &ACCOUNTS[*i];
            let recent = n + 1 == self.logins.len();
            text.push_str(&format!(
                "\t{}\n\t{{\n\t\t\"AccountName\"\t\t{}\n\t\t\"PersonaName\"\t\t{}\n\t\t\"RememberPassword\"\t\t\"1\"\n\t\t\"MostRecent\"\t\t\"{}\"\n\t\t\"Timestamp\"\t\t\"1700000000\"\n\t}}\n",
                q(&a.steam_id.to_string()),
                q(a.name),
                q(a.persona),
                u8::from(recent),
            ));
        }
        text.push_str("}\n");
        self.jail
            .write(&self.root.join("config/loginusers.vdf"), &text);
        self.jail.create_dir_all(
            &self
                .root
                .join(format!("userdata/{}/config", ACCOUNTS[i].account_id())),
        );
    }

    fn library(&mut self, name: &str) -> PathBuf {
        let Some(base) = &self.library_base else {
            fail("a sandbox Steam has no extra libraries");
        };
        let path = base.join(component("library name", name));
        self.jail.create_dir_all(&path.join("steamapps/common"));
        if !self.libraries.iter().any(|l| l.path == path) {
            self.libraries.push(Library {
                path: path.clone(),
                apps: Vec::new(),
            });
            self.write_libraries();
        }
        path
    }

    fn app(&mut self, library: Option<&Path>, appid: u32, name: &str) {
        let name = component("app name", name);
        let path = library.unwrap_or(&self.root).to_path_buf();
        let Some(lib) = self.libraries.iter_mut().find(|l| l.path == path) else {
            fail(format!(
                "no library {}; add it with library() first",
                path.display()
            ));
        };
        if !lib.apps.contains(&appid) {
            lib.apps.push(appid);
        }
        write_manifest(&self.jail, &path, appid, name, name);
        self.jail.write(
            &path.join("steamapps/common").join(name).join("game.bin"),
            "x",
        );
        self.write_libraries();
    }

    fn proton_experimental(&mut self) {
        let dir = self.root.join("steamapps/common/Proton - Experimental");
        self.jail
            .write(&dir.join("version"), "1700000000 proton-fixture\n");
        write_executable(&self.jail, &dir.join("proton"));
        let root = self.root.clone();
        write_manifest(
            &self.jail,
            &root,
            PROTON_EXPERIMENTAL_APPID,
            "Proton Experimental",
            "Proton - Experimental",
        );
        if let Some(main) = self.libraries.first_mut()
            && !main.apps.contains(&PROTON_EXPERIMENTAL_APPID)
        {
            main.apps.push(PROTON_EXPERIMENTAL_APPID);
        }
        self.write_libraries();
    }

    /// Folder `folder` with a `compatibilitytool.vdf` naming the tool
    /// `key` (the name Steam maps by) shown as `display`.
    fn compat_tool(&self, folder: &str, key: &str, display: &str) {
        let dir = self
            .root
            .join("compatibilitytools.d")
            .join(component("compat tool name", folder));
        self.jail.write(
            &dir.join("compatibilitytool.vdf"),
            &format!(
                "\"compatibilitytools\"\n{{\n\t\"compat_tools\"\n\t{{\n\t\t{}\n\t\t{{\n\t\t\t\"install_path\"\t\t\".\"\n\t\t\t\"display_name\"\t\t{}\n\t\t\t\"from_oslist\"\t\t\"windows\"\n\t\t\t\"to_oslist\"\t\t\"linux\"\n\t\t}}\n\t}}\n}}\n",
                q(key),
                q(display)
            ),
        );
        write_executable(&self.jail, &dir.join("proton"));
    }

    fn compat_mapping(&mut self, appid: u32, tool: &str) {
        self.mappings.insert(appid, tool.to_owned());
        self.write_config();
    }

    fn write_config(&self) {
        let mut text = String::from(
            "\"InstallConfigStore\"\n{\n\t\"Software\"\n\t{\n\t\t\"Valve\"\n\t\t{\n\t\t\t\"Steam\"\n\t\t\t{\n\t\t\t\t\"CompatToolMapping\"\n\t\t\t\t{\n",
        );
        for (appid, tool) in &self.mappings {
            text.push_str(&format!(
                "\t\t\t\t\t{}\n\t\t\t\t\t{{\n\t\t\t\t\t\t\"name\"\t\t{}\n\t\t\t\t\t\t\"config\"\t\t\"\"\n\t\t\t\t\t\t\"priority\"\t\t\"250\"\n\t\t\t\t\t}}\n",
                q(&appid.to_string()),
                q(tool)
            ));
        }
        text.push_str("\t\t\t\t}\n\t\t\t}\n\t\t}\n\t}\n}\n");
        self.jail.write(&self.root.join("config/config.vdf"), &text);
    }

    fn write_libraries(&self) {
        let mut text = String::from("\"libraryfolders\"\n{\n");
        for (i, lib) in self.libraries.iter().enumerate() {
            text.push_str(&format!(
                "\t{}\n\t{{\n\t\t\"path\"\t\t{}\n\t\t\"label\"\t\t\"\"\n\t\t\"apps\"\n\t\t{{\n",
                q(&i.to_string()),
                q(&lib.path.to_string_lossy())
            ));
            for appid in &lib.apps {
                text.push_str(&format!("\t\t\t{}\t\t\"1024\"\n", q(&appid.to_string())));
            }
            text.push_str("\t\t}\n\t}\n");
        }
        text.push_str("}\n");
        self.jail
            .write(&self.root.join("steamapps/libraryfolders.vdf"), &text);
    }
}

fn write_manifest(jail: &Jail, library: &Path, appid: u32, name: &str, installdir: &str) {
    jail.write(
        &library.join(format!("steamapps/appmanifest_{appid}.acf")),
        &format!(
            "\"AppState\"\n{{\n\t\"appid\"\t\t{}\n\t\"Universe\"\t\t\"1\"\n\t\"name\"\t\t{}\n\t\"StateFlags\"\t\t\"4\"\n\t\"installdir\"\t\t{}\n\t\"LastUpdated\"\t\t\"1700000000\"\n\t\"SizeOnDisk\"\t\t\"1024\"\n\t\"buildid\"\t\t\"1000\"\n}}\n",
            q(&appid.to_string()),
            q(name),
            q(installdir)
        ),
    );
}

fn write_executable(jail: &Jail, path: &Path) {
    jail.check(path);
    crate::script(path, "#!/bin/sh\nexit 0\n");
}

/// Methods both fixtures have, over their `steam` field.
macro_rules! steam_methods {
    () => {
        /// The Steam root.
        pub fn steam(&self) -> &Path {
            &self.steam.root
        }

        /// Adds `account` (`player_one` or `player_two`) to
        /// `loginusers.vdf` as the most recent login, with its `userdata`
        /// folder.
        pub fn logged_in(mut self, account: &str) -> Self {
            self.steam.login(account);
            self
        }

        /// Installs the app in the Steam root's library: its manifest and a
        /// folder named `name` under `steamapps/common`.
        pub fn app(mut self, appid: u32, name: &str) -> Self {
            self.steam.app(None, appid, name);
            self
        }

        /// Maps `appid` to the compatibility tool `tool` in `config.vdf`,
        /// by the name Steam writes (`GE-Proton9-20`, `proton_experimental`).
        pub fn compat_mapping(mut self, appid: u32, tool: &str) -> Self {
            self.steam.compat_mapping(appid, tool);
            self
        }
    };
}

/// The Steam inside a sandbox HOME.
pub struct SandboxFix {
    home: PathBuf,
    steam: SteamDir,
}

impl SandboxFix {
    pub(crate) fn new(jail: Jail, home: PathBuf) -> SandboxFix {
        let steam = SteamDir::new(jail, home.join(".local/share/Steam"), None);
        SandboxFix { home, steam }
    }

    /// The sandbox HOME.
    pub fn home(&self) -> &Path {
        &self.home
    }

    steam_methods!();
}

/// The desktop's own Steam: libraries, manifests, compatibility tools, login.
pub struct HostSteamFix {
    steam: SteamDir,
}

impl HostSteamFix {
    pub(crate) fn new(jail: Jail, root: PathBuf, library_base: PathBuf) -> HostSteamFix {
        HostSteamFix {
            steam: SteamDir::new(jail, root, Some(library_base)),
        }
    }

    steam_methods!();

    /// Adds a library folder `name` beside the root, with its `steamapps`;
    /// its path is [`HostSteamFix::library_path`].
    pub fn library(mut self, name: &str) -> Self {
        self.steam.library(name);
        self
    }

    pub fn library_path(&self, name: &str) -> PathBuf {
        self.steam
            .library_base
            .as_deref()
            .map_or_else(PathBuf::new, |b| b.join(component("library name", name)))
    }

    /// Installs the app in the library `library` (added before).
    pub fn app_in(mut self, library: &str, appid: u32, name: &str) -> Self {
        let path = self.library_path(library);
        self.steam.app(Some(&path), appid, name);
        self
    }

    /// A custom compatibility tool folder `name` in `compatibilitytools.d`
    /// whose `compatibilitytool.vdf` names the tool `name`, shown as
    /// `<name> (custom)`: the display name is never what Steam maps by.
    pub fn compat_tool(self, name: &str) -> Self {
        self.steam
            .compat_tool(name, name, &format!("{name} (custom)"));
        self
    }

    /// A custom compatibility tool in folder `folder` whose
    /// `compatibilitytool.vdf` names the tool `key`, shown as `display`:
    /// Steam maps a game to `key`, never to the folder or display name.
    pub fn compat_tool_named(self, folder: &str, key: &str, display: &str) -> Self {
        self.steam.compat_tool(folder, key, display);
        self
    }

    /// The official Proton Experimental install and its manifest.
    pub fn proton_experimental(mut self) -> Self {
        self.steam.proton_experimental();
        self
    }
}
