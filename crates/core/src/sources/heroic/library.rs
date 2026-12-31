//! What Heroic shows of a game beside its install record: the title of the
//! store's library file and the pictures it keeps on disk.

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::fsx;
use crate::games::art::starts_as_picture;
use crate::games::model::Roots;
use crate::sources::{MAX_RECORDS, MAX_STORE_BYTES, Reader, home_relative};

use super::{dicts, str_of};

/// What a store's library file says of a game beside its record.
#[derive(Default)]
pub(super) struct Shown {
    pub(super) title: String,
    pub(super) pictures: Pictures,
}

/// The addresses of a game's pictures, empty for none.
#[derive(Default)]
pub(super) struct Pictures {
    square: String,
    cover: String,
}

impl Pictures {
    pub(super) fn of(game: &Value) -> Pictures {
        Pictures {
            square: str_of(game, "art_square").to_owned(),
            cover: str_of(game, "art_cover").to_owned(),
        }
    }

    /// The slots of game `app` that Heroic has a picture on disk for (see
    /// the module text). `app` is [`safe`].
    pub(super) fn art(&self, root: &Path, app: &str, roots: &Roots) -> BTreeMap<String, String> {
        let picture = |dir: &str, name: String| {
            starts_as_picture(root, dir, &name).then(|| root.join(dir).join(name))
        };
        let cached = |url: &str| {
            let name = fsx::hex(&Sha256::digest(url.as_bytes()));
            (!url.is_empty())
                .then(|| picture("images-cache", name))
                .flatten()
        };
        let icon = || {
            ["jpg", "png"]
                .iter()
                .find_map(|ext| picture("icons", format!("{app}.{ext}")))
        };
        [
            ("grid", cached(&self.square).or_else(icon)),
            ("wide", cached(&self.cover)),
        ]
        .into_iter()
        .filter_map(|(slot, file)| Some((slot.to_owned(), home_relative(roots, &file?))))
        .collect()
    }
}

/// App name to title and pictures; a library file that cannot be read gives
/// none (the rows fall back to the info file or the app name).
pub(super) fn library(rd: &Reader, root: &Path, store: &str) -> BTreeMap<String, Shown> {
    let (file, id_key) = match store {
        "gog" => ("store_cache/gog_library.json", "app_name"),
        "nile" => ("nile_config/nile/library.json", "id"),
        _ => return BTreeMap::new(),
    };
    let Ok(Some(data)) = rd.json(&root.join(file), MAX_STORE_BYTES, "title list") else {
        return BTreeMap::new();
    };
    let list = if store == "gog" {
        dicts(data.get("games"))
    } else {
        dicts(Some(&data))
    };
    list.into_iter()
        .take(MAX_RECORDS * 2)
        .map(|g| {
            let title = if store == "gog" {
                str_of(g, "title")
            } else {
                g.get("product").map_or("", |p| str_of(p, "title"))
            };
            let shown = Shown {
                title: title.to_owned(),
                pictures: Pictures::of(g),
            };
            (str_of(g, id_key).to_owned(), shown)
        })
        .collect()
}
