# Migrating from podstage 0.9.5 or 0.10 with an agent

The new program starts with its own config, `podstage.toml`, and reads
nothing of the old `config.toml`. Settings, sandboxes and games are carried
over once, either by the script or by hand through the command line. Both
paths below only read the old config. Both only create new files.

## Before anything else: ask, then stop the old program

Ask the person and wait for a yes before anything is stopped. First find out
what runs, without changing anything, with these commands and the old
program's own commands from its install:

```sh
systemctl --user is-active podstage-web.service podstage.service
podstage session status NAME    # once per [[sessions]] name in the old config
podman ps --filter name=podstage --format '{{.Names}}'
```

`podstage.service` is the Quadlet unit of the control container. Then ask
the person, and name in the question everything that will be stopped: each
user unit printed as `active` (`podstage-web.service`, `podstage.service`),
each sandbox whose status is `running`, and every listed container, by name.
A session that is stopped ends the game that runs in it, and with it any
state not saved. Wait for a yes. Without a yes, stop here and change nothing.

After the yes, run this, before any printed command and before the new
program starts. The old program's sessions and its user unit hold the
sandbox folders and the web port.

```sh
systemctl --user stop podstage-web.service
systemctl --user is-active podstage-web.service
```

The second command must print `inactive` (or `failed`). Then stop a running
session of the old version with the old program's own commands, from its
install:

```sh
podstage session stop NAME      # once per sandbox that runs
podstage runtime stop           # the container of any other session
```

A listed `podstage-control` is the web service in a container: stop it with
`systemctl --user stop podstage.service` when that unit is active, else with
`podman stop podstage-control`. Run the listing again:

```sh
podman ps --filter name=podstage --format '{{.Names}}'
```

It must print nothing. No root is needed. Do not continue while a unit is
active or a container is listed: report what is left and ask the person.

## What to read

- The config folder below is `$XDG_CONFIG_HOME/podstage` when
  `XDG_CONFIG_HOME` is an absolute path, else `~/.config/podstage`: the
  folder the script's `cp` line names.
- The old config: `config.toml` in the config folder. Read it, never write
  it. `config_version = 2` is 0.10 (`[[sessions]]` and top-level `[[games]]`). No
  `config_version`, or a `[[sessions.games]]` list per sandbox, is 0.9.5.
- The new config, if it exists: `podstage.toml` in the config folder.
  If it exists, ask the person and wait. Nothing here overwrites it.
- Nothing else. Do not open sandbox folders, prefixes, save vaults, device
  or pairing files.

## Path 1: the script

`tools/migrate/podstage_migrate.py` runs on Python 3.11 or newer, uses only
the standard library and imports nothing of podstage. Without a checkout, get
it from the release, which carries it as
[`podstage_migrate.py`](https://github.com/slooock-dev/podstage/releases/latest/download/podstage_migrate.py);
the commands below then name that file.

```sh
python3 tools/migrate/podstage_migrate.py OLD_CONFIG --dry-run
python3 tools/migrate/podstage_migrate.py OLD_CONFIG --out ./podstage.toml
```

- `--dry-run` prints the file and the list; it writes nothing.
- `--out` defaults to `./podstage.toml` in the current folder. The script
  refuses when that file exists, with or without `--dry-run`.
- The last section of the output is the list of what was not carried or
  was changed, by sandbox and game. Read it to the person in full. After
  it come the commands for data folders, one block in the order to run
  them; each moves a folder only when it exists and its new name is free
  or an empty folder.
- Copy the result only after the person agreed, with the `cp -n` line the
  script prints: it names the config folder the script judged by, the one
  the new program reads. `-n` keeps an existing file.

An entry the script knows the new program would refuse is left out and
listed. Add each left-out entry again with Path 2, except a sandbox left
out for its folder.

A sandbox folder the new program refuses (a sandbox HOME, the sandbox
root, or `<data folder>/homes` itself, see the rules below) holds a Steam
login and saves. Moving or re-pointing it is the person's step, never an
agent's: report the folder and the reason the script printed, ask the
person and wait. The sandbox can be carried once its folder is in none of
the refused classes; when `<data folder>/homes` is
refused, the script writes no file until then.

### First step after the copy: let the new program read the file

The new program has no command that only checks a config. `podstage
sandbox list` is the first command that loads it; run it before anything
else and before the printed commands.

```sh
podstage sandbox list
```

If it refuses with `config_invalid`, the message names the key, for a game
`game[N].<key>` with N counted from 0 over the `[[game]]` tables in the
file. The script judges `host_lock` patterns by a model of the new engine's
size and nesting limits, not by the engine itself: a key
`game[N].host_lock` that is refused means that game's pattern is too large
or too deep. Report the game, its `host_lock` pattern as written in the file
and the reason the message gives. Say that without the line a launch is no
longer blocked by a desktop process that matches the pattern, so both can
write one prefix or save folder at once and damage it.
Then ask the person and wait for their answer. Ask which: remove the line, remove the table, or
neither. A plain yes picks none of them. Make only the edit they named, run
the command again, and tell the person which game lost its lock or was
dropped. With neither, change nothing and stop here: the file does not load.
Another key is fixed by editing that key.

### The printed commands

Show the person the printed block and say what moves where: each folder, its
old name and its new one, and each empty target folder that is replaced.
Ask the person and wait for a yes; without it run none of the commands.

Run the data-folder commands after this check passes, as one block in
the order printed, before the new program's service is started and before
any session runs. The check only reads the config. A start creates empty
folders under the new names; a command replaces an empty target folder but
never moves onto one with content (it names that move on stderr and goes
on), so after a start the old data would stay behind under the old name and
the games would read empty vaults. When the folder of a renamed sandbox is
skipped that way, the commands for the game folders in it find nothing and
print nothing; the skipped line says so. The block is a subshell that
starts with `set -e` and sets `D` to the data folder the script judged by:
it stops at the first command that fails (a refused `mv`), and the shell it
is pasted into stays open. The commands need GNU coreutils
(`mv -T`). A missing source is skipped silently: the folders are made on
first use of a game or sandbox.

## Path 2: by hand

Create sandboxes and games with the commands, or write `podstage.toml`
with the mapping below. Run `podstage <command> --help` for the options a
command takes; the commands:

| Purpose | Command |
|---|---|
| New sandbox | `podstage sandbox add NAME` |
| Sandbox on an existing folder (login, library and prefixes stay) | `podstage sandbox add NAME --home DIR` |
| Change a sandbox | `podstage sandbox edit` |
| New game | `podstage game add` (options as `--help` lists them) |
| Game under its former id, with its saves, prefix and own copies | `podstage game add --id ID --adopt-data` |
| Ids with leftover data | `podstage game leftover` |
| Hide or show a game in a sandbox | `podstage game hide`, `podstage game show` |
| Game folders to scan | `podstage game dirs add` |
| Host name, session limit, same account | `podstage config host-name`, `config max-sessions`, `config same-account` |
| Mouse and keyboard of the clients (on by default), metrics | `podstage config mouse-keyboard`, `config perf-metrics` |
| Experimental features | `podstage experimental enable` |
| LAN access | `podstage web enable` |

A game keeps its saves, prefix and own copies only under the same id.
A sandbox keeps its vaults and own copies only under the same name.

## Mapping

Settings, old top-level key to new key:

| Old | New |
|---|---|
| `language` | `[app] language` |
| `sessions_home_root` | `[app] sandbox_root` (absolute, `~` or `~/...`) |
| `game_dirs` | `[app] game_dirs` |
| `tray_load`, `login_start_offered` | `[app] tray_load`, `login_start_offered` |
| `close_desktop_steam`, `close_desktop_steam_remote`, `preview_keep_last` | `[host]`, same names |
| `mouse_keyboard`, `perf_metrics`, `guide_hold_ms` | `[host]`, same names |
| `[web] enabled` and `bind = "lan"` | `[web] lan = true` |
| `[web] port`, `access_requests` | `[web]`, same names |
| `[experimental] hdr` | `[experimental] hdr = true` |
| `retired_port_bases`, other experimental keys | not carried |

Sandbox, `[[sessions]]` to `[[sandbox]]`:

| Old | New |
|---|---|
| `name` | `name` (not `adopt-check` or `adoptable`) |
| `home` | `home` (empty, one folder name, absolute, `~` or `~/...`) |
| `sunshine_port_base` | `port_base` |
| `resolution`, `dynamic_resolution`, `app_ids`, `preview_interval_s`, `extra_mounts`, `library_rw`, `steam`, `surface`, `autostart_game`, `hidden_games` | same names, `app_ids` as `apps` |
| `moonshine_fec_percent` | `fec_percent` |
| `moonshine_keyboard_layout`, `moonshine_keyboard_variant` | `keyboard_layout`, `keyboard_variant` |
| `moonshine_disconnect_grace_min` | `disconnect_grace_min` |
| `backend`, `sunshine_extra`, `stream_name` | not carried |

Game, `[[games]]` (0.10) or `[[sessions.games]]` (0.9.5) to `[[game]]`:

| Old | New |
|---|---|
| `id` | `id` (not `batch`, `leftover` or `own-add`) |
| `name`, `kind`, `target`, `args`, `workdir`, `env`, `compat_tool`, `mounts`, `art`, `host_lock`, `saves`, `own_files`, `desktop_appid`, `source`, `source_ref`, `proton_drift_ok`, `save_sync` | same names |
| native game | `prefix_mode = "none"` |
| `shared_prefix` (proton) or `prefix` (umu) | `prefix_mode = "desktop"`, `prefix_path`; with `prefix_per_sandbox` also `prefix_base = "parallel"` (the mode a save that leaves desktop returns to; left out, shared, as for every 0.9.5 game) |
| `prefix_per_sandbox`, or a prefix in `env` | `prefix_mode = "parallel"` |
| none of these (0.10, top-level `[[games]]`) | `prefix_mode = "shared"` |
| own prefix (0.9.5 game below a sandbox) | `prefix_mode = "parallel"`; a umu game also needs `env.WINEPREFIX = "${SANDBOX_HOME}/Games/umu/<GAMEID or umu-default>"`, the folder below `Games/umu` named by the game's own `GAMEID` in `env`, else `umu-default` |
| `umu_legacy_prefix` (0.10) | `prefix_mode = "parallel"` and the same `env.WINEPREFIX` |
| `autostart` (0.9.5) | `autostart_game` of that sandbox |

0.9.5 keeps a game list per sandbox. Merge them: the same id with the same
content is one game; the same id with different content gets a new id
`<id>-<sandbox>`, hidden in the other sandboxes. Entries with the same
name (case-folded), kind (a missing kind is `proton`) and target (with `~`,
`${HOST_HOME}` and `${SANDBOX_HOME}` expanded, so two spellings of one path
are one target) under different ids are one group: each sandbox keeps the
members it listed, one per Steam shortcut, and hides the others. A native
or umu shortcut id derives from the id, so such twins are both shown in one
sandbox; proton twins share a shortcut, and an `autostart_game` on a
hidden one moves to the shown one. The vault and own copies of a game
stay under the old id until moved. The per-sandbox rules above (parallel
prefix, `env.WINEPREFIX`, `source`, cleared `compat_tool` for non-proton)
apply to entries that were listed below a sandbox only; a top-level
`[[games]]` entry keeps what it stores.

The files `game-appids.json`, `own-prefix-stamps.json` and `played.json`
in a sandbox HOME are keyed by game id. Nothing here edits them, and the new core of
this build does not read them yet. A game whose id changed keeps its keys
under the old id.

## Rules the new config enforces

Check each game and sandbox against these before writing the file; an entry
that breaks one makes the whole file fail to load.

- Sandbox names and game ids may not be the reserved words above.
- The sandbox root (`sessions_home_root`, `[app] sandbox_root`) may not be
  `/`, the home directory or a folder above it, podstage's config folder
  (nor lie in it or hold it), podstage's data folder or a folder above it,
  a folder in the data folder outside its `homes/`, a folder drives mount
  in (`/mnt`, `/media`, `/var/mnt`, `/run/media` and a user's folder
  there), a folder the system empties (`/tmp`, `/var/tmp`, `/dev/shm`,
  `/run`, and below), or a system folder (`/usr`, `/etc`, `/var/lib`,
  `/root`, `/opt` itself and others). The script leaves such a root out,
  and the sandboxes kept in it with it.
- A sandbox HOME may not be `/`, the home directory or a folder above it,
  podstage's config folder (nor lie in it or hold it), the data folder or
  a folder above it, or a folder in the data folder outside its `homes/`.
  The script leaves such a sandbox out. Both rules judge a path as written
  and with its links resolved: a link to the home directory counts as the
  home directory. When `<data folder>/homes` itself resolves to a refused
  folder, no config loads and the script writes none. A refused sandbox
  folder is moved or re-pointed by the person only (see Path 1).
- `host_lock` is a Rust regex: no lookaround, no backreferences, no
  possessive quantifiers, no flags `a`, `L` or `x`; `\Z` is `\z`, `{,n}` is
  `{0,n}`, a literal `{` is `\{`, `\<` is `<`, also inside a class. An
  escaped non-ASCII character loses its backslash, also inside a class
  (`\é` is `é`, `[\é]` is `[é]`): the new engine refuses it, and with it
  the whole file. `&&` and `~~` and `[` inside a class need a backslash.
  Capturing and named
  groups are written as non-capturing groups (`(?:...)`): the lock is only
  matched. An empty group (`()`, `(?:)`) is refused. A class with `--` is
  a range in Python and a set difference in the new engine: the script
  leaves that game out; by hand, rewrite the class without the double
  dash (escape the hyphen: `\-`) and check that it still matches the same
  characters. An escaped letter or digit outside `\d \D \s \S \w \W \b
  \B \A \Z \n \r \t \f \v \a \x \u \U` is refused; inside a class
  `\b`, `\A` and `\Z` are too. Compiled size and nesting are limited:
  the script carries a pattern only when it is made of the constructs of
  its table (`CONSTRUCTS` in the script) and its size and nesting model
  allows it. Every construct the script carries has cases at the model's
  limit that the core's test loads; anything else is refused, and the game
  is left out. `$` matches before a final newline in Python and only at
  the end in the new engine; a path or command line never ends in a
  newline, so it makes no difference for `host_lock`.
- A carried `host_lock` matches what Python matched, except for the
  characters the script's table names (`difference` in `CONSTRUCTS`); the
  game's note repeats the ones its pattern uses:
  - `\w`, `\W`, `\b`, `\B`: combining marks, connector punctuation other
    than `_`, U+200C, U+200D and circled and squared Latin letters such as
    `Ⓐ` are word characters only in the new program; number characters
    that are no decimal digits, such as `²` and `½`, only in Python.
  - `\s`, `\S`: U+001C to U+001F are white space only in Python.
  - The `i` flag: `i`, `I`, `İ` (U+0130) and `ı` (U+0131) match each other
    only in Python; in the new program `i` and `I` match only each other.
  - `\d`, `\w` and the `i` flag follow each engine's Unicode version: a
    character only one version knows matches on that side only.
- Names and targets: no control, format, private-use or unassigned
  characters; a name is at most 128 characters.
- Mounts and desktop prefixes may not lie in a system folder, `/run`,
  `/var/run` and `/var/lock` included, nor in `/home/player`. A path below
  `/run/media` (the drives the desktop mounts) is user data and allowed;
  `/run/media` itself is a system path.
- A umu game with a desktop prefix and a `WINEPREFIX` in `env` is refused:
  keep one of them.
- A desktop `prefix_path` is absolute, `~`, `~/...` or starts with
  `${HOST_HOME}` or `${SANDBOX_HOME}`, without `:`.

## Checks afterwards

```sh
podstage doctor
podstage sandbox list
podstage game list
```

For every carried game, and for each sandbox that shows it:

```sh
podstage game saves SANDBOX GAME status
podstage game saves GAME status
```

`SANDBOX` is optional (`game saves [SANDBOX] GAME status`). `GAME` is the
id as written in `podstage.toml`.

`doctor` must show no failure about the config. `sandbox list` and
`game list` must show every sandbox and game that was carried, and the
sandbox HOMEs must be the folders the person already used. `game saves`
shows the save state per game; a game that reports no vault was probably
carried under another id.

## Never touched

- Sandbox folders (`homes/` and any folder given as `home`), including the
  Steam login in them.
- A sandbox HOME or sandbox root the new program refuses: the script leaves
  the sandbox out and names the folder; the person moves or re-points it,
  never an agent.
- `<data folder>/homes` when it resolves to a refused folder: the script
  writes no file and names it; the person re-points it, never an agent.
- Wine prefixes, compat data, `games/<id>/`, overlays, `own/`.
- Save vaults under `saves/`, with their snapshot history.
- The old `config.toml` and its backups.

The script moves, renames and deletes none of this. A folder that has to
move to match a new id or name is named in the script's list with a
command; ask the person and wait for a yes before running any of them. Each
is an `if` around `mv -T SRC DST`. They move folders and nothing else: a command whose
source is missing does nothing, one whose target is an empty folder
removes that folder (`rmdir`) and moves, one whose target has content
names the skipped move on stderr and does nothing else. What no command
can move (the Steam shortcut of a renamed native or umu game, with its
play time, Steam Input layout and artwork) is said in the list.
