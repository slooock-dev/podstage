//! The tray on the session bus: the `ksni` item, the notices and the
//! clicks on them. The logic is [`super::run::drive`]; this file connects
//! it to D-Bus.
//!
//! The tray is on when a session bus answers: no bus is one log line and
//! no tray for this run, no retry. A missing tray host is one log line too;
//! the item stays, and `ksni` registers it again whenever a host appears
//! (it follows the watcher's bus name by signal). An item that cannot be
//! put on the bus is tried again ([`SPAWN_RETRY`]). The task ends with the
//! service, and the item leaves the bus with it (T-TRY-05).
//!
//! A notice that names a page offers the default action; its id is kept
//! with the page (the last [`NOTICES_KEPT`]), and a click on it opens the
//! page as the menu's entries do. A host without the click signal or
//! without a notification daemon costs a log line, never the tray.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use ksni::TrayMethods;
use podstage_proto::api::{State, WebPage};
use tokio::sync::{mpsc, watch};
use zbus::Connection;

use super::menu::{EVENTS_MAX, Event, Item};
use super::model::{self, Extras, TrayModel};
use super::notices::Notice;
use super::run::{Outputs, TrayOpts, drive};
use crate::notify;
use crate::server::Shared;

/// How many shown notices keep their page for a click.
const NOTICES_KEPT: usize = 16;

/// The waits between attempts to put the item on the bus, the last one
/// repeating. A panel that restarts at login can fail an attempt; without
/// another one the service has no tray for this run, silently.
const SPAWN_RETRY: [Duration; 5] = [
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(5),
    Duration::from_secs(10),
    Duration::from_secs(30),
];

/// Notice ids with the page a click on each opens, newest last.
type Pages = Arc<Mutex<VecDeque<(u32, WebPage)>>>;

/// The item and the notification daemon on the session bus.
struct OnBus {
    models: watch::Sender<Option<TrayModel>>,
    conn: Connection,
    pages: Pages,
}

impl Outputs for OnBus {
    /// An unchanged model is not sent: each update makes `ksni` signal
    /// the hosts, which then read the whole item again.
    fn model(&mut self, _state: &State, model: &TrayModel) {
        self.models.send_if_modified(|shown| {
            let changed = shown.as_ref() != Some(model);
            if changed {
                *shown = Some(model.clone());
            }
            changed
        });
    }

    fn notice(&mut self, notice: Notice) {
        let (conn, pages) = (self.conn.clone(), self.pages.clone());
        tokio::spawn(async move {
            match notify::send(&conn, &notice).await {
                Ok(id) => {
                    if let Some(page) = notice.page {
                        let mut kept = pages.lock().unwrap_or_else(PoisonError::into_inner);
                        if kept.len() == NOTICES_KEPT {
                            kept.pop_front();
                        }
                        kept.push_back((id, page));
                    }
                }
                Err(e) => log::info!("a notice was not shown: {e}"),
            }
        });
    }
}

/// Runs the tray until the service stops. Called once per service run.
pub(crate) async fn run(shared: Arc<Shared>, opts: TrayOpts) {
    let conn = match opts.bus.connect().await {
        Ok(conn) => conn,
        Err(e) => {
            log::info!("no tray: the session bus is not available: {e}");
            return;
        }
    };
    let lang = opts.lang;
    // The first picture holds no state; the first read follows at once.
    let first = model::model(&empty_state(), &Extras::default(), &lang);
    let (events_tx, events) = mpsc::channel(EVENTS_MAX);
    let pages = Pages::default();
    let listener = tokio::spawn(listen(conn.clone(), pages.clone(), events_tx.clone()));
    let paths = &shared.ctx.paths;
    let item = || {
        Item::new(
            &paths.instance,
            [paths.symbolic_icon_name(), paths.badged_icon_name()],
            first.clone(),
            events_tx.clone(),
        )
    };
    let mut stop = shared.stop_signal();
    let mut retry = 0;
    let handle = loop {
        match item().assume_sni_available(true).spawn().await {
            Ok(handle) => break handle,
            Err(e) if retry == 0 => log::info!("no tray yet, it is tried again: {e}"),
            Err(e) => log::debug!("still no tray: {e}"),
        }
        let wait = SPAWN_RETRY[retry.min(SPAWN_RETRY.len() - 1)];
        retry += 1;
        tokio::select! {
            () = tokio::time::sleep(wait) => {}
            () = crate::discovery::stopped(&mut stop) => {
                listener.abort();
                return;
            }
        }
    };
    let (models, mut shown) = watch::channel(None::<TrayModel>);
    let forward = handle.clone();
    let forwarder = tokio::spawn(async move {
        while shown.changed().await.is_ok() {
            let next = shown.borrow_and_update().clone();
            if let Some(model) = next
                && forward.update(|item| item.model = model).await.is_none()
            {
                return;
            }
        }
    });
    let out = OnBus {
        models,
        conn,
        pages,
    };
    drive(shared, lang, opts.doctor, out, events).await;
    forwarder.abort();
    listener.abort();
    handle.shutdown().await;
}

/// Hands each click on a notice that names a page to the tray's task.
async fn listen(conn: Connection, pages: Pages, events: mpsc::Sender<Event>) {
    let mut clicks = match notify::clicks(&conn).await {
        Ok(clicks) => clicks,
        Err(e) => {
            log::info!("clicks on notices are not heard: {e}");
            return;
        }
    };
    while let Some(id) = clicks.next().await {
        let page = pages
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .find(|(kept, _)| *kept == id)
            .map(|(_, page)| *page);
        if let Some(page) = page
            && events.try_send(Event::Notice(page)).is_err()
        {
            log::debug!("a click on a notice was dropped: the queue is full");
        }
    }
}

/// The state before the first read succeeded: nothing runs, no sandbox.
fn empty_state() -> State {
    State {
        sessions: Vec::new(),
        sandboxes: Vec::new(),
        jobs: Vec::new(),
        config_rev: 0,
        limits: podstage_proto::api::SessionLimits {
            max_sessions: 1,
            running: 0,
        },
        host: podstage_proto::api::HostInfo {
            name: String::new(),
            fps_millihz: false,
            own_guide: false,
            sealed: false,
            library: false,
            load: None,
            up: false,
            port: 0,
            mouse_keyboard: true,
            beside: false,
            steam_orders: false,
            stream_game: false,
            hdr: false,
        },
        old_config_present: false,
        hint: false,
        caller: podstage_proto::api::CallerKind::Local,
        right: podstage_proto::api::DeviceRight::Manage,
        offers: None,
        wake: None,
        steam: None,
    }
}
