//! The https side of the web port: the API for a device with its token,
//! and the stream page ([`page`]) for a browser.
//!
//! [`answered`] names what of the web port's routes answers here: the API
//! and the package the podstage client fetches. They pass the same pipeline
//! as over http, with every guard, right and limit of it. Every other path
//! is the page's fixed list of files; no page of the web UI is served.
//!
//! No cookie counts on this side. A browser sends the ones of the web UI
//! here as well, they ignore scheme and port, and a page this port serves
//! over https can ask for anything on it. So a request loses its cookies
//! before the pipeline sees it, an answer loses its `Set-Cookie`, and
//! [`Transport::Tls`] is a case of its own: a request here comes from the
//! device its `Authorization` header names or from nobody. No local session
//! exists here, on loopback neither.

use std::sync::Arc;

use hyper::body::Incoming;
use hyper::header::{COOKIE, SET_COOKIE};
use hyper::{Request, Response};

use super::{Shared, Transport, page, pipeline};
use crate::guards::Peer;
use crate::routes::Body;

/// The client package, at the one address the podstage client uses.
const PACKAGE: &str = "/client/podstage.AppImage";

/// Whether the pipeline answers `path` over TLS.
fn answered(path: &str) -> bool {
    path.starts_with("/api/") || path == PACKAGE
}

/// The answer to one request of a TLS client.
pub(super) async fn answer(
    shared: Arc<Shared>,
    peer: Peer,
    mut req: Request<Incoming>,
) -> Response<Body> {
    if !answered(req.uri().path()) {
        return page::answer(shared, peer.local.map(|a| a.ip()), req).await;
    }
    req.headers_mut().remove(COOKIE);
    let mut response = pipeline::answer(shared, Transport::Tls(peer), req).await;
    response.headers_mut().remove(SET_COOKIE);
    response
}

#[cfg(test)]
mod tests {
    use podstage_proto::api::ROUTES;
    use podstage_testkit::covers;

    use super::*;

    #[test]
    fn test_the_routes_answered_over_tls_are_the_api_and_the_package() {
        covers!("F-SVC-07");
        let beside: Vec<&str> = ROUTES
            .iter()
            .filter(|r| !r.path.starts_with("/api/") && answered(r.path))
            .map(|r| r.id)
            .collect();
        assert_eq!(beside, ["open.client_package"]);
        for path in ["/", "/api", "/login", "/local", "/static/api/", "*"] {
            assert!(!answered(path), "{path}");
        }
    }
}
