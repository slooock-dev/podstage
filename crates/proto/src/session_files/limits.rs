//! The `limits` of `contracts/session-files-v1.json`: `<Object>.bytes` is
//! the most a reader reads of that file (it refuses a longer one, the log
//! is read from its end), `<Object>[.<field>].items` the most entries of
//! that list or map, `<Object>.depth` the deepest nesting of blocks in a
//! text file, `<Object>.wait` the most milliseconds a taker waits for that
//! lock (for `ProtonChangeFile` the flock of its folder). The reader of the
//! file checks each before it uses the content; a file a game can write is
//! read only within them, and no taker waits without a bound for a lock a
//! game can hold. A wait bounds one lock: an operation that takes several
//! in turn waits at most the number of locks times the wait.

pub const SESSION_FILE_BYTES: u64 = 65_536;
pub const STREAM_FILE_BYTES: u64 = 16_384;
pub const STATS_FILE_BYTES: u64 = 16_384;
pub const PERF_FILE_BYTES: u64 = 4096;
pub const LAUNCH_FILE_BYTES: u64 = 4096;

pub const GAMES_FILE_BYTES: u64 = 8_388_608;
pub const GAMES_FILE_GAMES_ITEMS: u64 = 4096;
pub const PLAYED_FILE_BYTES: u64 = 1_048_576;
pub const PLAYED_FILE_ITEMS: u64 = 4096;
pub const GAME_APPIDS_FILE_BYTES: u64 = 1_048_576;
pub const GAME_APPIDS_FILE_ITEMS: u64 = 4096;
pub const OWN_PREFIX_STAMPS_FILE_BYTES: u64 = 1_048_576;
pub const OWN_PREFIX_STAMPS_FILE_ITEMS: u64 = 4096;
pub const PLAYING_FILE_BYTES: u64 = 16_384;
pub const REQUEST_FILE_BYTES: u64 = 4096;
pub const ANSWER_FILE_BYTES: u64 = 65_536;
pub const REFUSED_FILE_BYTES: u64 = 4096;
pub const SAVES_ELSEWHERE_FILE_BYTES: u64 = 1_048_576;
pub const SAVES_ELSEWHERE_FILE_ITEMS: u64 = 4096;
pub const AUTOSTART_FILE_BYTES: u64 = 64;
pub const COMPAT_BASELINE_FILE_BYTES: u64 = 1_048_576;
pub const COMPAT_BASELINE_FILE_DEPTH: u64 = 8;

pub const LOCK_HOLDER_FILE_BYTES: u64 = 4096;
/// The runner's wait for a prefix or save lock (R-PLK-02).
pub const LOCK_FILE_WAIT: u64 = 1000;
/// Every taker's wait for a vault lock; then the vault is busy elsewhere.
pub const VAULT_LOCK_FILE_WAIT: u64 = 60_000;
/// The host's wait for a game's backups lock (R-PLK-07).
pub const BACKUPS_LOCK_FILE_WAIT: u64 = 5000;
/// The service's wait for the flock of a game's folder around `proton-change`.
pub const PROTON_CHANGE_FILE_WAIT: u64 = 5000;

pub const VAULT_PAIRS_FILE_BYTES: u64 = 1_048_576;
pub const VAULT_PAIRS_FILE_ITEMS: u64 = 1024;
pub const RETIRED_PAIRS_FILE_BYTES: u64 = 1_048_576;
pub const RETIRED_PAIRS_FILE_ITEMS: u64 = 1024;
pub const VAULT_STATE_FILE_BYTES: u64 = 67_108_864;
pub const VAULT_STATE_FILE_PAIRS_ITEMS: u64 = 1024;
pub const PAIR_STATE_MANIFEST_ITEMS: u64 = 200_000;
/// A longer `running.tree` reads as null: it holds the post.
pub const RUNNING_MARKER_TREE_ITEMS: u64 = 4096;
pub const VAULT_LOG_FILE_BYTES: u64 = 1_048_576;
pub const SNAPSHOT_IDENTITY_FILE_BYTES: u64 = 65_536;

pub const BACKUPS_FILE_BYTES: u64 = 4_194_304;
pub const BACKUPS_FILE_ITEMS: u64 = 10_000;
pub const SWITCH_FILE_BYTES: u64 = 4_194_304;
pub const SWITCH_FILE_OTHERS_ITEMS: u64 = 4096;
pub const SWITCH_FILE_KEPT_ITEMS: u64 = 4096;
pub const SWITCH_FILE_KEPT_WHY_ITEMS: u64 = 4096;
pub const SWITCH_FILE_VAULTS_ITEMS: u64 = 4096;
pub const SWITCH_FILE_ROOTS_ITEMS: u64 = 4096;
pub const SWITCH_FILE_ASIDE_ITEMS: u64 = 4096;
pub const SWITCH_FILE_OWN_ITEMS: u64 = 4096;
pub const SWITCH_FILE_OWN_FILES_ITEMS: u64 = 100_000;
pub const JOURNAL_FILE_BYTES: u64 = 4_194_304;
pub const PROTON_BUILD_FILE_BYTES: u64 = 4096;
pub const PROTON_CHANGE_FILE_BYTES: u64 = 4096;
pub const COPIER_FILE_BYTES: u64 = 4096;

/// The `limits` of the contract file, by name, sorted.
pub const ALL: &[(&str, u64)] = &[
    ("AnswerFile.bytes", ANSWER_FILE_BYTES),
    ("AutostartFile.bytes", AUTOSTART_FILE_BYTES),
    ("BackupsFile.bytes", BACKUPS_FILE_BYTES),
    ("BackupsFile.items", BACKUPS_FILE_ITEMS),
    ("BackupsLockFile.wait", BACKUPS_LOCK_FILE_WAIT),
    ("CompatBaselineFile.bytes", COMPAT_BASELINE_FILE_BYTES),
    ("CompatBaselineFile.depth", COMPAT_BASELINE_FILE_DEPTH),
    ("CopierFile.bytes", COPIER_FILE_BYTES),
    ("GameAppidsFile.bytes", GAME_APPIDS_FILE_BYTES),
    ("GameAppidsFile.items", GAME_APPIDS_FILE_ITEMS),
    ("GamesFile.bytes", GAMES_FILE_BYTES),
    ("GamesFile.games.items", GAMES_FILE_GAMES_ITEMS),
    ("JournalFile.aside.items", SWITCH_FILE_ASIDE_ITEMS),
    ("JournalFile.bytes", JOURNAL_FILE_BYTES),
    ("JournalFile.kept.items", SWITCH_FILE_KEPT_ITEMS),
    ("JournalFile.kept_why.items", SWITCH_FILE_KEPT_WHY_ITEMS),
    ("JournalFile.others.items", SWITCH_FILE_OTHERS_ITEMS),
    ("JournalFile.own.items", SWITCH_FILE_OWN_ITEMS),
    ("JournalFile.own_files.items", SWITCH_FILE_OWN_FILES_ITEMS),
    ("JournalFile.roots.items", SWITCH_FILE_ROOTS_ITEMS),
    ("JournalFile.vaults.items", SWITCH_FILE_VAULTS_ITEMS),
    ("LaunchFile.bytes", LAUNCH_FILE_BYTES),
    ("LockFile.wait", LOCK_FILE_WAIT),
    ("LockHolderFile.bytes", LOCK_HOLDER_FILE_BYTES),
    ("OwnPrefixStampsFile.bytes", OWN_PREFIX_STAMPS_FILE_BYTES),
    ("OwnPrefixStampsFile.items", OWN_PREFIX_STAMPS_FILE_ITEMS),
    ("PairState.manifest.items", PAIR_STATE_MANIFEST_ITEMS),
    ("PerfFile.bytes", PERF_FILE_BYTES),
    ("PlayedFile.bytes", PLAYED_FILE_BYTES),
    ("PlayedFile.items", PLAYED_FILE_ITEMS),
    ("PlayingFile.bytes", PLAYING_FILE_BYTES),
    ("ProtonBuildFile.bytes", PROTON_BUILD_FILE_BYTES),
    ("ProtonChangeFile.bytes", PROTON_CHANGE_FILE_BYTES),
    ("ProtonChangeFile.wait", PROTON_CHANGE_FILE_WAIT),
    ("RefusedFile.bytes", REFUSED_FILE_BYTES),
    ("RequestFile.bytes", REQUEST_FILE_BYTES),
    ("RetiredPairsFile.bytes", RETIRED_PAIRS_FILE_BYTES),
    ("RetiredPairsFile.items", RETIRED_PAIRS_FILE_ITEMS),
    ("RunningMarker.tree.items", RUNNING_MARKER_TREE_ITEMS),
    ("SavesElsewhereFile.bytes", SAVES_ELSEWHERE_FILE_BYTES),
    ("SavesElsewhereFile.items", SAVES_ELSEWHERE_FILE_ITEMS),
    ("SessionFile.bytes", SESSION_FILE_BYTES),
    ("SnapshotIdentityFile.bytes", SNAPSHOT_IDENTITY_FILE_BYTES),
    ("StatsFile.bytes", STATS_FILE_BYTES),
    ("StreamFile.bytes", STREAM_FILE_BYTES),
    ("SwitchFile.aside.items", SWITCH_FILE_ASIDE_ITEMS),
    ("SwitchFile.bytes", SWITCH_FILE_BYTES),
    ("SwitchFile.kept.items", SWITCH_FILE_KEPT_ITEMS),
    ("SwitchFile.kept_why.items", SWITCH_FILE_KEPT_WHY_ITEMS),
    ("SwitchFile.others.items", SWITCH_FILE_OTHERS_ITEMS),
    ("SwitchFile.own.items", SWITCH_FILE_OWN_ITEMS),
    ("SwitchFile.own_files.items", SWITCH_FILE_OWN_FILES_ITEMS),
    ("SwitchFile.roots.items", SWITCH_FILE_ROOTS_ITEMS),
    ("SwitchFile.vaults.items", SWITCH_FILE_VAULTS_ITEMS),
    ("VaultLockFile.wait", VAULT_LOCK_FILE_WAIT),
    ("VaultLogFile.bytes", VAULT_LOG_FILE_BYTES),
    ("VaultPairsFile.bytes", VAULT_PAIRS_FILE_BYTES),
    ("VaultPairsFile.items", VAULT_PAIRS_FILE_ITEMS),
    ("VaultStateFile.bytes", VAULT_STATE_FILE_BYTES),
    ("VaultStateFile.pairs.items", VAULT_STATE_FILE_PAIRS_ITEMS),
];
