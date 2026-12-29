//! One typed call per route of `contracts/client-v2.json` that answers JSON
//! or an image. Method names are the route ids with `_` for `.`; a path
//! capture is a `&str` argument in path order; a route whose request is
//! `Empty` takes no request argument. A route that starts a job answers
//! `JobStarted`; read the job with [`Client::wait_job`]. A route that
//! answers a page or a file (the static tree, the client package) is not an
//! API call. [`CALLS`] lists the route ids covered, and a test compares it
//! with the route table, so a route added to the contract without a call
//! here fails.

use podstage_proto::api::{
    AccessAsk, AccessCancel, AccessPoll, AccessPollState, AccessRequestList, AccessTicket,
    AdoptCheck, Adoptable, AdoptableList, Applied, AppliedRequest, ArtQuery, ArtStored,
    BackupDelete, BackupList, BackupQuery, BatchAdd, ConnectInfo, ConnectRequest, Device,
    DeviceList, DevicePatch, DoctorReport, Empty, FinishLogin, FixPlan, FixQuery, FixRequest,
    FixRun, FsListing, FsQuery, GameDelete, GameDeleted, GameList, GameMembership, GameNew,
    GamePatch, GameSaved, GameStatus, Hello, HomeRootMove, HostLoginFinish, HostLoginPrepare,
    Invite, InviteRequest, Job, JobStarted, LeftoverList, LocalTicket, LocalTicketRequest, LogPage,
    LogQuery, LoginRequest, MembershipSaved, Mo2Query, Mo2Starts, NativeTicket, OwnAdd, OwnFile,
    OwnLine, OwnPath, OwnText, OwnWrite, PairRequest, PendingList, PinRequest, PrefixChange,
    PreviewQuery, Sandbox, SandboxDelete, SandboxList, SandboxNew, SandboxPatch, SandboxRename,
    SaveCandidatesRequest, SaveCommand, SaveMessage, SaveStatus, ServiceQuit, ServiceStatus,
    Settings, SettingsPatch, SetupPlan, Sizes, SourceApply, SourceScan, StartCheck, StartRequest,
    State, SteamLibrary, StopRequest, StreamRequest, Token, UninstallHandoff, UninstallInventory,
    UninstallRequest, UpdateInfo,
};

use crate::{Client, ClientError};

/// The route ids with a typed call.
pub const CALLS: &[&str] = &[
    "open.hello",
    "auth.pair",
    "auth.request",
    "auth.request_poll",
    "auth.request_cancel",
    "auth.invite",
    "auth.logout",
    "auth.local_ticket",
    "devices.list",
    "devices.rename",
    "devices.revoke",
    "devices.requests",
    "devices.allow",
    "devices.deny",
    "devices.pair",
    "devices.pending",
    "jobs.get",
    "play.state",
    "play.check",
    "play.start",
    "play.stop",
    "play.preview",
    "play.logs",
    "play.stream",
    "play.connect",
    "play.login",
    "play.finish_login",
    "sandboxes.list",
    "sandboxes.add",
    "sandboxes.adoptable",
    "sandboxes.adopt_check",
    "sandboxes.patch",
    "sandboxes.rename",
    "sandboxes.delete",
    "sandboxes.clear_overlay",
    "sandboxes.sizes_run",
    "sandboxes.sizes",
    "sandboxes.host_login_prepare",
    "sandboxes.host_login_finish",
    "sandboxes.host_login_run",
    "sandboxes.move_root",
    "sandboxes.steam_library",
    "games.list",
    "games.add",
    "games.leftover",
    "games.save",
    "games.delete",
    "games.status",
    "games.proton_change_clear",
    "games.membership",
    "games.sources",
    "games.batch",
    "games.prefix",
    "games.detach",
    "games.source_check",
    "games.source_apply",
    "games.backups",
    "games.backup_delete",
    "games.art",
    "games.art_store",
    "games.art_discard",
    "games.mo2",
    "games.own_add",
    "games.own_reset",
    "games.own_read",
    "games.own_write",
    "games.fs",
    "saves.status",
    "saves.command",
    "saves.candidates",
    "setup.doctor_run",
    "setup.doctor",
    "setup.plan_run",
    "setup.plan",
    "setup.fix_plan",
    "setup.fix",
    "setup.fix_all",
    "setup.fix_run",
    "setup.applied",
    "setup.image_build",
    "setup.image_prune",
    "setup.update",
    "setup.uninstall_inventory",
    "setup.uninstall",
    "setup.uninstall_run",
    "settings.appimage_place",
    "settings.get",
    "settings.patch",
    "settings.hint_dismiss",
    "settings.service",
    "settings.quit",
];

impl Client {
    /// The newest preview picture of the session (`PNG`).
    pub fn play_preview(&self, req: &PreviewQuery) -> Result<Vec<u8>, ClientError> {
        self.call_bytes("play.preview", &[], req)
    }

    /// A game's art of one slot (`PNG` or `JPEG`).
    pub fn games_art(
        &self,
        game: &str,
        slot: &str,
        req: &ArtQuery,
    ) -> Result<Vec<u8>, ClientError> {
        self.call_bytes("games.art", &[game, slot], req)
    }

    /// Stores `bytes` as a game's art of `slot`; `content_type` is
    /// `image/png` or `image/jpeg`.
    pub fn games_art_store(
        &self,
        game: &str,
        slot: &str,
        content_type: &str,
        bytes: &[u8],
    ) -> Result<ArtStored, ClientError> {
        self.call_image("games.art_store", &[game, slot], content_type, bytes)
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

    pub fn auth_invite(&self, req: &InviteRequest) -> Result<Invite, ClientError> {
        self.call_at("auth.invite", &[], req)
    }

    pub fn auth_logout(&self) -> Result<Empty, ClientError> {
        self.call_at("auth.logout", &[], &Empty {})
    }

    /// A ticket for a local web session and the address that trades it;
    /// answers on the unix socket only.
    pub fn auth_local_ticket(&self, req: &LocalTicketRequest) -> Result<LocalTicket, ClientError> {
        self.call_at("auth.local_ticket", &[], req)
    }

    pub fn devices_list(&self) -> Result<DeviceList, ClientError> {
        self.call_at("devices.list", &[], &Empty {})
    }

    /// Name and sandboxes of a device, in one write.
    pub fn devices_rename(&self, device: &str, req: &DevicePatch) -> Result<Device, ClientError> {
        self.call_at("devices.rename", &[device], req)
    }

    pub fn devices_revoke(&self, device: &str) -> Result<Empty, ClientError> {
        self.call_at("devices.revoke", &[device], &Empty {})
    }

    pub fn devices_requests(&self) -> Result<AccessRequestList, ClientError> {
        self.call_at("devices.requests", &[], &Empty {})
    }

    pub fn devices_allow(&self, request: &str) -> Result<Empty, ClientError> {
        self.call_at("devices.allow", &[request], &Empty {})
    }

    pub fn devices_deny(&self, request: &str) -> Result<Empty, ClientError> {
        self.call_at("devices.deny", &[request], &Empty {})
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

    pub fn play_logs(&self, req: &LogQuery) -> Result<LogPage, ClientError> {
        self.call_at("play.logs", &[], req)
    }

    /// A single-use ticket for `podstage-play`; it carries the session
    /// keys, so it goes to the player's ticket file and nowhere else.
    pub fn play_stream(&self, req: &StreamRequest) -> Result<NativeTicket, ClientError> {
        self.call_at("play.stream", &[], req)
    }

    pub fn play_connect(&self, req: &ConnectRequest) -> Result<ConnectInfo, ClientError> {
        self.call_at("play.connect", &[], req)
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

    pub fn sandboxes_adoptable(&self) -> Result<AdoptableList, ClientError> {
        self.call_at("sandboxes.adoptable", &[], &Empty {})
    }

    pub fn sandboxes_adopt_check(&self, req: &AdoptCheck) -> Result<Adoptable, ClientError> {
        self.call_at("sandboxes.adopt_check", &[], req)
    }

    pub fn sandboxes_patch(&self, sid: &str, req: &SandboxPatch) -> Result<Sandbox, ClientError> {
        self.call_at("sandboxes.patch", &[sid], req)
    }

    pub fn sandboxes_rename(&self, sid: &str, req: &SandboxRename) -> Result<Sandbox, ClientError> {
        self.call_at("sandboxes.rename", &[sid], req)
    }

    /// Starts a job; its result is `SandboxDeleted` (read with `wait_job`).
    pub fn sandboxes_delete(
        &self,
        sid: &str,
        req: &SandboxDelete,
    ) -> Result<JobStarted, ClientError> {
        self.call_at("sandboxes.delete", &[sid], req)
    }

    /// Starts a job; its result is `Empty` (read with `wait_job`).
    pub fn sandboxes_clear_overlay(&self, sid: &str) -> Result<JobStarted, ClientError> {
        self.call_at("sandboxes.clear_overlay", &[sid], &Empty {})
    }

    /// Starts a job; its result is `Sizes` (read with `wait_job`).
    pub fn sandboxes_sizes_run(&self, sid: &str) -> Result<JobStarted, ClientError> {
        self.call_at("sandboxes.sizes_run", &[sid], &Empty {})
    }

    pub fn sandboxes_sizes(&self, sid: &str) -> Result<Sizes, ClientError> {
        self.call_at("sandboxes.sizes", &[sid], &Empty {})
    }

    /// Starts a job; its result is `HostLoginLaunch` (read with `wait_job`).
    pub fn sandboxes_host_login_prepare(
        &self,
        sid: &str,
        req: &HostLoginPrepare,
    ) -> Result<JobStarted, ClientError> {
        self.call_at("sandboxes.host_login_prepare", &[sid], req)
    }

    /// Starts a job; its result is `HostLoginDone` (read with `wait_job`).
    pub fn sandboxes_host_login_finish(
        &self,
        sid: &str,
        req: &HostLoginFinish,
    ) -> Result<JobStarted, ClientError> {
        self.call_at("sandboxes.host_login_finish", &[sid], req)
    }

    /// Starts a job; its result is `HostLoginDone` (read with `wait_job`).
    pub fn sandboxes_host_login_run(&self, sid: &str) -> Result<JobStarted, ClientError> {
        self.call_at("sandboxes.host_login_run", &[sid], &Empty {})
    }

    /// Starts a job; its result is `HomeRoot` (read with `wait_job`).
    pub fn sandboxes_move_root(&self, req: &HomeRootMove) -> Result<JobStarted, ClientError> {
        self.call_at("sandboxes.move_root", &[], req)
    }

    pub fn sandboxes_steam_library(&self) -> Result<SteamLibrary, ClientError> {
        self.call_at("sandboxes.steam_library", &[], &Empty {})
    }

    pub fn games_list(&self) -> Result<GameList, ClientError> {
        self.call_at("games.list", &[], &Empty {})
    }

    pub fn games_add(&self, req: &GameNew) -> Result<GameSaved, ClientError> {
        self.call_at("games.add", &[], req)
    }

    pub fn games_leftover(&self) -> Result<LeftoverList, ClientError> {
        self.call_at("games.leftover", &[], &Empty {})
    }

    pub fn games_save(&self, game: &str, req: &GamePatch) -> Result<GameSaved, ClientError> {
        self.call_at("games.save", &[game], req)
    }

    pub fn games_delete(&self, game: &str, req: &GameDelete) -> Result<GameDeleted, ClientError> {
        self.call_at("games.delete", &[game], req)
    }

    pub fn games_status(&self, game: &str) -> Result<GameStatus, ClientError> {
        self.call_at("games.status", &[game], &Empty {})
    }

    pub fn games_proton_change_clear(&self, game: &str) -> Result<Empty, ClientError> {
        self.call_at("games.proton_change_clear", &[game], &Empty {})
    }

    pub fn games_membership(
        &self,
        sid: &str,
        game: &str,
        req: &GameMembership,
    ) -> Result<MembershipSaved, ClientError> {
        self.call_at("games.membership", &[sid, game], req)
    }

    /// Starts a job; its result is `SourceRows` (read with `wait_job`).
    pub fn games_sources(&self, source: &str, req: &SourceScan) -> Result<JobStarted, ClientError> {
        self.call_at("games.sources", &[source], req)
    }

    /// Starts a job; its result is `BatchResult` (read with `wait_job`).
    pub fn games_batch(&self, req: &BatchAdd) -> Result<JobStarted, ClientError> {
        self.call_at("games.batch", &[], req)
    }

    /// Starts a job; its result is `PrefixReport` (read with `wait_job`).
    pub fn games_prefix(&self, game: &str, req: &PrefixChange) -> Result<JobStarted, ClientError> {
        self.call_at("games.prefix", &[game], req)
    }

    /// Starts a job; its result is `PrefixReport` (read with `wait_job`).
    pub fn games_detach(&self, game: &str) -> Result<JobStarted, ClientError> {
        self.call_at("games.detach", &[game], &Empty {})
    }

    /// Starts a job; its result is `SourceUpdate` (read with `wait_job`).
    pub fn games_source_check(&self, game: &str) -> Result<JobStarted, ClientError> {
        self.call_at("games.source_check", &[game], &Empty {})
    }

    /// Starts a job; its result is `SourceUpdate` (read with `wait_job`).
    pub fn games_source_apply(
        &self,
        game: &str,
        req: &SourceApply,
    ) -> Result<JobStarted, ClientError> {
        self.call_at("games.source_apply", &[game], req)
    }

    pub fn games_backups(&self, game: &str, req: &BackupQuery) -> Result<BackupList, ClientError> {
        self.call_at("games.backups", &[game], req)
    }

    /// Starts a job; its result is `Backup` (read with `wait_job`).
    pub fn games_backup_delete(
        &self,
        game: &str,
        index: &str,
        req: &BackupDelete,
    ) -> Result<JobStarted, ClientError> {
        self.call_at("games.backup_delete", &[game, index], req)
    }

    pub fn games_art_discard(&self, game: &str) -> Result<Empty, ClientError> {
        self.call_at("games.art_discard", &[game], &Empty {})
    }

    pub fn games_mo2(&self, sid: &str, req: &Mo2Query) -> Result<Mo2Starts, ClientError> {
        self.call_at("games.mo2", &[sid], req)
    }

    pub fn games_own_add(&self, sid: &str, req: &OwnAdd) -> Result<OwnLine, ClientError> {
        self.call_at("games.own_add", &[sid], req)
    }

    pub fn games_own_reset(
        &self,
        sid: &str,
        game: &str,
        req: &OwnPath,
    ) -> Result<OwnFile, ClientError> {
        self.call_at("games.own_reset", &[sid, game], req)
    }

    pub fn games_own_read(
        &self,
        sid: &str,
        game: &str,
        req: &OwnPath,
    ) -> Result<OwnText, ClientError> {
        self.call_at("games.own_read", &[sid, game], req)
    }

    pub fn games_own_write(
        &self,
        sid: &str,
        game: &str,
        req: &OwnWrite,
    ) -> Result<OwnFile, ClientError> {
        self.call_at("games.own_write", &[sid, game], req)
    }

    pub fn games_fs(&self, req: &FsQuery) -> Result<FsListing, ClientError> {
        self.call_at("games.fs", &[], req)
    }

    pub fn saves_status(&self, sid: &str, game: &str) -> Result<SaveStatus, ClientError> {
        self.call_at("saves.status", &[sid, game], &Empty {})
    }

    pub fn saves_command(
        &self,
        sid: &str,
        game: &str,
        req: &SaveCommand,
    ) -> Result<SaveMessage, ClientError> {
        self.call_at("saves.command", &[sid, game], req)
    }

    /// Starts a job; its result is `SaveCandidates` (read with `wait_job`).
    pub fn saves_candidates(
        &self,
        sid: &str,
        game: &str,
        req: &SaveCandidatesRequest,
    ) -> Result<JobStarted, ClientError> {
        self.call_at("saves.candidates", &[sid, game], req)
    }

    /// Starts a job; its result is `DoctorReport` (read with `wait_job`).
    pub fn setup_doctor_run(&self) -> Result<JobStarted, ClientError> {
        self.call_at("setup.doctor_run", &[], &Empty {})
    }

    pub fn setup_doctor(&self) -> Result<DoctorReport, ClientError> {
        self.call_at("setup.doctor", &[], &Empty {})
    }

    /// Starts a job; its result is `SetupPlan` (read with `wait_job`).
    pub fn setup_plan_run(&self) -> Result<JobStarted, ClientError> {
        self.call_at("setup.plan_run", &[], &Empty {})
    }

    pub fn setup_plan(&self) -> Result<SetupPlan, ClientError> {
        self.call_at("setup.plan", &[], &Empty {})
    }

    pub fn setup_fix_plan(&self, req: &FixQuery) -> Result<FixPlan, ClientError> {
        self.call_at("setup.fix_plan", &[], req)
    }

    /// Starts a job; its result is `FixResult` (read with `wait_job`).
    pub fn setup_fix(&self, req: &FixRequest) -> Result<JobStarted, ClientError> {
        self.call_at("setup.fix", &[], req)
    }

    /// Starts a job; its result is `FixAll` (read with `wait_job`).
    pub fn setup_fix_all(&self) -> Result<JobStarted, ClientError> {
        self.call_at("setup.fix_all", &[], &Empty {})
    }

    /// Starts a job; its result is `RootRun` (read with `wait_job`).
    pub fn setup_fix_run(&self, req: &FixRun) -> Result<JobStarted, ClientError> {
        self.call_at("setup.fix_run", &[], req)
    }

    pub fn setup_applied(&self, req: &AppliedRequest) -> Result<Applied, ClientError> {
        self.call_at("setup.applied", &[], req)
    }

    /// Starts a job; its result is `ImageBuilt` (read with `wait_job`).
    pub fn setup_image_build(&self) -> Result<JobStarted, ClientError> {
        self.call_at("setup.image_build", &[], &Empty {})
    }

    /// Starts a job; its result is `Pruned` (read with `wait_job`).
    pub fn setup_image_prune(&self) -> Result<JobStarted, ClientError> {
        self.call_at("setup.image_prune", &[], &Empty {})
    }

    pub fn setup_update(&self) -> Result<UpdateInfo, ClientError> {
        self.call_at("setup.update", &[], &Empty {})
    }

    pub fn setup_uninstall_inventory(
        &self,
        req: &UninstallRequest,
    ) -> Result<UninstallInventory, ClientError> {
        self.call_at("setup.uninstall_inventory", &[], req)
    }

    pub fn setup_uninstall(&self, req: &UninstallRequest) -> Result<UninstallHandoff, ClientError> {
        self.call_at("setup.uninstall", &[], req)
    }

    /// Starts a job; its result is `RootRun` (read with `wait_job`).
    pub fn setup_uninstall_run(&self, req: &UninstallRequest) -> Result<JobStarted, ClientError> {
        self.call_at("setup.uninstall_run", &[], req)
    }

    /// Starts a job; its result is `AppImagePlaced` (read with `wait_job`).
    pub fn settings_appimage_place(&self) -> Result<JobStarted, ClientError> {
        self.call_at("settings.appimage_place", &[], &Empty {})
    }

    pub fn settings_get(&self) -> Result<Settings, ClientError> {
        self.call_at("settings.get", &[], &Empty {})
    }

    pub fn settings_patch(&self, req: &SettingsPatch) -> Result<Settings, ClientError> {
        self.call_at("settings.patch", &[], req)
    }

    pub fn settings_hint_dismiss(&self) -> Result<Empty, ClientError> {
        self.call_at("settings.hint_dismiss", &[], &Empty {})
    }

    pub fn settings_service(&self) -> Result<ServiceStatus, ClientError> {
        self.call_at("settings.service", &[], &Empty {})
    }

    pub fn settings_quit(&self, req: &ServiceQuit) -> Result<Empty, ClientError> {
        self.call_at("settings.quit", &[], req)
    }
}
