//! The stream page for a browser, on the https side of the web port
//! ([`super::secure`]), and the certificate of that side.
//!
//! WebTransport and WebCodecs exist in a secure context only, so the page
//! cannot come over the web UI's http. What answers here is the fixed list
//! [`FILES`], over GET and HEAD, after the web UI's own guards for the header
//! count and the Host (DNS rebinding): no folder, no upload. A browser sends
//! the web UI's cookies here as well, they ignore scheme and port: the page
//! reads no cookie and no token, sets none and answers the same with or
//! without them. No CORS header, and no other page may frame this one.
//!
//! The page has no ticket and asks the host for none. The web UI that opened
//! it hands it one (`web/js/play_tab.mjs`, `opener.js` of the page); it finds
//! the web UI's origin in its own address, since both share host and port.
//! No Cross-Origin-Opener-Policy for that reason: `same-origin` would cut the
//! page from the tab that opened it, silently.

pub(super) mod cert;

use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use hyper::body::Incoming;
use hyper::header::{ALLOW, CACHE_CONTROL, CONTENT_LENGTH, CONTENT_TYPE, HeaderName, HeaderValue};
use hyper::{HeaderMap, Method, Request, Response, StatusCode};
use podstage_client::Fingerprint;
use podstage_core::config::WebConfig;
use podstage_core::run::Ctx;
use podstage_core::session::files::LOCAL_NAMES;
use podstage_proto::Code;
use tokio_rustls::TlsAcceptor;

use self::cert::Held;
use super::Shared;
use super::pipeline::named_host;
use crate::guards::{self, Authority};
use crate::routes::{Body, Refusal, Reply};

const HTML: &str = "text/html; charset=utf-8";
const CSS: &str = "text/css; charset=utf-8";
const JS: &str = "text/javascript; charset=utf-8";
const JSON: &str = "application/json";
const TEXT: &str = "text/plain; charset=utf-8";

/// One file of the page's folder, shared with the Android app.
macro_rules! page_file {
    ($name:literal) => {
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../clients/android/app/src/main/assets/play/",
            $name
        ))
    };
}

/// Every path a TLS client can read, with its type. A file the page needs
/// and this list lacks is a 404 and a page that does not start;
/// `test_the_list_is_the_pages_folder` compares it with the folder.
pub static FILES: &[(&str, &str, &[u8])] = &[
    ("/", HTML, page_file!("index.html")),
    ("/play.css", CSS, page_file!("play.css")),
    ("/play.js", JS, page_file!("play.js")),
    ("/opener.js", JS, page_file!("opener.js")),
    ("/stream.js", JS, page_file!("stream.js")),
    ("/stream-pad.js", JS, page_file!("stream-pad.js")),
    ("/stream-audio.js", JS, page_file!("stream-audio.js")),
    ("/desk.js", JS, page_file!("desk.js")),
    ("/fec.js", JS, page_file!("fec.js")),
    ("/i18n.js", JS, page_file!("i18n.js")),
    ("/mode.js", JS, page_file!("mode.js")),
    ("/ticket.js", JS, page_file!("ticket.js")),
    ("/de.json", JSON, page_file!("de.json")),
    ("/LICENSE.txt", TEXT, page_file!("LICENSE.txt")),
];

/// How long after a renewal that failed the next one is tried: any TLS
/// client asks for the certificate, and each try writes a log line.
const RETRY: Duration = Duration::from_secs(3600);

/// The certificate of the https side, None when it could not be made: no TLS
/// client is answered then, and the web UI offers no "Play here" to a
/// browser.
pub struct StreamPage {
    file: PathBuf,
    name: String,
    held: Mutex<Option<Held>>,
    /// The next renewal is tried from here on, after one that failed.
    retry_at: Mutex<Option<SystemTime>>,
}

impl StreamPage {
    /// Loads the certificate, or makes it. A failure is one log line; the
    /// web UI works without it.
    pub fn open(ctx: &Ctx) -> StreamPage {
        let file = ctx.paths.stream_page_file();
        let name = guards::host_name();
        let held = cert::open(&file, &name, ctx.clock.now())
            .inspect_err(|e| log::warn!("no stream page for browsers: {}", e.detail))
            .ok();
        StreamPage {
            file,
            name,
            held: Mutex::new(held),
            retry_at: Mutex::new(None),
        }
    }

    /// Whether a TLS client is answered.
    pub fn serves(&self) -> bool {
        let held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        held.is_some()
    }

    /// The SHA-256 of the certificate, None without one.
    pub fn fingerprint(&self) -> Option<Fingerprint> {
        let held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        held.as_ref().map(|h| h.fingerprint)
    }

    /// The address of the page by the name a request used: None without a
    /// certificate, by an IPv6 literal (the listener is IPv4) and where no
    /// session admits it (`session::files::page_origins`): at another port
    /// than `web.port` (`serve --port`), and by a LAN name while `web.lan` is
    /// off (`serve --bind lan`).
    pub fn address(&self, host: &Authority, web: &WebConfig) -> Option<String> {
        let held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        let admitted = host.port == Some(web.port)
            && (web.lan == Some(true) || LOCAL_NAMES.contains(&host.name.as_str()));
        let served = held.is_some() && admitted && !host.name.contains(':');
        served.then(|| format!("https://{}/", host.display()))
    }

    /// What a TLS client is answered with, renewed when its end is near. A
    /// renewal that fails keeps the certificate in use and is tried again
    /// after [`RETRY`].
    fn acceptor(&self, now: SystemTime) -> Option<TlsAcceptor> {
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        let current = held.as_ref()?;
        let mut retry_at = self.retry_at.lock().unwrap_or_else(PoisonError::into_inner);
        if current.due(now) && retry_at.is_none_or(|at| now >= at || at > now + RETRY) {
            match cert::make(&self.file, &self.name, now) {
                Ok(made) => {
                    *held = Some(made);
                    *retry_at = None;
                }
                Err(e) => {
                    log::warn!("the stream page's certificate is not renewed: {}", e.detail);
                    *retry_at = Some(now + RETRY);
                }
            }
        }
        held.as_ref().map(|h| h.acceptor.clone())
    }
}

/// [`StreamPage::acceptor`] on the blocking pool: a renewal writes a file.
pub(super) async fn acceptor(shared: &Arc<Shared>) -> Option<TlsAcceptor> {
    let s = shared.clone();
    tokio::task::spawn_blocking(move || s.stream_page.acceptor(s.ctx.clock.now()))
        .await
        .ok()
        .flatten()
}

/// The answer to one request for the page, which arrived on the address
/// `arrived`.
pub(super) async fn answer(
    shared: Arc<Shared>,
    arrived: Option<IpAddr>,
    req: Request<Incoming>,
) -> Response<Body> {
    let (parts, _) = req.into_parts();
    let mut response = match file(&shared, &parts.headers, &parts.method, parts.uri.path()).await {
        Ok((kind, bytes)) => reply(StatusCode::OK, kind, bytes, parts.method == Method::HEAD),
        Err(e) => {
            let status = StatusCode::from_u16(e.code.http_status())
                .unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
            let mut response = reply(status, TEXT, b"", false);
            if e.code == Code::MethodNotAllowed {
                let allow = HeaderValue::from_static("GET, HEAD");
                response.headers_mut().insert(ALLOW, allow);
            }
            response
        }
    };
    page_headers(response.headers_mut(), arrived);
    response
}

/// The listed file `path` names, or the refusal: the guards of the web UI
/// first, then the path, then the method.
async fn file(
    shared: &Arc<Shared>,
    headers: &HeaderMap,
    method: &Method,
    path: &str,
) -> Result<(&'static str, &'static [u8]), Refusal> {
    guards::header_count(headers, shared.limits.headers_max)?;
    named_host(shared, headers).await?;
    let (_, kind, bytes) = FILES
        .iter()
        .find(|(listed, _, _)| *listed == path)
        .ok_or_else(|| Refusal::new(Code::NotFound, "no such file"))?;
    if !matches!(*method, Method::GET | Method::HEAD) {
        return Err(Refusal::new(Code::MethodNotAllowed, "GET or HEAD"));
    }
    Ok((kind, bytes))
}

fn reply(
    status: StatusCode,
    kind: &'static str,
    bytes: &'static [u8],
    head: bool,
) -> Response<Body> {
    let sent = if head { &[][..] } else { bytes };
    let reply = Reply::bytes(status, kind, sent);
    let mut response = Response::new(reply.body);
    *response.status_mut() = reply.status;
    *response.headers_mut() = reply.headers;
    let headers = response.headers_mut();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static(kind));
    headers.insert(CONTENT_LENGTH, HeaderValue::from(bytes.len()));
    response
}

/// The page's Content-Security-Policy. The one connection beside its own
/// files is the stream: the address the page itself came from, at the port
/// of any sandbox. `index.html` repeats the policy for the Android app with
/// every https address, and a browser holds the page to both.
fn policy(arrived: Option<IpAddr>) -> String {
    let stream = match arrived.map(|a| a.to_canonical()) {
        Some(IpAddr::V4(address)) => format!(" https://{address}:*"),
        _ => String::new(),
    };
    format!(
        "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'{stream}; \
         media-src 'self' blob: mediastream:; worker-src 'self'; base-uri 'none'; \
         form-action 'none'; frame-ancestors 'none'"
    )
}

/// The headers of every answer on this side.
fn page_headers(headers: &mut HeaderMap, arrived: Option<IpAddr>) {
    if let Ok(policy) = HeaderValue::from_str(&policy(arrived)) {
        headers.insert(HeaderName::from_static("content-security-policy"), policy);
    }
    for (name, value) in [
        ("x-content-type-options", "nosniff"),
        ("x-frame-options", "DENY"),
        ("referrer-policy", "no-referrer"),
        ("cross-origin-resource-policy", "same-origin"),
    ] {
        headers.insert(
            HeaderName::from_static(name),
            HeaderValue::from_static(value),
        );
    }
    // Page and web UI are one version: a page kept over an update would
    // speak another hand-over than the web UI that opens it.
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use podstage_testkit::covers;

    use super::*;

    #[test]
    fn test_the_list_is_the_pages_folder() {
        covers!("F-BRS-06");
        let folder = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../clients/android/app/src/main/assets/play");
        let mut there: Vec<String> = std::fs::read_dir(&folder)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .map(|n| match n.as_str() {
                "index.html" => "/".to_owned(),
                _ => format!("/{n}"),
            })
            .collect();
        there.sort();
        let mut listed: Vec<&str> = FILES.iter().map(|(path, _, _)| *path).collect();
        listed.sort_unstable();
        assert_eq!(listed, there);
    }

    #[test]
    fn test_a_failed_renewal_is_tried_again_after_an_hour() {
        covers!("F-BRS-10");
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("host");
        let file = folder.join("stream-page.json");
        let start = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000);
        let held = cert::open(&file, "desk", start).unwrap();
        let page = StreamPage {
            file: file.clone(),
            name: "desk".to_owned(),
            held: Mutex::new(Some(held)),
            retry_at: Mutex::new(None),
        };
        // A file where the folder belongs takes no certificate; the one in
        // use serves on.
        std::fs::remove_file(&file).unwrap();
        std::fs::remove_dir(&folder).unwrap();
        std::fs::write(&folder, "").unwrap();
        let due = start + Duration::from_secs(3640 * 24 * 3600);
        assert!(page.acceptor(due).is_some());
        // Any client can connect: a try for each would fill the journal.
        std::fs::remove_file(&folder).unwrap();
        for minutes in [0, 1, 59] {
            assert!(
                page.acceptor(due + Duration::from_secs(minutes * 60))
                    .is_some()
            );
            assert!(!file.exists(), "tried again after {minutes} minutes");
        }
        assert!(page.acceptor(due + Duration::from_secs(3600)).is_some());
        assert!(file.exists());
    }

    #[test]
    fn test_the_stream_is_reached_at_the_address_the_page_came_from_only() {
        covers!("F-BRS-06");
        let at = |ip: &str| policy(Some(ip.parse().unwrap()));
        assert!(
            at("192.0.2.7").contains("connect-src 'self' https://192.0.2.7:*;"),
            "{}",
            at("192.0.2.7")
        );
        // An IPv4 client of a dual stack listener.
        assert_eq!(at("::ffff:192.0.2.7"), at("192.0.2.7"));
        assert!(at("::1").contains("connect-src 'self';"));
        assert!(policy(None).contains("connect-src 'self';"));
    }
}
