//! What the pad, the keyboard and the pointer do.

use super::*;

impl Launcher {
    /// What a button, or the hold, does.
    pub fn choose(&mut self, choice: Choice) {
        let lang = self.lang().to_owned();
        match choice {
            Choice::Back => self.back_to_game(),
            Choice::ShowPodstage => {
                self.close_all();
                self.update_marks();
            }
            Choice::EndGame => {
                if self.ending.is_none() {
                    self.end_game(Ending::Game);
                }
            }
            Choice::OpenMenu => self.open_menu(),
            Choice::Close | Choice::Cancel => self.close(),
            Choice::Conflicts => {
                let panel = menu::conflicts(&lang, &self.conflicts());
                self.open(panel);
            }
            Choice::Volume => {}
            Choice::About => self.open(menu::about(&lang, &self.flow.lib.sandbox)),
            Choice::EndSession => self.open(menu::end_session_question(&lang)),
            Choice::ConfirmEndSession => self.confirm_end_session(),
            Choice::Pick(id) => {
                if let Some(g) = self.flow.lib.game(&id) {
                    let panel = menu::resolve_question(&lang, g, &self.flow.lib.sandbox);
                    self.open(panel);
                }
            }
            Choice::Keep(id, side) => self.keep(id, side),
        }
    }

    pub(super) fn open_menu(&mut self) {
        if self.top().is_some_and(|p| p.kind == Kind::Menu) {
            return;
        }
        let conflicts = !self.conflicts().is_empty();
        self.open(menu::menu(self.lang(), conflicts, self.volume));
    }

    pub(super) fn step_volume(&mut self, delta: i32) {
        let Some(new) = volume::step(self.flow.runner.as_ref(), self.volume, delta) else {
            return;
        };
        self.volume = new;
        let label = menu::volume_label(&self.flow.lang, new);
        if let Some(panel) = self.overlays.last_mut() {
            for (text, choice) in &mut panel.buttons {
                if *choice == Choice::Volume {
                    text.clone_from(&label);
                }
            }
        }
        self.dirty = true;
    }

    pub(super) fn details(&mut self) {
        self.update_marks();
        let Some(g) = self.rows.focused().and_then(|id| self.flow.lib.game(id)) else {
            return;
        };
        let facts = Facts {
            art: self.image(g, TILE_ART),
            save: self.save_of(&g.id),
            elsewhere: self.flow.elsewhere(g),
            failure: self.failures.get(&g.id).map_or(&[], Vec::as_slice),
        };
        let panel = details::details(self.lang(), g, facts);
        self.open(panel);
    }

    /// One action, through the same gate as the router's: a bound action
    /// the hint bar does not list is dropped, so a test that drives the
    /// launcher here meets the bar a player meets.
    pub fn on(&mut self, action: Action) {
        if !self.hints().allows(&action) {
            return;
        }
        self.dirty = true;
        if std::mem::take(&mut self.missed) && action == Action::Confirm {
            return;
        }
        let Some(panel) = self.overlays.last_mut() else {
            match action {
                Action::Move(dir) => {
                    self.rows.go(dir);
                }
                Action::Confirm => {
                    if let Some(id) = self.rows.focused().cloned() {
                        self.play(&id);
                    }
                }
                Action::Hold(Button::Y) => self.details(),
                Action::Menu => self.open_menu(),
                Action::Back
                | Action::Press(_)
                | Action::Extra
                | Action::Jump(_)
                | Action::Text(_) => {}
            }
            return;
        };
        match action {
            Action::Move(Dir::Left) if panel.focused() == Some(&Choice::Volume) => {
                self.step_volume(-volume::STEP);
            }
            Action::Move(Dir::Right) if panel.focused() == Some(&Choice::Volume) => {
                self.step_volume(volume::STEP);
            }
            Action::Move(dir) => {
                panel.go(dir);
            }
            Action::Confirm => {
                if let Some(choice) = panel.focused().cloned() {
                    self.choose(choice);
                }
            }
            Action::Back => match panel.kind {
                Kind::Busy => {}
                Kind::Running => {
                    if !panel.buttons.is_empty() {
                        self.back_to_game();
                    }
                }
                Kind::Starting => {
                    if !panel.buttons.is_empty() {
                        self.choose(Choice::ShowPodstage);
                    }
                }
                _ => self.close(),
            },
            Action::Menu => match panel.kind {
                Kind::Menu => self.close(),
                Kind::Running if !panel.buttons.is_empty() => self.open_menu(),
                _ => {}
            },
            Action::Hold(Button::Y) => {
                if panel.kind == Kind::Details {
                    self.close();
                } else if let Some((_, choice)) = panel.hold.clone() {
                    self.choose(choice);
                }
            }
            Action::Press(_) | Action::Extra | Action::Jump(_) | Action::Text(_) => {}
        }
    }

    /// The pointer is on widget `id`.
    pub fn point(&mut self, id: usize) {
        self.missed = match self.overlays.last_mut() {
            Some(panel) => {
                let at = id
                    .checked_sub(FIRST_ID)
                    .filter(|&at| at < panel.buttons.len());
                panel.focus = at.unwrap_or(panel.focus);
                at.is_none()
            }
            None => !self.rows.point(id),
        };
        self.dirty = true;
    }
}
