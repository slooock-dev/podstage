//! The hints of the page or overlay on top: what its hint bar shows, and
//! the only confirm, back, menu and hold the router lets through to it.
//! Each page words its own in its module; a bind left out here is a button
//! that silently does nothing.

use podstage_sdlui::{Bind, Hints, tr};

use super::{App, Overlay, Page};

impl App {
    pub fn hints(&self) -> Hints {
        let lang = self.lang();
        let h = Hints::new(lang);
        let select = tr(lang, "Select", &[]);
        match &self.overlay {
            Some(Overlay::Menu(_)) => {
                return h
                    .on(Bind::Confirm, select)
                    .on(Bind::Back, tr(lang, "Close", &[]))
                    .hidden(Bind::Menu);
            }
            Some(
                Overlay::Pc(_)
                | Overlay::Places(_)
                | Overlay::Choice(_)
                | Overlay::Trust(_)
                | Overlay::Wake(_),
            ) => {
                return h
                    .on(Bind::Confirm, select)
                    .on(Bind::Back, tr(lang, "Cancel", &[]));
            }
            Some(Overlay::Unreachable(_)) => return h.on(Bind::Confirm, select),
            Some(Overlay::Ask(ask)) => return self.ask_hints(ask, h),
            Some(Overlay::Update(prompt)) => return self.update_hints(prompt, h),
            Some(Overlay::HostUpdate(page)) => return self.host_update_hints(page, h),
            None => {}
        }
        match &self.page {
            Page::Missing(_) => h
                .on(Bind::Confirm, tr(lang, "Sign in", &[]))
                .on(Bind::Back, tr(lang, "Quit", &[])),
            Page::Assistant(a) => self.assistant_hints(a, h),
            Page::Host(page) => self.host_hints(page, h),
            // Its one button is Cancel; Back cancels too.
            Page::Access(_) => h
                .on(Bind::Confirm, tr(lang, "Cancel", &[]))
                .hidden(Bind::Back),
            Page::Tiles(page) => self.tiles_hints(page, h),
            Page::Games(page) => self.games_hints(page, h),
            Page::OneGame(page) => self.one_hints(page, h),
            Page::Pcs(page) => self.pcs_hints(page, h),
            Page::Session(page) => self.session_hints(page, h),
            Page::Stream(page) => self.stream_hints(page, h),
            Page::Steam(page) => self.steam_hints(page, h),
        }
    }
}
