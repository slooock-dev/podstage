# Reference recordings

What the Python implementation of 0.10 computes for deterministic
functions, recorded once by `tools/golden/record.py` from the commit named in
`SOURCE`. A Rust test rebuilds a case from its `input/` and this file's
rules and compares its own result with `expected/`. The `data_files` cases
are format samples instead: a test reads or writes the file under
`expected/`, it does not replay `input/world.json`.

`MANIFEST` lists `<sha256>  <path>` for every file here except `README.md`
and `MANIFEST`. `cargo xtask gate` (step `golden`) fails on a file that is
missing, extra or changed against it, on a `tree.json` that disagrees with
its `tree/`, on a case without `case.toml`, `input/` or `expected/`, and on
a `SOURCE` other than the reference: an expected value is never edited by
hand, only recorded again, against a checkout of the commit `tests/golden/SOURCE`
names (the current tree no longer holds the reference):

    git worktree add target/golden-ref "$(cat tests/golden/SOURCE)"
    find tests/golden -mindepth 1 -maxdepth 1 ! -name README.md -exec rm -rf {} +
    PYTHONDONTWRITEBYTECODE=1 python3 tools/golden/record.py --ref-tree target/golden-ref --out tests/golden
    PYTHONDONTWRITEBYTECODE=1 python3 tools/golden/record.py --ref-tree target/golden-ref --self-check
    PYTHONDONTWRITEBYTECODE=1 python3 tools/golden/record.py --ref-tree target/golden-ref --verify

`--self-check` records twice (two hash seeds) and compares; `--verify`
records once and compares with this folder. The recorder refuses a
reference tree whose `src`, `host`, `assets`, `pyproject.toml` or reference
folders of `containers` differ from `SOURCE`.

## Layout

    SOURCE                      full hash of the reference commit
    MANIFEST                    sha256 of every other recorded file
    <area>/<case>/case.toml     area, case, function (Python module path),
                                inputs (one line), ids (inventory ids),
                                notes (normalisations, optional)
    <area>/<case>/input/        what the function saw
    <area>/<case>/expected/     what it returned and left on disk

`input/` holds one of `args.json` (call arguments), `steps.json` (a call
sequence), `case.json` (a host description) or `world.json` (an operation
log), plus `tree.json` and `tree/` where the function reads files.
`expected/` holds `result.json` (return values) and, where the function
writes files, `tree.json` and `tree/`, or one raw file (`data_files`).

JSON written by the recorder (`args.json`, `result.json`, `tree.json`, ...)
is indented by 2 with sorted keys. Every other file is the exact bytes.

## Paths

Every path is spelled below `/fix`, the fixture root. A test creates a
root `R`, writes `input/tree` below it (`/fix/x` becomes `R/x`) and replaces
`/fix` by `R` in the contents of input files and in path arguments that are
opened; it replaces `R` by `/fix` in its own output before comparing. A
path that is only a string to the function (a game's target, a library path
passed to the mount builder, an overlay home) stays `/fix`: names are hashed
from it.

Names hashed from an opened path (the overlay key and slot of a provision
upper, a prefix lock file name in `manifest` and `data_files`, an own copy
file name) are the ones of the path's `/fix` spelling. A test hashes both
spellings: it renames the `/fix`-derived names of `input/tree` to the
`R`-derived ones before the call (`provision/shared-earlier` holds such
uppers) and the `R`-derived names in its output back before comparing.

Fixture names: host user `player1` (uid 1000), host home `/fix/home/player1`,
host Steam `/fix/home/player1/.local/share/Steam`, data dir `/fix/data`,
config dir `/fix/config`, sandbox homes `/fix/sessions/stream-a` (and `-b`),
libraries `/fix/lib-a`, `/fix/lib-b`, runtime dir `/fix/run`.

## tree.json

A list sorted by the bytes of `path`. Each entry: `path`, `type` (`dir`,
`file`, `link`), `mode` (dirs and files, octal string), `size` and `sha256`
(files), `mtime_ns` (files: the input side of `shortcuts`, `manifest`,
`provision` and `saves`, and the expected side of `saves`), `target` (links;
`/fix` spelled when it points into the root, else verbatim). The bytes of
each file are under `tree/<path without /fix/>`. An empty folder exists only
in `tree.json` (git keeps no empty folder).

## Clock and names

Every wall-clock read returns 981173106 (`2001-02-03T04:05:06Z`), the time
zone is UTC. Where an input `tree.json` gives `mtime_ns`, a test sets it;
files a setup call wrote carry the clock time. Where the reference
text names one of the two stream implementations the recording has
`impl-a` (the 0.10 default) or `impl-b` (the other), in the same letter
case (`Impl-a`, `IMPL-A`); `notes` says so. A test applies the same
replacement to its own output.

## Areas

**overlay_keys**: one case `table`. `args.json` holds `data_dir` and
`rows` of `{home, library}`; `result.json` holds per row `key`, `slot`,
`overlay_root`, `upper`, `work`. No path exists: the home is resolved
lexically only (`..`, trailing slash).

**appids**: `shortcut-id` maps `{exe, name}` (exe quoted as Steam stores
it) to `appid`. `entries` maps game entries (`host_home` for `~` and
`${HOST_HOME}`) to the quoted `exe`, `appid`, `game_id64` and the session
`stub` path.

**slugs**: one case `table`, `args.json` a list of `{name, taken}`,
`result.json` the list of slugs.

**vdf_splice**: `input/tree` holds the host `config.vdf`, the sandbox
`config.vdf`, an optional `.cache/podstage/compat-baseline.vdf` and the
sandbox's compat tool links. The mirror cases run
`mirror_compat_mappings(home, steam_root)` from `args.json`, then
`ensure_compat_default(home)`; `result.json` holds `mirror` (`changed`,
`dropped`, `kept_from_session`), `compat_default_set` and the following
`default_compat_tool`. The `set-*` cases run
`set_compat_mappings(home, wanted, drop)` from `args.json`; `result.json`
holds `changed`. `expected/tree` is the sandbox's `config/` (and
`.cache/podstage` for the mirror cases). The reference keeps
session-only entries in set order: every input holds at most one, as two or
more have no reference order.

**shortcuts**: `steamsync.sync(home, games)`. `args.json` holds `home`,
`host_home`, `games_dir` and the game entries; their art paths name files
of `input/tree` (opened), their targets stay `/fix` (they feed the appid).
`input/tree` lists mtimes. `expected/tree` is the whole sandbox home after
the call (`shortcuts.vdf` byte for byte), `result.json` the sync result
(`skipped`, `added`, `updated`, `removed`, `problems`).

**data_files**: one sample per case. `expected/<file name>` holds the bytes
0.10 wrote, `expected/result.json` where (`path`) and by which `operation`;
`input/world.json` lists the game entries and the operations run in order
with their outcomes, for orientation only. In that world no host process
holds a prefix (`hostlock.prefix_users` and `host_lock_hits` answer
nothing), and the `to_shared-copy` operation runs the copy branch by force
(`prefixmove.common._same_fs` answers False, the fixtures share one file
system); `notes` repeat both. Case names:
`journal-<operation>-<n>-<step>` (every `switch.json` version an operation
wrote, in order; the `done` version moves unchanged to `journals/` as the
finished journal), `history-carry_prefixes-carry` (a carry journal, written
straight to `journals/`), `backups-<why>` (one per backup reason),
`game-appids`, `game-appids-moving`, `game-appids-after-carry`,
`own-prefix-stamps`, `vault-pairs`, `vault-state` (written by the engine),
`vault-state-merged` (the chosen sandbox's state after `to_shared`,
identities rebased onto the shared prefix), `vault-pairs-retired` (a source
vault's `pairs.json` renamed by `to_shared`), `played`,
`proton-build-record` (written by a prefix switch), `proton-build-runner`
(written by the game runner), `proton-change`, `compat-baseline`, and
`vault-from-snapshot` (`expected/tree` of the shared vault right after
`to_shared`: the merged state and each sandbox's snapshots as
`<stamp>-host-from-<sandbox>-sync` with rebased `0.json`). Values replaced
for stability are named in `notes`.

**saves**: the save engine. `input/tree` (with mtimes) holds the vault
`/fix/data/saves/stream-a/example-game`, host folders `/fix/host/saves-N`,
sandbox folders `/fix/sandbox/saves-N` and a proc view `/fix/proc`
(`self/ns/pid` link, `<pid>/stat`, a marker process's `environ` and
`cmdline`). `steps.json` holds `vault`, `pid`, `game`, `proc`, `setup` (the
engine calls that produced the input, already applied, with outcomes),
`held` (prefix lock files another process holds exclusively during the
calls) and `calls`, run in order: `pre(vault, pid, game, proc)`,
`post(vault, proc)`, `resolve(vault, keep, proc)`, `restore(vault,
snapshot, proc)`, `request(vault, keep)`, `status(vault)`,
`rebase_identities(vault, old, new)`, `names_root(vault, root)`,
`reconcile(vault, proc)` (the watcher's pass, not final). `result.json`
holds per call `call`, `args` and `returned`, or `error` (exception class)
and `message`. `expected/tree` holds the vault, host and sandbox folders
after the calls with mtimes: host and sandbox files carry the mtime the
engine gave them (a copy keeps its source's), files the vault wrote with
the clock carry 981173106 s.

**game_mounts**: `entries` and `entries-home-link` (`home_link()` returns
`player1`, `/fix/home/player1`) hold game entries in `args.json` and per entry `rows`
and `entry_rows` (`{path, writable, origin}` lists, or `{error}`), `pv_rw`,
`pv_ro`, `prefix_mode`, `outside_prefix_dir`, `compat_dir` and
`prefix_root` in `result.json`. No path exists. `merge` maps lists of
`extra_mounts` entries to the merged lists.

**manifest**: `write_session_files` for six kept games and one left out,
arguments in `args.json`. The art paths are opened: a test passes them at
its root `R`; every other path stays `/fix`. `input/tree` holds the art
files, the host Steam with its compat tool and a stale stub. `expected/tree` holds the sandbox's
`.local/share/podstage` (`games.json`, stubs, art copies) and `/fix/data`
(vault `pairs.json`); the runner and engine copies are left out.
`result.json` holds the returned lines.

**mount_rows**: `podman_run_args`. `args.json` describes the host: GPU
vendor, the stream implementation's `spec` (`full_dev`, `needs_kcmp`,
`nested_procfs`), library paths (strings), `library_rw`, extra mounts,
binds, env, data and runtime dirs, the ntsync node and the NVIDIA library
search dirs; `input/tree` holds the host files that exist (ntsync node,
CDI spec, NVIDIA libraries by ELF class). `result.json` is the argument
list without the `-e` pairs and without the image name. `full-dev-*` cases
are the implementation that binds `/dev` whole, `narrow-dev-*` the other.

**provision**: `ensure_all(stream_home, steam_root, app_ids)` from
`args.json`. `input/tree` (with mtimes) holds the host Steam, `/fix/lib-a`,
the sandbox home and `/fix/data` (overlay uppers); `expected/tree` the
sandbox home and `/fix/data` after the call; `result.json` the provision
result or `{error}`.

**seccomp**: `ensure_seccomp_profile()`. `args.json` names podman's
default profile (`default_profile`, in `input/tree`) and the derived one
(`profile`). `expected/tree` holds the derived profile (none for
`unparsable`), `result.json` the returned path.

**udev**: `stage()` for user `player1`. `expected/tree` holds the three
staged files (the static rule is a copy of `host/` of the reference),
`result.json` the staged paths, `install_shell`, `install_commands` and
`owner_rule_text`.

**firewall**: `case.json` describes the host: `stream_port_bases` (one
sandbox per base; `[]`: none, the default base applies), `web` (the web
config), `firewalld` (null: not installed; `state`, `ports`, optional
`ports_rc`, `mdns`), `ufw_conf`,
`ufw_rules`, `fix_record` and `ufw_search_dirs`; `input/tree` holds the ufw
binary, `ufw.conf`, `user.rules` and `ufw-fix.json` where present.
`firewall-cmd --state` exits 0 with `running` when `state` is `running`,
else 252; `--list-ports` exits `ports_rc` (default 0) with `ports`;
`--query-service=mdns` exits 0 with `yes` when `mdns` is `yes`, else 1 with
`mdns`. Any other program is missing (exit 127).
`result.json` holds `check_stream_firewall`, `check_mdns` and
`check_web_firewall`, each `{name, status, detail, fix}`.
