//! What the assistant's threads answer: the outcome of each step.

use podstage_sdlui::tr;

use super::{Button, Finish, SetupEvent};
use crate::screens::App;
use crate::setup::{self, PlaceError, Shortcut, ShortcutError};
use crate::shortcut;
use crate::steaminput::Layout;

impl App {
    pub(crate) fn setup_event(&mut self, event: SetupEvent) {
        let lang = self.lang().to_owned();
        let data = self.env.dirs.data.display().to_string();
        let retry = vec![Button::Retry, Button::Skip, Button::Quit];
        match event {
            SetupEvent::Placed(Ok(placed)) => {
                let line = if placed.menu_entry.is_some() {
                    tr(
                        &lang,
                        "Client placed in {dir}, with a menu entry",
                        &[("dir", &data)],
                    )
                } else {
                    tr(&lang, "Client placed in {dir}", &[("dir", &data)])
                };
                self.step_done(line);
            }
            SetupEvent::Placed(Err(e)) => {
                let text = match e {
                    PlaceError::NotAppImage => tr(
                        &lang,
                        "Not started from an AppImage: nothing to place.",
                        &[],
                    ),
                    PlaceError::Io(error) => tr(
                        &lang,
                        "The client could not be placed: {error}",
                        &[("error", &error)],
                    ),
                };
                self.assistant_set(text, true, retry);
            }
            SetupEvent::Shortcut(result, was_running) => self.shortcut_done(result, was_running),
        }
    }

    fn shortcut_done(&mut self, result: Result<Shortcut, ShortcutError>, was_running: bool) {
        let lang = self.lang().to_owned();
        let again = vec![Button::Create, Button::Skip, Button::Quit];
        let shortcut = match result {
            Err(ShortcutError::SteamFlatpak) => {
                if let Some(a) = self.assistant() {
                    a.finish = Finish::Skipped;
                }
                let line = tr(
                    &lang,
                    "Steam shortcut skipped: Steam runs as a flatpak",
                    &[],
                );
                return self.step_done(line);
            }
            Err(ShortcutError::SteamRunning(detail)) => {
                log::warn!("{detail}");
                let text = tr(
                    &lang,
                    "Steam did not close within a minute. Close it and try again.",
                    &[],
                );
                return self.assistant_set(text, true, again);
            }
            Ok(Shortcut::Declined) => {
                let text = tr(&lang, "Steam is running. Close it and try again.", &[]);
                return self.assistant_set(text, true, again);
            }
            Ok(Shortcut::Fallback(out)) => {
                log::info!("{}: {out}", setup::ADD_TOOL);
                if let Some(a) = self.assistant() {
                    a.finish = Finish::Fallback;
                }
                let line = tr(
                    &lang,
                    "Steam shortcut added through Steam, without artwork",
                    &[],
                );
                return self.step_done(line);
            }
            Ok(shortcut) => shortcut,
        };
        let Shortcut::Written { shortcuts, layouts } = shortcut else {
            return;
        };
        if let Some(a) = self.assistant() {
            a.steam_closed |= was_running;
        }
        let mut problems = Vec::new();
        for (account, result) in &shortcuts {
            if let Err(e) = result {
                log::warn!("{e}");
                let id = account
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or_default();
                problems.push(tr(
                    &lang,
                    "Steam account {account}: shortcuts.vdf left untouched.",
                    &[("account", id)],
                ));
            }
        }
        let hint = tr(
            &lang,
            "Steam Input: set {name}'s right trackpad to As mouse.",
            &[("name", shortcut::NAME)],
        );
        for (path, layout) in &layouts {
            match layout {
                Ok(Layout::Kept) | Err(_) => {
                    if let Err(e) = layout {
                        log::warn!("{}: {e}", path.display());
                    }
                    if !problems.contains(&hint) {
                        problems.push(hint.clone());
                    }
                }
                Ok(_) => {}
            }
        }
        if !shortcuts.iter().any(|(_, r)| r.is_ok()) {
            let text = if shortcuts.is_empty() {
                tr(
                    &lang,
                    "No Steam account found. Sign in to Steam once, then try again.",
                    &[],
                )
            } else {
                tr(&lang, "The shortcut was not written.", &[])
            };
            self.assistant_set(text, true, again);
            if let Some(a) = self.assistant() {
                a.detail = problems;
                if a.steam_closed {
                    a.buttons.insert(1, Button::StartSteam);
                }
            }
            return;
        }
        if let Some(a) = self.assistant() {
            a.finish = Finish::Shortcut;
        }
        self.step_done(tr(&lang, "Steam shortcut created", &[]));
        if let Some(a) = self.assistant() {
            a.detail = problems;
        }
    }
}
