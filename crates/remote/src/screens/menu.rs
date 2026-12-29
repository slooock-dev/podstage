//! The menu (F-CLT-07): host, device and version; Close, the update to the
//! host's version when there is one (F-UPD-02), Stream (the stream
//! settings, F-RMT-09), Other host, Sign out, Quit.

use podstage_sdlui::widgets::color;
use podstage_sdlui::{Action, Frame, Id, tr};

use super::update::OWN_VERSION;
use super::{App, Overlay, dialog, step};
use crate::update::{self, Decision};
use podstage_proto::api::API_LEVEL;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pick {
    Close,
    Stream,
    Update,
    OtherHost,
    SignOut,
    Quit,
}

#[derive(Default)]
pub struct Menu {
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
    /// The host's version for the update entry: offered or required, a
    /// postponed one too.
    fn menu_update(&self) -> Option<String> {
        let hello = self.hello.as_ref()?;
        update::menu_version(OWN_VERSION, API_LEVEL, hello, &self.state)
    }

    pub(super) fn open_menu(&mut self) {
        let mut picks = vec![Pick::Close];
        if self.menu_update().is_some() {
            picks.push(Pick::Update);
        }
        picks.extend([Pick::Stream, Pick::OtherHost, Pick::SignOut, Pick::Quit]);
        self.open(Overlay::Menu(Menu { focus: 0, picks }));
    }

    pub(super) fn on_menu(&mut self, a: &Action) {
        let Some(Overlay::Menu(menu)) = &mut self.overlay else {
            return;
        };
        step(&mut menu.focus, menu.picks.len(), a);
        let picked = menu.picks.get(menu.focus).copied();
        match (a, picked) {
            (Action::Back | Action::Menu, _) => self.close_overlay(),
            (Action::Confirm, Some(pick)) => match pick {
                Pick::Close => self.close_overlay(),
                Pick::Stream => self.open_stream(),
                Pick::Update => {
                    let hello = self.hello.as_ref();
                    let required = hello.and_then(|h| {
                        let d = update::decide(OWN_VERSION, API_LEVEL, h, &self.state);
                        (d != Decision::None).then_some(d == Decision::Required)
                    });
                    self.close_overlay();
                    if let Some(required) = required {
                        self.open_update(required);
                    }
                }
                Pick::OtherHost => self.other_host(),
                Pick::SignOut => self.sign_out(),
                Pick::Quit => self.quit = true,
            },
            _ => {}
        }
    }

    pub(super) fn view_menu(&self, menu: &Menu, f: &mut Frame) {
        let lang = self.lang();
        let base = self.state.host.as_str();
        let host = match &self.hello {
            Some(hello) => format!("{} ({base})", hello.host),
            None => base.to_owned(),
        };
        let device = if self.state.device.is_empty() {
            "-"
        } else {
            &self.state.device
        };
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
        let version = self.menu_update().unwrap_or_default();
        let labels: Vec<String> = menu
            .picks
            .iter()
            .map(|p| match p {
                Pick::Close => tr(lang, "Close", &[]),
                Pick::Stream => tr(lang, "Stream", &[]),
                Pick::Update => tr(lang, "Update to {version}", &[("version", &version)]),
                Pick::OtherHost => tr(lang, "Other host", &[]),
                Pick::SignOut => tr(lang, "Sign out", &[]),
                Pick::Quit => tr(lang, "Quit", &[]),
            })
            .collect();
        dialog(
            f,
            &tr(lang, "Menu", &[]),
            &lines,
            &labels,
            menu.focus,
            false,
        );
    }
}
