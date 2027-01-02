//! The orders for Steam's games: what a person asked podstage to install,
//! update or remove, kept until it is done. An order outlives the run that
//! works on it: one that was cut short is open still, and the next run goes
//! on with what Steam has loaded.
//!
//! The file, `state/steam-orders.json` in the data folder, written whole
//! (temp file, rename) under `state/steam-orders.lock`:
//!
//! ```text
//! { "orders": [ { "appid": 1001, "name": "Demo Racer",
//!                 "installdir": "Demo Racer", "action": "install",
//!                 "sandbox": "stream-a", "state": "waiting" } ] }
//! ```
//!
//! Oldest first, one per app id. `action` is `install`, `update` or
//! `remove`, `state` is `waiting`, `running` or `failed`. Further keys of an
//! order, each left out without a value: `prefix` (true: a remove takes the
//! sandbox's Proton prefix along), `bytes` (what an install needs),
//! `done_bytes` and `total_bytes` (what Steam loaded of how much) and `why`
//! (an English sentence of the catalog, with `failed`), `begun` (true: a run
//! wrote the app's manifest for it), `found` (true: the game's folder was
//! there before that, with what somebody left in it), `base` (of a game of
//! the desktop's Steam: the build of the desktop's manifest this order set
//! the sandbox's to), `wanted` (the newer build that is known for it) and
//! `dropped` (true: cancelled, what was loaded still to be removed; it is no
//! order of anybody then). A key this build does not know is read past. An
//! order that is done is taken out; without orders there is no file.

use std::path::PathBuf;
use std::time::Duration;

use podstage_proto::api::{SteamAction, SteamOrderState};
use podstage_proto::{Code, Sid};
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::fsx;
use crate::locks;
use crate::run::Ctx;

const FILE: &str = "steam-orders.json";
const LOCK: &str = "steam-orders.lock";
/// A holder reads and writes one small file.
const LOCK_WAIT: Duration = Duration::from_secs(5);

/// One order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Order {
    pub appid: u32,
    pub name: String,
    /// The game's folder below `steamapps/common`: a remove that was cut
    /// short between the manifest and the folder finds it here alone.
    pub installdir: String,
    pub action: SteamAction,
    /// The sandbox whose Steam works on it.
    pub sandbox: Sid,
    pub state: SteamOrderState,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub prefix: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub done_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub begun: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub found: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wanted: Option<u64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dropped: bool,
}

impl Order {
    /// A new order, waiting.
    pub fn new(
        action: SteamAction,
        sandbox: &Sid,
        appid: u32,
        name: &str,
        installdir: &str,
    ) -> Order {
        Order {
            appid,
            name: name.to_owned(),
            installdir: installdir.to_owned(),
            action,
            sandbox: sandbox.clone(),
            state: SteamOrderState::Waiting,
            prefix: false,
            bytes: None,
            done_bytes: None,
            total_bytes: None,
            why: None,
            begun: false,
            found: false,
            base: None,
            wanted: None,
            dropped: false,
        }
    }

    /// Still to be done: a failed one is not tried again by itself.
    pub fn open(&self) -> bool {
        self.dropped || self.state != SteamOrderState::Failed
    }

    /// Files go, no Steam is needed for it.
    pub fn removes(&self) -> bool {
        self.dropped || self.action == SteamAction::Remove
    }

    pub fn fail(&mut self, why: &str) {
        self.state = SteamOrderState::Failed;
        self.why = Some(why.to_owned());
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Store {
    orders: Vec<Order>,
}

fn file(ctx: &Ctx) -> PathBuf {
    ctx.paths.state_dir().join(FILE)
}

/// Every order, oldest first. `Code::StoreInvalid` for a file that is no
/// list of orders: never "no orders", which would forget them at the next
/// write.
pub fn load(ctx: &Ctx) -> Result<Vec<Order>> {
    Ok(fsx::read_json_strict::<Store>(&file(ctx))?
        .unwrap_or_default()
        .orders)
}

/// True while there may be orders: a look at the file alone.
pub fn any(ctx: &Ctx) -> bool {
    !matches!(file(ctx).try_exists(), Ok(false))
}

/// Runs `change` on the orders and writes what it left; the orders then.
/// `Code::Busy` while another holder keeps the file's lock.
pub fn alter(ctx: &Ctx, change: impl FnOnce(&mut Vec<Order>)) -> Result<Vec<Order>> {
    let dir = ctx.paths.state_dir();
    std::fs::create_dir_all(&dir).map_err(|e| Error::io("create", &dir, &e))?;
    let _lock = locks::file_lock_ranked(&dir.join(LOCK), LOCK_WAIT, locks::Rank::Leaf)?;
    let before = load(ctx)?;
    let mut orders = before.clone();
    change(&mut orders);
    if orders == before {
        return Ok(orders);
    }
    let path = file(ctx);
    if orders.is_empty() {
        std::fs::remove_file(&path).map_err(|e| Error::io("remove", &path, &e))?;
        return Ok(orders);
    }
    let store = Store { orders };
    let bytes = serde_json::to_vec_pretty(&store)
        .map_err(|e| Error::new(Code::Internal, format!("cannot encode {FILE}: {e}")))?;
    fsx::write_private(&path, &bytes)?;
    Ok(store.orders)
}

/// Adds `new`, each in the place of an older order of its app. An app that
/// is being worked on keeps its order while the new one asks for the same.
pub fn add(ctx: &Ctx, new: Vec<Order>) -> Result<Vec<Order>> {
    alter(ctx, |orders| {
        for order in new {
            let same = |o: &Order| {
                o.appid == order.appid
                    && o.open()
                    && !o.dropped
                    && o.action == order.action
                    && o.sandbox == order.sandbox
                    && o.prefix == order.prefix
            };
            if orders.iter().any(same) {
                continue;
            }
            // What a run began for the app is there whatever is asked now.
            let old = orders.iter().find(|o| o.appid == order.appid && o.begun);
            let (begun, found) = (old.is_some(), old.is_some_and(|o| o.found));
            // What it loaded is of use for the same again.
            let again = old.filter(|o| o.action == order.action && o.sandbox == order.sandbox);
            let (base, wanted) = again.map_or((None, None), |o| (o.base, o.wanted));
            orders.retain(|o| o.appid != order.appid);
            orders.push(Order {
                begun,
                found,
                base,
                wanted,
                ..order
            });
        }
    })
}

/// Takes `order` up, as its turn comes: it runs from here. `found`: whether
/// its game's folder is there, noted the first time. None when it was taken
/// back or replaced since it was read: whoever goes on with the copy would
/// do what nobody asks for any more.
pub fn take_up(ctx: &Ctx, order: &Order, found: bool) -> Result<Option<Order>> {
    let mut taken = None;
    alter(ctx, |orders| {
        let same = |o: &&mut Order| {
            o.appid == order.appid
                && o.action == order.action
                && o.sandbox == order.sandbox
                && o.prefix == order.prefix
                && o.dropped == order.dropped
        };
        if let Some(o) = orders.iter_mut().find(same) {
            o.state = SteamOrderState::Running;
            o.found |= found && !o.begun;
            o.begun = true;
            taken = Some(o.clone());
        }
    })?;
    Ok(taken)
}

/// Changes the order of `appid` that `action` names; nothing when it was
/// taken away or replaced meanwhile.
pub fn change(
    ctx: &Ctx,
    appid: u32,
    action: SteamAction,
    with: impl FnOnce(&mut Order),
) -> Result<()> {
    alter(ctx, |orders| {
        if let Some(order) = orders
            .iter_mut()
            .find(|o| o.appid == appid && o.action == action)
        {
            with(order);
        }
    })
    .map(drop)
}

/// Takes `order` out: it is done. One that replaced it meanwhile stays.
pub fn done(ctx: &Ctx, order: &Order) -> Result<()> {
    let is = |o: &Order| {
        o.appid == order.appid
            && o.action == order.action
            && o.prefix == order.prefix
            && (o.dropped || !order.dropped)
    };
    alter(ctx, |orders| {
        orders.retain(|o| !is(o));
    })
    .map(drop)
}

/// The sandbox `old` is named `new` now.
pub fn rename(ctx: &Ctx, old: &Sid, new: &Sid) -> Result<()> {
    if !any(ctx) {
        return Ok(());
    }
    alter(ctx, |orders| {
        for order in orders.iter_mut().filter(|o| &o.sandbox == old) {
            order.sandbox = new.clone();
        }
    })
    .map(drop)
}
