//! Steam's own compat tools as its app info names them: which app a tool
//! is, and which runtime it needs below itself.

use std::collections::BTreeMap;
use std::path::Path;

use super::{Field, Value, bytes_of, each_app, is_folder_name, section, text, whole};

/// The app whose info lists the tools by the names Steam maps games to.
const MANIFESTS: u32 = 891_390;
/// The most tools one needs, itself included.
const CHAIN_MAX: usize = 4;

/// A tool with what an install of it needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tool {
    pub appid: u32,
    pub name: String,
    pub installdir: String,
    /// As `OwnedGame::bytes`.
    pub bytes: Option<u64>,
}

/// The tool a game is mapped to as `name`, last, after the runtimes it
/// needs. Empty for a tool that is not Steam's own, and while its app info
/// does not say all of it.
pub fn needed(home: &Path, name: &str) -> Vec<Tool> {
    // By name: the app and the app it needs.
    let mut known: BTreeMap<String, (u32, Option<u32>)> = BTreeMap::new();
    each_app(home, &|id| id == MANIFESTS, &mut |_, map| {
        let info = section(map, "appinfo").unwrap_or(map);
        let tools = section(info, "extended").and_then(|e| section(e, "compat_tools"));
        for tool in tools.unwrap_or_default() {
            if let Value::Map(fields) = &tool.value
                && let Some(app) = id(fields, "appid")
            {
                let key = String::from_utf8_lossy(tool.key).into_owned();
                known.insert(key, (app, id(fields, "require_tool_appid")));
            }
        }
    });
    let mut chain = Vec::new();
    let mut next = known.get(name).copied();
    while let Some((app, below)) = next {
        if chain.contains(&app) || chain.len() == CHAIN_MAX {
            log::warn!("Steam's compat tool {name} needs itself");
            return Vec::new();
        }
        chain.push(app);
        next = below.map(|app| {
            let of = known.values().find(|(id, _)| *id == app);
            of.copied().unwrap_or((app, None))
        });
    }
    let mut found = BTreeMap::new();
    each_app(home, &|id| chain.contains(&id), &mut |appid, map| {
        found.extend(described(appid, map).map(|tool| (appid, tool)));
    });
    let tools = chain.iter().rev().map(|app| found.remove(app)).collect();
    Option::unwrap_or_default(tools)
}

fn id(fields: &[Field<'_>], key: &str) -> Option<u32> {
    let id = crate::steam::binvdf::last(fields, key).and_then(whole)?;
    u32::try_from(id).ok().filter(|id| *id != 0)
}

fn described(appid: u32, map: &[Field<'_>]) -> Option<Tool> {
    let info = section(map, "appinfo").unwrap_or(map);
    let installdir = text(section(info, "config")?, "installdir")?;
    Some(Tool {
        appid,
        name: text(section(info, "common")?, "name")?,
        installdir: Some(installdir).filter(|dir| is_folder_name(dir))?,
        bytes: section(info, "depots").and_then(|d| bytes_of(d, true, &Default::default())),
    })
}
