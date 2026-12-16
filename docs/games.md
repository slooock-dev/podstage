# Games

How games reach a sandbox: the shared Steam library, non-Steam games, save
sync, and games taken over from the desktop Steam. Everything here works the
same on the desktop app's Games page, the web Manage → Games page and the
`podstage game` commands.

- [Steam library](#steam-library)
- [Non-Steam games](#non-steam-games)
- [Saves](#saves)
- [Take over from the desktop](#take-over-from-the-desktop)
- [Own copies](#own-copies)
- [Touch and trackpad on a Deck](#touch-and-trackpad-on-a-deck)

<p align="center">
  <img src="images/app-games.png" width="49%" alt="Games page: cover grid">
  <img src="images/app-game-editor.png" width="49%" alt="Game editor">
</p>

## Steam library

Installed Steam games come from the host's libraries, mounted as read-only
overlays per sandbox: a sandbox-side update lands in the sandbox's overlay
and is purged once the host updates the game past it. Proton prefixes stay
per sandbox. With *Write game updates to the host library* (`library_rw`)
the sandbox writes updates to the host library directly; see
[architecture.md](architecture.md#game-library).

## Non-Steam games

Each sandbox keeps its own list of games outside Steam. podstage writes them
into the sandbox Steam as shortcuts at every session start, so Big Picture
lists them like any other game.

| Kind | Start file | Runs through |
|---|---|---|
| `proton` | Windows exe | Steam with the sandbox's default compat tool, or one set per game |
| `native` | Linux program or script | a generated launcher |
| `umu` | Windows exe | `umu-run` from the image, with the entry's `WINEPREFIX` |

```bash
podstage game add deck --name "Example Game" --target ~/Games/ExampleGame/game.exe
podstage game dirs add ~/Games                # folders the scan looks through
podstage game scan --sandbox deck             # numbered suggestions
podstage game scan --sandbox deck --add 1 3   # add the confirmed ones
podstage game copy deck example-game tv       # same entry in another sandbox
```

- **Scan** proposes one entry per game folder, with the most likely start
  file; nothing is added until you confirm it. A folder that a desktop
  shortcut starts is added as a [takeover](#take-over-from-the-desktop).
  `game_dirs` is global, shared by all sandboxes.
- **Copy** takes the entry, not its prefix or saves, and never its
  autostart. A taken-over entry keeps sharing the desktop's prefix; one on
  Steam's own Proton is not copied into an overlay sandbox.
- **Folders.** The folders of the start file, the working folder and a umu
  prefix are mounted on their own; more with `--mount PATH[:rw]`. Read-only
  folders are per-sandbox overlays, writes stay in the sandbox. `:rw` folders
  and a umu prefix go through to the host.
- **Variables.** Paths, arguments and environment values take `~` and
  `${HOST_HOME}` (your home on the desktop) and `${SANDBOX_HOME}` (the
  sandbox's home in the session, `$HOME` there). Host paths keep their
  location inside the session.
- **Host lock** (`--host-lock REGEX`, *Warn if this runs on the desktop*) is
  matched against the desktop's process command lines at session start. A
  match means the game or its prefix is in use there: the app and the web ask
  before starting anyway, `podstage session start` aborts unless `--force`.
- **Autostart** starts one game per sandbox with the session.
- **Art**: `--art SLOT=PATH` for `grid`, `wide`, `hero`, `logo` and `icon`.
  The desktop editor takes a dropped picture, the web editor an upload (PNG
  or JPEG, up to 16 MiB).
- **Renames keep the prefix.** Steam derives a shortcut's id from name and
  start file, so a rename gives the game a new id; podstage moves its Proton
  prefix along. If the new id already has one, both stay and the start says
  so.

## Saves

Steam Cloud covers Steam games. For a non-Steam game played on the desktop
and in the stream in turn, an entry can sync save folders: pairs of a host
folder and the folder the game uses in the session (`${PREFIX}` stands for
its Wine prefix). Set them in the editor, with `--save HOST[=SANDBOX]` and
`--unsave HOST` on `podstage game add|edit`, or as
`[[sessions.games.saves]]` in the config.

<p align="center">
  <img src="images/app-save-conflict.png" width="70%" alt="Editor with an open save conflict">
</p>

- **The host is the truth.** At game start the sandbox gets the host's saves
  if they changed; at game end the sandbox's saves go to the host. A game end
  the launcher misses (Steam's *Exit game*, a launcher that forks and
  returns) is caught by a watcher in the container, and stopping the session
  ends an open game and syncs it.
- **A snapshot precedes every overwrite**, under
  `~/.local/share/podstage/saves/<sandbox>/<game>/`. The newest 10 per game
  are kept, plus both sides of an open conflict.
- **Parallel play becomes a conflict.** When both sides changed, nothing is
  overwritten and the game plays on the sandbox copy. Pick the side to keep in
  the editor or with `podstage game saves deck example-game resolve --keep
  host|sandbox`; the other stays as a snapshot. `restore <snapshot>` puts one
  back.
- **Host lock and saves.** While the lock matches, podstage does not write
  the game's host save folders: a forced start runs the game without save
  sync for that session, and stop, `sync`, `resolve` and `restore` leave it
  alone. A host game started after the session start is not detected, only
  its effect: changes on both sides become a conflict.
- **Find save folder** lists the user folders of a Wine prefix (documents,
  saved games, AppData), newest change first: a prefix usually belongs to
  one game, so the folder it saves to is among them. Windows defaults,
  caches and Wine's links to your own folders are left out. A folder from a
  host prefix fills both sides of a pair, one from the sandbox's own prefix
  only the session side.

Sync runs at game start and end; there is no live sharing. Do not share
saves through `:rw` mounts: a pair inside one is rejected, and two sides
writing one folder at once get no snapshot and no conflict check.

## Take over from the desktop

A Windows game that the desktop Steam starts as a non-Steam shortcut runs in
a sandbox from the same install: same game folder, same Wine prefix, same
compat tool, nothing copied. *Take over from the desktop …* (desktop and web
editor), the folder scan or the CLI fill the entry: name, art, compat tool,
folders `:rw`, the shared prefix, a host lock and, for Mod Organizer 2, the
direct start. The web takeover lists the same shortcuts, previews the entry
and applies it in place, like the desktop app.

<p align="center">
  <img src="images/app-takeover.png" width="70%" alt="Takeover dialog">
</p>

```bash
podstage game takeover deck                       # numbered desktop shortcuts
podstage game takeover deck 2 --dry-run           # the entry, change nothing
podstage game takeover deck "ExampleList"
```

- **One install, used in turn, never on both sides at once.** Saves, mod
  profiles and prefix changes are shared; there is no save sync. A desktop
  process in the prefix (the game, `winecfg`, `protontricks`) or a host lock
  match refuses the session start; *Start anyway* or `--force` leaves that
  game out of the session.
- **One Steam account at a time.** With desktop Steam and the session's Steam
  up under one account, a desktop game start fails and Steam keeps
  relaunching it. For a sandbox with taken-over games, a failed close by
  *Close the desktop Steam when a session starts* refuses the start; with
  that setting off, desktop Steam under the same account refuses it. The web
  Play view and the podstage client then offer *Start without the taken-over
  games*, the desktop app and web Manage *Start anyway*, both leaving those
  games out; the streamed login has no override. Desktop
  Steam started during a session is only reported (Session page, `podstage
  session status`); restart it after the session, otherwise its game starts
  keep failing.
- **Proton relinks its builtin DLLs** at the first start after a side
  switch, because the prefix's `config_info` names the Steam client path of
  the side that ran it last. Both sides must use the same compat tool at the
  same path, otherwise every switch converts the prefix; `podstage doctor`
  reports a tool that differs from the desktop's.
- **Mod Organizer 2.** The entry starts the game directly through MO2 (the
  desktop's executable title by default, `--start TITLE`) and keeps the
  desktop's other MO2 arguments (`-p <profile>`, `-i <instance>`); the
  suggested own copies come from that profile. `--start window` starts the
  MO2 window instead.
- **Steam's own Proton** in the desktop shortcut needs a sandbox with
  `library_rw`: in the library overlay a sandbox update of that Proton would
  differ from the desktop's and upgrade the shared prefix. The takeover
  offers the switch; if declined, nothing is taken over. Tools in
  `compatibilitytools.d` work in any sandbox.
- **Paths.** Where `/home` is a link (`/home/<user>` → `/var/home/<user>`),
  the session serves both spellings. Other symlinked paths reach the session
  only resolved; the takeover notes them. A game folder that is the home or
  lies above it, a system path, or a path with `:` cannot be mounted: the
  takeover is refused with the reason.
- **If Steam ignores the shared prefix**, the game silently starts on an
  empty prefix of the sandbox and looks like lost progress; `podstage doctor`
  reports it ("the sandbox ran its own prefix"). The entry then still runs as
  kind `umu` (after *Detach*) with `prefix = <host prefix>/pfx` and
  `PROTONPATH=<compat tool folder>` in `env`.

## Own copies

Own copies keep chosen files of a game per sandbox, the client
resolution in `gameprefs.ini` for example: the session sees the sandbox's
copy at the desktop path, the desktop file stays as it is.

```bash
podstage game own deck examplelist                # list
podstage game own deck examplelist path 1         # where the sandbox's copy is
podstage game own deck examplelist reset 1        # copy the desktop file again
```

- *Add file …* in the game editor (desktop and web) lists a file; it must
  lie in a folder the session shares live (`:rw`, the shared or umu
  prefix). Save stores the list.
- The copy is made from the desktop file once; later edits of the desktop
  file never reach it, only *Reset from desktop* (`own … reset`).
- *Edit* changes the sandbox's copy (in the web editor: text files up to
  500 KiB). An edit during a session applies at the next session start.
- Only programs that rewrite the file in place can save it in the session;
  one that replaces it by rename fails there (`EBUSY`).
- A desktop file that is a link or a folder gets no copy, the session uses
  the desktop's; the editor and `podstage doctor` name it.

## Touch and trackpad on a Deck

A game that wants the pointer (the MO2 window, a launcher) needs an absolute
mouse and a trackpad that clicks. The [podstage client](client.md) sets both:
its pointer mode *Desktop* per sandbox and its own Steam Input layout. With
plain Moonlight: *Optimize mouse for remote desktop instead of games* on, and
in the Moonlight shortcut's Steam Input the right trackpad *As mouse*.

## See also

- [cli.md](cli.md)
- [configuration.md](configuration.md)
- [web.md](web.md)
