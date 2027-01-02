//! What a run does while Steam is off: removes, and the requests in Steam's
//! manifests.

use podstage_proto::Code;
use podstage_proto::api::{SteamAction, SteamOrderState};

use super::super::desktop::{self, Now};
use super::super::{desktop_open, room};
use super::why::{DESKTOPS, FILES, NO_FOLDER, NO_SPACE, SIGNED_OUT, TAKEN};
use super::{Site, fail, fail_all, forget, tools};
use crate::config;
use crate::error::Result;
use crate::locks;
use crate::run::{Ctx, Progress};
use crate::sandbox::{self, provision};
use crate::steam::installed;
use crate::steam::orders::{self, Order};
use crate::steam::shared::{self, Place};
use crate::steam::{Fact, login};

impl Site {
    /// What is done while no Steam of the place runs, under the sandbox's
    /// session lock: removes, and what asks Steam for the updates and one
    /// install, unless the `desktop`'s Steam is open. With two new manifests
    /// at one start Steam crashes, so every further install has a start of
    /// its own. True when a run has something to do.
    pub(super) fn prepare(
        &self,
        ctx: &Ctx,
        desktop: bool,
        progress: &dyn Progress,
    ) -> Result<bool> {
        let _lock = locks::sandbox(ctx, &self.sid, locks::SESSION_WAIT)?;
        sandbox::require_stopped(ctx, &self.sid)?;
        sandbox::steam_closed(ctx, &self.sid, &self.home)?;
        let ready = match &self.place {
            Place::Shared(folder) => shared::ready(ctx, folder),
            Place::Home => Ok(()),
        };
        if let Err(e) = ready {
            log::warn!("{}: {e}", self.sid);
            let why = if e.code == Code::NotFound {
                NO_FOLDER
            } else {
                FILES
            };
            fail_all(ctx, &self.sid, why)?;
            return Ok(false);
        }
        let signed_in = login::logged_in(&self.home) == Fact::Yes;
        let (mut run, mut installs) = (false, false);
        for order in self.open(ctx)? {
            let remove = order.removes();
            let install = !remove && order.action == SteamAction::Install;
            // A session in between may have finished it.
            let whole = || self.at.status(order.appid).is_some_and(|s| s.complete());
            if install && whole() {
                self.settle(ctx, &order, true, progress)?;
                continue;
            }
            if !remove && desktop || install && installs {
                continue;
            }
            if install && self.at.user_of(&order.installdir, order.appid).is_some() {
                fail(ctx, &order, TAKEN)?;
                continue;
            }
            if !remove && !signed_in {
                fail(ctx, &order, SIGNED_OUT)?;
                continue;
            }
            let mut app = None;
            if !remove && self.on_desktop(&order) {
                let cfg = config::load(ctx)?;
                // A remove before it took its time.
                if desktop_open(ctx, &cfg) {
                    continue;
                }
                // What the check goes by, as Steam will find it.
                if let Err(e) = provision::mirror_tools(ctx, &self.home, progress) {
                    log::warn!("{}: its compat tools: {e}", self.sid);
                }
                match desktop::now(ctx, &cfg, &self.sid, &self.home, order.appid) {
                    Now::Refused => {
                        fail(ctx, &order, DESKTOPS)?;
                        continue;
                    }
                    Now::Current => {
                        orders::done(ctx, &order)?;
                        continue;
                    }
                    Now::Waits(found, wanted) => app = Some((found, wanted)),
                }
            }
            let found = install && self.at.has_folder(&order.installdir);
            // The games before it took their time.
            let Some(order) = orders::take_up(ctx, &order, found)? else {
                continue;
            };
            let done = match &app {
                _ if remove => self.remove(ctx, &order, progress),
                Some((app, wanted)) => desktop::ask(ctx, &order, app, *wanted),
                None => self.ask(ctx, &order),
            };
            match done {
                Ok(()) => {
                    run |= !remove;
                    installs |= install;
                }
                Err(e) => {
                    log::warn!("{}: app {}: {e}", self.sid, order.appid);
                    let why = if e.code == Code::NoSpace {
                        NO_SPACE
                    } else {
                        FILES
                    };
                    fail(ctx, &order, why)?;
                }
            }
        }
        Ok(run)
    }

    fn remove(&self, ctx: &Ctx, order: &Order, progress: &dyn Progress) -> Result<()> {
        progress.step(&format!("removing {}", order.name));
        if order.dropped {
            let folder = (!order.found).then_some(order.installdir.as_str());
            self.at.undo(order.appid, folder)?;
            return orders::done(ctx, order);
        }
        self.at.remove(order.appid, &order.installdir)?;
        if order.prefix {
            installed::remove_prefix(&self.home, order.appid)?;
        }
        forget(ctx, order.appid)?;
        orders::done(ctx, order)
    }

    fn ask(&self, ctx: &Ctx, order: &Order) -> Result<()> {
        let installed = self.at.status(order.appid).is_some_and(|s| s.installed());
        if order.action == SteamAction::Update || installed {
            return self.at.ask_update(order.appid);
        }
        for failed in orders::load(ctx)? {
            if failed.state == SteamOrderState::Failed && failed.action == SteamAction::Install {
                self.at.withdraw(failed.appid)?;
            }
        }
        let left = order
            .bytes
            .unwrap_or(0)
            .saturating_sub(self.at.loaded(order.appid));
        let tools = tools::missing(&self.home, &self.at, order.appid);
        room(&self.at, left, tools.iter().filter_map(|t| t.bytes).sum())?;
        if let Some(tool) = tools.last() {
            self.at.withdraw(order.appid)?;
            return self
                .at
                .ask_install(tool.appid, &tool.name, &tool.installdir);
        }
        self.at
            .ask_install(order.appid, &order.name, &order.installdir)
    }
}
