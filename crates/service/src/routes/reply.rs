//! What a handler answers: a [`Reply`], or a [`Refusal`] the service sends
//! as `{"error": ...}` under the code's status.

use std::any::Any;
use std::fmt;
use std::io;
use std::ops::{Deref, DerefMut};
use std::pin::Pin;
use std::task::{Context, Poll};

use hyper::body::{Body as HttpBody, Bytes, Frame, SizeHint};
use hyper::header::{CACHE_CONTROL, CONTENT_TYPE, ETAG, HeaderName, HeaderValue, LOCATION};
use hyper::{HeaderMap, StatusCode};
use podstage_core::error::Error;
use podstage_proto::api::JobStarted;
use podstage_proto::{ApiError, Code};
use serde::Serialize;

use crate::static_files::{FileBody, WebFile, matches_etag};

/// A handler's result.
pub type Answer = Result<Reply, Refusal>;

/// A refusal on its way to the client: an [`ApiError`], boxed so the
/// `Result` of every guard and handler stays a pointer wide. `?` takes a
/// core error (through the core's mapping to `ApiError`) and an
/// `ApiError` alike.
#[derive(Debug)]
pub struct Refusal(Box<ApiError>);

impl Refusal {
    pub fn new(code: Code, detail: impl Into<String>) -> Refusal {
        Refusal(Box::new(ApiError::new(code, detail)))
    }

    pub fn into_inner(self) -> ApiError {
        *self.0
    }
}

impl From<ApiError> for Refusal {
    fn from(e: ApiError) -> Refusal {
        Refusal(Box::new(e))
    }
}

impl From<Error> for Refusal {
    fn from(e: Error) -> Refusal {
        Refusal(Box::new(ApiError::from(e)))
    }
}

impl Deref for Refusal {
    type Target = ApiError;

    fn deref(&self) -> &ApiError {
        &self.0
    }
}

impl DerefMut for Refusal {
    fn deref_mut(&mut self) -> &mut ApiError {
        &mut self.0
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// A handler's answer.
pub struct Reply {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Body,
}

impl Reply {
    /// 200 with `value` as JSON.
    pub fn ok<T: Serialize>(value: &T) -> Answer {
        Reply::json(StatusCode::OK, value)
    }

    /// 202 `{"job": id}`: the answer of a route that started a job.
    pub fn started(id: String) -> Answer {
        Reply::json(StatusCode::ACCEPTED, &JobStarted { job: id })
    }

    pub fn json<T: Serialize>(status: StatusCode, value: &T) -> Answer {
        let bytes = serde_json::to_vec(value).map_err(|e| {
            Refusal::new(
                Code::Internal,
                format!("the answer does not serialise: {e}"),
            )
        })?;
        Ok(Reply::bytes(status, "application/json", bytes))
    }

    pub fn bytes(status: StatusCode, content_type: &'static str, bytes: impl Into<Bytes>) -> Reply {
        let mut headers = HeaderMap::new();
        headers.insert(CONTENT_TYPE, HeaderValue::from_static(content_type));
        Reply {
            status,
            headers,
            body: Body::Bytes(Some(bytes.into())),
        }
    }

    /// An open file, sent with the length it has now ([`FileBody`]).
    pub fn file(file: std::fs::File, content_type: &'static str) -> io::Result<Reply> {
        let body = FileBody::open(file)?;
        let mut headers = HeaderMap::new();
        headers.insert(CONTENT_TYPE, HeaderValue::from_static(content_type));
        Ok(Reply {
            status: StatusCode::OK,
            headers,
            body: Body::File(body),
        })
    }

    /// An embedded file with its ETag, revalidated on every use
    /// (`no-cache`); 304 without a body when `If-None-Match` names it.
    pub fn web_file(file: &WebFile, request: &HeaderMap) -> Reply {
        let fresh = request
            .get(hyper::header::IF_NONE_MATCH)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| matches_etag(v, &file.etag));
        let mut reply = if fresh {
            Reply {
                status: StatusCode::NOT_MODIFIED,
                headers: HeaderMap::new(),
                body: Body::Bytes(None),
            }
        } else {
            Reply::bytes(StatusCode::OK, file.content_type, file.bytes)
        };
        if let Ok(etag) = HeaderValue::from_str(&file.etag) {
            reply.headers.insert(ETAG, etag);
        }
        reply
            .headers
            .insert(CACHE_CONTROL, HeaderValue::from_static("no-cache"));
        reply
    }

    pub fn redirect(location: &'static str) -> Reply {
        let mut headers = HeaderMap::new();
        headers.insert(LOCATION, HeaderValue::from_static(location));
        Reply {
            status: StatusCode::FOUND,
            headers,
            body: Body::Bytes(None),
        }
    }

    pub fn header(mut self, name: HeaderName, value: HeaderValue) -> Reply {
        self.headers.insert(name, value);
        self
    }

    /// The reply with `hold` kept until its body is sent or the
    /// connection ends, whichever comes first.
    pub fn holding(mut self, hold: impl Any + Send + Sync) -> Reply {
        let body = std::mem::replace(&mut self.body, Body::Bytes(None));
        self.body = Body::Held(Box::new(body), Box::new(hold));
        self
    }
}

/// A response body: bytes in memory or a file from disk, or one of them
/// with what it holds until it is dropped ([`Reply::holding`]).
pub enum Body {
    Bytes(Option<Bytes>),
    File(FileBody),
    Held(Box<Body>, Box<dyn Any + Send + Sync>),
}

impl HttpBody for Body {
    type Data = Bytes;
    type Error = io::Error;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, io::Error>>> {
        match self.get_mut() {
            Body::Bytes(bytes) => Poll::Ready(bytes.take().map(|b| Ok(Frame::data(b)))),
            Body::File(file) => Pin::new(file).poll_frame(cx),
            Body::Held(body, _) => Pin::new(body.as_mut()).poll_frame(cx),
        }
    }

    fn is_end_stream(&self) -> bool {
        match self {
            Body::Bytes(bytes) => bytes.is_none(),
            Body::File(file) => file.is_end_stream(),
            Body::Held(body, _) => body.is_end_stream(),
        }
    }

    fn size_hint(&self) -> SizeHint {
        match self {
            Body::Bytes(bytes) => {
                SizeHint::with_exact(bytes.as_ref().map_or(0, |b| b.len() as u64))
            }
            Body::File(file) => file.size_hint(),
            Body::Held(body, _) => body.size_hint(),
        }
    }
}
