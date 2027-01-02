//! A host whose certificate this client knows shows another one
//! (F-CLT-12): no request goes there until the person says what it is. The
//! question opens by itself on the page of a single host and on the pages of
//! this one; among several its group offers it, and the page of the PCs. The
//! sign-in page asks it before a code goes out.

use podstage_client::Fingerprint;
use podstage_sdlui::chrome::Dialog;
use podstage_sdlui::widgets::{Button, color};
use podstage_sdlui::{Action, Frame, Id, tr};

use super::pc::Key;
use super::{App, HostRow, Overlay, Page, Unreachable, step};

const CANCEL: usize = 0;
const TRUST: usize = 1;

pub struct Trust {
    pub(super) host: Key,
    /// The certificate asked about: the one shown when the question opened.
    cert: Fingerprint,
    /// The button of the sign-in page that led here, pressed again after
    /// Trust.
    again: Option<HostRow>,
    pub focus: usize,
}

impl Trust {
    pub(super) fn point(&mut self, id: Id) {
        self.focus = id.min(TRUST);
    }
}

/// The line of a host with another certificate.
pub(super) fn changed_line(lang: &str) -> String {
    tr(
        lang,
        "This PC identifies itself differently than before.",
        &[],
    )
}

/// The line of a host without the API over TLS, which had it before.
pub(super) fn plain_line(lang: &str) -> String {
    tr(
        lang,
        "This PC no longer answers over the encrypted connection. If an older podstage was put there, sign in again. Otherwise another device may be answering.",
        &[],
    )
}

impl App {
    /// Opens the question about host `key`, if it shows another certificate.
    pub(super) fn ask_trust(&mut self, key: Key, again: Option<HostRow>) {
        let Some(pc) = self.pc_mut(key) else { return };
        let Some(cert) = pc.changed else { return };
        pc.asked = Some(cert);
        self.open(Overlay::Trust(Trust {
            host: key,
            cert,
            again,
            focus: CANCEL,
        }));
    }

    pub(super) fn on_trust(&mut self, a: &Action) {
        let Some(Overlay::Trust(question)) = &mut self.overlay else {
            return;
        };
        step(&mut question.focus, TRUST + 1, a);
        let (host, cert, again) = (question.host, question.cert, question.again);
        match (a, question.focus) {
            (Action::Confirm, TRUST) => self.trust(host, cert, again),
            (Action::Confirm | Action::Back, _) => self.distrust(host),
            _ => {}
        }
    }

    /// Host `key` is the one that shows `cert` from now on. Its token goes
    /// there with the next call; what waits for the old one stays refused.
    fn trust(&mut self, key: Key, cert: Fingerprint, again: Option<HostRow>) {
        let Some(base) = self.pc(key).map(|pc| pc.base.clone()) else {
            return self.close_overlay();
        };
        self.state.pin(&base, cert);
        self.save();
        let key = self.renew(key);
        self.close_overlay();
        match (again, &self.page) {
            (Some(row), _) => self.press_row(row),
            (None, Page::Pcs(_)) => self.ask_hello(key),
            (None, _) => self.show_tiles(),
        }
    }

    /// The old certificate stays, and the page of this host waits as for one
    /// that does not answer.
    fn distrust(&mut self, key: Key) {
        self.close_overlay();
        let of_host = matches!(
            self.page,
            Page::Tiles(_) | Page::Session(_) | Page::Stream(_)
        );
        if of_host && (!self.several() || self.is_on(key)) {
            self.open(Overlay::Unreachable(Unreachable::new(self.now_ms, false)));
        }
    }

    pub(super) fn view_trust(&self, question: &Trust, f: &mut Frame) {
        let lang = self.lang();
        let Some(pc) = self.pc(question.host) else {
            return;
        };
        let text = tr(
            lang,
            "This is expected when podstage was set up anew there. Otherwise another device answers at {address}.",
            &[("address", pc.address())],
        );
        let labels = [tr(lang, "Cancel", &[]), tr(lang, "Trust it", &[])];
        let title = tr(
            lang,
            "This PC identifies itself differently than before",
            &[],
        );
        let lines = [(text, color::TEXT)];
        let buttons = labels.into_iter().enumerate();
        let buttons: Vec<Button> = buttons
            .map(|(i, label)| Button::new(label).focused(i == question.focus))
            .collect();
        // A dialog's title does not wrap: this one is cut at the usual width.
        f.dialog(&Dialog {
            title: &title,
            lines: &lines,
            buttons: &buttons,
            wide: true,
            ..Dialog::default()
        });
    }
}
