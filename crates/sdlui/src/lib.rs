//! Widgets shared by the client and the launcher, on SDL3 and SDL3_ttf.
//!
//! A [`Screen`] draws itself into a [`Frame`] and answers [`Action`]s, which
//! pads, the keyboard, the mouse and touch give alike. Focus lives in the
//! screen ([`Grid`], [`List`], [`Picker`]); layout, focus, input and the
//! [`Router`] are plain Rust, [`Ui`] and [`Cache`] are the thin SDL layer.
//!
//! All coordinates are logical: the window is [`scale::BASE_HEIGHT`] high.
//! The look (colours, type, shape, motion) is [`theme`]; a screen's
//! [`Hints`] feed its hint bar and gate its bound actions.
//!
//! The crate embeds two files at build time; the image's source bundle
//! needs them: `crates/sdlui/assets/NotoSans-Regular.ttf` and
//! `NotoSans-SemiBold.ttf` beside it. The catalog lookup [`tr`] is
//! `podstage-proto`'s, which embeds `i18n/de.toml`.

pub mod chrome;
pub mod controller;
pub mod focus;
pub mod hints;
pub mod input;
pub mod paint;
pub mod router;
pub mod scale;
pub mod shape;
pub mod steam;
pub mod steam_button;
pub mod text;
pub mod theme;
pub mod tile;
pub mod ui;
pub mod widgets;

pub use chrome::{Dialog, Header, Link};
pub use focus::{CODE_ROWS, Dir, Grid, List, Picker, Rect};
pub use hints::{Bind, Hints, Source};
pub use input::Action;
pub use paint::{Cache, line_height};
pub use podstage_proto::i18n::tr;
pub use router::{Next, Router, Screen};
pub use scale::scale;
pub use sdl3;
pub use text::Entry;
pub use tile::{Art, Pill, Status, Tile};
pub use ui::{Error, Hook, Options, Shot, Ui, headless};
pub use widgets::{Frame, Id};
