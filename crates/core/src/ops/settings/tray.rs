//! What the tray reads and does besides `State` and the routes, through
//! `ops` like every other surface: the config's tray load and notices, whether the
//! login start is the tray, and the browser open of the web UI. The
//! language is `ops::host::language`.

use crate::config::{self, TrayLoad};
use crate::run::Ctx;
use crate::setup::{browser, desktop};
use podstage_proto::api::LoginStart;

pub use crate::setup::browser::Opened;

/// The tray's reading of the settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayView {
    /// The config's tray load; None while the config does not load.
    pub tray_load: Option<TrayLoad>,
    /// The tray's unasked notices; on while the config does not load.
    pub notifications: bool,
    /// The login start is the tray; false when it cannot be read. Read
    /// from the unit and the entries, so it holds while the config does
    /// not load.
    pub login_tray: bool,
}

/// Reads [`TrayView`]. Blocks: reads the config file and the unit.
pub fn tray_view(ctx: &Ctx) -> TrayView {
    let cfg = config::load(ctx).ok();
    TrayView {
        tray_load: cfg.as_ref().map(|c| c.app.tray_load),
        notifications: cfg.as_ref().is_none_or(|c| c.app.notifications),
        login_tray: desktop::login_start(ctx).is_ok_and(|l| l == LoginStart::Tray),
    }
}

/// Opens `url` in the desktop's browser (`setup::browser::open`).
pub fn open_browser(ctx: &Ctx, url: &str) -> Opened {
    browser::open(ctx, url)
}
