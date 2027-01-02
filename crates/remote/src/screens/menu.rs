//! The menu (F-CLT-07): host, device and version; Close, the update to the
//! host's version when there is one (F-UPD-02), the update of the PC itself
//! for a device that manages it (F-CLT-15), Stream (the stream
//! settings, F-RMT-09), the pointer mode and the controller page of this
//! device (F-RMT-07, F-RMT-10), Other host, Sign out, Quit. With several hosts it is
//! about the one of the selected tile, and PCs takes the place of Other
//! host.

use podstage_sdlui::widgets::{Button, color};
use podstage_sdlui::{Action, Dialog, Frame, Id, tr};

use super::pc::Key;
use super::{App, Overlay, step};
use crate::state::Pointer;
use crate::update::Decision;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pick {
    Close,
    Stream,
    Pointer,
    Controller,
    Update,
    UpdatePc,
    OtherHost,
    Pcs,
    SignOut,
    Quit,
}

pub struct Menu {
    /// The host it is about, fixed as the entries are.
    pub(super) host: Key,
    pub focus: usize,
    /// The entries shown, fixed while the menu is open.
    pub picks: Vec<Pick>,
}

impl Menu {
    pub(super) fn point(&mut self, id: Id) {
        self.focus = id.min(self.picks.len().saturating_sub(1));
    }
}

impl App {
    pub(super) fn open_menu(&mut self) {
        let mut picks = vec![Pick::Close];
        if self.update_source().is_some() {
            picks.push(Pick::Update);
        }
        let hosts = if self.several() {
            Pick::Pcs
        } else {
            Pick::OtherHost
        };
        picks.extend([Pick::Stream, Pick::Pointer, Pick::Controller]);
        // The update of this client comes first: with both entries the lines
        // above them would be cut on a 16:9 screen.
        if self.update_source().is_none() && self.can_update(self.host()) {
            picks.push(Pick::UpdatePc);
        }
        picks.extend([hosts, Pick::SignOut, Pick::Quit]);
        let host = self.host().key;
        self.open(Overlay::Menu(Menu {
            host,
            focus: 0,
            picks,
        }));
    }

    pub(super) fn on_menu(&mut self, a: &Action) {
        let Some(Overlay::Menu(menu)) = &mut self.overlay else {
            return;
        };
        step(&mut menu.focus, menu.picks.len(), a);
        let (host, picked) = (menu.host, menu.picks.get(menu.focus).copied());
        match (a, picked) {
            (Action::Back | Action::Menu, _) => self.close_overlay(),
            (Action::Confirm, Some(pick)) => match pick {
                Pick::Close => self.close_overlay(),
                Pick::Stream => self.open_stream(host),
                Pick::Pointer => {
                    self.state.pointer = self.state.pointer.next();
                    self.save();
                }
                Pick::Controller => self.open_steam(),
                Pick::Update => {
                    let source = self.update_source().map(|(pc, d)| (pc.key, d));
                    self.close_overlay();
                    if let Some((from, decision)) = source {
                        self.open_update(from, decision == Decision::Required);
                    }
                }
                Pick::UpdatePc => self.open_host_update(host),
                Pick::OtherHost => self.other_host(false),
                Pick::Pcs => self.open_pcs(),
                Pick::SignOut => self.sign_out(host),
                Pick::Quit => self.quit = true,
            },
            _ => {}
        }
    }

    pub(super) fn view_menu(&self, menu: &Menu, f: &mut Frame) {
        let lang = self.lang();
        let pc = self.pc(menu.host).unwrap_or(&self.pcs[0]);
        let host = match &pc.hello {
            Some(hello) => format!("{} ({})", hello.host, pc.shown_base()),
            None => pc.shown_base().to_owned(),
        };
        let known = self.state.known(&pc.base).map(|k| k.device);
        let device = known.filter(|d| !d.is_empty());
        let device = device.as_deref().unwrap_or("-");
        let lines = [
            tr(lang, "Host: {host}", &[("host", &host)]),
            tr(lang, "Device: {device}", &[("device", device)]),
            tr(
                lang,
                "Version: {version}",
                &[("version", env!("CARGO_PKG_VERSION"))],
            ),
        ]
        .map(|l| (l, color::SECONDARY));
        let source = self.update_source().and_then(|(pc, _)| pc.hello.as_ref());
        let version = source.map_or("", |h| h.version.as_str());
        let label = |p: &Pick| match p {
            Pick::Close => tr(lang, "Close", &[]),
            Pick::Stream => tr(lang, "Stream", &[]),
            Pick::Pointer => {
                let mode = match self.state.pointer {
                    Pointer::Automatic => tr(lang, "Automatic", &[]),
                    Pointer::Games => tr(lang, "Games", &[]),
                    Pointer::Desktop => tr(lang, "Desktop", &[]),
                };
                tr(lang, "Pointer: {mode}", &[("mode", &mode)])
            }
            Pick::Controller => tr(lang, "Controller", &[]),
            Pick::Update => tr(lang, "Update to {version}", &[("version", version)]),
            Pick::UpdatePc if self.several() => {
                tr(lang, "Update {host}", &[("host", &self.pc_name(pc))])
            }
            Pick::UpdatePc => tr(lang, "Update this PC", &[]),
            Pick::OtherHost => tr(lang, "Other host", &[]),
            Pick::Pcs => tr(lang, "PCs", &[]),
            Pick::SignOut if self.several() => {
                tr(lang, "Sign out of {host}", &[("host", &self.pc_name(pc))])
            }
            Pick::SignOut => tr(lang, "Sign out", &[]),
            Pick::Quit => tr(lang, "Quit", &[]),
        };
        let picks = menu.picks.iter().enumerate();
        let buttons: Vec<Button> = picks
            .map(|(i, p)| Button::new(label(p)).focused(i == menu.focus))
            .collect();
        f.dialog(&Dialog {
            title: &tr(lang, "Menu", &[]),
            lines: &lines,
            buttons: &buttons,
            whole: true,
            ..Dialog::default()
        });
    }
}
