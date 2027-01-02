//! HTTP API level 2: the objects and routes of `contracts/client-v2.json`.
//!
//! Plain serde types, one module per area, each named like its contract
//! object; field meanings are in the contract's route notes and in the
//! inventory. Request objects refuse unknown keys. `ROUTES` is the route
//! table, generated from the contract (`cargo xtask routes --write`). A
//! field or route changed here without the contract file fails
//! `tests/contract.rs`; one changed in both without the service and the
//! surfaces breaks them silently at run time.

use serde::Serialize;

use crate::codes::Code;

/// A string enum of the contract: the variants, their wire strings, `ALL`
/// in declaration order and `as_str`. One list feeds all three, so a variant
/// can not be missing from `ALL`.
macro_rules! str_enum {
    ($(#[$meta:meta])* $name:ident { $($variant:ident = $s:literal,)+ }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum $name {
            $($variant,)+
            /// A value of a newer service ([`crate::unknown`]).
            Other($crate::unknown::Text),
        }

        impl $name {
            /// Every known value, in declaration order.
            pub const ALL: &'static [$name] = &[$($name::$variant,)+];
        }

        $crate::unknown::open_enum_impls!($name { $($variant = $s,)+ });
    };
}

mod auth;
mod devices;
mod games;
mod games_files;
mod games_sources;
mod handover;
mod host;
mod jobs;
mod library;
pub mod limits;
mod login;
mod open;
mod play;
mod routes;
mod sandboxes;
mod saves;
mod settings;
mod setup;
mod steam;

pub use auth::*;
pub use devices::*;
pub use games::*;
pub use games_files::*;
pub use games_sources::*;
pub use handover::*;
pub use host::*;
pub use jobs::*;
pub use library::*;
pub use login::*;
pub use open::*;
pub use play::*;
pub use routes::ROUTES;
pub use sandboxes::*;
pub use saves::*;
pub use settings::*;
pub use setup::*;
pub use steam::*;

/// `hello.api`. A client with another level updates before it reads
/// anything else.
pub const API_LEVEL: u32 = 2;

/// Codes any route may answer: the transport guards, the token check (and
/// the device store it reads), the route lookup, the config load and the
/// unexpected failure.
pub const COMMON_CODES: &[Code] = &[
    Code::BadRequest,
    Code::BadJson,
    Code::BadLength,
    Code::ShortBody,
    Code::Unauthorized,
    Code::BadOrigin,
    Code::LocalOnly,
    Code::ManageOnly,
    Code::NotFound,
    Code::MethodNotAllowed,
    Code::Timeout,
    Code::LengthRequired,
    Code::TooLarge,
    Code::UnsupportedType,
    Code::WrongHost,
    Code::TooManyHeaders,
    Code::ConfigInvalid,
    Code::StoreInvalid,
    Code::Internal,
];

/// The start gates in check order, each with the answers a blocker of it
/// may carry. A blocker without answers is shown, not asked.
pub const BLOCKERS: &[(Code, &[StartAnswer])] = &[
    (Code::NotSetUp, &[]),
    (Code::NoLogin, &[]),
    (Code::SteamOff, &[]),
    (Code::LauncherImage, &[]),
    (Code::SandboxSteamOpen, &[StartAnswer::CloseSandboxSteam]),
    (Code::ResolutionNeeded, &[StartAnswer::Resolution]),
    (Code::HostLock, &[StartAnswer::Force]),
    (
        Code::DesktopSteam,
        &[
            StartAnswer::ConfirmDesktopSteam,
            StartAnswer::AlwaysCloseDesktopSteam,
        ],
    ),
    (
        Code::DesktopSteamAccount,
        &[
            StartAnswer::ConfirmDesktopSteam,
            StartAnswer::LeaveOutTakenOver,
        ],
    ),
    (Code::GpuUnknown, &[]),
    (Code::ImageMissing, &[]),
    (Code::OtherSession, &[]),
    (Code::MaxSessions, &[]),
    (Code::LibraryRwExclusive, &[]),
    (Code::SameAccount, &[]),
    (Code::SharedRwPath, &[]),
    (Code::NoAnswer, &[]),
    (Code::Busy, &[]),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub enum Method {
    #[serde(rename = "GET")]
    Get,
    #[serde(rename = "POST")]
    Post,
    #[serde(rename = "PATCH")]
    Patch,
    #[serde(rename = "DELETE")]
    Delete,
}

impl Method {
    pub const fn as_str(self) -> &'static str {
        match self {
            Method::Get => "GET",
            Method::Post => "POST",
            Method::Patch => "PATCH",
            Method::Delete => "DELETE",
        }
    }
}

/// Who may call a route: `Open` without a token, `Device` with a token over
/// TCP, `Manage` with the token of a device whose right is manage, `Local`
/// a local caller only (the unix socket or a local web session), `Socket`
/// the unix socket only: a local web session is refused there, so no TCP
/// request mints what makes a local caller. A local caller also passes
/// `Device` and `Manage`.
///
/// A route that names none is `Manage` ([`Route::new`]): a new route is
/// closed to a device that only plays until the contract opens it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Caller {
    Open,
    Device,
    Manage,
    Local,
    Socket,
}

impl Caller {
    /// A device caller is refused: `Local` and `Socket`.
    pub const fn refuses_devices(self) -> bool {
        matches!(self, Caller::Local | Caller::Socket)
    }
}

/// The request body: none (GET; the request object is the query), a JSON
/// object, or a raw `image/png` or `image/jpeg` body.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Body {
    None,
    Json,
    Image,
}

/// The response body: a JSON object, a page, a PNG, a PNG or JPEG, or a
/// file of the static tree or the client package.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Media {
    Json,
    Html,
    Png,
    Image,
    File,
}

/// The job lane of a route that starts a job. `Session` is the lane of the
/// request's sandbox (`session:<sid>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub enum Lane {
    #[serde(rename = "session:<sid>")]
    Session,
    #[serde(rename = "maintenance")]
    Maintenance,
    #[serde(rename = "checks")]
    Checks,
}

/// One route. `request`, `response` and `result` name contract objects;
/// a route with a `lane` answers 202 `JobStarted`, its job's result is
/// `result` and `read` is the route that reads it. `codes` are the route's
/// own refusals, `job_codes` those a failed job carries; `COMMON_CODES`
/// come on top.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Route {
    pub id: &'static str,
    pub method: Method,
    pub path: &'static str,
    pub caller: Caller,
    pub body: Body,
    pub request: Option<&'static str>,
    pub response: Option<&'static str>,
    pub status: u16,
    pub media: Media,
    pub lane: Option<Lane>,
    pub result: Option<&'static str>,
    pub read: Option<&'static str>,
    pub codes: &'static [Code],
    pub job_codes: &'static [Code],
}

impl Route {
    const fn new(id: &'static str, method: Method, path: &'static str) -> Route {
        let body = match method {
            Method::Get => Body::None,
            _ => Body::Json,
        };
        Route {
            id,
            method,
            path,
            caller: Caller::Manage,
            body,
            request: None,
            response: None,
            status: 200,
            media: Media::Json,
            lane: None,
            result: None,
            read: None,
            codes: &[],
            job_codes: &[],
        }
    }

    const fn open(self) -> Route {
        Route {
            caller: Caller::Open,
            ..self
        }
    }

    const fn device(self) -> Route {
        Route {
            caller: Caller::Device,
            ..self
        }
    }

    const fn local(self) -> Route {
        Route {
            caller: Caller::Local,
            ..self
        }
    }

    const fn socket(self) -> Route {
        Route {
            caller: Caller::Socket,
            ..self
        }
    }

    const fn image_body(self) -> Route {
        Route {
            body: Body::Image,
            ..self
        }
    }

    const fn req(self, object: &'static str) -> Route {
        Route {
            request: Some(object),
            ..self
        }
    }

    const fn res(self, object: &'static str) -> Route {
        Route {
            response: Some(object),
            ..self
        }
    }

    const fn created(self) -> Route {
        Route {
            status: 201,
            ..self
        }
    }

    const fn media(self, media: Media) -> Route {
        Route { media, ..self }
    }

    /// A job route: 202 `JobStarted`, the result read through `jobs.get`.
    const fn job(self, lane: Lane, result: &'static str) -> Route {
        Route {
            lane: Some(lane),
            result: Some(result),
            read: Some("jobs.get"),
            response: Some("JobStarted"),
            status: 202,
            ..self
        }
    }

    const fn read(self, route: &'static str) -> Route {
        Route {
            read: Some(route),
            ..self
        }
    }

    const fn codes(self, codes: &'static [Code]) -> Route {
        Route { codes, ..self }
    }

    const fn job_codes(self, job_codes: &'static [Code]) -> Route {
        Route { job_codes, ..self }
    }
}

/// `skip_serializing_if` of request flags: a false flag is left out.
fn is_false(b: &bool) -> bool {
    !*b
}
