//! What reaches the screens beside input: the answers of the threads, the
//! polls of the hosts and the countdown of the unreachable overlay.

use podstage_client::{Client, ClientError};
use podstage_proto::Sid;
use podstage_proto::api::{PreviewQuery, State, limits};
use podstage_sdlui::widgets::Image;

use super::pc::{Key, refused};
use super::{App, Msg, Overlay, Page, unreachable};
use crate::flow::{self, Status};

/// How often a host among several is asked that did not answer or speaks
/// another API: as seldom as the overlay of a single one tries in the end.
const SILENT_MS: u64 = 8000;

/// The state of `client`'s host. Its offers and the address that wakes it
/// count only where the request went out with the host's certificate known:
/// anybody can answer over http, also after the certificate came.
pub(super) fn asked_state(client: &Client) -> Msg {
    let pinned = client.pinned().is_some();
    let mut state = client.play_state();
    if let Ok(state) = &mut state
        && !pinned
    {
        (state.offers, state.wake) = (None, None);
    }
    Msg::State(state)
}

impl App {
    /// Reads the answers, polls the hosts and runs the timers. True when the
    /// picture changed.
    pub fn tick(&mut self, now_ms: u64) -> bool {
        self.now_ms = now_ms;
        let mut changed = false;
        while let Ok((tag, msg)) = self.rx.try_recv() {
            // Of a host that was removed or signed in anew, or of a page
            // before that: dropped.
            if tag == self.epoch || self.pc(tag).is_some() {
                self.receive(tag, msg);
                changed = true;
            }
        }
        if let Some(Overlay::Unreachable(u)) = &mut self.overlay {
            match u.tick(now_ms) {
                unreachable::Step::Retry => {
                    self.ask_hello(self.host().key);
                    changed = true;
                }
                unreachable::Step::Counted => changed = true,
                unreachable::Step::Waiting => {}
            }
        }
        changed |= self.tick_wake();
        changed |= self.tick_steam(now_ms);
        changed |= self.offers_tick();
        changed |= self.play_waiting();
        self.poll(now_ms);
        changed
    }

    fn poll(&mut self, now: u64) {
        // The Stream screen's bitrate figure follows a running stream.
        let on_host = matches!(
            self.page,
            Page::Tiles(_) | Page::Games(_) | Page::OneGame(_) | Page::Session(_) | Page::Stream(_)
        );
        let waits = matches!(
            self.overlay,
            Some(
                Overlay::Unreachable(_)
                    | Overlay::Trust(_)
                    | Overlay::Wake(_)
                    | Overlay::HostUpdate(_)
            )
        );
        if !on_host || waits || self.streaming() {
            return;
        }
        // The start page and the games show every host, the other pages one.
        let every = matches!(
            self.page,
            Page::Tiles(_) | Page::Games(_) | Page::OneGame(_)
        );
        let hosts: Vec<Key> = if every {
            self.pcs.iter().map(|pc| pc.key).collect()
        } else {
            vec![self.host().key]
        };
        for host in hosts {
            self.poll_host(host, now);
            self.poll_library(host, now);
        }
    }

    fn poll_host(&mut self, host: Key, now: u64) {
        let several = self.several();
        let wanted = self.preview_wanted(host);
        let Some(pc) = self.pc_mut(host) else { return };
        let Some(client) = pc.client.clone() else {
            return;
        };
        let due =
            |last: Option<u64>, every: u64| last.is_none_or(|at| now.saturating_sub(at) >= every);
        // Its state is not this client's to read; its hello says when it was
        // updated.
        if several && !pc.fits() {
            if due(pc.polled_ms, SILENT_MS) {
                pc.polled_ms = Some(now);
                self.ask_hello(host);
            }
            return;
        }
        let every = if several && pc.silent {
            SILENT_MS
        } else {
            limits::POLL_STATE_MS
        };
        let state = !pc.polling && due(pc.polled_ms, every);
        if state {
            pc.polling = true;
            pc.polled_ms = Some(now);
        }
        // Without a state no sandbox is known to run: no stamp, so the first
        // state is followed by its previews at once. A page change clears
        // the stamp: the new page asks at once.
        let previews = pc.state.is_some() && due(pc.preview_polled_ms, limits::POLL_PREVIEW_MS);
        if previews {
            pc.preview_polled_ms = Some(now);
        }
        if state {
            let client = client.clone();
            self.ask(host, move || asked_state(&client));
        }
        for sid in wanted.into_iter().filter(|_| previews) {
            let client = client.clone();
            self.ask(host, move || {
                let query = PreviewQuery {
                    sandbox: sid.clone(),
                };
                Msg::Preview(sid, client.play_preview(&query))
            });
        }
    }

    /// Host `host` is asked for its state with the next tick.
    pub(super) fn poll_soon(&mut self, host: Key) {
        if let Some(pc) = self.pc_mut(host) {
            pc.polled_ms = None;
        }
    }

    /// The sandboxes of `host` whose preview the page shows: the session
    /// page's while it runs, every running tile's. Each is asked no more
    /// often than [`limits::POLL_PREVIEW_MS`].
    fn preview_wanted(&self, host: Key) -> Vec<Sid> {
        let Some(pc) = self.pc(host) else {
            return Vec::new();
        };
        match &self.page {
            Page::Session(page) if pc.runs(&page.sandbox) => vec![page.sandbox.clone()],
            Page::Tiles(tiles) if tiles.entry.is_none() && self.lists(pc) => pc
                .shown()
                .into_iter()
                .map(|s| s.name)
                .filter(|sid| pc.runs(sid))
                .collect(),
            _ => Vec::new(),
        }
    }

    /// A state of `host`. Its running sessions keep their pictures: the
    /// state that ends one takes the picture from the tile and the session
    /// page, which would otherwise go on showing the session as running.
    fn stated(&mut self, host: Key, mut state: State) {
        let offers = state.offers.take().unwrap_or_default();
        let wake = state.wake.take();
        let busy = self.busy_on(host).cloned();
        let several = self.several();
        let Some(pc) = self.pc_mut(host) else { return };
        let (managed, back) = (pc.manages(), pc.answered());
        pc.polling = false;
        pc.note.clear();
        pc.previews.retain(|sid, _| flow::runs(&state, sid));
        pc.drop_ended_flows(&state, busy.as_ref());
        pc.shelf.follow(pc.state.as_ref(), &state);
        pc.state = Some(state);
        let changed = pc.manages() != managed;
        let base = pc.base.clone();
        if self.state.set_wake(&base, wake) {
            self.save();
        }
        if let Some(pc) = self.pcs.iter().find(|pc| pc.key == host)
            && let Page::Session(page) = &mut self.page
            && page.host == host
            && !pc.runs(&page.sandbox)
        {
            page.preview = None;
        }
        self.list_all();
        // Buttons came or went: a press on the old ones is dropped.
        if changed {
            self.generation += 1;
        }
        // It may have been updated or renamed meanwhile.
        if several && back {
            self.ask_hello(host);
        }
        self.offered(host, offers);
    }

    fn preview(&mut self, host: Key, sid: Sid, result: Result<Vec<u8>, ClientError>) {
        // A failed fetch keeps the last picture. One answered after the
        // state that ended its session is dropped.
        let image = result.ok().and_then(|png| Image::from_png(&png).ok());
        let Some(image) = image else { return };
        self.preview_pictures += 1;
        let Some(pc) = self.pc_mut(host).filter(|pc| pc.runs(&sid)) else {
            return;
        };
        pc.previews.insert(sid.clone(), image.clone());
        if let Page::Session(page) = &mut self.page
            && (page.host, &page.sandbox) == (host, &sid)
        {
            page.preview = Some(image);
        }
    }

    /// `text`, which host `host` answered instead of what was asked: on the
    /// page of a single host, else under its name.
    fn note_of(&mut self, host: Key, text: String) {
        if !self.several() {
            return self.note(text);
        }
        if let Some(pc) = self.pc_mut(host) {
            pc.note = text;
        }
    }

    fn receive(&mut self, from: Key, msg: Msg) {
        match msg {
            Msg::Hello(Ok(hello)) => {
                self.greeted(from, hello);
                self.confirm_update();
                let over = match &self.overlay {
                    Some(Overlay::Unreachable(_)) => self.host().key == from,
                    // The host of the known certificate is back.
                    Some(Overlay::Trust(question)) => question.host == from,
                    Some(Overlay::Wake(wait)) => wait.host == from,
                    _ => false,
                };
                if over {
                    self.close_overlay();
                    self.poll_soon(from);
                }
                self.list_all();
                self.check_version();
            }
            Msg::Hello(Err(e)) => {
                // Any answer, a refusal or none: the client came up.
                self.confirm_update();
                if !self.failed(from, &e) {
                    self.note_of(from, e.to_string());
                }
                self.looked(from);
            }
            Msg::State(Ok(state)) => self.stated(from, state),
            Msg::State(Err(e)) => {
                if let Some(pc) = self.pc_mut(from) {
                    pc.polling = false;
                }
                if !self.failed(from, &e) {
                    self.note_of(from, e.to_string());
                }
            }
            Msg::Library(result) => self.library_answered(from, result),
            Msg::SteamGames(result) => self.steam_answered(from, result),
            Msg::SteamWork(result) => self.work_answered(from, result),
            Msg::Boxes(result) => self.boxes_answered(from, result),
            Msg::BoxPatched(result) => self.box_answered(from, result),
            Msg::Preview(sid, result) => self.preview(from, sid, result),
            Msg::Flow(id, event) => self.flow_event(from, id, event),
            Msg::Stopped(sid, result) => self.stopped(from, &sid, result),
            Msg::Patched(sid, result) => {
                if let Err(e) = result
                    && !self.failed(from, &e)
                {
                    let status = Status::Refused(refused(self.lang(), &e));
                    if let Some(pc) = self.pc_mut(from) {
                        pc.set_status(&sid, status);
                    }
                }
                self.poll_soon(from);
            }
            Msg::Created(Ok(sid)) => {
                self.poll_soon(from);
                if let Page::Tiles(tiles) = &mut self.page {
                    tiles.entry = None;
                    tiles.note = String::new();
                    self.generation += 1;
                }
                log::info!("sandbox {sid} created");
            }
            Msg::Created(Err(e)) => {
                if !self.failed(from, &e) {
                    self.note(refused(self.lang(), &e));
                }
                self.poll_soon(from);
            }
            Msg::HostUpdate(event) => self.host_update_event(from, event),
            Msg::Hosts(found) => match &mut self.page {
                Page::Host(page) => page.set_hosts(found),
                Page::Pcs(_) => self.set_found(found),
                _ => {}
            },
            Msg::Probe(address, result) => {
                if let Page::Host(page) = &mut self.page {
                    page.probed(&address, result.ok().as_ref());
                }
            }
            Msg::SignedIn(result) => self.sign_in_answered(result),
            Msg::Access(event) => self.access_event(event),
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
