//! What a handler sees: the request after every guard passed, and the
//! decoding of its captures, query and body.

use std::collections::BTreeMap;
use std::fmt;

use hyper::HeaderMap;
use hyper::body::Bytes;
use hyper::header::{AUTHORIZATION, COOKIE, PROXY_AUTHORIZATION};
use podstage_core::run::Caller;
use podstage_proto::api::Route;
use podstage_proto::{Code, DeviceId, GameId, Sid};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

use super::{Captures, Refusal};
use crate::auth::Token;
use crate::guards::Peer;

/// One request as a handler sees it. Its `Debug` prints no secret: the
/// token prints as `Token(..)`, the headers that carry one are not kept
/// ([`visible_headers`]), the query prints its names only (the query of
/// `/local` is a ticket), and so does a JSON body ([`ReqBody`]).
pub struct Req {
    pub route: Route,
    /// None: a TCP request on an open route that is no local session.
    pub caller: Option<Caller>,
    /// What the transport knows of the TCP connection; None on the socket.
    pub peer: Option<Peer>,
    /// It came over TLS, where no cookie reaches the caller.
    pub tls: bool,
    /// The token the request presented; for the route that ends it.
    pub token: Option<Token>,
    /// `(name, value)` per capture of the pattern, in path order.
    pub captures: Captures,
    /// Decoded query parameters; only a GET route with a request object
    /// gets any, others are refused before the handler.
    pub query: BTreeMap<String, String>,
    pub body: ReqBody,
    /// The request headers without `Authorization`, `Proxy-Authorization`
    /// and `Cookie`.
    pub headers: HeaderMap,
}

impl fmt::Debug for Req {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Req")
            .field("route", &self.route.id)
            .field("caller", &self.caller)
            .field("peer", &self.peer)
            .field("tls", &self.tls)
            .field("token", &self.token)
            .field("captures", &self.captures)
            .field("query", &self.query.keys().collect::<Vec<_>>())
            .field("body", &self.body)
            .field("headers", &self.headers)
            .finish()
    }
}

pub enum ReqBody {
    None,
    Json(Map<String, Value>),
    Image(Bytes),
}

/// The key names of a JSON body and the length of a picture, never a
/// value: a body carries the invite code of `auth.pair` and the poll
/// secret of `auth.request_poll`.
impl fmt::Debug for ReqBody {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ReqBody::None => f.write_str("None"),
            ReqBody::Json(map) => f
                .debug_tuple("Json")
                .field(&map.keys().collect::<Vec<_>>())
                .finish(),
            ReqBody::Image(bytes) => write!(f, "Image({} bytes)", bytes.len()),
        }
    }
}

/// `headers` without the ones that carry a secret, for [`Req::headers`].
pub fn visible_headers(headers: &HeaderMap) -> HeaderMap {
    let mut out = headers.clone();
    for name in [AUTHORIZATION, PROXY_AUTHORIZATION, COOKIE] {
        out.remove(name);
    }
    out
}

impl Req {
    pub fn capture(&self, name: &str) -> Option<&str> {
        self.captures
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, v)| v.as_str())
    }

    /// The caller of a route that is not open; the guards have set it.
    pub fn caller(&self) -> Result<Caller, Refusal> {
        self.caller
            .clone()
            .ok_or_else(|| Refusal::new(Code::Internal, "the route has no caller"))
    }

    /// The capture `name` as a sandbox name; `_runtime` and reserved
    /// names are `invalid`.
    pub fn sid(&self, name: &str) -> Result<Sid, Refusal> {
        id_capture(self, name, Sid::parse)
    }

    pub fn game(&self, name: &str) -> Result<GameId, Refusal> {
        id_capture(self, name, GameId::parse)
    }

    pub fn device(&self, name: &str) -> Result<DeviceId, Refusal> {
        id_capture(self, name, DeviceId::parse)
    }

    /// The JSON body decoded into the route's request object.
    pub fn json<T: DeserializeOwned>(&self) -> Result<T, Refusal> {
        match &self.body {
            ReqBody::Json(map) => decode_body(map),
            _ => Err(Refusal::new(Code::BadJson, "the route takes a JSON body")),
        }
    }

    /// The query decoded into the route's request object, the one decoder
    /// of every GET route. A parameter outside `known` is `invalid`; one of
    /// `numbers` is read as an unsigned integer, one of `bools` as `1`,
    /// `0`, `true` or `false` (the contract's decoding note), any other as
    /// text. Every misfit, a missing required parameter included, is
    /// `invalid` naming its field, never `bad_json` (a query has none),
    /// and the refused value is not echoed.
    pub fn query_as<T: DeserializeOwned>(
        &self,
        known: &[&str],
        numbers: &[&str],
        bools: &[&str],
    ) -> Result<T, Refusal> {
        let mut map = Map::new();
        for (name, value) in &self.query {
            let name_is = |list: &[&str]| list.contains(&name.as_str());
            if !name_is(known) {
                return Err(invalid(name, "not a parameter of this route"));
            }
            let value = if name_is(numbers) {
                let n: u64 = value.parse().map_err(|_| invalid(name, "not a number"))?;
                Value::from(n)
            } else if name_is(bools) {
                Value::Bool(match value.as_str() {
                    "1" | "true" => true,
                    "0" | "false" => false,
                    _ => return Err(invalid(name, "1, 0, true or false")),
                })
            } else {
                Value::from(value.as_str())
            };
            map.insert(name.clone(), value);
        }
        serde_path_to_error::deserialize(Value::Object(map)).map_err(|e| {
            let message = e.inner().to_string();
            let path = e.path().to_string();
            if let Some(kind) = id_kind(&message) {
                return invalid(&path, &format!("invalid {kind}"));
            }
            match message
                .strip_prefix("missing field `")
                .and_then(|rest| rest.split_once('`'))
            {
                Some((name, _)) => invalid(name, "missing"),
                None => invalid(&path, "not a value of this parameter"),
            }
        })
    }
}

fn id_capture<T>(
    req: &Req,
    name: &str,
    parse: impl Fn(&str) -> Result<T, podstage_proto::IdError>,
) -> Result<T, Refusal> {
    let value = req
        .capture(name)
        .ok_or_else(|| Refusal::new(Code::Internal, format!("the route has no {name}")))?;
    parse(value).map_err(|e| invalid(name, &format!("invalid {}", e.kind)))
}

/// `invalid` naming one field; the refused value is not echoed.
pub fn invalid(field: &str, why: &str) -> Refusal {
    let mut e = Refusal::new(Code::Invalid, format!("{field}: {why}"));
    e.extra.fields = Some(BTreeMap::from([(field.to_owned(), why.to_owned())]));
    e
}

/// Decodes a JSON body into `T`. A malformed id names its field as
/// `invalid`; every other misfit (wrong type, unknown or missing key) is
/// `bad_json`.
pub fn decode_body<T: DeserializeOwned>(map: &Map<String, Value>) -> Result<T, Refusal> {
    let value = Value::Object(map.clone());
    serde_path_to_error::deserialize(&value).map_err(|e| {
        let message = e.inner().to_string();
        match id_kind(&message) {
            Some(kind) => invalid(&e.path().to_string(), &format!("invalid {kind}")),
            None => Refusal::new(Code::BadJson, format!("{}: {message}", e.path())),
        }
    })
}

/// The id kind an id type's decode error names, from the id types
/// themselves: `invalid <kind>: <value>`.
fn id_kind(message: &str) -> Option<&'static str> {
    [
        Sid::parse("").err(),
        GameId::parse("").err(),
        DeviceId::parse("").err(),
    ]
    .into_iter()
    .flatten()
    .map(|e| e.kind)
    .find(|kind| message.starts_with(&format!("invalid {kind}: ")))
}

/// A sandbox a client names: the runtime session's name decodes (one
/// route takes it), every other field refuses it as `invalid`.
pub fn client_sid(field: &str, sid: Sid) -> Result<Sid, Refusal> {
    if sid == Sid::RUNTIME {
        return Err(invalid(field, "invalid sandbox name"));
    }
    Ok(sid)
}

/// Parses a query string: `+` is a space, `%XX` a byte, the result UTF-8;
/// a repeated parameter keeps its last value, a blank value stays blank.
/// A parameter that does not decode is the error, by its name (raw if
/// the name itself does not decode).
pub fn parse_query(query: &str) -> Result<BTreeMap<String, String>, String> {
    let mut out = BTreeMap::new();
    for piece in query.split('&').filter(|p| !p.is_empty()) {
        let (raw_key, raw_value) = piece.split_once('=').unwrap_or((piece, ""));
        let key = percent_decode(raw_key).ok_or_else(|| raw_key.to_owned())?;
        let value = percent_decode(raw_value).ok_or_else(|| key.clone())?;
        out.insert(key, value);
    }
    Ok(out)
}

fn percent_decode(s: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(s.len());
    let mut it = s.bytes();
    while let Some(c) = it.next() {
        match c {
            b'+' => bytes.push(b' '),
            b'%' => {
                let hi = hex(it.next()?)?;
                let lo = hex(it.next()?)?;
                bytes.push(hi << 4 | lo);
            }
            c => bytes.push(c),
        }
    }
    String::from_utf8(bytes).ok()
}

fn hex(c: u8) -> Option<u8> {
    char::from(c)
        .to_digit(16)
        .and_then(|d| u8::try_from(d).ok())
}

#[cfg(test)]
mod tests {
    use hyper::header::{HOST, HeaderValue};
    use podstage_proto::api::ROUTES;

    use super::*;
    use crate::auth;

    #[test]
    fn test_a_request_prints_no_secret() {
        let mut headers = HeaderMap::new();
        headers.insert(HOST, HeaderValue::from_static("localhost"));
        headers.insert(
            AUTHORIZATION,
            HeaderValue::from_static("Bearer s3cr3t-bearer"),
        );
        headers.insert(
            COOKIE,
            HeaderValue::from_static("podstage_token=s3cr3t-cookie"),
        );
        let req = Req {
            route: ROUTES[0],
            caller: None,
            peer: None,
            tls: false,
            token: auth::presented(&headers),
            captures: Vec::new(),
            query: BTreeMap::from([("t".to_owned(), "s3cr3t-ticket".to_owned())]),
            body: ReqBody::None,
            headers: visible_headers(&headers),
        };
        assert_eq!(req.token.as_ref().map(Token::as_str), Some("s3cr3t-bearer"));
        let printed = format!("{req:?}");
        assert!(!printed.contains("s3cr3t"), "{printed}");
        assert!(printed.contains("localhost"), "{printed}");
        assert!(printed.contains("\"t\""), "{printed}");

        // A body prints its key names only: the invite code of
        // `auth.pair`, the poll secret of `auth.request_poll`.
        let mut body = Map::new();
        body.insert("code".to_owned(), Value::from("s3cr3t-code"));
        let req = Req {
            body: ReqBody::Json(body),
            ..req
        };
        let printed = format!("{req:?}");
        assert!(!printed.contains("s3cr3t"), "{printed}");
        assert!(printed.contains("\"code\""), "{printed}");
        let image = format!("{:?}", ReqBody::Image(Bytes::from_static(b"s3cr3t")));
        assert!(!image.contains("s3cr3t"), "{image}");
    }
}
