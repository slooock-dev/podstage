//! Typed calls for the routes the surfaces use. Method names are the
//! route ids with `_` for `.`; a path capture is a `&str` argument in path
//! order; a route whose request is `Empty` takes no request argument. A
//! route that starts a job answers `JobStarted`; read the job with
//! [`Client::wait_job`]. Every other route that takes a JSON body or none
//! and answers JSON is called through [`Client::call`] or
//! [`Client::call_with`]. Not callable through the client: the art upload
//! `games.art_store` (an image body) and the art picture `games.art`; a
//! page or file route is no API call.

use podstage_proto::api::{
    AccessAsk, AccessCancel, AccessPoll, AccessPollState, AccessTicket, Device, Empty, FinishLogin,
    GameLibrary, HandoverDone, Hello, Job, JobStarted, LocalTicket, LocalTicketRequest,
    LoginRequest, NativeTicket, PairRequest, PendingList, PinRequest, PreviewQuery, Sandbox,
    SandboxList, SandboxNew, SandboxPatch, ServiceStatus, StartCheck, StartRequest, State,
    SteamGames, SteamGamesQuery, SteamLibrary, SteamOrderRequest, SteamWork, StopRequest,
    StreamRequest, Token, UpdateInfo, UpdateInstall,
};

use crate::{Client, ClientError};

impl Client {
    /// The newest preview picture of the session (`PNG`).
    pub fn play_preview(&self, req: &PreviewQuery) -> Result<Vec<u8>, ClientError> {
        self.call_bytes("play.preview", &[], req)
    }

    pub fn open_hello(&self) -> Result<Hello, ClientError> {
        self.call_at("open.hello", &[], &Empty {})
    }

    pub fn auth_pair(&self, req: &PairRequest) -> Result<Token, ClientError> {
        self.call_at("auth.pair", &[], req)
    }

    pub fn auth_request(&self, req: &AccessAsk) -> Result<AccessTicket, ClientError> {
        self.call_at("auth.request", &[], req)
    }

    pub fn auth_request_poll(&self, req: &AccessPoll) -> Result<AccessPollState, ClientError> {
        self.call_at("auth.request_poll", &[], req)
    }

    pub fn auth_request_cancel(&self, req: &AccessCancel) -> Result<Empty, ClientError> {
        self.call_at("auth.request_cancel", &[], req)
    }

    /// Nothing is left to do about an offer of this host.
    pub fn auth_handover_done(&self, req: &HandoverDone) -> Result<Empty, ClientError> {
        self.call_at("auth.handover_done", &[], req)
    }

    /// A ticket for a local web session and the address that trades it;
    /// answers on the unix socket only.
    pub fn auth_local_ticket(&self, req: &LocalTicketRequest) -> Result<LocalTicket, ClientError> {
        self.call_at("auth.local_ticket", &[], req)
    }

    /// Pairs the Moonlight that shows `pin`; answers once its handshake
    /// ended.
    pub fn devices_pair(&self, req: &PinRequest) -> Result<Device, ClientError> {
        self.call_at("devices.pair", &[], req)
    }

    pub fn devices_pending(&self) -> Result<PendingList, ClientError> {
        self.call_at("devices.pending", &[], &Empty {})
    }

    pub fn jobs_get(&self, job: &str) -> Result<Job, ClientError> {
        self.call_at("jobs.get", &[job], &Empty {})
    }

    pub fn play_state(&self) -> Result<State, ClientError> {
        self.call_at("play.state", &[], &Empty {})
    }

    /// The installed games of the host. Only for a host whose
    /// `HostInfo.library` is true: another has no such route.
    pub fn play_library(&self) -> Result<GameLibrary, ClientError> {
        self.call_at("play.library", &[], &Empty {})
    }

    pub fn play_check(&self, req: &StartRequest) -> Result<StartCheck, ClientError> {
        self.call_at("play.check", &[], req)
    }

    /// Starts a job; its result is `Started` (read with `wait_job`).
    pub fn play_start(&self, req: &StartRequest) -> Result<JobStarted, ClientError> {
        self.call_at("play.start", &[], req)
    }

    /// Starts a job; its result is `Stopped` (read with `wait_job`).
    pub fn play_stop(&self, req: &StopRequest) -> Result<JobStarted, ClientError> {
        self.call_at("play.stop", &[], req)
    }

    /// A single-use ticket for `podstage-play`; it carries the session
    /// keys, so it goes to the player's ticket file and nowhere else.
    pub fn play_stream(&self, req: &StreamRequest) -> Result<NativeTicket, ClientError> {
        self.call_at("play.stream", &[], req)
    }

    /// Starts a job; its result is `Started` (read with `wait_job`).
    pub fn play_login(&self, req: &LoginRequest) -> Result<JobStarted, ClientError> {
        self.call_at("play.login", &[], req)
    }

    /// Starts a job; its result is `Started` (read with `wait_job`).
    pub fn play_finish_login(&self, req: &FinishLogin) -> Result<JobStarted, ClientError> {
        self.call_at("play.finish_login", &[], req)
    }

    pub fn sandboxes_list(&self) -> Result<SandboxList, ClientError> {
        self.call_at("sandboxes.list", &[], &Empty {})
    }

    pub fn sandboxes_add(&self, req: &SandboxNew) -> Result<Sandbox, ClientError> {
        self.call_at("sandboxes.add", &[], req)
    }

    pub fn sandboxes_patch(&self, sid: &str, req: &SandboxPatch) -> Result<Sandbox, ClientError> {
        self.call_at("sandboxes.patch", &[sid], req)
    }

    pub fn sandboxes_steam_library(&self) -> Result<SteamLibrary, ClientError> {
        self.call_at("sandboxes.steam_library", &[], &Empty {})
    }

    /// What the Steam account of a sandbox owns. This and the two below are
    /// for a host whose `HostInfo.steam_orders` is true.
    pub fn steam_games(&self, req: &SteamGamesQuery) -> Result<SteamGames, ClientError> {
        self.call_at("steam.games", &[], req)
    }

    /// Adds an order; the answer is the list with it.
    pub fn steam_order(&self, req: &SteamOrderRequest) -> Result<SteamWork, ClientError> {
        self.call_at("steam.order", &[], req)
    }

    pub fn steam_cancel(&self, appid: u32) -> Result<SteamWork, ClientError> {
        self.call_at("steam.cancel", &[&appid.to_string()], &Empty {})
    }

    /// Has the host ask its release server.
    pub fn setup_update(&self) -> Result<UpdateInfo, ClientError> {
        self.call_at("setup.update", &[], &Empty {})
    }

    pub fn setup_update_install(&self, req: &UpdateInstall) -> Result<JobStarted, ClientError> {
        self.call_at("setup.update_install", &[], req)
    }

    pub fn settings_service(&self) -> Result<ServiceStatus, ClientError> {
        self.call_at("settings.service", &[], &Empty {})
    }
}
