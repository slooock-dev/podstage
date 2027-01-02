//! A sign-in at a host: the way it is reached, what the host answered, and
//! what the page does with it.

use std::sync::mpsc::Sender;

use podstage_client::{Client, ClientError, normalize_host};
use podstage_proto::Code;
use podstage_proto::api::{Hello, PairRequest};
use podstage_sdlui::tr;

use super::super::pc::Key;
use super::super::trust::{changed_line, plain_line};
use super::super::{App, Msg, Page};
use super::Row;
use crate::contact::{self, Way};
use crate::state::Known;

/// What a sign-in saves, and the hello it began with.
pub struct SignedIn {
    known: Known,
    hello: Hello,
}

pub enum SignInError {
    Address(String),
    NotPodstage(String),
    Host(ClientError),
}

/// What a sign-in begins with: a podstage host and the client without a
/// token that reaches it from here on.
pub(in crate::screens) struct Contact {
    base: String,
    pub client: Client,
    pub hello: Hello,
}

/// Reaches the host at `address` the way it is reached. Refused unless a
/// podstage host answers.
pub(in crate::screens) fn contact(address: &str, way: Way) -> Result<Contact, SignInError> {
    let base = normalize_host(address).map_err(|_| SignInError::Address(address.to_owned()))?;
    let client = contact::open(&base, way);
    let known = match way {
        Way::New => None,
        Way::Pinned(cert) | Way::Again(cert) => Some(cert),
    };
    let hello = contact::greet(&client, known).map_err(SignInError::Host)?;
    if hello.product != "podstage" {
        return Err(SignInError::NotPodstage(base));
    }
    Ok(Contact {
        base,
        client,
        hello,
    })
}

impl Contact {
    /// The sign-in with the `token` the host gave `device`.
    pub(in crate::screens) fn signed_in(self, token: String, device: &str) -> SignedIn {
        SignedIn {
            known: Known {
                cert: self.client.pinned(),
                host: self.base,
                token,
                device: device.to_owned(),
                name: self.hello.host.clone(),
                wake: None,
            },
            hello: self.hello,
        }
    }
}

pub(super) fn sign_in(
    address: &str,
    way: Way,
    code: &str,
    device: &str,
) -> Result<SignedIn, SignInError> {
    let host = contact(address, way)?;
    let request = PairRequest {
        code: code.to_owned(),
        device: device.to_owned(),
    };
    let answer = host.client.auth_pair(&request);
    let token = answer.map_err(SignInError::Host)?.token;
    Ok(host.signed_in(token, device))
}

/// The sentence for a sign-in or access request the host refused.
pub(in crate::screens) fn sign_in_sentence(lang: &str, error: &SignInError) -> String {
    match error {
        SignInError::Address(address) => tr(
            lang,
            "Not a host address: {address}",
            &[("address", address)],
        ),
        SignInError::NotPodstage(address) => tr(
            lang,
            "{address} is not a podstage host.",
            &[("address", address)],
        ),
        SignInError::Host(ClientError::Down(_)) => tr(lang, "The host does not answer.", &[]),
        SignInError::Host(ClientError::OtherCert(_)) => changed_line(lang),
        SignInError::Host(ClientError::NoTls(_)) => plain_line(lang),
        SignInError::Host(ClientError::Api(e)) => match e.code {
            Code::BadCode => tr(lang, "Wrong code.", &[]),
            Code::NoInvite => tr(
                lang,
                "Code expired or used. Create a new invite on the host.",
                &[],
            ),
            Code::BadDevice => tr(lang, "Device name: 1 to 40 characters.", &[]),
            Code::RequestsOff => tr(
                lang,
                "The host takes no access requests. Sign in with a code.",
                &[],
            ),
            Code::TooMany => tr(lang, "Wait a few minutes, then ask again.", &[]),
            Code::RequestPending => tr(
                lang,
                "Another device is waiting for an answer. Try again in a few minutes.",
                &[],
            ),
            _ => tr(lang, "The host refused: {detail}", &[("detail", &e.detail)]),
        },
        SignInError::Host(e) => e.to_string(),
    }
}

impl App {
    /// How the host at `address` is reached from the sign-in page.
    pub(in crate::screens) fn way_to(&self, address: &str) -> Way {
        let base = normalize_host(address).unwrap_or_default();
        let Some(cert) = self.state.known(&base).and_then(|known| known.cert) else {
            return Way::New;
        };
        let plain = self.pcs.iter().any(|pc| pc.base == base && pc.plain);
        if plain {
            Way::Again(cert)
        } else {
            Way::Pinned(cert)
        }
    }

    /// A sign-in met another certificate than the known one, or a host
    /// without the API over TLS that had it: the question about the first,
    /// after which `row` is pressed again; the second is a first contact at
    /// the next press.
    pub(in crate::screens) fn unlike(&mut self, error: &SignInError, row: Row) {
        let SignInError::Host(error) = error else {
            return;
        };
        let address = match &self.page {
            Page::Host(page) => normalize_host(&page.address).unwrap_or_default(),
            _ => return,
        };
        let pinned = self.state.known(&address).is_some_and(|k| k.cert.is_some());
        let Some(pc) = self.pcs.iter_mut().find(|pc| pc.base == address && pinned) else {
            return;
        };
        match error {
            ClientError::OtherCert(cert) => {
                pc.changed = Some(*cert);
                let key = pc.key;
                self.ask_trust(key, Some(row));
            }
            ClientError::NoTls(_) => pc.plain = true,
            _ => {}
        }
    }

    pub(in crate::screens) fn sign_in_answered(&mut self, result: Result<SignedIn, SignInError>) {
        match result {
            Ok(done) => self.signed_in(done.known, done.hello),
            Err(e) if matches!(self.page, Page::Access(_)) => self.access_refused(&e),
            Err(e) => {
                let note = sign_in_sentence(self.lang(), &e);
                if let Page::Host(page) = &mut self.page {
                    page.busy = false;
                    page.note = note;
                }
                self.unlike(&e, Row::SignIn);
            }
        }
    }

    pub(in crate::screens) fn sign_in_sender(
        tx: &Sender<(Key, Msg)>,
        epoch: Key,
        result: Result<SignedIn, SignInError>,
    ) {
        let _ = tx.send((epoch, Msg::SignedIn(result)));
    }
}
