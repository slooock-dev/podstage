//! The tray: a StatusNotifierItem of the service through `ksni`, on the
//! service's runtime, without a GUI toolkit. This file holds the entry
//! table only: every string literal in it is the id of an action of
//! `contracts/surface.toml` that the tray offers, and the gate's `surface`
//! step reads the file that way. A literal of another kind here fails that
//! step, so the rest lives below `tray/`.

pub mod bus;
pub mod events;
pub mod icon;
pub mod menu;
pub mod model;
pub mod notices;
pub mod run;

pub use run::{Outputs, TrayOpts, drive};

pub const START: &str = "session.start";
pub const STOP: &str = "session.stop";
pub const OPEN: &str = "session.open_web";
pub const QUIT: &str = "session.quit";
pub const LOGIN_START: &str = "setup.login_start";
pub const SHOW_PROBLEMS: &str = "setup.show_problems";
pub const INVITE: &str = "devices.invite";
pub const ALLOW: &str = "devices.allow";
pub const PAIR: &str = "devices.pair";
pub const SESSION: &str = "session.tab";
