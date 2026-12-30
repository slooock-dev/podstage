//! `podstage.toml`: the one config file, its typed model and its only
//! writer.
//!
//! [`load`] reads the file fresh on every call; nothing caches a config
//! between calls, so a change another process wrote is seen at the next
//! call. [`update`] is the only way the file is written: under
//! `podstage.toml.lock` it reads the file again, applies the change,
//! validates the whole config and replaces the file atomically. A writer
//! that wrote a config it loaded earlier would drop what another process
//! wrote in between, silently.
//!
//! The file of 0.10 and older (`config.toml`) is never opened; only its
//! existence is noticed ([`old_config_present`]), and it decides the seed.

pub mod folders;
mod game_rules;
pub(crate) use game_rules::{in_wine_user_folder, is_path_form};
mod schema;
mod store;
mod validate;

pub use game_rules::{
    HOST_HOME_VAR, PREFIX_VAR, SANDBOX_HOME, SANDBOX_HOME_VAR, duplicate_ids, env_prefix_key,
    has_category_c, is_system_path, py_space, trim_space,
};
pub use schema::{
    ASK, AppConfig, Art, Config, EXPERIMENTAL, Experimental, GameKind, HostConfig, Language,
    PrefixBase, PrefixMode, RawGame, SandboxConfig, SavePair, Surface, TrayLoad, WebConfig,
};
pub use store::{load, old_config_present, revision, update};
pub(crate) use validate::block as port_block;
pub use validate::{
    HEAD_PORTS, PORT_BASE_DEFAULT, PORT_BASES, PORT_BLOCK_TCP, PORT_BLOCK_UDP, Problems,
    SESSION_PORTS, field,
};
