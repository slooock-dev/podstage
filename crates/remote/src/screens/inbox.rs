//! What reaches the screens beside input: the answers of the threads, the
//! polls of the host and the countdown of the unreachable overlay.

use podstage_client::ClientError;
use podstage_core::i18n::code_sentence;
use podstage_proto::api::{PreviewQuery, State, limits};
use podstage_proto::{Code, Sid};
use podstage_sdlui::widgets::Image;

use super::{App, Msg, Overlay, Page, session, unreachable};
use crate::flow::{self, Status};

/// A refused change in words. A device lowered since the last state meets
/// its own sentence; the next state takes the button away.
fn refused(lang: &str, e: &ClientError) -> String {
    match e {
        ClientError::Api(e) if e.code == Code::ManageOnly => {
            code_sentence(lang, e.code).unwrap_or_else(|| e.detail.clone())
        }
        _ => e.to_string(),
    }
}

impl App {
    /// Reads the answers, polls the host and runs the timers. True when the
    /// picture changed.
    pub fn tick(&mut self, now_ms: u64) -> bool {
        self.now_ms = now_ms;
        let mut changed = false;
        while let Ok((epoch, msg)) = self.rx.try_recv() {
            if epoch == self.epoch {
                self.receive(msg);
                changed = true;
            }
        }
        if let Some(Overlay::Unreachable(u)) = &mut self.overlay {
            match u.tick(now_ms) {
                unreachable::Step::Retry => {
                    self.ask_retry();
                    changed = true;
                }
                unreachable::Step::Counted => changed = true,
                unreachable::Step::Waiting => {}
            }
        }
        self.poll(now_ms);
        changed
    }

    fn poll(&mut self, now: u64) {
        // The Stream screen's bitrate figure follows a running stream.
        let on_host = matches!(
            self.page,
            Page::Tiles(_) | Page::Session(_) | Page::Stream(_)
        );
        if !on_host || matches!(self.overlay, Some(Overlay::Unreachable(_))) || self.streaming() {
            return;
        }
        let Some(client) = self.client() else { return };
        let due =
            |last: Option<u64>, every: u64| last.is_none_or(|at| now.saturating_sub(at) >= every);
        if !self.polling && due(self.polled_ms, limits::POLL_STATE_MS) {
            self.polling = true;
            self.polled_ms = Some(now);
            let client = client.clone();
            self.call(move || Msg::State(client.play_state()));
        }
        // Without a state no sandbox is known to run: no stamp, so the first
        // state is followed by its previews at once.
        if self.host_state.is_some() && due(self.preview_polled_ms, limits::POLL_PREVIEW_MS) {
            // A page change clears the stamp: the new page asks at once.
            self.preview_polled_ms = Some(now);
            for sid in self.preview_wanted() {
                let client = client.clone();
                self.call(move || {
                    let query = PreviewQuery {
                        sandbox: sid.clone(),
                    };
                    Msg::Preview(sid, client.play_preview(&query))
                });
            }
        }
    }

    /// The sandboxes whose preview the page shows: the session page's while
    /// it runs, every running tile's. Each is asked no more often than
    /// [`limits::POLL_PREVIEW_MS`].
    fn preview_wanted(&self) -> Vec<Sid> {
        let Some(state) = &self.host_state else {
            return Vec::new();
        };
        match &self.page {
            Page::Session(page) if flow::runs(state, &page.sandbox) => vec![page.sandbox.clone()],
            Page::Tiles(tiles) if tiles.entry.is_none() => self
                .shown()
                .into_iter()
                .map(|s| s.name)
                .filter(|sid| flow::runs(state, sid))
                .collect(),
            _ => Vec::new(),
        }
    }

    /// A picture is the last frame of a running session: the state that
    /// ends the session takes it from the tile and the session page, which
    /// would otherwise go on showing the session as running.
    fn drop_ended_pictures(&mut self, state: &State) {
        self.previews.retain(|sid, _| flow::runs(state, sid));
        if let Page::Session(page) = &mut self.page
            && !flow::runs(state, &page.sandbox)
        {
            page.preview = None;
        }
    }

    /// What this client's last stream or try left on a sandbox does not
    /// outlive its session: no "Continue playing" or old line on one
    /// another surface starts. The lines about the running stream end with
    /// it.
    fn drop_ended_flows(&mut self, state: &State) {
        let busy = self.flow.as_ref().map(|f| f.sandbox().clone());
        for (sid, local) in &mut self.local {
            if busy.as_ref() == Some(sid) {
                // The flow's own start and stream change the session: its
                // line is left alone. A session neither running nor starting
                // in the last state the flow saw ended under it, so the first
                // state after the flow that shows it running is another
                // start. Silent if dropped: the line of the end stays on a
                // session started elsewhere.
                local.gone = !flow::runs(state, sid) && !session::starting(state, sid);
                continue;
            }
            if !flow::runs(state, sid) {
                let returned = std::mem::take(&mut local.returned);
                if returned || local.status == Some(Status::ResumeRefused) {
                    local.status = None;
                }
                // The line of an end or a failure stays until the session
                // runs again.
                local.gone = local.status.is_some();
            } else if std::mem::take(&mut local.gone) {
                local.status = None;
                local.failed = false;
            }
        }
    }

    pub(crate) fn ask_retry(&mut self) {
        if let Some(client) = self.client() {
            self.call(move || Msg::Hello(client.open_hello()));
        }
    }

    fn receive(&mut self, msg: Msg) {
        match msg {
            Msg::Hello(Ok(hello)) => {
                self.hello = Some(hello);
                self.confirm_update();
                if matches!(self.overlay, Some(Overlay::Unreachable(_))) {
                    self.close_overlay();
                    self.polled_ms = None;
                }
                self.check_version();
            }
            Msg::Hello(Err(e)) => {
                // Any answer, a refusal or none: the client came up.
                self.confirm_update();
                if !self.failed(&e) {
                    self.note(e.to_string());
                }
            }
            Msg::State(Ok(state)) => {
                self.polling = false;
                self.drop_ended_pictures(&state);
                self.drop_ended_flows(&state);
                let managed = self.manages();
                if let Page::Tiles(tiles) = &mut self.page {
                    let selected = tiles.selected();
                    self.host_state = Some(state);
                    let (shown, manages) = (self.shown(), self.manages());
                    if let Page::Tiles(tiles) = &mut self.page {
                        tiles.select(selected.as_ref(), &shown, manages);
                    }
                } else {
                    self.host_state = Some(state);
                }
                // Buttons came or went: a press on the old ones is dropped.
                if managed != self.manages() {
                    self.generation += 1;
                }
            }
            Msg::State(Err(e)) => {
                self.polling = false;
                if !self.failed(&e) {
                    self.note(e.to_string());
                }
            }
            Msg::Preview(sid, result) => {
                // A failed fetch keeps the last picture. One answered after
                // the state that ended its session is dropped.
                let runs = self
                    .host_state
                    .as_ref()
                    .is_some_and(|s| flow::runs(s, &sid));
                let image = result.ok().and_then(|png| Image::from_png(&png).ok());
                let Some(image) = image else { return };
                self.preview_pictures += 1;
                if !runs {
                    return;
                }
                self.previews.insert(sid.clone(), image.clone());
                if let Page::Session(page) = &mut self.page
                    && page.sandbox == sid
                {
                    page.preview = Some(image);
                }
            }
            Msg::Hosts(found) => {
                if let Page::Host(page) = &mut self.page {
                    page.set_hosts(found);
                }
            }
            Msg::Probe(address, result) => {
                if let Page::Host(page) = &mut self.page {
                    page.probed(&address, result.ok().as_ref());
                }
            }
            Msg::SignedIn(result) => self.sign_in_answered(result),
            Msg::Access(event) => self.access_event(event),
            Msg::Flow(id, event) => self.flow_event(id, event),
            Msg::Stopped(sid, result) => self.stopped(&sid, result),
            Msg::Patched(sid, result) => {
                if let Err(e) = result
                    && !self.failed(&e)
                {
                    self.set_status(&sid, Status::Refused(refused(self.lang(), &e)));
                }
                self.polled_ms = None;
            }
            Msg::Created(Ok(sid)) => {
                self.polled_ms = None;
                if let Page::Tiles(tiles) = &mut self.page {
                    tiles.entry = None;
                    tiles.note = String::new();
                    self.generation += 1;
                }
                log::info!("sandbox {sid} created");
            }
            Msg::Created(Err(e)) => {
                if !self.failed(&e) {
                    self.note(refused(self.lang(), &e));
                }
                self.polled_ms = None;
            }
            Msg::Setup(event) => self.setup_event(event),
            Msg::Update(event) => self.update_event(event),
            Msg::Decoders(codecs) => {
                if let Page::Stream(page) = &mut self.page {
                    page.decoders = Some(codecs);
                }
            }
        }
    }
}
