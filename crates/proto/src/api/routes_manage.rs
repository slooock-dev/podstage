//! Management routes of games, saves, setup and settings, in the order of
//! `contracts/client-v2.json`; `routes.rs` puts them after the others.

use crate::codes::Code::*;

use super::{Lane, Media, Method, Route};

pub(super) const MANAGE: &[Route] = &[
    Route::new("games.list", Method::Get, "/api/v1/games")
        .res("GameList")
        .codes(&[Invalid]),
    Route::new("games.add", Method::Post, "/api/v1/games")
        .req("GameNew")
        .res("GameSaved")
        .created()
        .codes(&[Invalid, IdHasData, ConfirmNeeded, Busy]),
    Route::new("games.leftover", Method::Get, "/api/v1/games/leftover")
        .res("LeftoverList")
        .codes(&[Invalid]),
    Route::new("games.save", Method::Patch, "/api/v1/games/{game}")
        .req("GamePatch")
        .res("GameSaved")
        .codes(&[Invalid, ConfirmNeeded, MoveUnfinished, Busy]),
    Route::new("games.delete", Method::Delete, "/api/v1/games/{game}")
        .req("GameDelete")
        .res("GameDeleted")
        .codes(&[
            Invalid,
            LockBusy,
            MoveUnfinished,
            SessionRunning,
            OtherSession,
            NoAnswer,
            Busy,
        ]),
    Route::new("games.status", Method::Get, "/api/v1/games/{game}/status")
        .res("GameStatus")
        .codes(&[Invalid]),
    Route::new(
        "games.proton_change_clear",
        Method::Delete,
        "/api/v1/games/{game}/proton-change",
    )
    .req("Empty")
    .res("Empty")
    .codes(&[Invalid, Busy]),
    Route::new(
        "games.membership",
        Method::Patch,
        "/api/v1/sandboxes/{sid}/games/{game}",
    )
    .req("GameMembership")
    .res("MembershipSaved")
    .codes(&[Invalid, LastSandbox, ConfirmNeeded, Busy]),
    Route::new(
        "games.sources",
        Method::Post,
        "/api/v1/game-sources/{source}",
    )
    .req("SourceScan")
    .job(Lane::Checks, "SourceRows")
    .codes(&[Invalid, Forbidden, Busy])
    .job_codes(&[SourceUnreadable, Forbidden]),
    Route::new("games.batch", Method::Post, "/api/v1/games/batch")
        .req("BatchAdd")
        .job(Lane::Maintenance, "BatchResult")
        .codes(&[Invalid, ConfirmNeeded, Busy])
        .job_codes(&[ConfirmNeeded]),
    Route::new("games.prefix", Method::Post, "/api/v1/games/{game}/prefix")
        .req("PrefixChange")
        .job(Lane::Maintenance, "PrefixReport")
        .codes(&[Invalid, KeepSyncNeeded, Busy])
        .job_codes(&[
            SessionRunning,
            OtherSession,
            NoAnswer,
            Busy,
            LockBusy,
            SaveConflict,
            SavePending,
            PairOutsidePrefix,
            DesktopUsesPrefix,
            MoveUnfinished,
            GamesDir,
            NotSwitchable,
            KeepSyncNeeded,
            PrefixChangeFailed,
        ]),
    Route::new("games.detach", Method::Post, "/api/v1/games/{game}/detach")
        .req("Empty")
        .job(Lane::Maintenance, "PrefixReport")
        .codes(&[Invalid, NotInPlace, Busy])
        .job_codes(&[
            NotInPlace,
            SessionRunning,
            OtherSession,
            NoAnswer,
            Busy,
            LockBusy,
            SaveConflict,
            SavePending,
            PairOutsidePrefix,
            DesktopUsesPrefix,
            MoveUnfinished,
            GamesDir,
            NotSwitchable,
            KeepSyncNeeded,
            PrefixChangeFailed,
        ]),
    Route::new(
        "games.source_check",
        Method::Post,
        "/api/v1/games/{game}/update-from-source",
    )
    .req("Empty")
    .job(Lane::Checks, "SourceUpdate")
    .codes(&[Invalid, NoSource, Busy])
    .job_codes(&[NoSource, SourceGone, SourceUnreadable]),
    Route::new(
        "games.source_apply",
        Method::Post,
        "/api/v1/games/{game}/update-from-source/apply",
    )
    .req("SourceApply")
    .job(Lane::Maintenance, "SourceUpdate")
    .codes(&[Invalid, NoSource, Busy])
    .job_codes(&[
        NoSource,
        SourceGone,
        SourceUnreadable,
        MoveUnfinished,
        ConfirmNeeded,
    ]),
    Route::new("games.backups", Method::Get, "/api/v1/games/{game}/backups")
        .req("BackupQuery")
        .res("BackupList")
        .codes(&[Invalid]),
    Route::new(
        "games.backup_delete",
        Method::Delete,
        "/api/v1/games/{game}/backups/{index}",
    )
    .req("BackupDelete")
    .job(Lane::Maintenance, "Backup")
    .codes(&[Invalid, Busy])
    .job_codes(&[BackupKept, BackupChanged, NotFound, MoveUnfinished]),
    Route::new("games.art", Method::Get, "/api/v1/games/{game}/art/{slot}")
        .req("ArtQuery")
        .media(Media::Image)
        .codes(&[Invalid]),
    Route::new(
        "games.art_store",
        Method::Post,
        "/api/v1/games/{game}/art/{slot}",
    )
    .image_body()
    .res("ArtStored")
    .codes(&[Invalid]),
    Route::new(
        "games.art_discard",
        Method::Delete,
        "/api/v1/games/{game}/art",
    )
    .req("Empty")
    .res("Empty")
    .codes(&[Invalid]),
    Route::new("games.mo2", Method::Get, "/api/v1/sandboxes/{sid}/mo2")
        .req("Mo2Query")
        .res("Mo2Starts")
        .codes(&[Invalid, Forbidden]),
    Route::new(
        "games.own_add",
        Method::Post,
        "/api/v1/sandboxes/{sid}/games/own-add",
    )
    .req("OwnAdd")
    .res("OwnLine")
    .codes(&[Invalid]),
    Route::new(
        "games.own_reset",
        Method::Post,
        "/api/v1/sandboxes/{sid}/games/{game}/own-reset",
    )
    .req("OwnPath")
    .res("OwnFile")
    .codes(&[Invalid, OwnRefused, OwnFailed, Forbidden, TooLarge, NotText]),
    Route::new(
        "games.own_read",
        Method::Get,
        "/api/v1/sandboxes/{sid}/games/{game}/own-file",
    )
    .req("OwnPath")
    .res("OwnText")
    .codes(&[Invalid, OwnRefused, OwnFailed, Forbidden, TooLarge, NotText]),
    Route::new(
        "games.own_write",
        Method::Post,
        "/api/v1/sandboxes/{sid}/games/{game}/own-file",
    )
    .req("OwnWrite")
    .res("OwnFile")
    .codes(&[Invalid, OwnRefused, OwnFailed, Forbidden, TooLarge, NotText]),
    Route::new("games.fs", Method::Get, "/api/v1/fs")
        .req("FsQuery")
        .res("FsListing")
        .codes(&[Invalid, Forbidden]),
    Route::new(
        "saves.status",
        Method::Get,
        "/api/v1/sandboxes/{sid}/games/{game}/saves",
    )
    .res("SaveStatus")
    .codes(&[Invalid]),
    Route::new(
        "saves.command",
        Method::Post,
        "/api/v1/sandboxes/{sid}/games/{game}/saves",
    )
    .req("SaveCommand")
    .res("SaveMessage")
    .codes(&[
        Invalid,
        NoSaves,
        SaveSyncOff,
        NotShown,
        SaveRefused,
        LockBusy,
        Busy,
        NoAnswer,
        SessionRunning,
        OtherSession,
    ]),
    Route::new(
        "saves.candidates",
        Method::Post,
        "/api/v1/sandboxes/{sid}/games/{game}/save-candidates",
    )
    .req("SaveCandidatesRequest")
    .job(Lane::Checks, "SaveCandidates")
    .codes(&[Invalid, Forbidden, Busy])
    .job_codes(&[Forbidden, NotFound]),
    Route::new("setup.doctor_run", Method::Post, "/api/v1/doctor")
        .req("Empty")
        .job(Lane::Checks, "DoctorReport")
        .read("setup.doctor")
        .codes(&[Invalid, Busy]),
    Route::new("setup.doctor", Method::Get, "/api/v1/doctor")
        .res("DoctorReport")
        .codes(&[Invalid]),
    Route::new("setup.plan_run", Method::Post, "/api/v1/setup/plan")
        .req("Empty")
        .job(Lane::Checks, "SetupPlan")
        .read("setup.plan")
        .codes(&[Invalid, Busy]),
    Route::new("setup.plan", Method::Get, "/api/v1/setup/plan")
        .res("SetupPlan")
        .codes(&[Invalid]),
    Route::new("setup.fix_plan", Method::Get, "/api/v1/doctor/fix")
        .req("FixQuery")
        .res("FixPlan")
        .codes(&[Invalid, NothingToFix]),
    Route::new("setup.fix", Method::Post, "/api/v1/doctor/fix")
        .req("FixRequest")
        .job(Lane::Maintenance, "FixResult")
        .codes(&[Invalid, NothingToFix, OwnUnit, Busy])
        .job_codes(&[FixFailed, BuildFailed, NothingToFix, Busy]),
    Route::new("setup.fix_all", Method::Post, "/api/v1/doctor/fix-all")
        .req("Empty")
        .job(Lane::Maintenance, "FixAll")
        .codes(&[Invalid, Busy]),
    Route::new("setup.fix_run", Method::Post, "/api/v1/doctor/fix-run")
        .local()
        .req("FixRun")
        .job(Lane::Maintenance, "RootRun")
        .codes(&[Invalid, NothingToFix, Busy])
        .job_codes(&[
            NoAgent,
            Dismissed,
            NoAnswer,
            FixFailed,
            NothingToFix,
            Invalid,
        ]),
    Route::new("setup.applied", Method::Post, "/api/v1/doctor/applied")
        .req("AppliedRequest")
        .res("Applied")
        .codes(&[Invalid]),
    Route::new("setup.image_build", Method::Post, "/api/v1/image/build")
        .req("Empty")
        .job(Lane::Maintenance, "ImageBuilt")
        .codes(&[Invalid, Busy])
        .job_codes(&[BuildFailed, Busy]),
    Route::new("setup.image_prune", Method::Post, "/api/v1/image/prune")
        .req("Empty")
        .job(Lane::Maintenance, "Pruned")
        .codes(&[Invalid, SessionRunning, NoAnswer, Busy])
        .job_codes(&[SessionRunning, NoAnswer, Busy]),
    Route::new("setup.update", Method::Post, "/api/v1/update")
        .req("Empty")
        .res("UpdateInfo")
        .codes(&[Invalid, UpdateFailed]),
    Route::new(
        "setup.uninstall_inventory",
        Method::Get,
        "/api/v1/uninstall",
    )
    .req("UninstallRequest")
    .res("UninstallInventory")
    .codes(&[Invalid, NoAnswer]),
    Route::new("setup.uninstall", Method::Post, "/api/v1/uninstall")
        .req("UninstallRequest")
        .res("UninstallHandoff")
        .codes(&[
            Invalid,
            UninstallScheduled,
            HandoffFailed,
            SessionRunning,
            OtherSession,
            NoAnswer,
            SandboxSteamOpen,
            SavePending,
            Busy,
        ]),
    Route::new("setup.uninstall_run", Method::Post, "/api/v1/uninstall/run")
        .local()
        .req("UninstallRequest")
        .job(Lane::Maintenance, "RootRun")
        .codes(&[
            Invalid,
            UninstallScheduled,
            SessionRunning,
            OtherSession,
            NoAnswer,
            SandboxSteamOpen,
            SavePending,
            Busy,
        ])
        .job_codes(&[
            NoAgent,
            Dismissed,
            NoAnswer,
            FixFailed,
            NothingToFix,
            Invalid,
            UninstallScheduled,
            SessionRunning,
            SavePending,
            OtherSession,
            SandboxSteamOpen,
        ]),
    Route::new("settings.get", Method::Get, "/api/v1/settings")
        .res("Settings")
        .codes(&[Invalid]),
    Route::new("settings.patch", Method::Patch, "/api/v1/settings")
        .req("SettingsPatch")
        .res("Settings")
        .codes(&[Invalid, UnitFailed, Busy, PortBusy]),
    Route::new(
        "settings.hint_dismiss",
        Method::Post,
        "/api/v1/hint/dismiss",
    )
    .req("Empty")
    .res("Empty")
    .codes(&[Invalid]),
    Route::new("settings.service", Method::Get, "/api/v1/service")
        .res("ServiceStatus")
        .codes(&[Invalid]),
    Route::new("settings.quit", Method::Post, "/api/v1/service/quit")
        .local()
        .req("ServiceQuit")
        .res("Empty")
        .codes(&[Invalid, SessionRunning, NoAnswer, Busy]),
    Route::new(
        "settings.appimage_place",
        Method::Post,
        "/api/v1/appimage/place",
    )
    .local()
    .req("Empty")
    .job(Lane::Maintenance, "AppImagePlaced")
    .codes(&[Invalid, NotFound, NothingToFix, Busy])
    .job_codes(&[NotFound, NothingToFix, TargetExists, MoveFailed]),
];
