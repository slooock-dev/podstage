//! Service limits, the `limits` of `contracts/client-v2.json`. Sizes in
//! bytes, times in the unit their name ends with.

pub const HEADERS_MAX: u64 = 64;
pub const PATH_CAPTURE_BYTES: u64 = 64;
pub const BODY_JSON_BYTES: u64 = 1048576;
pub const BODY_IMAGE_BYTES: u64 = 16777216;
pub const CONNECTIONS_MAX: u64 = 32;
pub const CONNECTIONS_PER_PEER: u64 = 16;
pub const HANDLER_S: u64 = 180;
pub const SOCKET_TIMEOUT_S: u64 = 15;
pub const DRAIN_BODY_FACTOR: u64 = 2;
pub const DRAIN_S: u64 = 5;
pub const FILE_CHUNK_BYTES: u64 = 65536;
pub const PREVIEW_BYTES_MAX: u64 = 8388608;
pub const ART_BYTES_MAX: u64 = 16777216;
pub const OWN_TEXT_BYTES_MAX: u64 = 512000;
pub const FS_ENTRIES_MAX: u64 = 2000;
pub const HOST_ALLOW_CACHE_S: u64 = 30;
pub const JOBS_KEPT: u64 = 20;
pub const JOB_LOG_LINES: u64 = 500;
pub const LOGS_LIMIT_DEFAULT: u64 = 200;
pub const LOGS_LIMIT_MAX: u64 = 1000;
pub const STATE_CACHE_MS: u64 = 1000;
pub const POLL_STATE_MS: u64 = 2000;
pub const POLL_PREVIEW_MS: u64 = 5000;
pub const POLL_JOB_MS: u64 = 1000;
pub const POLL_MISSED_MAX: u64 = 3;
pub const INVITE_TTL_S: u64 = 900;
pub const INVITE_TRIES: u64 = 5;
pub const REQUEST_TTL_S: u64 = 300;
pub const LEASE_WAIT_S: u64 = 120;
pub const LOCAL_TICKET_S: u64 = 60;
pub const LOCAL_TICKETS_MAX: u64 = 8;
pub const LOCAL_SESSIONS_MAX: u64 = 16;
/// Characters of a game's name.
pub const GAME_NAME_MAX: u64 = 128;
/// Bytes of a sandbox name (`Sid`).
pub const SANDBOX_NAME_MAX: u64 = 64;
/// Characters of a device's name.
pub const DEVICE_NAME_MAX: u64 = 40;
/// Life of an invite of a handover and of the offer that carries it.
pub const HANDOVER_TTL_S: u64 = 2592000;
/// Devices in one handover, and invites of handovers open at once.
pub const HANDOVER_DEVICES_MAX: u64 = 64;
/// Offers one device holds.
pub const HANDOVER_OFFERS_MAX: u64 = 16;

/// The `limits` of the contract file, by name.
pub const ALL: &[(&str, u64)] = &[
    ("headers_max", HEADERS_MAX),
    ("path_capture_bytes", PATH_CAPTURE_BYTES),
    ("body_json_bytes", BODY_JSON_BYTES),
    ("body_image_bytes", BODY_IMAGE_BYTES),
    ("connections_max", CONNECTIONS_MAX),
    ("connections_per_peer", CONNECTIONS_PER_PEER),
    ("handler_s", HANDLER_S),
    ("socket_timeout_s", SOCKET_TIMEOUT_S),
    ("drain_body_factor", DRAIN_BODY_FACTOR),
    ("drain_s", DRAIN_S),
    ("file_chunk_bytes", FILE_CHUNK_BYTES),
    ("preview_bytes_max", PREVIEW_BYTES_MAX),
    ("art_bytes_max", ART_BYTES_MAX),
    ("own_text_bytes_max", OWN_TEXT_BYTES_MAX),
    ("fs_entries_max", FS_ENTRIES_MAX),
    ("host_allow_cache_s", HOST_ALLOW_CACHE_S),
    ("jobs_kept", JOBS_KEPT),
    ("job_log_lines", JOB_LOG_LINES),
    ("logs_limit_default", LOGS_LIMIT_DEFAULT),
    ("logs_limit_max", LOGS_LIMIT_MAX),
    ("state_cache_ms", STATE_CACHE_MS),
    ("poll_state_ms", POLL_STATE_MS),
    ("poll_preview_ms", POLL_PREVIEW_MS),
    ("poll_job_ms", POLL_JOB_MS),
    ("poll_missed_max", POLL_MISSED_MAX),
    ("invite_ttl_s", INVITE_TTL_S),
    ("invite_tries", INVITE_TRIES),
    ("request_ttl_s", REQUEST_TTL_S),
    ("lease_wait_s", LEASE_WAIT_S),
    ("local_ticket_s", LOCAL_TICKET_S),
    ("local_tickets_max", LOCAL_TICKETS_MAX),
    ("local_sessions_max", LOCAL_SESSIONS_MAX),
    ("game_name_max", GAME_NAME_MAX),
    ("sandbox_name_max", SANDBOX_NAME_MAX),
    ("device_name_max", DEVICE_NAME_MAX),
    ("handover_ttl_s", HANDOVER_TTL_S),
    ("handover_devices_max", HANDOVER_DEVICES_MAX),
    ("handover_offers_max", HANDOVER_OFFERS_MAX),
];
