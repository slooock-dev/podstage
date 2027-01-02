//! Steam's caches in a HOME, written in their own layout (the module text
//! of `podstage_core::steam::owned`): the account's licences and what Steam
//! knows of each app, plus the pictures of its library page.

use std::collections::BTreeMap;
use std::path::Path;

use crate::files::put as plant;

pub const PACKAGES: &str = ".local/share/Steam/appcache/packageinfo.vdf";
pub const APPS: &str = ".local/share/Steam/appcache/appinfo";
pub const PICTURES: &str = ".local/share/Steam/appcache/librarycache";
/// The access token of every package and app written here.
pub const TOKEN: u64 = 7_766_554_433_221_100;

/// A field of a map.
#[derive(Clone)]
pub enum V {
    Map(Vec<(String, V)>),
    Text(String),
    Number(u32),
    Long(u64),
}

fn f(key: &str, value: V) -> (String, V) {
    (key.to_owned(), value)
}

fn text(key: &str, value: &str) -> (String, V) {
    f(key, V::Text(value.to_owned()))
}

/// `key` writes a field's key.
fn put(out: &mut Vec<u8>, fields: &[(String, V)], key: &mut dyn FnMut(&mut Vec<u8>, &str)) {
    for (name, value) in fields {
        out.push(match value {
            V::Map(_) => 0,
            V::Text(_) => 1,
            V::Number(_) => 2,
            V::Long(_) => 7,
        });
        key(out, name);
        match value {
            V::Map(inner) => put(out, inner, key),
            V::Text(s) => {
                out.extend_from_slice(s.as_bytes());
                out.push(0);
            }
            V::Number(n) => out.extend_from_slice(&n.to_le_bytes()),
            V::Long(n) => out.extend_from_slice(&n.to_le_bytes()),
        }
    }
    out.push(8);
}

pub struct Package {
    id: u32,
    apps: Vec<u32>,
    licence: u32,
    status: u32,
}

impl Package {
    pub fn new(id: u32, apps: &[u32]) -> Package {
        Package {
            id,
            apps: apps.to_vec(),
            licence: 1,
            status: 0,
        }
    }

    pub fn licence(mut self, kind: u32) -> Package {
        self.licence = kind;
        self
    }

    pub fn status(mut self, status: u32) -> Package {
        self.status = status;
        self
    }
}

pub struct Depot(String, Vec<(String, V)>, Vec<(String, V)>);

impl Depot {
    pub fn new(id: u32) -> Depot {
        Depot(id.to_string(), Vec::new(), Vec::new())
    }

    pub fn size(mut self, bytes: u32) -> Depot {
        let public = vec![text("gid", "1"), f("size", V::Number(bytes))];
        self.1
            .push(f("manifests", V::Map(vec![f("public", V::Map(public))])));
        self
    }

    pub fn os(mut self, list: &str) -> Depot {
        self.2.push(text("oslist", list));
        self
    }

    pub fn arch(mut self, arch: &str) -> Depot {
        self.2.push(text("osarch", arch));
        self
    }

    pub fn language(mut self, language: &str) -> Depot {
        self.2.push(text("language", language));
        self
    }

    pub fn of_app(mut self, app: u32) -> Depot {
        self.1.push(f("depotfromapp", V::Number(app)));
        self
    }

    pub fn dlc(mut self, app: u32) -> Depot {
        self.1.push(f("dlcappid", V::Number(app)));
        self
    }
}

pub struct App {
    id: u32,
    name: String,
    kind: String,
    dir: String,
    os: String,
    depots: Vec<Depot>,
    extended: Vec<(String, V)>,
    builds: Vec<(String, V)>,
    file: u8,
}

impl App {
    pub fn kind(id: u32, name: &str, kind: &str) -> App {
        App {
            id,
            name: name.to_owned(),
            kind: kind.to_owned(),
            dir: String::new(),
            os: "windows".to_owned(),
            depots: Vec::new(),
            extended: Vec::new(),
            builds: Vec::new(),
            file: (id % 3) as u8,
        }
    }

    pub fn game(id: u32, name: &str, dir: &str) -> App {
        App::kind(id, name, "Game").dir(dir)
    }

    pub fn dir(mut self, dir: &str) -> App {
        self.dir = dir.to_owned();
        self
    }

    pub fn os(mut self, list: &str) -> App {
        self.os = list.to_owned();
        self
    }

    pub fn depot(mut self, depot: Depot) -> App {
        self.depots.push(depot);
        self
    }

    /// The build `branch` has now; the players' branch is `public`.
    pub fn build(mut self, branch: &str, build: u32) -> App {
        let build = vec![text("buildid", &build.to_string())];
        self.builds.push(f(branch, V::Map(build)));
        self
    }

    /// The app info file it is in.
    pub fn file(mut self, number: u8) -> App {
        self.file = number;
        self
    }

    fn fields(&self) -> Vec<(String, V)> {
        let mut config = Vec::new();
        if !self.dir.is_empty() {
            config.push(text("installdir", &self.dir));
        }
        let mut depots: Vec<(String, V)> = vec![text("baselanguages", "")];
        for Depot(id, fields, only) in &self.depots {
            let mut fields = fields.clone();
            if !only.is_empty() {
                fields.push(f("config", V::Map(only.clone())));
            }
            depots.push((id.clone(), V::Map(fields)));
        }
        depots.push(f("workshopdepot", V::Number(self.id)));
        if !self.builds.is_empty() {
            depots.push(f("branches", V::Map(self.builds.clone())));
        }
        let common = vec![
            text("name", &self.name),
            text("type", &self.kind),
            text("oslist", &self.os),
            f("gameid", V::Long(u64::from(self.id))),
        ];
        vec![f(
            "appinfo",
            V::Map(vec![
                f("appid", V::Number(self.id)),
                f("common", V::Map(common)),
                f("extended", V::Map(self.extended.clone())),
                f("config", V::Map(config)),
                f("depots", V::Map(depots)),
            ]),
        )]
    }
}

#[derive(Default)]
pub struct Cache {
    packages: Vec<Package>,
    apps: Vec<App>,
    tools: Vec<(String, V)>,
}

impl Cache {
    pub fn new() -> Cache {
        Cache::default()
    }

    pub fn package(mut self, package: Package) -> Cache {
        self.packages.push(package);
        self
    }

    pub fn app(mut self, app: App) -> Cache {
        self.apps.push(app);
        self
    }

    /// `app` is a compat tool Steam maps games to as `name`; it needs the
    /// tool `needs`.
    pub fn tool(mut self, name: &str, app: App, needs: Option<u32>) -> Cache {
        let mut fields = vec![f("appid", V::Number(app.id))];
        fields.extend(needs.map(|id| f("require_tool_appid", V::Number(id))));
        self.tools.push(f(name, V::Map(fields)));
        self.app(app)
    }

    /// Writes both caches below `home`.
    pub fn write(&self, home: &Path) {
        plant(home.join(PACKAGES), self.packages());
        let mut list = App::kind(891_390, "Play Manifests", "Config");
        list.extended = vec![f("compat_tools", V::Map(self.tools.clone()))];
        let mut files: BTreeMap<u8, Vec<&App>> = BTreeMap::new();
        for app in self.apps.iter().chain([&list]) {
            files.entry(app.file).or_default().push(app);
        }
        for (number, apps) in files {
            let file = home.join(APPS).join(format!("appinfo_{number:02x}.vdf"));
            plant(file, app_file(number, &apps));
        }
    }

    fn packages(&self) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&0x0656_5528u32.to_le_bytes());
        out.extend_from_slice(&1u32.to_le_bytes());
        for p in &self.packages {
            out.extend_from_slice(&p.id.to_le_bytes());
            out.extend_from_slice(&[0xab; 20]);
            out.extend_from_slice(&77u32.to_le_bytes());
            out.extend_from_slice(&TOKEN.to_le_bytes());
            let apps = (0u32..)
                .zip(&p.apps)
                .map(|(n, id)| (n.to_string(), V::Number(*id)))
                .collect();
            let fields = vec![
                f("packageid", V::Number(p.id)),
                f("billingtype", V::Number(1)),
                f("licensetype", V::Number(p.licence)),
                f("status", V::Number(p.status)),
                f("appids", V::Map(apps)),
            ];
            put(
                &mut out,
                &[(p.id.to_string(), V::Map(fields))],
                &mut |out, key| {
                    out.extend_from_slice(key.as_bytes());
                    out.push(0);
                },
            );
        }
        out.extend_from_slice(&u32::MAX.to_le_bytes());
        out
    }
}

fn count(n: usize) -> u32 {
    crate::must(u32::try_from(n), "a length of the fixture")
}

fn app_file(number: u8, apps: &[&App]) -> Vec<u8> {
    let (mut index, mut data) = (Vec::new(), Vec::new());
    let mut names: Vec<String> = Vec::new();
    for app in apps {
        let at = data.len();
        data.extend_from_slice(&[0xcd; 20]);
        put(&mut data, &app.fields(), &mut |out, key| {
            let n = names.iter().position(|k| k == key).unwrap_or_else(|| {
                names.push(key.to_owned());
                names.len() - 1
            });
            out.extend_from_slice(&count(n).to_le_bytes());
        });
        let mut entry = Vec::new();
        for n in [app.id, count(at), count(data.len() - at), 64, 1, 2] {
            entry.extend_from_slice(&n.to_le_bytes());
        }
        entry.extend_from_slice(&TOKEN.to_le_bytes());
        entry.resize(80, 0);
        index.extend_from_slice(&entry);
    }
    let strings: Vec<u8> = names
        .iter()
        .flat_map(|n| [n.as_bytes(), &[0]].concat())
        .collect();
    let mut out = Vec::new();
    for n in [
        0x0756_442A,
        1,
        u32::from(number),
        256,
        count(apps.len()),
        count(index.len()),
        count(names.len()),
        count(strings.len()),
        count(data.len()),
        0,
        0,
    ] {
        out.extend_from_slice(&n.to_le_bytes());
    }
    out.extend_from_slice(&index);
    out.extend_from_slice(&strings);
    out.extend_from_slice(&data);
    out
}
