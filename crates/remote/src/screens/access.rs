//! An access request (F-CLT-03): the check number both screens show, a
//! wait of the request's lifetime with a poll every two seconds, Cancel.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use podstage_client::ClientError;
use podstage_proto::api::{AccessAsk, AccessCancel, AccessPoll, AccessState, limits};
use podstage_sdlui::theme::{RADIUS, S16, S24};
use podstage_sdlui::widgets::{Button, Text, color};
use podstage_sdlui::{Action, Frame, Rect, tr};

use super::host::{Contact, SignInError, SignedIn, contact, sign_in_sentence};
use super::{App, HostRow, Page, actions, column, heading_at, left, page, paragraph};
use crate::contact::Way;

/// The card that shows the check number.
const CHECK_H: f32 = 112.0;
/// The check number's size: larger than any title, read across a room.
const CHECK_SIZE: f32 = 56.0;

const POLL: Duration = Duration::from_secs(2);

pub enum Event {
    Check(u32),
    Denied,
    Expired,
    /// The host dropped the request, or takes none.
    Dropped,
}

#[derive(Default)]
pub struct Access {
    pub address: String,
    pub check: Option<u32>,
    cancel: Arc<AtomicBool>,
}

impl Drop for Access {
    /// Leaving the page withdraws the request.
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

/// Asks, then polls until the host answers. A poll the host does not answer
/// is tried again within the request's lifetime.
fn wait(
    address: &str,
    way: Way,
    device: &str,
    cancel: &AtomicBool,
    pause: Duration,
    say: &dyn Fn(Event),
) -> Result<Option<SignedIn>, SignInError> {
    let host = contact(address, way)?;
    let Contact { client, hello, .. } = &host;
    if !hello.access_requests {
        say(Event::Dropped);
        return Ok(None);
    }
    let ticket = client
        .auth_request(&AccessAsk {
            handover: false,
            device: device.to_owned(),
        })
        .map_err(SignInError::Host)?;
    say(Event::Check(ticket.check));
    let end = Instant::now() + Duration::from_secs(limits::REQUEST_TTL_S);
    loop {
        if cancel.load(Ordering::Acquire) {
            // Left behind, the request holds the host's one pending slot.
            let _ = client.auth_request_cancel(&AccessCancel {
                id: ticket.id,
                poll: ticket.poll,
            });
            return Ok(None);
        }
        if Instant::now() >= end {
            say(Event::Expired);
            return Ok(None);
        }
        let answer = client.auth_request_poll(&AccessPoll {
            id: ticket.id.clone(),
            poll: ticket.poll.clone(),
            cookie: false,
        });
        match answer {
            Ok(a) => match (a.state, a.token) {
                (AccessState::Allowed, Some(token)) => {
                    return Ok(Some(host.signed_in(token, device)));
                }
                (AccessState::Pending, _) => {}
                (AccessState::Denied, _) => {
                    say(Event::Denied);
                    return Ok(None);
                }
                (AccessState::Expired, _) => {
                    say(Event::Expired);
                    return Ok(None);
                }
                _ => {
                    say(Event::Dropped);
                    return Ok(None);
                }
            },
            Err(ClientError::Down(_)) => {}
            Err(e) => return Err(SignInError::Host(e)),
        }
        thread::sleep(pause);
    }
}

impl App {
    pub(super) fn request_access(&mut self, address: String, device: String) {
        let way = self.way_to(&address);
        let page = Access {
            address: address.clone(),
            check: None,
            cancel: Arc::default(),
        };
        let cancel = page.cancel.clone();
        self.go(Page::Access(page));
        let pause = POLL.min(self.env.pause * 4);
        self.spawn(self.epoch, move |tx, epoch| {
            let say = |e| {
                let _ = tx.send((epoch, super::Msg::Access(e)));
            };
            match wait(&address, way, &device, &cancel, pause, &say) {
                Ok(Some(done)) => App::sign_in_sender(&tx, epoch, Ok(done)),
                Ok(None) => {}
                Err(e) => App::sign_in_sender(&tx, epoch, Err(e)),
            }
        });
    }

    pub(super) fn access_event(&mut self, event: Event) {
        let Page::Access(page) = &mut self.page else {
            return;
        };
        let lang = self.env.lang.clone();
        let note = match event {
            Event::Check(check) => {
                page.check = Some(check);
                return;
            }
            Event::Denied => tr(&lang, "Access denied on the host.", &[]),
            Event::Expired => tr(&lang, "The request expired. Ask again.", &[]),
            Event::Dropped => tr(&lang, "The host dropped the request. Ask again.", &[]),
        };
        self.leave_access(note);
    }

    fn leave_access(&mut self, note: String) {
        let address = match &self.page {
            Page::Access(page) => page.address.clone(),
            _ => return,
        };
        self.open_host(&address, "");
        if let Page::Host(page) = &mut self.page {
            page.note = note;
        }
    }

    pub(super) fn on_access(&mut self, a: &Action) {
        if matches!(a, Action::Confirm | Action::Back) {
            self.leave_access(String::new());
        }
    }

    /// A refusal of the request or of its sign-in shows on the sign-in page.
    pub(super) fn access_refused(&mut self, error: &SignInError) {
        let note = sign_in_sentence(self.lang(), error);
        self.leave_access(note);
        self.unlike(error, HostRow::Request);
    }

    pub(super) fn view_access(&self, access: &Access, f: &mut Frame) {
        let lang = self.lang();
        page(f, |f, top| {
            let y = heading_at(f, top, &tr(lang, "Request access", &[]));
            let text = tr(
                lang,
                "Allow this device on the host. Both screens show the same number.",
                &[],
            );
            let y = paragraph(f, y, &text, color::SECONDARY) + S16;
            let card = Rect::new(left(f), y, column(f), CHECK_H);
            f.round_rect(card, RADIUS, color::SURFACE);
            match access.check {
                Some(n) => {
                    let number = Text::new(n.to_string())
                        .size(CHECK_SIZE)
                        .semibold()
                        .centered();
                    f.text_mid(card, &number);
                }
                None => f.spinner(card.x + card.w / 2.0, card.y + card.h / 2.0, 20.0),
            }
            // Cancel is the only action and no step forward: secondary.
            let cancel = Button::new(tr(lang, "Cancel", &[])).focused(true);
            actions(f, card.y + card.h + S24, &[cancel])
        });
    }
}
