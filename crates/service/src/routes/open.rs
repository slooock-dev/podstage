//! The open routes: the bootstrap (`hello`), the pages, the static files,
//! the client package and the invite's install script and download.
//! No route here takes a file path from the request.

use hyper::StatusCode;
use hyper::header::{CACHE_CONTROL, CONTENT_DISPOSITION, HeaderValue};
use podstage_core::config::{self, Language};
use podstage_core::ops::devices;
use podstage_core::setup::clientpkg::{self, Package};
use podstage_proto::Code;
use podstage_proto::api::{API_LEVEL, ClientPackage, Hello};

use super::{Answer, Handler, Refusal, Reply, Req};
use crate::guards;
use crate::server::{Place, Shared};

pub static HANDLERS: &[(&str, Handler)] = &[
    ("open.hello", hello),
    ("open.index", index),
    ("open.login", login),
    ("open.invite_page", invite_page),
    ("open.static", static_file),
    ("open.static_dir", static_file),
    ("open.static_sub", static_file),
    ("open.client_package", client_package),
    ("open.client_download", client_package),
    ("open.client", client_package),
    ("open.install_script", install_script),
    ("open.invite_client", invite_client),
];

/// `GET /api/v1/hello`. Answers on an unreadable config too, with the
/// defaults, so a client can still find the host and show the error that
/// `state` then names.
pub fn hello(shared: &Shared, req: Req) -> Answer {
    let (host, lang, access_requests, stream_page) = match config::load(&shared.ctx) {
        Ok(cfg) => {
            let lang = match cfg.app.language {
                Language::Auto => None,
                Language::En => Some("en".to_owned()),
                Language::De => Some("de".to_owned()),
            };
            (
                cfg.host.name_in_use(&shared.ctx),
                lang,
                cfg.web.access_requests,
                stream_page(shared, &req, &cfg.web),
            )
        }
        Err(e) => {
            log::warn!("hello on an unreadable config: {}", e.detail);
            (
                config::HostConfig::default().name_in_use(&shared.ctx),
                None,
                false,
                None,
            )
        }
    };
    Reply::ok(&Hello {
        product: "podstage".to_owned(),
        version: env!("CARGO_PKG_VERSION").to_owned(),
        api: API_LEVEL,
        auth: "invite".to_owned(),
        host,
        client: shared
            .packages
            .locate(&shared.ctx.paths)
            .map(|p| ClientPackage {
                version: env!("CARGO_PKG_VERSION").to_owned(),
                sha256: p.sha256,
                size: p.size,
            }),
        lang,
        access_requests,
        stream_page,
        api_tls: req.peer.is_some() && shared.stream_page.serves(),
    })
}

/// The stream page's address for the browser that asks, by the name it used:
/// its exception for the certificate and the web UI's own address keep to
/// that name. None over the socket and where [`StreamPage::address`] has
/// none.
///
/// [`StreamPage::address`]: crate::server::StreamPage::address
fn stream_page(shared: &Shared, req: &Req, web: &config::WebConfig) -> Option<String> {
    req.peer?;
    let host = guards::host(&req.headers).ok()?;
    shared.stream_page.address(&host, web)
}

/// `GET /`: the web UI page.
pub fn index(shared: &Shared, req: Req) -> Answer {
    page(shared, &req, "index.html")
}

/// `GET /login`: the sign-in page.
pub fn login(shared: &Shared, req: Req) -> Answer {
    page(shared, &req, "login.html")
}

/// `GET /i/{code}`: the invite page with the code in upper case and the
/// address the browser used. It neither checks nor counts the code: a
/// link preview that fetches it cannot spend a try or burn the invite, only
/// `auth.pair` does. `no-store`: the page carries a live code.
pub fn invite_page(shared: &Shared, req: Req) -> Answer {
    let file = shared
        .files
        .get("invite.html")
        .ok_or_else(|| Refusal::new(Code::Internal, "invite.html is not built in"))?;
    let template = std::str::from_utf8(file.bytes)
        .map_err(|_| Refusal::new(Code::Internal, "invite.html is not UTF-8"))?;
    let code = req.capture("code").unwrap_or_default().to_uppercase();
    let host = guards::host(&req.headers)?.display();
    let text = template
        .replace("{{code}}", &escape(&code))
        .replace("{{host}}", &escape(&host));
    Ok(Reply::bytes(StatusCode::OK, file.content_type, text)
        .header(CACHE_CONTROL, HeaderValue::from_static("no-store")))
}

/// `text` as HTML text or a quoted attribute value.
fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#x27;")
}

fn page(shared: &Shared, req: &Req, name: &str) -> Answer {
    let file = shared
        .files
        .get(name)
        .ok_or_else(|| Refusal::new(Code::Internal, format!("{name} is not built in")))?;
    Ok(Reply::web_file(file, &req.headers))
}

/// `GET /static/...`: an embedded file, its name the captures joined by
/// `/`. A name outside the embedded list is `not_found`.
pub fn static_file(shared: &Shared, req: Req) -> Answer {
    let name = req
        .captures
        .iter()
        .map(|(_, v)| v.as_str())
        .collect::<Vec<_>>()
        .join("/");
    let file = shared
        .files
        .get(&name)
        .ok_or_else(|| Refusal::new(Code::NotFound, "no such file"))?;
    Ok(Reply::web_file(file, &req.headers))
}

const SCRIPT_TYPE: &str = "text/x-shellscript; charset=utf-8";

fn no_package() -> Refusal {
    Refusal::new(Code::NoClientPackage, "this host serves no client package")
}

/// A place among the package downloads of the request's TCP peer
/// address, kept until the download ends; None on the socket. Past
/// `downloads_per_peer` of one address `Code::TooMany`: a download that
/// reads a little every few seconds holds its connection as long as the
/// file lasts, and a few addresses would hold every LAN slot with them.
fn download_place(shared: &Shared, req: &Req) -> Result<Option<Place>, Refusal> {
    let Some(peer) = &req.peer else {
        return Ok(None);
    };
    match shared.downloads.take(peer.addr.ip().to_canonical()) {
        Some(place) => Ok(Some(place)),
        None => Err(Refusal::new(
            Code::TooMany,
            "this address downloads the client package already; wait until that ends",
        )),
    }
}

/// The package as a download named `name`, holding `place` while it is
/// sent.
fn attachment(package: Package, name: &str, place: Option<Place>) -> Answer {
    let gone = |e| Refusal::new(Code::Internal, format!("the client package: {e}"));
    let value = HeaderValue::from_str(&format!("attachment; filename=\"{name}\""))
        .map_err(|_| Refusal::new(Code::Internal, "the file name is no header value"))?;
    Ok(Reply::file(package.file, "application/octet-stream")
        .map_err(gone)?
        .header(CONTENT_DISPOSITION, value)
        .holding(place))
}

/// `GET /client/podstage.AppImage`, `/client/podstage-client.AppImage` and
/// `/client`: the located package, open like `hello` (a client installs
/// before it signs in). Nothing of the request names a file.
pub fn client_package(shared: &Shared, req: Req) -> Answer {
    let place = download_place(shared, &req)?;
    let package = shared
        .packages
        .locate(&shared.ctx.paths)
        .ok_or_else(no_package)?;
    attachment(package, clientpkg::DOWNLOAD_NAME, place)
}

/// The request's code in upper case when it is the live invite's. A wrong
/// code of the right shape spends a try, the live one nothing.
fn live_code(shared: &Shared, req: &Req) -> Result<Option<String>, Refusal> {
    let code = req.capture("code").unwrap_or_default().to_uppercase();
    Ok((clientpkg::code_shape(&code) && devices::invite_live(&shared.ctx, &code)?).then_some(code))
}

/// The host and port the client used; a Host without a port gets the port
/// this service listens on.
fn host_port(shared: &Shared, req: &Req) -> Result<guards::Authority, Refusal> {
    let mut host = guards::host(&req.headers)?;
    host.port = host.port.or_else(|| shared.tcp_addr().map(|a| a.port()));
    Ok(host)
}

/// `GET /i/{code}/install.sh`: installs and starts the client for the live
/// invite, else a script that names the dead invite and exits 1. A live
/// invite on a host without a package, or on a Host name the command cannot
/// carry, gets a script that says so. Spends no try for the live code.
/// `no-store`: it carries a live code.
pub fn install_script(shared: &Shared, req: Req) -> Answer {
    let script = match live_code(shared, &req)? {
        None => clientpkg::DEAD_SCRIPT.to_owned(),
        Some(_) if shared.packages.locate(&shared.ctx.paths).is_none() => {
            clientpkg::NO_PACKAGE_SCRIPT.to_owned()
        }
        Some(code) => clientpkg::live_script(&host_port(shared, &req)?.display(), &code),
    };
    Ok(Reply::bytes(StatusCode::OK, SCRIPT_TYPE, script)
        .header(CACHE_CONTROL, HeaderValue::from_static("no-store")))
}

/// `GET /i/{code}/client`: the package under a name the client reads host
/// and code from. Without a package the code is not looked at, so no try
/// is spent. A dead code is `not_found`. `no-store`: the name carries a
/// live code.
pub fn invite_client(shared: &Shared, req: Req) -> Answer {
    let package = shared
        .packages
        .locate(&shared.ctx.paths)
        .ok_or_else(no_package)?;
    let code = live_code(shared, &req)?
        .ok_or_else(|| Refusal::new(Code::NotFound, "no live invite has this code"))?;
    let place = download_place(shared, &req)?;
    let host = host_port(shared, &req)?;
    let name = clientpkg::invite_name(&host.name, host.port.unwrap_or(0), &code);
    Ok(attachment(package, &name, place)?
        .header(CACHE_CONTROL, HeaderValue::from_static("no-store")))
}
