//! The picture: the top overlay, else the home screen; and the art copies.

use super::*;
use crate::art;

impl Launcher {
    pub(super) fn image(&self, g: &Game, slots: &[&str]) -> Option<Image> {
        let rel = games::art_of(g, slots)?;
        let size = if slots == HERO_ART {
            art::HERO
        } else {
            art::TILE
        };
        self.images.borrow_mut().get(&self.flow.home, rel, size)
    }

    pub(super) fn tile(&self, id: &GameId) -> Tile {
        let g = self.flow.lib.game(id);
        Tile {
            name: g.map(|g| g.name.clone()).unwrap_or_default(),
            image: g.and_then(|g| self.image(g, TILE_ART)),
            mark: self.seen.get(id).map_or(Mark::None, |s| s.mark),
        }
    }

    /// The binds of what is on top, for the hint bar and the router: the
    /// home screen's, or those of the top panel.
    pub fn hints(&self) -> Hints {
        let lang = self.lang();
        let h = Hints::new(lang);
        let Some(panel) = self.overlays.last() else {
            let h = if self.rows.focused().is_some() {
                h.on(Bind::Confirm, tr(lang, "Play", &[]))
                    .on(Bind::Hold, tr(lang, "Details", &[]))
            } else {
                h
            };
            let h = h.on(Bind::Menu, tr(lang, "Menu", &[]));
            return if self.note.is_empty() {
                // Whether the device has one of its own, only the client
                // knows.
                let hint = if self.flow.lib.guide_hold_ms == 0 {
                    tr(lang, "Steam button: end game", &[])
                } else {
                    tr(lang, "Steam button or hold Select: end game", &[])
                };
                h.note(hint)
            } else {
                h.alert(self.note.clone())
            };
        };
        let with_buttons = !panel.buttons.is_empty();
        let h = if with_buttons {
            h.on(Bind::Confirm, tr(lang, "Select", &[]))
        } else {
            h
        };
        let h = match panel.kind {
            Kind::Busy => h,
            Kind::Running if with_buttons => h.on(Bind::Back, tr(lang, "Back to the game", &[])),
            Kind::Starting if with_buttons => h.on(Bind::Back, tr(lang, "Show podstage", &[])),
            Kind::Running | Kind::Starting => h,
            _ => h.on(Bind::Back, tr(lang, "Close", &[])),
        };
        let h = match panel.kind {
            Kind::Menu => h.hidden(Bind::Menu),
            Kind::Running if with_buttons => h.on(Bind::Menu, tr(lang, "Menu", &[])),
            _ => h,
        };
        match (&panel.hold, panel.kind) {
            // Details opened on the hold; the hold closes it again.
            (_, Kind::Details) => h.hidden(Bind::Hold),
            (Some((label, _)), _) => h.on(Bind::Hold, label.clone()),
            (None, _) => h,
        }
    }

    /// The home screen; the top panel over it on the scrim; the hint bar.
    pub fn view(&self, f: &mut Frame) {
        self.view_home(f);
        if let Some(panel) = self.overlays.last() {
            f.scrim();
            panel.view(f);
        }
        f.hint_bar(&self.hints());
    }

    fn view_home(&self, f: &mut Frame) {
        let lang = self.lang();
        let lib = &self.flow.lib;
        let focused = self.rows.focused().and_then(|id| lib.game(id));
        let caption = focused.map(|g| {
            let played = self
                .played
                .get(g.id.as_str())
                .map(|s| games::played_text(lang, s, SystemTime::now()))
                .unwrap_or_default();
            let save = games::save_text(lang, self.save_of(&g.id), &g.name);
            let info = [g.runs_with.clone(), played, save]
                .into_iter()
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" · ");
            let status = match self.seen.get(&g.id).map_or(Mark::None, |s| s.mark) {
                Mark::Running => (tr(lang, "Running", &[]), color::SUCCESS),
                Mark::Elsewhere => (tr(lang, "Running elsewhere", &[]), color::SECONDARY),
                Mark::Conflict => (
                    tr(lang, "Save conflict: resolve it in the menu.", &[]),
                    color::DANGER,
                ),
                Mark::Off => {
                    let why = games::reason_text(lang, g);
                    (
                        tr(lang, "Cannot start: {reason}", &[("reason", &why)]),
                        color::DANGER,
                    )
                }
                Mark::None => (String::new(), color::SECONDARY),
            };
            (g.name.clone(), info, status)
        });
        home::draw(
            f,
            &home::View {
                lang,
                sandbox: &lib.sandbox,
                rows: &self.rows,
                tile: &|id| self.tile(id),
                caption,
                hero: focused.and_then(|g| self.image(g, HERO_ART)),
            },
        );
    }
}
