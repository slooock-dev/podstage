# Games

How games reach a sandbox: the shared Steam library and non-Steam games from
other launchers, a folder or by hand. Everything here is on Manage → Games and
in the `podstage game` commands; saves are in [saves.md](saves.md).

<p align="center">
  <img src="images/web-manage-games.png" width="49%" alt="Games page: cover grid">
  <img src="images/web-manage-game-editor.png" width="49%" alt="Game editor">
</p>

## Share the Steam library

Nothing to do: installed Steam games come from the host's libraries, mounted as
read-only overlays per sandbox. Install and update games on the desktop. An
update made in a session lands in the sandbox's overlay. Once the host has the
same version, a session start drops the files there that equal the host's and
keeps the rest, such as mods, settings and saves. It compares for at most 30 s
and goes on at the next start; a file too large for that stays. Once the host
updates the game past the sandbox, everything the sandbox wrote into the game's
folder is purged, a mod too. Proton prefixes stay per sandbox. A sandbox with
`library_rw` writes updates to the host library instead, see
[sandboxes.md](sandboxes.md#choose-what-the-sandbox-shares).
`podstage provision <app_id> <sandbox>` shares one game without a session start.

## Add from a source

*Add games …* lists what other programs on the host hold; nothing is added
until you confirm it.

<p align="center">
  <img src="images/web-manage-add-games.png" width="70%" alt="Add games: a scanned folder with the start file of each game and a warning about a link">
</p>

| Source | What it gives |
|---|---|
| Desktop Steam (`desktop-steam`) | non-Steam shortcuts that start a Windows game: same install, compat tool, art |
| Heroic | GOG and sideloaded games; Epic and Amazon games are listed but cannot start outside Heroic |
| Lutris | installed games with their prefix and Proton build |
| Scan folder (`scan`) | one entry per game folder of `app.game_dirs`, with the most likely start file |

```bash
podstage game add --from desktop-steam               # numbered shortcuts
podstage game add --from desktop-steam 2 --dry-run   # the entry, change nothing
podstage game add --from heroic --pick 1
podstage game dirs add ~/Games                       # a folder for the scan
podstage game add --from scan --pick 1 3
```

A scan row names its start file and the kind of it. It warns when the start
needs a symbolic link to a place the session does not have: a session sees the
game folder, the host's Steam libraries and the folders entered for the game or
the sandbox, not what a link names elsewhere. Enter the folder under *Folders in
the session* in the game's editor, or replace the link with a copy. podstage
looks at the way to the start file and reads a start script as text, without
running it; a link that a variable, another script or the game itself names is
not found.

A game that a Wine build runs (Heroic, Lutris) is offered as a copy only:
Proton in the desktop's prefix would hide the desktop's saves. Its found save
folders can be ticked for sync. A game from a source keeps a link to it:
`podstage game update-from-source <game> [--apply]` takes over changes.

## Add a game by hand

*Add games …* → *By hand …*, or:

```bash
podstage game add --name "Example Game" --target ~/Games/ExampleGame/game.exe
```

| Kind | Start file | Runs through |
|---|---|---|
| `proton` | Windows exe | Steam with the sandbox's default compat tool, or one set per game |
| `native` | Linux program or script | a generated launcher |
| `umu` | Windows exe | `umu-run` from the image, with a Wine prefix |

podstage writes the games into the sandbox's Steam as shortcuts at every
session start, so Big Picture lists them like any other game.

## Limit a game to sandboxes

One list of games serves every sandbox. *Appears in* in the editor, or
`podstage game hide|show <sandbox> <game>`, limits a game to some of them.
*Autostart* starts one game per sandbox with the session.

## Choose a prefix

| Prefix | What it is |
|---|---|
| `shared` | one prefix for every sandbox, a copy under `~/.local/share/podstage/games/` |
| `parallel` | one prefix per sandbox |
| desktop | the desktop's prefix, used in place: [saves.md](saves.md#use-the-desktops-prefix) |
| none | native games |

`podstage game edit <game> --prefix shared|parallel` switches and keeps the
earlier prefixes as backups (`podstage game backups <game>`). A shared prefix
runs with one Proton, pinned at the first use: a downgrade can break the
prefix. A change is reported; *Accept Proton changes* (`--proton-drift-ok`)
runs without a pin. A game in a shared prefix runs in one session at a time.

## Mount folders and use variables

The folders of the start file, the working folder and the prefix are mounted on
their own; more with `--mount PATH[:rw]`. Read-only folders are per-sandbox
overlays, writes stay in the sandbox. `:rw` folders and a umu prefix go through
to the host. Paths, arguments and environment values take `~` and
`${HOST_HOME}` (your home on the desktop) and `${SANDBOX_HOME}` (`$HOME` in the
session). Host paths keep their location inside the session. A game folder that
is the home or lies above it, a system path, or a path with `:` cannot be
mounted.

## Guard a game that also runs on the desktop

*Warn if this runs on the desktop* (`--host-lock REGEX`) is matched against the
desktop's process command lines at session start. A match means the game or its
prefix is in use there: the web UI and the client ask before starting anyway,
`podstage session start` aborts unless `--force`. A forced start runs the game
without save sync.

## Set artwork

Upload in the editor (PNG or JPEG, up to 16 MiB), or `--art SLOT=PATH` for
`grid`, `wide`, `hero`, `logo` and `icon`. Games from the desktop Steam and
Lutris bring theirs. Games from Heroic bring the covers Heroic has shown once;
podstage downloads none.

## Rename or remove a game

Steam derives a shortcut's id from name and start file, so a rename gives the
game a new id: play time and Steam Input layout reset, podstage moves the
prefix and the saves along. Removing a game keeps its data unless
`--delete-prefix`; `podstage game leftover` lists what removed games left, and
*Attach* in *Add games …* brings it back to a new game.

## Keep own copies of files

Own copies keep chosen files of a game per sandbox, a resolution in a config
file for example: the session sees the sandbox's copy at the desktop path, the
desktop file stays as it is.

```bash
podstage game own stream-a example-game              # list
podstage game own stream-a example-game path 1       # where the sandbox's copy is
podstage game own stream-a example-game reset 1      # copy the desktop file again
```

- *Add file …* in the editor; the file must lie in a folder the session shares
  live (`:rw`, the shared or umu prefix).
- The copy is made from the desktop file once; later edits of the desktop file
  reach it only through *Reset from desktop*.
- *Edit* changes the sandbox's copy (text files up to 500 KiB) and applies at
  the next session start.
- A program that replaces the file by rename cannot save it in the session
  (`EBUSY`); one that rewrites it in place can.
- A desktop file that is a link or a folder gets no copy.

## See also

- [saves.md](saves.md)
- [cli.md](cli.md#non-steam-games)
- [troubleshooting.md](troubleshooting.md)
