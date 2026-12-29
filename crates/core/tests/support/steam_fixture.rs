//! Fixture folders for the Steam facts: a temp tree in the `Paths::under`
//! layout and the files of a Steam HOME.

#![allow(dead_code)] // each test crate uses part of it

use std::fs;
use std::path::{Path, PathBuf};

use podstage_core::paths::Paths;
use podstage_core::run::Ctx;
use tempfile::TempDir;

pub const ID_A: &str = "76561190000000001";
pub const ID_B: &str = "76561190000000002";

pub fn write(path: &Path, bytes: &[u8]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

/// A temp tree with the `Paths::under` layout; `home` exists.
pub struct Fixture {
    pub dir: TempDir,
    pub paths: Paths,
}

impl Fixture {
    pub fn new() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let paths = Paths::under(&root);
        fs::create_dir_all(paths.home.as_ref().unwrap()).unwrap();
        Fixture { dir, paths }
    }

    pub fn root(&self) -> PathBuf {
        self.dir.path().canonicalize().unwrap()
    }

    pub fn home(&self) -> PathBuf {
        self.paths.home.clone().unwrap()
    }

    pub fn ctx(&self) -> Ctx {
        Ctx::system(self.paths.clone())
    }

    /// `home/.local/share/Steam`, the second candidate of the discovery.
    pub fn steam(&self) -> PathBuf {
        self.home().join(".local/share/Steam")
    }
}

pub fn user(id: &str, account: &str, recent: bool) -> String {
    format!(
        "\t\"{id}\"\n\t{{\n\t\t\"AccountName\"\t\t\"{account}\"\n\t\t\"PersonaName\"\t\t\"Persona {account}\"\n\t\t\"MostRecent\"\t\t\"{}\"\n\t}}\n",
        u8::from(recent)
    )
}

pub fn loginusers(users: &[String]) -> Vec<u8> {
    format!("\"users\"\n{{\n{}}}\n", users.concat()).into_bytes()
}

pub fn login_file(home: &Path) -> PathBuf {
    home.join(".local/share/Steam/config/loginusers.vdf")
}
