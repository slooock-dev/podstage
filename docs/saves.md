# Saves

How a non-Steam game keeps one set of saves when it is played on the desktop
and in a stream in turn: by syncing save folders, or by running in the
desktop's own prefix. Steam Cloud covers Steam games.

## Sync save folders

Give the game pairs of a host folder and the folder it uses in the session
(`${PREFIX}` stands for its Wine prefix): *Saves* in the game editor,
`--save HOST[=SANDBOX]` and `--unsave HOST` on `podstage game add|edit`, or
`saves` of a `[[game]]`.

- **The host is the truth.** At game start the sandbox gets the host's saves if
  they changed; at game end the sandbox's saves go to the host.
- **Missed ends are caught.** A watcher in the container catches a game end the
  launcher does not see (Steam's *Exit game*, a launcher that forks), and
  stopping the session ends an open game and syncs it.
- **A helper left running does not hold the saves back.** When the game's start
  program has ended but a launcher or crash reporter stays open, the saves reach
  the host once nothing in the save folders changed for a minute and no program
  has a save open for writing. The sync at the real end still runs; anything
  podstage cannot check waits for it.
- **The session side lies in the session**: below `${SANDBOX_HOME}` or in a
  folder the session mounts. Any other folder is refused.

Apart from that, sync runs at game start and end; there is no live sharing. A
pair inside a `:rw` mount is rejected: two sides writing one folder at once get
no snapshot and no conflict check.

## See the saves of all games

*Saves* on the Games page lists every game that syncs saves, conflicts first:
its state, the last sync and the number of snapshots. A row opens the game at
its saves, where you resolve, restore or sync. The view is there once a game
has save folders; `podstage game saves` prints the same list.

| State | Meaning |
|-------|---------|
| Conflict | both sides changed: [pick one](#resolve-a-conflict) |
| Cannot sync | a folder is missing or the sync's records do not read; the game's saves say what |
| Locked | the game runs on the desktop, nothing syncs |
| Waiting | never synced, the game runs, or its saves are still in the sandbox |
| Synced | both sides were the same at the last sync |

## Find the save folder

*Find save folder …* in the editor, or
`podstage game saves <sandbox> <game> scan`, lists the user folders of the
game's Wine prefix (documents, saved games, AppData), newest change first.
Windows defaults, caches and Wine's links to your own folders are left out.

## Resolve a conflict

When both sides changed since the last sync, nothing is overwritten and the
game plays on the sandbox's copy. Pick the side to keep; the other stays as a
snapshot.

<p align="center">
  <img src="images/web-manage-save-conflict.png" width="70%" alt="Game editor: a save conflict with Keep host, Keep the sandbox and the snapshots">
</p>

```bash
podstage game saves stream-a example-game status
podstage game saves stream-a example-game resolve --keep host    # or: sandbox
```

The Games page marks the tile, and the podstage surface offers *Resolve save
conflicts* in its menu.

## Restore a snapshot

A snapshot precedes every overwrite. The newest 10 per game are kept, plus both
sides of an open conflict; of the states between two syncs while a helper runs
only the last. *Restore* in the editor, or
`podstage game saves <sandbox> <game> restore`, puts one back; the state it
replaces goes into a snapshot first. *Sync now* (`sync`) runs a sync outside a
game start.

## Play the same game in two sessions

With a prefix per sandbox both may run; the second runs without save sync and
says where the saves sync. With a shared prefix the second launch is refused.

## Mind the host lock

While a game's [host lock](games.md#guard-a-game-that-also-runs-on-the-desktop)
matches, podstage does not write its host save folders: a forced start runs the
game without save sync, and stop, `sync`, `resolve` and `restore` leave it
alone. A desktop game started after the session start is not detected, only
its effect: changes on both sides become a conflict.

## Use the desktop's prefix

A Windows game that the desktop Steam starts as a non-Steam shortcut can run in
a sandbox from the same install: same game folder, same Wine prefix, same
compat tool, nothing copied and no save sync. Choose *From the desktop* when
adding it from the desktop Steam.

- **Used in turn, never on both sides at once.** A desktop process in the
  prefix (the game, `winecfg`, `protontricks`) or a host lock match refuses the
  session start; *Start anyway* or `--force` leaves that game out.
- **One Steam account at a time.** With the desktop Steam and the session's
  Steam up under one account, a desktop game start fails. A failed close of the
  desktop Steam refuses the start; with *Close the desktop Steam when a session
  starts* off, a desktop Steam under the same account refuses it. *Start
  without the taken-over games* (`--leave-out-taken-over`) starts anyway.
- **Same compat tool at the same path on both sides**, otherwise Proton
  converts the prefix at every switch; `podstage doctor` reports a tool that
  differs (`non-Steam games`).
- **Steam's own Proton** in the desktop shortcut needs a sandbox with
  `library_rw` (`--library-rw` switches the sandboxes): in the overlay a
  sandbox update of that Proton would upgrade the shared prefix. Tools in
  `compatibilitytools.d` work in any sandbox.
- **If Steam ignores the prefix**, the game starts on an empty prefix of the
  sandbox and looks like lost progress; `podstage doctor` reports it ("the
  sandbox ran its own prefix").
- **Paths.** Where `/home` is a link to `/var/home`, the session serves both
  spellings. Other symlinked paths reach the session only resolved.

## Leave the desktop's prefix

*Leave the desktop prefix* in the editor, or `podstage game detach <game>`,
copies the prefix into a shared or per-sandbox one. From then on the two sides
have their own saves; add save pairs to sync them.

## See also

- [games.md](games.md)
- [play.md](play.md#answer-the-questions-before-a-start)
- [configuration.md](configuration.md#files): where snapshots and prefixes live
