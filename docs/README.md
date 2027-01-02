# podstage documentation

Every task has one place. The [README](../README.md) says what podstage is and
whether it fits; start here with the walkthrough, then look a task up.

- A **sandbox** is one virtual gaming PC: a home folder and a configuration of
  its own.
- A **session** is a sandbox that runs, in a container.
- The **host** is your PC, a **device** is what somebody plays on.

## First stream

**[first-stream-on-a-deck.md](first-stream-on-a-deck.md)**: from the download
to a game on a Steam Deck, step by step.

## I want to

### Set up the PC

[Check the requirements](install.md#check-the-requirements) · [Install the AppImage](install.md#install-the-appimage) · [Pass the setup checks](install.md#pass-the-setup-checks) · [Build the session image](install.md#build-the-session-image) · [Allow access from the network](install.md#allow-access-from-the-network) · [Keep the service running](install.md#keep-the-service-running) · [Move the sandbox folder](install.md#move-the-sandbox-folder) · [Set up without a desktop](install.md#set-up-without-a-desktop)

### Connect a device

[Add a device with a code](devices.md#add-a-device-with-a-code) · [Install the client on a Steam Deck](devices.md#install-the-client-on-a-steam-deck) · [Finish the first-run assistant](devices.md#finish-the-first-run-assistant) · [Sign in without a code](devices.md#sign-in-without-a-code) · [Use the client on another Linux PC](devices.md#use-the-client-on-another-linux-pc) · [Play from more than one PC](devices.md#play-from-more-than-one-pc) · [Sign in a browser](devices.md#sign-in-a-browser) · [Pair Moonlight](devices.md#pair-moonlight) · [Use the Android app](devices.md#use-the-android-app) · [Limit a device to sandboxes](devices.md#limit-a-device-to-sandboxes) · [Remove a device](devices.md#remove-a-device) · [See what the client changes](devices.md#see-what-the-client-changes)

### Play

[Start a session](play.md#start-a-session) · [Play in a browser](play.md#play-in-a-browser) · [Answer the questions before a start](play.md#answer-the-questions-before-a-start) · [Sign in to Steam over the stream](play.md#sign-in-to-steam-over-the-stream) · [Use the overlay in the stream](play.md#use-the-overlay-in-the-stream) · [Set the pointer mode](play.md#set-the-pointer-mode) · [Change the stream settings](play.md#change-the-stream-settings) · [Pick Big Picture or the podstage surface](play.md#pick-big-picture-or-the-podstage-surface) · [Disconnect, resume, end](play.md#disconnect-resume-end)

### Sandboxes and sessions

[Use the standard sandbox](sandboxes.md#use-the-standard-sandbox) · [Create a sandbox](sandboxes.md#create-a-sandbox) · [Adopt an existing folder](sandboxes.md#adopt-an-existing-folder) · [Sign in to Steam](sandboxes.md#sign-in-to-steam) · [Set the resolution](sandboxes.md#set-the-resolution) · [Choose what the sandbox shares](sandboxes.md#choose-what-the-sandbox-shares) · [Run a sandbox without Steam](sandboxes.md#run-a-sandbox-without-steam) · [Run several sessions](sandboxes.md#run-several-sessions) · [Hold a LAN party on one PC](sandboxes.md#hold-a-lan-party-on-one-pc) · [Watch a session](sandboxes.md#watch-a-session) · [Rename, clear or delete a sandbox](sandboxes.md#rename-clear-or-delete-a-sandbox)

### Games

[Share the Steam library](games.md#share-the-steam-library) · [Share games without a desktop Steam](games.md#share-games-without-a-desktop-steam) · [Add from a source](games.md#add-from-a-source) · [Add a game by hand](games.md#add-a-game-by-hand) · [Limit a game to sandboxes](games.md#limit-a-game-to-sandboxes) · [Choose a prefix](games.md#choose-a-prefix) · [Mount folders and use variables](games.md#mount-folders-and-use-variables) · [Guard a game that also runs on the desktop](games.md#guard-a-game-that-also-runs-on-the-desktop) · [Set artwork](games.md#set-artwork) · [Rename or remove a game](games.md#rename-or-remove-a-game) · [Keep own copies of files](games.md#keep-own-copies-of-files)

### Saves

[Sync save folders](saves.md#sync-save-folders) · [Find the save folder](saves.md#find-the-save-folder) · [Resolve a conflict](saves.md#resolve-a-conflict) · [Restore a snapshot](saves.md#restore-a-snapshot) · [Play the same game in two sessions](saves.md#play-the-same-game-in-two-sessions) · [Mind the host lock](saves.md#mind-the-host-lock) · [Use the desktop's prefix](saves.md#use-the-desktops-prefix) · [Leave the desktop's prefix](saves.md#leave-the-desktops-prefix)

### Maintain

[Read the tray](maintain.md#read-the-tray) · [Switch the notifications](maintain.md#switch-the-notifications) · [Start podstage at login](maintain.md#start-podstage-at-login) · [Keep the menu entry and the file in place](maintain.md#keep-the-menu-entry-and-the-file-in-place) · [Update the host](maintain.md#update-the-host) · [Update the client](maintain.md#update-the-client) · [Remove the client](maintain.md#remove-the-client) · [Uninstall the host](maintain.md#uninstall-the-host) · [Move from an older version](maintain.md#move-from-an-older-version)

## Reference

| File | What it covers |
|---|---|
| [troubleshooting.md](troubleshooting.md) | symptom, cause, fix: stream quality, input, tray, web service, client |
| [cli.md](cli.md) | command overview |
| [configuration.md](configuration.md) | `podstage.toml`, ports, data paths, environment variables |
| [architecture.md](architecture.md) | parts, session lifecycle, network, sandboxes, overlays, input isolation |
| [security-guide.md](security-guide.md) | who gets in, what a device and a game can do, the certificate warning |
| [container.md](container.md) | `podstage serve` in a container |
| [android.md](android.md) | the experimental Android app: build, install, limits |
| [migrating-with-an-agent.md](migrating-with-an-agent.md) | carrying a 0.9.5 or 0.10 config over |

## What each surface can do

| | Web Manage | Web Play, client, tray | CLI |
|---|---|---|---|
| Sessions: start, stop, preview, quality | ✓ | ✓ (tray: start, stop, a status line) | start, stop, status |
| Play the stream | no | client; Play in Chrome, Edge, Firefox from 155 on a computer | no |
| Sandboxes, Steam login | ✓ | Play, client: new sandbox, streamed login | ✓ |
| Steam games: install, update, remove | ✓ | client | `podstage steam` |
| Non-Steam games, saves, art | ✓ | no | ✓ |
| Setup checks and fixes | ✓ | tray: shows problems | ✓ |
| Devices: invite, pair, allow, rights | ✓ | tray: opens the page | ✓ |
| Stream settings of a device | no | client | no |

A device needs the right to manage for *Web Manage* and for a new sandbox in
Play and the client: [devices.md](devices.md#let-a-device-manage). The tray and
`podstage open` show the web UI as a local session, which needs no
sign-in and can do everything on the host. The web UI, the client and the
tray speak English and German.

Contributors: [CONTRIBUTING.md](../CONTRIBUTING.md).
