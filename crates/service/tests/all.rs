//! The integration tests of podstage-service as one binary: each file of
//! `tests/` is a module, and the support several of them use is compiled
//! once, below. A process has one logger, so four keep a binary of their
//! own: `jobs.rs` installs the product's logger, which the testkit's of
//! the others would shut out (or it theirs); `discovery_log.rs` and
//! `tray_log.rs` count every line of the process; `poll_cost.rs` runs a
//! companion without the session image, whose line
//! `companion/supervise.rs` counts.
//! `autotests = false` (Cargo.toml): a file of `tests/` that is neither
//! declared here nor a `[[test]]` never compiles, silently;
//! `every_test_file_runs` fails on it.

mod common;
#[path = "web_support/manage.rs"]
mod manage;
mod routes_support;
mod web_support;

mod api_tls;
mod auth;
mod awake;
mod browser;
mod companion;
mod device_right;
mod discovery;
mod discovery_head;
mod discovery_own;
mod discovery_owner;
mod guards;
mod handover;
mod image_build;
mod jobs_api;
mod limits;
mod listeners;
mod local;
mod local_caller;
mod logs;
mod nvidia_part;
mod requests_watch;
mod routes_auth;
mod routes_auth_store;
mod routes_clientpkg;
mod routes_desktop;
mod routes_devices;
mod routes_games;
mod routes_games_files;
mod routes_play;
mod routes_quit;
mod routes_sandboxes;
mod routes_saves;
mod routes_settings;
mod routes_setup;
mod routes_steam;
mod routes_update;
mod stream_page;

mod stream_tls;
mod transport;
mod tray;
mod tray_bus;
mod tray_parity;
mod unit;
mod web_destructive;
mod web_devices;
mod web_fixes;
mod web_games;
mod web_handover;
mod web_manage;
mod web_missing;
mod web_pages;
mod web_play;
mod web_play_tab;
mod web_press;
mod web_rights;
mod web_sandbox_model;
mod web_sandbox_settings;
mod web_sandboxes;
mod web_saves;
mod web_session;
mod web_setup;
mod web_setup_checks;
mod web_setup_update;
mod web_start_choice;
mod web_steam;
mod web_steam_install;

#[test]
fn every_test_file_runs() {
    podstage_testkit::layout::assert_test_files_run(env!("CARGO_MANIFEST_DIR"));
}
