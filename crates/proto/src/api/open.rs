//! Open objects: `hello` and the client package it names.

use serde::{Deserialize, Serialize};

/// `api` is `API_LEVEL`; `client` names the client package (null without one); `lang` is the
/// host's language, none for automatic; `stream_page` is the https address of the stream page
/// by the name the request used, absent where the host serves none to it.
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream_page: Option<String>,
}

/// The client package the host serves.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClientPackage {
    pub version: String,
    pub sha256: String,
    pub size: u64,
}
