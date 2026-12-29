//! End game and End session, and the requests the service answers.

use super::*;

/// What End game is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Ending {
    Game,
    Session,
}

pub(super) struct Waiting {
    request: RequestFile,
    since: u64,
}

/// Longer than the service's final save reconcile of a stop.
const ANSWER_WAIT_MS: u64 = 90_000;

impl Launcher {
    /// Ends the game off this thread (it waits for the save post).
    pub(super) fn end_game(&mut self, why: Ending) {
        let Some(run) = &self.flow.run else {
            return;
        };
        let (procs, home, id, proc, times) = (
            self.flow.procs.clone(),
            self.flow.home.clone(),
            run.id.clone(),
            run.proc.clone(),
            self.flow.times,
        );
        let (tx, rx) = channel();
        let spawned = thread::Builder::new().name("end".into()).spawn(move || {
            let _ = tx.send(procs::end(procs.as_ref(), &home, &id, &proc, times));
        });
        if let Err(e) = spawned {
            log::warn!("cannot end the game: {e}");
            // The Busy panel takes no key: the stop goes out anyway.
            if why == Ending::Session {
                self.send(RequestOp::Stop, None, None);
            }
            return;
        }
        self.ending = Some((why, rx));
        if why == Ending::Game {
            let name = self.run_name();
            let lang = self.lang().to_owned();
            for p in &mut self.overlays {
                if matches!(p.kind, Kind::Running | Kind::Starting) {
                    *p = overlay::ending(&lang, p.kind, &name);
                }
            }
            self.changed();
        }
    }

    pub(super) fn confirm_end_session(&mut self) {
        self.close_all();
        if self.flow.lib.started == 0 {
            self.cannot_end();
            return;
        }
        self.open(Panel::new(
            Kind::Busy,
            tr(self.lang(), "Ending the session …", &[]),
        ));
        if self.flow.run.is_some() {
            self.end_game(Ending::Session);
        } else {
            self.send(RequestOp::Stop, None, None);
        }
    }

    pub(super) fn cannot_end(&mut self) {
        self.note = tr(
            self.lang(),
            "The session could not be ended from here. Stop it on the host.",
            &[],
        );
        self.dirty = true;
    }

    pub(super) fn keep(&mut self, id: GameId, side: Side) {
        self.close_all();
        if self.flow.lib.started == 0 {
            self.note = tr(
                self.lang(),
                "The request got no answer. Try it on the host.",
                &[],
            );
            return;
        }
        self.open(Panel::new(Kind::Busy, tr(self.lang(), "Resolving …", &[])));
        self.send(RequestOp::Resolve, Some(id), Some(side));
    }

    pub(super) fn send(&mut self, op: RequestOp, game: Option<GameId>, keep: Option<Side>) {
        let request = RequestFile {
            op,
            started: self.flow.lib.started,
            game,
            keep,
        };
        match requests::send(&self.flow.home, &request) {
            Ok(()) => {
                self.waiting = Some(Waiting {
                    request,
                    since: self.now,
                });
            }
            Err(e) => {
                log::warn!("cannot write request.json: {e}");
                self.close_all();
                self.note = e.to_string();
                self.dirty = true;
            }
        }
    }

    pub(super) fn tick_ending(&mut self) {
        let Some((why, rx)) = &self.ending else {
            return;
        };
        let why = *why;
        let Ok(ok) = rx.try_recv() else {
            return;
        };
        self.ending = None;
        match why {
            Ending::Session => self.send(RequestOp::Stop, None, None),
            Ending::Game if !ok && self.flow.run.is_some() => {
                let line = tr(
                    self.lang(),
                    "Could not end {name}.",
                    &[("name", &self.run_name())],
                );
                let name = self.run_name();
                let lang = self.lang().to_owned();
                for p in &mut self.overlays {
                    match p.kind {
                        Kind::Running => *p = overlay::running(&lang, &name),
                        Kind::Starting => *p = overlay::starting(&lang, &name, true),
                        _ => continue,
                    }
                    p.lines.push((line.clone(), color::DANGER));
                }
                self.note = line;
                self.changed();
            }
            Ending::Game => {}
        }
    }

    pub(super) fn tick_answer(&mut self) {
        let Some(waiting) = &self.waiting else {
            return;
        };
        let stop = waiting.request.op == RequestOp::Stop;
        if self.now.saturating_sub(waiting.since) >= ANSWER_WAIT_MS {
            // A service that comes back later must not act on it.
            requests::cancel(&self.flow.home);
            self.waiting = None;
            self.close_all();
            self.grab = false;
            if stop {
                self.cannot_end();
            } else {
                self.note = tr(
                    self.lang(),
                    "The request got no answer. Try it on the host.",
                    &[],
                );
            }
            return;
        }
        let Some(answer) = requests::take_answer(&self.flow.home, &waiting.request) else {
            return;
        };
        if answer.ok && stop {
            // The container ends; alive after the wait, the stop did not
            // happen.
            return;
        }
        self.waiting = None;
        self.close_all();
        if answer.ok {
            self.update_marks();
            return;
        }
        self.open_menu();
        if let Some(menu) = self.overlays.last_mut() {
            menu.lines.push((answer.detail, color::DANGER));
        }
    }
}
