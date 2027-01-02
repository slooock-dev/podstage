//! The integration tests of podstage-core as one binary: each file of
//! `tests/` is a module, and the support several of them use is compiled
//! once, below. `own_children.rs` keeps a binary of its own: its reaping
//! sweep takes any ended child of the process, also another test's.
//! `autotests = false` (Cargo.toml): a file of `tests/` that is neither
//! declared here nor a `[[test]]` never compiles, silently;
//! `every_test_file_runs` fails on it.

mod auth_support;
#[path = "support/podman.rs"]
mod fixtures;
mod game_support;
mod mo2_support;
#[path = "support/recordings.rs"]
mod recordings;
#[path = "support/sandbox_world.rs"]
mod sandbox_world;
#[path = "support/steam_fixture.rs"]
mod steam_fixture;

mod argv;
mod auth;
mod auth_handover;
mod auth_invites;
mod auth_requests;
mod auth_rights;
mod auth_switch;
mod clientpkg;
mod config;
mod config_form;
mod config_guards;
mod config_paths;
mod doctor;
mod elevate;
mod error_bridge;
mod fsx;
mod game_file_add;
mod game_file_ops;
mod game_files;
mod game_host_paths;
mod game_inventory;
mod game_model;
mod game_ops;
mod game_prefix;
mod game_rules;
mod game_steam;
mod gates;
mod headlink;
mod hostlink;
mod hostlogin_run;
mod i18n;
mod image_scripts;
mod lease;
mod library;
mod lifecycle;
mod lock_folder;
mod locks;
mod migrate_hint;
mod migrate_output;
mod mo2;
mod mo2_ini;
mod monitor;
mod nvidia_part;
mod pairing;
mod podman_base;
mod podman_image;
mod podman_ports;
mod podman_prune;
mod podman_start_files;
mod prefix;
mod provision;
mod quality;
mod run;
mod runner;
mod sandboxes;
mod sandboxes_delete;
mod sandboxes_folders;
mod sandboxes_guards;
mod sandboxes_moves;
mod sandboxes_ops;
mod save_engine;
mod save_host;
mod save_props;
mod served;
mod session_files;
mod settings;
mod setup;
mod sources;
mod steam_facts;
mod steam_formats;
mod steam_orders;
mod steam_owned;
mod steam_procs;
mod steam_run;
mod steam_shm;
mod tickets;

#[test]
fn every_test_file_runs() {
    podstage_testkit::layout::assert_test_files_run(env!("CARGO_MANIFEST_DIR"));
}
