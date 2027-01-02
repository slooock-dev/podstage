//! The core of podstage: the one synchronous crate that decides and
//! changes state. Its modules sit in layers (`LAYERS.toml`); a lower one
//! never imports a higher one, which `cargo xtask layers` checks. `unsafe`
//! is denied everywhere but `sys`.

#![deny(unsafe_code)]

pub mod auth;
pub mod config;
pub mod doctor;
pub mod error;
pub mod fsx;
pub mod games;
pub mod i18n;
pub mod lease;
pub mod library;
pub mod locks;
pub mod logs;
pub mod monitor;
pub mod ops;
pub mod paths;
pub mod podman;
pub mod prefix;
mod pyjson;
pub mod quality;
pub mod run;
pub mod runner;
pub mod sandbox;
pub mod saves;
pub mod served;
pub mod session;
pub mod setup;
pub mod sources;
pub mod steam;
pub mod sys;
