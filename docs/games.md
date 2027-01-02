# Games

How games reach a sandbox: the shared Steam library and non-Steam games from
other launchers, a folder or by hand. Everything here is on Manage → Games and
in the `podstage game` commands; saves are in [saves.md](saves.md). With a
sandbox that has Steam the page has two tabs, *Steam* and *Other games*.

<p align="center">
  <img src="images/web-manage-games.png" width="49%" alt="Games page, tab Other games: covers with the source of each game">
  <img src="images/web-manage-game-editor.png" width="49%" alt="Game editor">
</p>

## Share the Steam library

Nothing to do: installed Steam games come from the host's libraries, mounted as
read-only overlays per sandbox. Install and update games on the desktop, or let
a `library_rw` sandbox
[update them](#update-games-of-the-desktops-steam-without-a-session). An
update made in a session lands in the sandbox's overlay. Once the host has the
same version, a session start drops the files there that equal the host's and
keeps the rest, such as mods, settings and saves. It compares for at most 30 s
and goes on at the next start; a file too large for that stays. Once the host
updates the game past the sandbox, everything the sandbox wrote into the game's
folder is purged, a mod too. Proton prefixes stay per sandbox. A sandbox with
`library_rw` writes updates to the host library instead, see
[sandboxes.md](sandboxes.md#choose-what-the-sandbox-shares).
`podstage provision <app_id> <sandbox>` shares one game without a session start.

### Share games without a desktop Steam

A host without a desktop Steam, a server for example, has a Steam library of
its own: podstage installs Steam games there once, and every sandbox sees them
as it would see the desktop's, with its own prefix and its own overlay.

- The folder is `~/.local/share/podstage/steam-library/`, made at the first
  install. `podstage config steam-library /mnt/games/steam` takes another one
  and makes it; the folder above it has to be there. Games in the folder before
  are not moved.
- It must not be a library of the desktop Steam, a folder of a sandbox, or one
  the system empties. On a host with a desktop Steam it is used once it is set
  or the default folder is there.
- A session gets it as an overlay and never writes it, with `library_rw`
  neither.
- A game or Proton a sandbox installed itself stays its own there; uninstall it
  in the sandbox's Steam to get the shared one.
- While its drive is away the sandboxes keep their links, and the games are
  back with the drive. podstage tells this by the file `.podstage-library` in
  the folder: leave it there.
- The check `steam library` of `podstage doctor` names the folder, its games and
  the free space.

## Install Steam games without a session

<p align="center">
  <img src="images/web-manage-steam.png" width="49%" alt="Steam games: the installed ones, one with an update waiting">
  <img src="images/web-manage-steam-install.png" width="49%" alt="Install a game: what the account owns, one game being installed">
</p>

Manage → Games → *Steam* lists the installed games with their size and the
sandboxes that show them. *Install a game …* opens the list of what the account
of a signed-in sandbox owns besides, with the free space. It stays open after an
order: the game's row says whether it waits, how far it is or why it failed,
with *Try again*.

Where the PC has a [library of its own](#share-games-without-a-desktop-steam),
the game goes there and every sandbox can show it. Otherwise it goes into the
HOME of the sandbox whose account ordered it and shows there alone.

*Update all* is there while updates wait. With several signed-in sandboxes,
*Account of the sandbox* chooses whose games show.

An update waits where the library's manifest says so, or where the Steam of a
signed-in sandbox heard of a newer version at its last start, in a session or
for an order. podstage starts no Steam to look for updates, so the list is as
fresh as that start. A game on a beta branch goes by its manifest alone.

An order is worked on while nobody plays on this PC; the strip above the games
says what runs, what waits and for what, and *Cancel* takes it back. A failed
one stays there with its reason.

A game's cover opens it:

- The boxes under *In these sandboxes* say which of them show it. One that
  shows every game gets a list of the others once a game is taken out of it, so
  a game installed later is not in it by itself. The last game of such a list
  cannot be taken out.
- *Start with this sandbox* starts it with the sandbox's session, in place of
  the game that did so before.
- *Update* and *Remove* are there for what podstage installed; for a game of
  the desktop's Steam there is at most
  [*Update*](#update-games-of-the-desktops-steam-without-a-session). *Remove* takes
  the game's folder with all that is in it, for every sandbox: mods too, and the
  saves some games keep there. The saves in the sandbox's Proton prefix stay
  unless the box for them is ticked. An *Update* in the host's own library drops
  what a sandbox changed or added in that folder at its next start.

The podstage client has the same in its list of games and on the page behind
*Install a game* there, see [play.md](play.md#choose-a-game).

### Update games of the desktop's Steam without a session

A sandbox with [*Write game updates to the PC's
library*](sandboxes.md#choose-what-the-sandbox-shares) on (Sandboxes →
*Advanced*, `library_rw`) can update the desktop's games the same way, for
example from another device while nobody is at the PC. *Update* is there once the
update waits, *Update all* includes it, and the order runs while nobody plays and
the desktop's Steam is closed. podstage never installs or removes a game there.

- The sandbox's account has to own the game and the DLCs installed with it, and
  the sandbox has to show it. A game on a beta branch and one whose update the
  desktop's Steam has begun are left to that Steam.
- A game for Windows and Linux has to run with Proton on both sides or on none,
  else the sandbox would load the build for the other system. A Proton version
  that is no longer installed on the desktop counts there, but not in the
  sandbox: choose one that is installed. A game for Windows alone needs Proton
  in the sandbox, which is the default.
- Afterwards podstage notes the new version in the manifest the desktop's Steam
  keeps of the game. Without that it would load the same update again.
- What the sandbox changed in the game's folder while it had no `library_rw` is
  dropped with the update.
- Only the folder of the ordered game, and that of Steam's redistributables it
  may need, can be written meanwhile, unlike in a session. Another game of the
  library that waits for an update keeps waiting.
- An update that is cut off goes on with the next run, or the desktop's Steam
  finishes it at its next start.
- On a host whose games go to
  [its own library](#share-games-without-a-desktop-steam) the desktop's games are
  not updated this way.

## Move files of a sandbox

podstage has no file manager and no desktop in the stream. A sandbox's files are
ordinary files of your account on the PC, in its HOME
([configuration.md](configuration.md#files)): move them with the PC's file
manager, or over SFTP from another device, while its session is stopped. A
shared Steam game's folder in that HOME is a link to the desktop's own files.
What the sandbox wrote there, mods included, lies under `overlays/` instead and
lasts as [Share the Steam library](#share-the-steam-library) says.

## Add from a source

*Add games …* lists what other programs on the host hold; nothing is added
until you confirm it.

<p align="center">
  <img src="images/web-manage-add-games.png" width="70%" alt="Add games: a scanned folder with the start file of each game and a folder shared along">
</p>

| Source | What it gives |
|---|---|
| Desktop Steam (`desktop-steam`) | non-Steam shortcuts that start a Windows game: same install, compat tool, art |
| Heroic | GOG and sideloaded games; Epic and Amazon games are listed but cannot start outside Heroic |
| Lutris | installed games with their prefix and Proton build |
| Scan folder (`scan`) | one entry per game folder of `app.game_dirs`, with the most likely start file |

A listed game says *Heroic* or *Lutris* where it comes from there, and *Own*
where it was added by hand, from a folder or from a shortcut.

```bash
podstage game add --from desktop-steam               # numbered shortcuts
podstage game add --from desktop-steam 2 --dry-run   # the entry, change nothing
podstage game add --from heroic --pick 1
podstage game dirs add ~/Games                       # a folder for the scan
podstage game add --from scan --pick 1 3
```

A scan row names its start file and the kind of it. Where the folder holds
several (Windows programs, scripts, Linux programs, AppImages), the row offers
up to 20 of them in the scan's order, and the chosen one is added. Its pictures
come from the game folder itself or from its `art`, `artwork`, `covers`,
`icons`, `images` or `pictures` folder.

Where the start needs a symbolic link to a place outside the game folder,
sessions get the folder behind it as well, read-only. The row names the folder
before you add the game, and it stands under *Folders in the session* in the
game's editor, where you change it or take it away. A game added by hand on the
PC gets such folders too, and so does one whose start file you change.

- A folder that is hidden or lies in a hidden one (`~/.config`), the home itself
  and a folder that is gone are not shared by themselves; the row then says what
  is missing. Enter the folder in the editor, or replace the link with a copy.
- Nor are they for a game added from another device: add it on the PC.
- podstage looks at the way to the start file and reads a start script as text,
  without running it. A link that a variable, another script or the game itself
  names is not found.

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
*Autostart* starts one game per sandbox with the session, on Big Picture too. A
start that names another game goes into that one.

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

A session leaves out a game whose start file is not on the host and starts
everything else: the game has no shortcut in Big Picture and no save sync, and
podstage's launcher says that it is not installed. Its prefix, saves and own
copies stay. Once the file is back, the game is there again from the next
session start; a drive mounted while a session runs does not reach it. A folder
podstage cannot read does not count as missing.

*Remove missing games …* on the Games page removes the entries of all such
games after one question, and keeps their data as above.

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
