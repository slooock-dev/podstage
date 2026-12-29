//! The route table, in the order of `contracts/client-v2.json`: open,
//! sign-in, devices, jobs, play and sandboxes here, the rest of management
//! in `routes_manage.rs`.

use crate::codes::Code::*;

use super::routes_manage::MANAGE;
use super::{Lane, Media, Method, Route};

/// Every route of `contracts/client-v2.json`, in the file's order.
pub static ROUTES: &[Route] = &ALL;

static ALL: [Route; BASE.len() + MANAGE.len()] = concat(BASE, MANAGE);

/// `a` then `b` as one array; `N` is their summed length.
const fn concat<const N: usize>(a: &[Route], b: &[Route]) -> [Route; N] {
    let mut out = [a[0]; N];
    let mut i = 0;
    while i < a.len() {
        out[i] = a[i];
        i += 1;
    }
    let mut j = 0;
    while j < b.len() {
        out[a.len() + j] = b[j];
        j += 1;
    }
    out
}

const BASE: &[Route] = &[
    Route::new("open.hello", Method::Get, "/api/v1/hello")
        .open()
        .res("Hello")
        .codes(&[Invalid]),
    Route::new("open.index", Method::Get, "/").media(Media::Html),
    Route::new("open.login", Method::Get, "/login")
        .open()
        .media(Media::Html),
    Route::new("open.invite_page", Method::Get, "/i/{code}")
        .open()
        .media(Media::Html),
    Route::new("open.static", Method::Get, "/static/{name}")
        .open()
        .media(Media::File),
    Route::new("open.static_dir", Method::Get, "/static/{dir}/{name}")
        .open()
        .media(Media::File),
    Route::new("open.static_sub", Method::Get, "/static/{dir}/{sub}/{name}")
        .open()
        .media(Media::File),
    Route::new(
        "open.client_package",
        Method::Get,
        "/client/podstage.AppImage",
    )
    .open()
    .media(Media::File)
    .codes(&[NoClientPackage, TooMany]),
    Route::new(
        "open.client_download",
        Method::Get,
        "/client/podstage-client.AppImage",
    )
    .open()
    .media(Media::File)
    .codes(&[NoClientPackage, TooMany]),
    Route::new("open.client", Method::Get, "/client")
        .open()
        .media(Media::File)
        .codes(&[NoClientPackage, TooMany]),
    Route::new("open.install_script", Method::Get, "/i/{code}/install.sh")
        .open()
        .media(Media::File)
        .codes(&[WrongHost]),
    Route::new("open.invite_client", Method::Get, "/i/{code}/client")
        .open()
        .media(Media::File)
        .codes(&[NoClientPackage, NotFound, TooMany]),
    Route::new("auth.pair", Method::Post, "/api/v1/auth/pair")
        .open()
        .req("PairRequest")
        .res("Token")
        .codes(&[Invalid, BadCode, NoInvite, BadDevice, Busy]),
    Route::new("auth.request", Method::Post, "/api/v1/auth/request")
        .open()
        .req("AccessAsk")
        .res("AccessTicket")
        .codes(&[
            Invalid,
            RequestsOff,
            BadDevice,
            RequestPending,
            TooMany,
            Busy,
        ]),
    Route::new(
        "auth.request_poll",
        Method::Post,
        "/api/v1/auth/request/poll",
    )
    .open()
    .req("AccessPoll")
    .res("AccessPollState")
    .codes(&[Invalid, BadDevice, Busy]),
    Route::new(
        "auth.request_cancel",
        Method::Post,
        "/api/v1/auth/request/cancel",
    )
    .open()
    .req("AccessCancel")
    .res("Empty")
    .codes(&[Invalid, Busy]),
    Route::new("auth.invite", Method::Post, "/api/v1/auth/invite")
        .req("InviteRequest")
        .res("Invite")
        .codes(&[Invalid, Busy]),
    Route::new("auth.logout", Method::Post, "/api/v1/auth/logout")
        .req("Empty")
        .res("Empty")
        .codes(&[Invalid, Busy]),
    Route::new(
        "auth.local_ticket",
        Method::Post,
        "/api/v1/auth/local-ticket",
    )
    .socket()
    .req("LocalTicketRequest")
    .res("LocalTicket")
    .codes(&[Invalid]),
    Route::new("auth.local_open", Method::Get, "/local")
        .open()
        .req("LocalOpen")
        .media(Media::Html),
    Route::new("devices.list", Method::Get, "/api/v1/auth/devices")
        .res("DeviceList")
        .codes(&[Invalid]),
    Route::new(
        "devices.rename",
        Method::Patch,
        "/api/v1/auth/devices/{device}",
    )
    .req("DevicePatch")
    .res("Device")
    .codes(&[Invalid, BadDevice, Busy]),
    Route::new(
        "devices.revoke",
        Method::Delete,
        "/api/v1/auth/devices/{device}",
    )
    .req("Empty")
    .res("Empty")
    .codes(&[Invalid, Busy]),
    Route::new("devices.requests", Method::Get, "/api/v1/auth/requests")
        .res("AccessRequestList")
        .codes(&[Invalid]),
    Route::new(
        "devices.allow",
        Method::Post,
        "/api/v1/auth/requests/{request}/allow",
    )
    .req("Empty")
    .res("Empty")
    .codes(&[Invalid, RequestsOff, Busy]),
    Route::new(
        "devices.deny",
        Method::Post,
        "/api/v1/auth/requests/{request}/deny",
    )
    .req("Empty")
    .res("Empty")
    .codes(&[Invalid, Busy]),
    Route::new("devices.pair", Method::Post, "/api/v1/auth/devices/pair")
        .req("PinRequest")
        .res("Device")
        .codes(&[
            Invalid,
            HostOffline,
            ImageMissing,
            NoPending,
            PairFailed,
            TooMany,
            Busy,
        ]),
    Route::new(
        "devices.pending",
        Method::Get,
        "/api/v1/auth/devices/pending",
    )
    .res("PendingList")
    .codes(&[Invalid, HostOffline, ImageMissing]),
    Route::new("jobs.get", Method::Get, "/api/v1/jobs/{job}")
        .res("Job")
        .codes(&[Invalid]),
    Route::new("play.state", Method::Get, "/api/v1/state")
        .res("State")
        .codes(&[Invalid]),
    Route::new("play.check", Method::Post, "/api/v1/session/check")
        .req("StartRequest")
        .res("StartCheck")
        .codes(&[Invalid, Forbidden]),
    Route::new("play.start", Method::Post, "/api/v1/session/start")
        .req("StartRequest")
        .job(Lane::Session, "Started")
        .codes(&[Invalid, Forbidden, Blocked, Busy])
        .job_codes(&[
            Forbidden,
            Blocked,
            Busy,
            PortBusy,
            SessionDied,
            ImageMissing,
            GpuUnknown,
            NoAnswer,
            DesktopSteamCloseFailed,
            SandboxSteamCloseFailed,
            SandboxSteamOpen,
            Invalid,
            TargetExists,
            OtherSession,
        ]),
    Route::new("play.stop", Method::Post, "/api/v1/session/stop")
        .req("StopRequest")
        .job(Lane::Session, "Stopped")
        .codes(&[Invalid, Forbidden, Busy])
        .job_codes(&[Forbidden, NoAnswer, Busy]),
    Route::new("play.login", Method::Post, "/api/v1/session/login")
        .req("LoginRequest")
        .job(Lane::Session, "Started")
        .codes(&[Invalid, Forbidden, Blocked, Busy])
        .job_codes(&[
            Forbidden,
            Blocked,
            Busy,
            PortBusy,
            SessionDied,
            ImageMissing,
            GpuUnknown,
            NoAnswer,
            DesktopSteamCloseFailed,
            SandboxSteamCloseFailed,
            SandboxSteamOpen,
            Invalid,
            OtherSession,
        ]),
    Route::new(
        "play.finish_login",
        Method::Post,
        "/api/v1/session/finish-login",
    )
    .req("FinishLogin")
    .job(Lane::Session, "Started")
    .codes(&[Invalid, Forbidden, Blocked, Busy, NotRunning])
    .job_codes(&[
        Forbidden,
        Blocked,
        Busy,
        NotRunning,
        PortBusy,
        SessionDied,
        ImageMissing,
        GpuUnknown,
        NoAnswer,
        DesktopSteamCloseFailed,
        SandboxSteamCloseFailed,
        SandboxSteamOpen,
        Invalid,
        OtherSession,
    ]),
    Route::new("play.preview", Method::Get, "/api/v1/session/preview.png")
        .req("PreviewQuery")
        .media(Media::Png)
        .codes(&[Invalid, Forbidden, NoPreview]),
    Route::new("play.logs", Method::Get, "/api/v1/logs")
        .req("LogQuery")
        .res("LogPage")
        .codes(&[Invalid, Forbidden]),
    Route::new("play.stream", Method::Post, "/api/v1/session/stream")
        .req("StreamRequest")
        .res("NativeTicket|BrowserTicket")
        .codes(&[
            Invalid,
            Forbidden,
            NotRunning,
            Busy,
            NoAnswer,
            SessionDied,
            ImageMissing,
            GpuUnknown,
        ]),
    Route::new("play.connect", Method::Post, "/api/v1/session/connect")
        .req("ConnectRequest")
        .res("ConnectInfo")
        .codes(&[Invalid, Forbidden]),
    Route::new("sandboxes.list", Method::Get, "/api/v1/sandboxes")
        .res("SandboxList")
        .codes(&[Invalid]),
    Route::new("sandboxes.add", Method::Post, "/api/v1/sandboxes")
        .req("SandboxNew")
        .res("Sandbox")
        .created()
        .codes(&[Invalid, Forbidden]),
    Route::new(
        "sandboxes.adoptable",
        Method::Get,
        "/api/v1/sandboxes/adoptable",
    )
    .res("AdoptableList")
    .codes(&[Invalid]),
    Route::new(
        "sandboxes.adopt_check",
        Method::Post,
        "/api/v1/sandboxes/adopt-check",
    )
    .req("AdoptCheck")
    .res("Adoptable")
    .codes(&[Invalid, Forbidden]),
    Route::new("sandboxes.patch", Method::Patch, "/api/v1/sandboxes/{sid}")
        .req("SandboxPatch")
        .res("Sandbox")
        .codes(&[Invalid, SessionRunning, OtherSession, NoAnswer, Busy]),
    Route::new(
        "sandboxes.rename",
        Method::Post,
        "/api/v1/sandboxes/{sid}/rename",
    )
    .req("SandboxRename")
    .res("Sandbox")
    .codes(&[
        Invalid,
        SandboxSteamOpen,
        SavePending,
        MoveFailed,
        SessionRunning,
        OtherSession,
        NoAnswer,
        Busy,
    ]),
    Route::new(
        "sandboxes.delete",
        Method::Delete,
        "/api/v1/sandboxes/{sid}",
    )
    .req("SandboxDelete")
    .job(Lane::Maintenance, "SandboxDeleted")
    .codes(&[
        Invalid,
        SandboxSteamOpen,
        SavePending,
        SessionRunning,
        OtherSession,
        NoAnswer,
        Busy,
    ])
    .job_codes(&[
        DeleteFailed,
        SandboxSteamOpen,
        SavePending,
        SessionRunning,
        OtherSession,
        NoAnswer,
        Busy,
        Invalid,
    ]),
    Route::new(
        "sandboxes.clear_overlay",
        Method::Post,
        "/api/v1/sandboxes/{sid}/clear-overlay",
    )
    .req("Empty")
    .job(Lane::Maintenance, "Empty")
    .codes(&[
        Invalid,
        SandboxSteamOpen,
        SessionRunning,
        OtherSession,
        NoAnswer,
        Busy,
    ])
    .job_codes(&[
        DeleteFailed,
        SandboxSteamOpen,
        SessionRunning,
        OtherSession,
        NoAnswer,
        Busy,
        Invalid,
    ]),
    Route::new(
        "sandboxes.sizes_run",
        Method::Post,
        "/api/v1/sandboxes/{sid}/sizes",
    )
    .req("Empty")
    .job(Lane::Maintenance, "Sizes")
    .read("sandboxes.sizes")
    .codes(&[Invalid, Busy]),
    Route::new(
        "sandboxes.sizes",
        Method::Get,
        "/api/v1/sandboxes/{sid}/sizes",
    )
    .res("Sizes")
    .codes(&[Invalid]),
    Route::new(
        "sandboxes.host_login_prepare",
        Method::Post,
        "/api/v1/sandboxes/{sid}/host-login/prepare",
    )
    .local()
    .req("HostLoginPrepare")
    .job(Lane::Session, "HostLoginLaunch")
    .codes(&[
        Invalid,
        Blocked,
        Busy,
        SessionRunning,
        OtherSession,
        NoAnswer,
    ])
    .job_codes(&[
        Blocked,
        DesktopSteamCloseFailed,
        SessionRunning,
        OtherSession,
        NoAnswer,
        Busy,
        Invalid,
    ]),
    Route::new(
        "sandboxes.host_login_finish",
        Method::Post,
        "/api/v1/sandboxes/{sid}/host-login/finish",
    )
    .local()
    .req("HostLoginFinish")
    .job(Lane::Session, "HostLoginDone")
    .codes(&[Invalid, Busy, LeaseEnded])
    .job_codes(&[
        SandboxSteamOpen,
        SessionRunning,
        OtherSession,
        NoAnswer,
        Busy,
        LeaseEnded,
        Invalid,
    ]),
    Route::new(
        "sandboxes.host_login_run",
        Method::Post,
        "/api/v1/sandboxes/{sid}/host-login/run",
    )
    .local()
    .req("Empty")
    .job(Lane::Session, "HostLoginDone")
    .codes(&[
        Invalid,
        Blocked,
        Busy,
        SessionRunning,
        OtherSession,
        NoAnswer,
        NoDisplay,
    ])
    .job_codes(&[
        Blocked,
        DesktopSteamCloseFailed,
        SessionRunning,
        OtherSession,
        NoAnswer,
        Busy,
        Invalid,
        NoDisplay,
        UnitFailed,
        SandboxSteamOpen,
        LeaseEnded,
    ]),
    Route::new(
        "sandboxes.move_root",
        Method::Post,
        "/api/v1/settings/home-root",
    )
    .local()
    .req("HomeRootMove")
    .job(Lane::Maintenance, "HomeRoot")
    .codes(&[
        Invalid,
        SandboxSteamOpen,
        SessionRunning,
        OtherSession,
        NoAnswer,
        Busy,
    ])
    .job_codes(&[
        MoveFailed,
        Invalid,
        SandboxSteamOpen,
        SessionRunning,
        OtherSession,
        NoAnswer,
        Busy,
    ]),
    Route::new(
        "sandboxes.steam_library",
        Method::Get,
        "/api/v1/steam/library",
    )
    .res("SteamLibrary")
    .codes(&[Invalid]),
];
