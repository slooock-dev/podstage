//! Open objects: `hello` and the client package it names.

use serde::{Deserialize, Serialize};

/// `api` is `API_LEVEL`; `client` names the client package (null without one); `lang` is the
/// host's language, none for automatic.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Hello {
    pub product: String,
    pub version: String,
    pub api: u32,
    pub auth: String,
    pub host: String,
    pub client: Option<ClientPackage>,
    pub lang: Option<String>,
    pub access_requests: bool,
}

/// The client package the host serves.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClientPackage {
    pub version: String,
    pub sha256: String,
    pub size: u64,
}
