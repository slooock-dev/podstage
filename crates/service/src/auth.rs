//! Who a TCP request comes from. A local web session presents the cookie
//! `podstage_local` (judged by `guards::local_rule`). A device presents its token as
//! `Authorization: Bearer` or, from the browser, as the cookie
//! `podstage_token`; a Bearer header wins and the cookie is then not
//! read, so a wrong Bearer token is never rescued by a cookie.
//!
//! The service compares no secret itself: the core's `verify` hashes the
//! token and compares in constant time. A token is never logged and never
//! put into an error detail; [`Token`] prints as `Token(..)`.
//!
//! What the found device may call is decided here as well ([`device`]).

use std::fmt;

use hyper::HeaderMap;
use hyper::header::{AUTHORIZATION, COOKIE};
use podstage_core::auth::devices::{self, Device};
use podstage_core::error::{Error, Result};
use podstage_core::run::Ctx;
use podstage_proto::Code;
use podstage_proto::api::Caller as RouteCaller;

/// The cookie a browser sends its token in.
pub const TOKEN_COOKIE: &str = "podstage_token";

/// How long a browser keeps the token cookie, seconds.
const COOKIE_MAX_AGE: u64 = 31_536_000;

/// `Set-Cookie` of a sign-in: HttpOnly (no script reads the token),
/// SameSite=Strict (no other site's request carries it), Path=/. No
/// `Secure`: the address is plain http on the LAN.
pub fn token_cookie(token: &str) -> String {
    format!("{TOKEN_COOKIE}={token}; HttpOnly; SameSite=Strict; Path=/; Max-Age={COOKIE_MAX_AGE}")
}

/// `Set-Cookie` that drops the token cookie.
pub fn cleared_cookie() -> String {
    format!("{TOKEN_COOKIE}=; HttpOnly; SameSite=Strict; Path=/; Max-Age=0")
}

/// A token as presented by a request.
#[derive(Clone)]
pub struct Token(String);

impl Token {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Token(..)")
    }
}

/// The token of a request: the Bearer token when the Authorization header
/// carries the Bearer scheme, else the cookie's.
pub fn presented(headers: &HeaderMap) -> Option<Token> {
    let bearer = headers
        .get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| {
            let (scheme, rest) = v.trim().split_once(' ')?;
            scheme.eq_ignore_ascii_case("bearer").then(|| rest.trim())
        });
    if let Some(token) = bearer {
        return Some(Token(token.to_owned()));
    }
    headers
        .get_all(COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .find_map(|pair| {
            let (name, value) = pair.trim().split_once('=')?;
            (name == TOKEN_COOKIE).then(|| Token(value.trim().to_owned()))
        })
}

/// The values of every `podstage_local` cookie the request carries, in
/// order. A browser sends several when another page of the same host (any
/// port) set one with another path; any of them may be the live one.
pub fn local_cookies(headers: &HeaderMap) -> Vec<&str> {
    headers
        .get_all(COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|pair| {
            let (name, value) = pair.trim().split_once('=')?;
            (name == crate::local::LOCAL_COOKIE).then(|| value.trim())
        })
        .collect()
}

/// The device holding `token`, admitted to a route for `needs`; None for
/// no token or a token no device holds. This is the one place that holds a
/// device against the route table: `Code::LocalOnly` for every device on a
/// local route, `Code::ManageOnly` for one that only plays on a route that
/// is not named for it. A device store that
/// cannot be read is its error, never None. A found device's `last_seen`
/// is noted (`devices::touch`, at most one write a minute); a failed note
/// is logged and the call goes on. Blocks: reads the store.
pub fn device(ctx: &Ctx, token: Option<&Token>, needs: RouteCaller) -> Result<Option<Device>> {
    let Some(found) = holder(ctx, token)? else {
        return Ok(None);
    };
    admit(&found, needs)?;
    if let Err(e) = devices::touch(ctx, &found.id) {
        log::warn!("last seen of device {} not noted: {e}", found.id);
    }
    Ok(Some(found))
}

/// [`device`] once more, without the note: for a request whose body took
/// its time, in which the device can have been revoked or lowered.
pub fn still(ctx: &Ctx, token: Option<&Token>, needs: RouteCaller) -> Result<Option<Device>> {
    let found = holder(ctx, token)?;
    if let Some(device) = &found {
        admit(device, needs)?;
    }
    Ok(found)
}

fn holder(ctx: &Ctx, token: Option<&Token>) -> Result<Option<Device>> {
    token.map_or(Ok(None), |t| devices::verify(ctx, t.as_str()))
}

fn admit(device: &Device, needs: RouteCaller) -> Result<()> {
    match needs {
        RouteCaller::Open | RouteCaller::Device => Ok(()),
        RouteCaller::Manage if device.right.manages() => Ok(()),
        RouteCaller::Manage => Err(Error::new(
            Code::ManageOnly,
            "this device only plays; the host lets it manage",
        )),
        RouteCaller::Local | RouteCaller::Socket => Err(Error::new(
            Code::LocalOnly,
            "this route answers a local caller only",
        )),
    }
}
