//! Automatic sleep held off while a device streams, from the first stream
//! of any session to the end of the last, and while Steam loads ordered
//! games ([`crate::steam_work`]). Suspending by hand, the power key
//! and the lid are left alone.
//!
//! One hold at a time. The desktop's own interface on the session bus comes
//! first, the one whose name has an owner (none is started for this):
//! PowerDevil's `org.freedesktop.PowerManagement.Inhibit`, then
//! gnome-session with the suspend flag alone. Both leave the screen free to
//! turn off. Without either, without a session bus, or when the desktop
//! refuses or does not answer: a logind `idle` block inhibitor on the system
//! bus.
//!
//! A desktop drops its hold with the caller's connection, which therefore
//! lives as long as the hold. When the desktop's name changes its owner (a
//! restart), the hold is taken again; logind stands in until the name is
//! back. No poll: `NameOwnerChanged` tells it.
//!
//! It follows the companion's streams ([`Companion::streaming`],
//! [`Companion::loading`]) on a task
//! of its own, so no stream waits for a desktop or for logind. A take that
//! fails is one line per cause and is tried again when the next stream
//! starts. logind's descriptor is close-on-exec (zbus receives it so): a
//! program the service starts must not keep the machine awake.
//!
//! [`Companion::streaming`]: crate::companion::Companion::streaming
//! [`Companion::loading`]: crate::companion::Companion::loading

use std::collections::{BTreeSet, HashSet};
use std::future::{Future, poll_fn};
use std::os::fd::OwnedFd;
use std::pin::Pin;
use std::sync::Arc;

use futures_core::Stream;
use podstage_core::i18n::tr;
use podstage_core::ops::host;
use zbus::message::Type as MessageType;
use zbus::{Connection, MatchRule, MessageStream};

use crate::discovery;
use crate::server::{AwakeOpts, CALL_WAIT, Shared};

const LOGIN1: &str = "org.freedesktop.login1";
const LOGIN1_PATH: &str = "/org/freedesktop/login1";
const MANAGER: &str = "org.freedesktop.login1.Manager";

const DBUS: &str = "org.freedesktop.DBus";
const DBUS_PATH: &str = "/org/freedesktop/DBus";

/// What the hold is called where the desktop lists it.
const APP: &str = "podstage";

/// gnome-session's flag for "no automatic suspend". Its idle flag would
/// keep the screen on as well.
const GNOME_SUSPEND: u32 = 4;

/// A desktop's inhibit interface; bus name and interface are the same.
struct Desktop {
    name: &'static str,
    path: &'static str,
    release: &'static str,
}

const KDE: Desktop = Desktop {
    name: "org.freedesktop.PowerManagement.Inhibit",
    path: "/org/freedesktop/PowerManagement/Inhibit",
    release: "UnInhibit",
};

const GNOME: Desktop = Desktop {
    name: "org.gnome.SessionManager",
    path: "/org/gnome/SessionManager",
    release: "Uninhibit",
};

/// What is held.
enum Held {
    /// logind's inhibitor, held by its descriptor.
    Logind(#[allow(dead_code)] OwnedFd),
    /// The desktop's cookie, on the connection of [`Watch`].
    Desktop(u32),
}

/// The desktop the hold is on, or was on before its name lost the owner.
struct Watch {
    desktop: &'static Desktop,
    conn: Connection,
    /// The owner the hold is on; empty once it is gone.
    owner: String,
    changes: MessageStream,
}

impl Watch {
    /// The next owner of the desktop's name, empty for none. None once the
    /// bus is gone.
    async fn changed(&mut self) -> Option<String> {
        loop {
            let message = poll_fn(|cx| Pin::new(&mut self.changes).poll_next(cx)).await?;
            let Ok(message) = message else { return None };
            if let Ok((_, _, new)) = message.body().deserialize::<(String, String, String)>() {
                return Some(new);
            }
        }
    }
}

/// The causes already logged.
#[derive(Default)]
struct Told(HashSet<String>);

impl Told {
    fn warn(&mut self, what: &str, cause: &zbus::Error) {
        let line = format!("{what}: {cause}");
        if !self.0.contains(&line) {
            log::warn!("{line}");
            self.0.insert(line);
        }
    }
}

/// `call`, bounded: a peer that never answers is a failure.
async fn answered<T>(call: impl Future<Output = zbus::Result<T>>) -> zbus::Result<T> {
    tokio::time::timeout(CALL_WAIT, call)
        .await
        .unwrap_or_else(|_| Err(zbus::Error::Failure("no answer".into())))
}

pub(crate) async fn run(shared: Arc<Shared>, opts: AwakeOpts) {
    let mut stop = shared.stop_signal();
    let mut streaming = shared.companion.streaming();
    let mut loading = shared.companion.loading();
    let mut loaded = false;
    let mut held: Option<Held> = None;
    let mut watch: Option<Watch> = None;
    let mut before = BTreeSet::new();
    let mut told = Told::default();
    let mut owner_changed = false;
    loop {
        let now = streaming.borrow_and_update().clone();
        let loads = *loading.borrow_and_update();
        let began = now.iter().any(|sid| !before.contains(sid)) || loads && !loaded;
        before = now;
        loaded = loads;
        if before.is_empty() && !loads {
            if held.is_some() {
                log::info!("nothing streams or loads: automatic sleep is allowed again");
            }
            release(held.take(), watch.take()).await;
        } else if owner_changed || (held.is_none() && began) {
            let lang = host::language(&shared.ctx, &opts.lang);
            let why = match before.is_empty() {
                true => tr(&lang, "Steam is loading games", &[]),
                false => tr(&lang, "A device is streaming", &[]),
            };
            let taken = tokio::select! {
                _ = discovery::stopped(&mut stop) => break,
                taken = take(&opts, &why, &mut told) => taken,
            };
            // The old hold goes after the new one stands.
            let (next, on) = taken;
            let kept = match (&next, on) {
                (_, Some(on)) => Some(on),
                // logind stands in: the lost name stays followed.
                (Some(Held::Logind(_)), None) if owner_changed => watch.take(),
                _ => None,
            };
            held = next;
            watch = kept;
        }
        owner_changed = false;
        tokio::select! {
            _ = discovery::stopped(&mut stop) => break,
            changed = streaming.changed() => {
                if changed.is_err() {
                    break;
                }
            }
            changed = loading.changed() => {
                if changed.is_err() {
                    break;
                }
            }
            new = async {
                match watch.as_mut() {
                    Some(watch) => watch.changed().await,
                    None => std::future::pending().await,
                }
            } => {
                let Some(on) = watch.as_mut() else { continue };
                match new {
                    Some(new) if new == on.owner => {}
                    Some(new) => {
                        // Its cookie went with the owner.
                        if matches!(held, Some(Held::Desktop(_))) {
                            held = None;
                        }
                        on.owner = String::new();
                        // A name without an owner changes nothing for a
                        // hold that is logind's already.
                        owner_changed = !new.is_empty() || held.is_none();
                    }
                    None => {
                        watch = None;
                        if matches!(held, Some(Held::Desktop(_))) {
                            held = None;
                            owner_changed = true;
                        }
                    }
                }
            }
        }
    }
    release(held, watch).await;
}

/// Lets go: the desktop is told, logind's descriptor closes with its drop,
/// and the connection closes with the watch.
async fn release(held: Option<Held>, watch: Option<Watch>) {
    let (Some(Held::Desktop(cookie)), Some(on)) = (held, watch) else {
        return;
    };
    let released = answered(on.conn.call_method(
        Some(on.owner.as_str()),
        on.desktop.path,
        Some(on.desktop.name),
        on.desktop.release,
        &cookie,
    ))
    .await;
    // The connection's close lets go as well.
    if let Err(e) = released {
        log::debug!("the desktop's hold on automatic sleep is not released: {e}");
    }
}

/// Takes one hold: the desktop's, else logind's. The watch is the desktop's.
async fn take(opts: &AwakeOpts, why: &str, told: &mut Told) -> (Option<Held>, Option<Watch>) {
    match answered(take_desktop(opts, why)).await {
        Ok(Some((cookie, watch))) => {
            log::info!("automatic sleep is held off through {}", watch.desktop.name);
            return (Some(Held::Desktop(cookie)), Some(watch));
        }
        Ok(None) => {}
        Err(e) => told.warn("the desktop does not hold off automatic sleep", &e),
    }
    match answered(take_logind(opts, why)).await {
        Ok(fd) => {
            log::info!("automatic sleep is held off through logind");
            (Some(Held::Logind(fd)), None)
        }
        Err(e) => {
            told.warn("automatic sleep is not held off while a device streams", &e);
            (None, None)
        }
    }
}

/// The hold of the first desktop whose name has an owner; None without one
/// or without a session bus.
async fn take_desktop(opts: &AwakeOpts, why: &str) -> zbus::Result<Option<(u32, Watch)>> {
    let conn = match opts.session.connect().await {
        Ok(conn) => conn,
        Err(e) => {
            log::debug!("no session bus, logind is asked: {e}");
            return Ok(None);
        }
    };
    for desktop in [&KDE, &GNOME] {
        // Followed before the owner is read, so no change falls between.
        let rule = MatchRule::builder()
            .msg_type(MessageType::Signal)
            .sender(DBUS)
            .interface(DBUS)
            .member("NameOwnerChanged")
            .arg(0, desktop.name)
            .build()?;
        let changes = MessageStream::for_match_rule(rule, &conn, None).await?;
        let owner = conn
            .call_method(
                Some(DBUS),
                DBUS_PATH,
                Some(DBUS),
                "GetNameOwner",
                &desktop.name,
            )
            .await;
        let owner: String = match owner {
            Ok(reply) => reply.body().deserialize()?,
            Err(zbus::Error::FDO(e)) if matches!(*e, zbus::fdo::Error::NameHasNoOwner(_)) => {
                continue;
            }
            Err(e) => return Err(e),
        };
        // To the owner, not the name: nothing is activated.
        let to = Some(owner.as_str());
        let reply = if desktop.name == GNOME.name {
            let body = (APP, 0u32, why, GNOME_SUSPEND);
            conn.call_method(to, desktop.path, Some(desktop.name), "Inhibit", &body)
                .await?
        } else {
            let body = (APP, why);
            conn.call_method(to, desktop.path, Some(desktop.name), "Inhibit", &body)
                .await?
        };
        let cookie = reply.body().deserialize()?;
        let watch = Watch {
            desktop,
            conn: conn.clone(),
            owner,
            changes,
        };
        return Ok(Some((cookie, watch)));
    }
    Ok(None)
}

async fn take_logind(opts: &AwakeOpts, why: &str) -> zbus::Result<OwnedFd> {
    let conn = opts.system.connect().await?;
    let reply = conn
        .call_method(
            Some(LOGIN1),
            LOGIN1_PATH,
            Some(MANAGER),
            "Inhibit",
            &("idle", APP, why, "block"),
        )
        .await?;
    let fd: zbus::OwnedFd = reply.body().deserialize()?;
    Ok(fd.into())
}
