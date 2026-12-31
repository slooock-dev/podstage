//! `podstage-launcher`: the launcher inside a session, the compositor's
//! direct child under the image's wrapper.
//!
//! The session has no host channel: the games list is read from the HOME,
//! a game starts through its stub (the runner holds the prefix lock and
//! syncs saves), and ending the session or resolving a save conflict is a
//! request the service answers ([`requests`]).

#![forbid(unsafe_code)]

pub mod app;
pub mod art;
pub mod compositor;
pub mod details;
pub mod games;
pub mod home;
pub mod menu;
pub mod overlay;
pub mod pads;
mod plain;
pub mod procs;
pub mod requests;
pub mod start;
pub mod volume;
pub mod window;
