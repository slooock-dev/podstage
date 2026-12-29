//! The client's folders: the ones the 0.10 client used, so its sign-in
//! carries over. `main` reads the environment and passes the values in.

use std::path::{Path, PathBuf};

const NAME: &str = "podstage-client";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dirs {
    pub config: PathBuf,
    pub data: PathBuf,
    /// Where the ticket file goes: it holds session keys and is short lived,
    /// so the runtime folder when there is one.
    pub runtime: PathBuf,
}

impl Dirs {
    /// `home` and the values of `XDG_CONFIG_HOME`, `XDG_DATA_HOME` and
    /// `XDG_RUNTIME_DIR`. A relative value counts as unset, as the XDG
    /// specification says.
    pub fn new(home: &Path, config: Option<&str>, data: Option<&str>, run: Option<&str>) -> Dirs {
        let absolute = |v: Option<&str>| v.map(PathBuf::from).filter(|p| p.is_absolute());
        let data = absolute(data)
            .unwrap_or_else(|| home.join(".local/share"))
            .join(NAME);
        Dirs {
            config: absolute(config)
                .unwrap_or_else(|| home.join(".config"))
                .join(NAME),
            runtime: absolute(run).map_or_else(|| data.clone(), |p| p.join(NAME)),
            data,
        }
    }

    pub fn state_file(&self) -> PathBuf {
        self.config.join("client.json")
    }
}
