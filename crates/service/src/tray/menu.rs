//! The item as `ksni` shows it: icon, tooltip and menu from the current
//! [`TrayModel`], and every click handed to the tray's task as an
//! [`Event`]. Nothing here runs a route or blocks: `ksni` calls these
//! functions under its own lock, and a click that blocked would freeze the
//! menu.
//!
//! Clicks go through a bounded channel. Any peer on the session bus can
//! send menu events; past [`EVENTS_MAX`] waiting ones the rest is dropped,
//! so a flood costs no memory and no work beyond the bound.

use ksni::menu::{CheckmarkItem, StandardItem, Submenu};
use ksni::{Icon, MenuItem, Status, ToolTip, Tray};
use tokio::sync::mpsc;

use podstage_proto::api::WebPage;

use super::model::{Entry, IconState, Kind, TrayModel};
use super::{OPEN, icon};
use crate::notify;

pub use super::icon::SIZES;

/// Clicks that may wait for the tray's task.
pub const EVENTS_MAX: usize = 16;

/// What the person did with the item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// The entry with this key was chosen.
    Click(String),
    /// The menu is about to show: the state is read again.
    Shown,
    /// A notice that names this page was clicked.
    Notice(WebPage),
}

/// Ends the log line of an item that found no tray host. From that line on
/// a host that appears gets the item once.
pub const WAITS_FOR_HOST: &str = "the item waits for one";

/// The item: what `ksni` asks for, from the model the tray's task sets.
pub struct Item {
    pub model: TrayModel,
    /// The item's id and title: `podstage`, with the instance after it.
    id: String,
    title: String,
    /// The icon theme names of the installed monochrome marks: whole, and
    /// cut back around the badge.
    marks: [String; 2],
    events: mpsc::Sender<Event>,
}

impl Item {
    pub fn new(
        instance: &str,
        marks: [String; 2],
        model: TrayModel,
        events: mpsc::Sender<Event>,
    ) -> Item {
        let (id, title) = if instance.is_empty() {
            ("podstage".to_owned(), "podstage".to_owned())
        } else {
            (
                format!("podstage-{instance}"),
                format!("podstage ({instance})"),
            )
        };
        Item {
            model,
            id,
            title,
            marks,
            events,
        }
    }

    fn send(&self, event: Event) {
        if self.events.try_send(event).is_err() {
            log::debug!("a tray event was dropped: the queue is full or closed");
        }
    }
}

impl Tray for Item {
    fn id(&self) -> String {
        self.id.clone()
    }

    fn title(&self) -> String {
        self.title.clone()
    }

    fn status(&self) -> Status {
        if self.model.urgent {
            Status::NeedsAttention
        } else {
            Status::Active
        }
    }

    /// The monochrome mark in every state: the panel loads it by name and
    /// recolours it. With a state, the one that leaves the overlay its
    /// room. A panel that does not find the name shows the pixmap.
    fn icon_name(&self) -> String {
        let [whole, badged] = &self.marks;
        if self.model.icon == IconState::Idle {
            whole.clone()
        } else {
            badged.clone()
        }
    }

    fn icon_pixmap(&self) -> Vec<Icon> {
        icon::pixmaps(self.model.icon)
    }

    fn overlay_icon_pixmap(&self) -> Vec<Icon> {
        icon::overlay(self.model.icon)
    }

    fn tool_tip(&self) -> ToolTip {
        let mut lines = self.model.tooltip.lines();
        let title = lines.next().unwrap_or_default().to_owned();
        let description = lines.map(notify::escape).collect::<Vec<_>>().join("\n");
        ToolTip {
            title,
            description,
            ..ToolTip::default()
        }
    }

    /// A left click opens the web UI, as "Open podstage" does.
    fn activate(&mut self, _x: i32, _y: i32, _xdg_token: Option<String>) {
        self.send(Event::Click(OPEN.to_owned()));
    }

    fn menu_about_to_show(&mut self) {
        self.send(Event::Shown);
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        items(&self.model.entries)
    }

    fn tray_available(&self) {
        log::info!("a tray host appeared, the item is registered with it");
    }

    /// The item stays: `ksni` registers it again when a host appears.
    fn tray_unavailable(&self, reason: ksni::Error) -> bool {
        log::info!("no tray host ({reason}); {WAITS_FOR_HOST}");
        true
    }
}

/// The menu items of `entries`, each click naming its entry's key.
pub fn items(entries: &[Entry]) -> Vec<MenuItem<Item>> {
    entries.iter().map(item).collect()
}

fn item(entry: &Entry) -> MenuItem<Item> {
    let label = escape_label(&entry.label);
    match entry.kind {
        Kind::Separator => MenuItem::Separator,
        Kind::Status => StandardItem {
            label,
            enabled: false,
            ..StandardItem::default()
        }
        .into(),
        // An empty submenu shows with an arrow: an entry without children
        // is a plain item, disabled when it has no action.
        Kind::Item if !entry.children.is_empty() => Submenu {
            label,
            enabled: entry.enabled,
            submenu: items(&entry.children),
            ..Submenu::default()
        }
        .into(),
        Kind::Item => {
            let key = entry.key.clone();
            let activate =
                Box::new(move |item: &mut Item, _xdg_token| item.send(Event::Click(key.clone())));
            match entry.checked {
                Some(checked) => CheckmarkItem {
                    label,
                    enabled: entry.enabled,
                    checked,
                    activate,
                    ..CheckmarkItem::default()
                }
                .into(),
                None => StandardItem {
                    label,
                    enabled: entry.enabled,
                    activate,
                    ..StandardItem::default()
                }
                .into(),
            }
        }
    }
}

/// dbusmenu reads `_` as the access-key marker: a sandbox `stream_a` would
/// show as "streama". Doubled, it shows as one.
pub fn escape_label(label: &str) -> String {
    label.replace('_', "__")
}
