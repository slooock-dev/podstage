# Changelog

All notable changes to podstage are documented here. The format is based on
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the project
follows [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.14.0] - 2027-01-02

### Added

- **Several PCs in the podstage client.** *Other host* in the client's menu adds a PC instead of replacing the first; the start page then groups the sandboxes by PC, and *PCs* in the menu adds and removes them. With one PC nothing changes.
- **One list of games in the podstage client.** *Games*, or X on the start page, lists the installed games of all PCs once, each with the PCs that hold it, and starts the sandbox that contains it; with more than one it asks which. What the accounts own besides is on a page behind *Install a game*; it, the orders and a game's page are for a device that manages the PC, and with a single PC the list is there once its Steam is signed in.
- **Straight into a game on Big Picture.** A game chosen in the podstage client starts with the session or goes into the Steam that runs, and a session a device started for it ends with that game, once Steam has uploaded its saves. A sandbox's start game works on Big Picture too, with `autostart_app` for one of Steam's; a start without any of them is as before.
- **Steam games in the web UI.** Manage → Games has a tab *Steam* with the installed games: update and remove them without a session, choose the sandboxes that show one and the one that starts with it, and install what a signed-in account owns besides from the dialog *Install a game …*. Without a sandbox that has Steam the page has no tabs.
- **Install Steam games without a window.** `podstage steam install`, `update` and `remove` order a game the account of a signed-in sandbox owns; while no session runs, the sandbox's own Steam loads it with nobody connected and ends again. A session somebody starts goes first, and the download goes on after it.
- **Update the desktop's Steam games without a session.** A sandbox with `library_rw` takes *Update* for a game in the desktop's library whose update waits, from the web UI, the podstage client and `podstage steam update`, while nobody plays and the desktop's Steam is closed. podstage then notes the new version in that Steam's manifest of the game, so it does not load the update again; it installs and removes nothing there.
- **One Steam library for all sandboxes of a server.** A host without a desktop Steam keeps its games in a library of its own that every sandbox shares, in podstage's data folder or where `podstage config steam-library FOLDER` puts it. Sessions never write it, and while its drive is away no sandbox loses a game.
- **podstage updates itself on request.** Setup → *Update to <version>*, or *Update this PC* in the podstage client on a device that manages the PC, installs the latest release while no session runs; nothing is looked up or installed without a press. A version that does not answer within two minutes is replaced by the one before with its settings and devices, and *Back to <version>* starts that one again later.
- **The session image builds itself after an update.** When an update needs a new image, the service builds it once no session runs, at a low share of CPU and disk, and only once per version; Setup → *Build the session image after an update* turns it off. A first install still waits for *Build image*.
- **A way back without a build.** The image before stays as `:previous`, one at most and up to 2 GB; starting the AppImage before, from 0.14.0 on, puts it back in use at once. Setup's `stale images` check names its size, and `podstage uninstall` removes both.
- **Watch or play along.** While somebody plays a sandbox from the podstage client, the client on a second device offers *Watch* and *Play along* there, and the player lets it in or refuses it in the overlay. Its name stands in the picture while it is there, the player ends it at any time, and it ends with the right to the sandbox.
- **HDR in the podstage client (experimental).** With *HDR stream* on at the PC and HDR on at the device's screen, *HDR: Automatic* in the client's stream settings plays a session in 10 bit HDR10, and the stats line names it; tested with NVIDIA under Wayland, while Gaming Mode and X11 have no HDR. A session stays HDR or not until it ends: a device with HDR joins one without as it is, and a device without HDR gets the question to restart an HDR one instead of wrong colours.
- **Lower the picture on a bad network.** The podstage client reports when each packet of the picture came, and the host lowers the bitrate while the network cannot keep up and raises it again up to the one set. A switch beside *Bitrate* in the client's stream settings turns it off; in Moonlight the bitrate holds as before.
- **What slows the stream down.** Once a stream was bad for some seconds, the menu of the podstage client's stream says in one line whether the network, this device or the PC holds it up, and what helps. It stays silent where the figures do not tell, for example with a game that runs slower than the stream.
- **Restart a session that does not fit.** Where this device cannot take over the running stream because of its codec, HDR or sound, the podstage client offers *Restart the session*. It asks first and names the game that ends.
- **Encrypted connection of the podstage client.** The client signs in and talks to its PC over https on the web port, remembers the PC's certificate at the first contact and asks before it sends anything to another one. Existing sign-ins switch by themselves once both sides run this version; the web UI in a browser stays on http.
- **Encrypted picture.** A stream to the podstage client is now encrypted with its picture, not only sound and input, once both sides and the session image are of this version and they talk over https; one whose encryption was struck on the way does not start. A device that takes a running stream over gets it encrypted as it asks, whatever the device before it did.
- **Take the devices of another PC over.** Manage → Devices offers *Take devices over from …* for every other podstage found on the network, `podstage web take-over` does the same; once you allowed it at that PC and confirmed the list here, its signed-in podstage clients add this PC by themselves and may play. One that manages that PC manages this one only where you tick it; browsers and Moonlight sign in anew.
- **Your own Steam button.** *Controller* in the podstage client's menu takes up to four buttons of the pad and opens Steam at a press, after a hold, when pressed twice or never, on this device in every session. Without a choice it is Select held for two seconds, as before.
- **Choose the controller a session sees.** *Controller* → *Sent as* in the podstage client's menu sends every pad of the device as an Xbox or a PlayStation one. A Steam Deck with Steam Input off then moves the mouse with its right trackpad everywhere.
- **The pointer switches by itself.** With *Pointer: Automatic* in the podstage client's menu, the new default, the client shows the session's cursor itself: the mouse is a position while it shows and is captured once a game hides it. A mouse is needed; an older host and touch keep what they do now.
- **Paste into the stream.** Ctrl+Alt+Shift+V in the podstage client types the text of the device's clipboard into the session. Nothing else of it leaves the device, and nothing comes back.
- **Wake up a sleeping PC.** Where the podstage client says that a PC does not answer, *Wake up* sends it a wake-on-LAN packet and goes on by itself once the PC is back, for up to a minute. It is there once the PC's network card is armed for wake-up and the client has reached it that way; nothing is sent without a press.
- **The saves of all games at a glance.** *Saves* on the Games page lists every game that syncs saves with its state, the last sync and its snapshots, conflicts first, and opens the game at its saves; `podstage game saves` without a game prints the same list. Without a game that syncs saves the view is not there.
- **Remove missing games at once.** *Remove missing games …* on the Games page removes the entries of all games whose start file is no longer on the host, after one question that names them. Prefixes and saves stay, and a game whose file is back by then is kept.
- **Choose the start file in Add games.** A scanned folder with several start files offers up to 20 of them in its row. The host takes the choice only if it finds that file among them again.
- **Where a game comes from.** The podstage client's list and game page and the covers under *Other games* in the web UI say *Steam*, *Heroic*, *Lutris* or *Own*. A game added by hand, from a folder or from a shortcut of the desktop's Steam is an own one.
- **Found without avahi.** On a host where avahi does not run, such as a server image, the service answers mDNS queries for its own records itself, so the podstage client, Moonlight and other podstages find it. Once avahi is there it takes over, and with avahi nothing changes.
- **NVIDIA servers without graphics libraries.** Where the driver came with its compute parts only, Setup and `podstage setup` offer to download the missing libraries from NVIDIA, under NVIDIA's licence and without installing anything on the system. After a driver update the service fetches the matching version by itself, and a session start is refused with the reason while they are missing.

### Changed

- **A game whose start leads elsewhere works at once.** Where the start of a game needs a link to a folder outside its own, adding it on the PC shares that folder read-only with the sessions, names it first and lists it under *Folders in the session* in the game's editor. Hidden folders and the home itself are left to the user, with a note.
- **Updates of Steam games are noticed.** A game shows an update that waits also once the Steam of a signed-in sandbox heard of a newer version at its last start, no longer only where a Steam looked after that library. Nothing starts Steam to look for updates, and a game on a beta branch goes by its manifest alone.
- **The Sandboxes page is a list with the settings beside it.** The chosen sandbox has one main button that fits its state (*Start*, *Show session*, *Sign in to Steam*), and each setting saves by itself instead of in an edit dialog, with a refusal at its field. What starts with the session can be set there too, *New sandbox* asks for little more than a name, and with one sandbox there is no list.
- **Pictures of a scanned game.** They come from its folder or a picture folder in it, no longer from any subfolder such as `mods/`.
- **Plainer notes on shortcuts of the desktop Steam.** They name no variable and no podman term.
- **Saves reach the host although a helper keeps running.** When a non-Steam game's start program has ended but a launcher or crash reporter of it lives on, its saves go to the host after a minute without a change, with a snapshot first, instead of waiting for that program or the session's end. The sync at the end still runs and decides; a save that is open for writing, a game on the desktop or a process that cannot be read waits for it.
- **A new session image is checked before it is used.** The build runs beside the image in use and replaces it only after its health check passed; a failed build or check leaves everything as it was and says why. Older images nothing uses go right after the switch.
- **The language of the host reaches the stream.** The podstage client's stream now speaks the language set on the PC, and with several PCs the client follows the one in front. On *Automatic* every device keeps its own, and podstage's surface in the stream takes the PC's instead of English.
- **More bitrate on Automatic.** The podstage client asks for twice Moonlight's default up to 1080p (22 Mbit/s at 1280x800, 40 at 1080p, 60 fps each) and for 60 at 1440p; 4K keeps 80. A bitrate set by hand holds.
- **AV1 where both graphics cards have it.** *Codec: Automatic* in the podstage client takes AV1 before HEVC once the device's hardware has shown a test picture and the host encodes it. Without either it stays with HEVC and H.264; a Moonlight that takes such a stream over has to be set to AV1.
- **The bitrate is used.** The encoder's buffer holds 1.2 frames, no longer a little less than one: HEVC and H.264 left up to 17 % of the bitrate unused and sent key frames several times their share.
- **Pictures leave spread out.** What follows the first 48 packets of a picture goes out over a few milliseconds, about 3 at 80 Mbit/s and 60 fps, not in one burst that Wi-Fi drops parts of. Small pictures and a link whose speed the client named go as before.
- **A session takes the host's keyboard.** A sandbox without a keyboard layout of its own had the US one. It takes the layout and variant of the host now.
- **No desktop, no missing Steam.** On a host without a desktop session the `steam` check is a note and no longer asks for a Steam to share games with.
- **One pointer mode per device.** *Pointer* moved from the client's session page to its menu and applies to every session; the modes chosen per sandbox are dropped.
- **The launcher names the Steam button.** podstage's launcher says *Steam button or hold Select: end game* instead of *Hold Select: end game*, since a device can have a button of its own.
- **A game gone from the host stays out of the session.** A non-Steam game whose start file is missing gets no shortcut, mounts, autostart or save sync, everything else starts, and podstage's launcher says that it is not installed. Its data and the Proton picked for it stay, and it is back at the next session start once the file is there.
- **The desktop's Steam stays open.** A new install starts sessions beside a running desktop Steam; Setup → *Close the desktop Steam when a session starts* turns the close on. Existing installs keep what they do now, and a desktop Steam on the sandbox's account still asks.
- **Moonlight's ports only with a reason.** The pairing and launch ports are open while *Access from the network* is on or a Moonlight device is paired, and closed otherwise; a change takes effect within seconds. Setup's `head ports` check and *Pair Moonlight device* say what to switch on.
- **The PC's Select hold is for Moonlight and the browser.** `host.guide_hold_ms` no longer counts for the podstage client, which has its own setting under *Controller*.

### Fixed

- **A sandbox's own install stays intact.** When the desktop's Steam had a newer version of a game that a sandbox had installed itself, the sandbox's Steam took its older files for the new version. Such a game is left to the sandbox now.
- **Updates load again after *Discard …*.** The sandbox's Steam still took a game for updated after the changes to its files were discarded, and started it with the host's older files. It goes by the host's version now.
- **Windows games keep their Proton.** When the desktop's Steam named a compat tool for single games but none for all, the sandbox's Steam had none for the others and took their files for another system's. The sandbox gets Proton Experimental as the one for all then.
- **Sharp on a scaled desktop.** On a Wayland desktop with scaling the podstage client asked for its size in points, 2560x1440 on a 4K display at 150 %, and drew the stream larger. It asks for the display's pixels now.
- **Lost packets at the start of a stream.** On Wi-Fi hardly any of the client's loss reports reached the host in the first five seconds, and it slowed the packets down too late. They arrive now, also from Moonlight, and a repaired picture counts as well when it missed a row of packets.
- **The stream menu opens on its first entry.** A mouse pointer at rest took the focus to the entry that appeared below it. It counts only once it moves.
- **No false word about a slow GPU.** *The host GPU cannot keep up.* showed for a still picture, when the GPU had lowered its clock. It shows only while fewer frames come than asked and encoding takes all the time between them.
- **A firewall in the way is named.** When the PC's firewall kept the stream out, the podstage client showed an RTSP error with a number. It names the firewall and where its ports are opened.
- **A failed update says why.** When the download of a new version failed or did not match its checksum, Setup and the podstage client named no reason. They do now, and say that nothing was changed.
- **Another controller in a running session.** A session kept its first virtual pad when another device took it over or the pad became another kind, so its gyro or trackpads went nowhere. The pad is replaced now when its kind changes.
- **A queued game that never started.** `podstage session start --app` handed the game to Steam before its UI listened, so Steam often waited for an answer nobody could give. It is handed over once Steam says that its start is done, or 30 seconds after its UI came up when it does not say so.
- **Steam gone seconds after its start.** Every start of Steam left about 50 MB in the session's shared memory, and after about 20 in one session the next Steam crashed. What an ended Steam left is removed before the next one starts.
- **A removed download that came back broken.** When podstage cleared what a cancelled download had left in a sandbox, Steam's record of it stayed, and Steam then refused that game for good. The record goes with it now.
- **A start refused for a port nobody listens on.** A lookup or a closed connection of any program can have one of the sandbox's stream ports for up to a minute, and the start gave up after five seconds. It says so now and waits for the end of that connection.
- **No redistributables among the games.** *Steamworks Common Redistributables* was listed as a game in the podstage client and the web UI. It counts as one of Steam's tools now and is shared with every sandbox like Proton.
- **Select held opens the Steam menu, not the power menu.** Guide stayed pressed with Select, or was let go by the end of the rumble pulse, by chance. It is now one short press, however long Select is held.
- **Dialogs keep their buttons.** A program's file dialog in a session had no *Open* or *Cancel*, as GTK hides the title bar they are in for a fullscreen window. A window that draws its own title bar is maximized now until it asks for fullscreen; games stay fullscreen.
- **Sign-in page instead of the web UI.** *Open* in the tray and `podstage open` led a Firefox that was already running to the sign-in page, because it leaves a new `SameSite=Strict` cookie out of a redirect when another program opened the address. The link now answers with a page that forwards by itself.
- **Signed in, but on the sign-in page.** A link to the web UI from another program or site comes without the `SameSite=Strict` cookie, so a signed-in browser landed on the sign-in page. That page now asks once whether the browser is signed in and goes on to where the link led.
- **`null` under a finished fix.** Setup's checks wrote `null` below the result of a fix and of a finished image step, and a long address in a reason made the page wider than a phone. Both are gone.
- **Presses that did nothing.** A button pressed while the page learned something new was replaced or moved under the pointer, and the click was lost; holding *Stop* broke off the same way. The web UI now draws what it learns once the press is over, at the latest after three seconds.
- **"No host firewall" beside a running firewalld.** Over ssh firewalld answers only root, which the firewall checks read as no firewall; they now say that the ports cannot be verified and offer the fix. `podstage setup --applied` records it once it ran.
- **Setup on a server.** `podstage setup --fix-all` prints a plain `sudo` line without podstage's own marks, `podstage setup` offers the tray's autostart only where there is a desktop, and names the command that fetches NVIDIA's part later.

## [0.12.0] - 2026-12-31

### Added

- **Play in a desktop browser.** *Play here* in the Play view opens the stream in a tab of Chrome, Edge or Firefox (from version 155), with fullscreen, mouse, keyboard and gamepad. The web port serves that page over https with a certificate the host signs itself, so the browser warns once; restart running sessions after the update.
- **LAN between sessions.** With more than one sandbox, sessions share a LAN of their own, so LAN games in them find each other; the desktop and other PCs are not on it. On by default from the next session start, off with Setup → *Sessions find each other for LAN games* or `podstage config session-lan off`.
- **No automatic sleep while a device streams.** On KDE Plasma and GNOME the service holds off automatic sleep through the desktop, so the screen may still turn off and suspending by hand, the power key and the lid still work. Without either it takes a logind `idle` lock, which logind's own `IdleAction` honours.
- **Covers from Heroic.** GOG and sideloaded games added from Heroic bring the pictures it has on disk, native and Flatpak; nothing is downloaded. A picture from its image cache has no file extension and is copied into podstage's artwork at the add.
- **Course of the stream.** The Sessions page draws the last ten minutes of FPS, bitrate, encode time, round trip and loss beside the figures, collected while the page is open. The pointer reads the figures of one moment.
- **Frames in step with the display.** The podstage client reports when its display refreshes, and the session's compositor times the frames to arrive shortly before that, with room for those the network holds up, instead of at a random point of the refresh. On by itself on Wayland and under Xwayland; with V-Sync, a variable rate or one that does not fit the stream's, the host keeps its own clock.
- **The way back in the stream.** The podstage client shows for the first seconds of a stream which buttons, or keys without a gamepad, lead back to it, then the line fades.
- **Start file in the folder scan.** A row of *Add games …* names the file it starts and its kind, and says when it is a desktop Steam shortcut.
- **Warning for dead links.** A scan row warns when its start file or start script needs a symbolic link to a folder the session does not mount, with the link, its target and what to do. Start scripts are read as text, up to 64 KiB, and never run.
- **The whole controller of a Steam Deck.** With Steam Input off for the *podstage* shortcut the client sends trackpads, back buttons and gyro, which the session's Steam reads as a Steam Controller; on podstage's launcher, and with *Pointer: Desktop*, the right trackpad is the mouse. Other controllers send their touchpad and gyro too.

### Changed

- **Session gamepads stay in the session.** They belong to root and open only to a group of the session's container, so programs of the desktop do not get them, a running desktop Steam included, also with systemd 258 and newer. *Fix all* in Setup installs the rule with the password once and needs `setfacl` (package `acl`); until then the old rule stays in force.
- **Sessions without gamescope.** Steam and the launcher run in the stream's own compositor, one step less between a game and the stream, and a game with a Wayland window shows over the launcher. A small game window is scaled with its shape instead of forced to full size, FSR and NIS scaling and variable refresh rate are gone, and HDR reaches 64-bit games only.
- **FPS and preview from the stream.** The preview is a copy of the streamed picture, and Steam's FPS figure comes from the stream's compositor. On the launcher surface the FPS figure is the stream's rate.
- **An older session image is refused.** Session starts, the host for Moonlight and the doctor treat an image of 0.11 as missing and ask to rebuild it (`podstage runtime build`). A session that keeps running through the update can be stopped, and takes a stream again after a new start.
- **New devices only play.** A device you let in starts and streams the sandboxes open to it; *Play and manage* is a choice on the host, on the Devices page, with `podstage web invite|allow --manage` or with `podstage device right`. Devices signed in before this version keep managing until you set them to *Play*.
- **A sandbox list is a limit.** A device that only plays sees no other sandbox or session, and the Moonlights it paired open nothing more and go with it when it is removed.
- **The desktop's Steam is closed at the PC.** A device that only plays is not offered to close it for a session and reads that somebody at the PC has to. Setup → *Also for remote starts, without asking* closes it for every device.
- **The sandboxes of a device are chosen when you let it in.** Allowing, inviting and pairing list them, with *New sandbox for this device* and *All*; on the command line `--sandbox`, `--all-sandboxes` or, with one sandbox, neither.
- **podman 4.2.** The image build needs podman 4.2 or newer, and the `podman` check fails on an older one.
- **Image build without a compiler.** The AppImage brings the streaming host, the launcher and the Vulkan layer compiled, and `podstage runtime build` compiles them only if they are missing, damaged or of other sources. All packages of the image come from one day of archive.archlinux.org, so every build of a version has the same content; build the image once.
- **Android stream at the display's frame rate.** *Play here* asks for the refresh rate of the display, in whole Hz up to 240, instead of 60; above 60 fps the bitrate grows by the square root, as for the other clients. Rebuild the app once.
- **Android stream page.** It drops frames that stopped arriving while it waits for a key frame and sets the datagram buffer under its current name, as the streaming library's page does.
- **Streaming library.** The streaming host builds on moonshine at commit 9a9073e with ferriscope 0.8.1. Run `podstage runtime build` once.
- **No warning on packet loss.** Web UI, client and `podstage session status` no longer comment on lost packets; the loss figure stays.
- **README, docs and one wording.** The README says first what podstage is for and how it is built up, and the docs follow its words. `podstage sandbox list` and the client name a resolution as the web UI does: *Automatic (from the device)* and *Choose at the start*.
- **Game updates take their space once.** When the desktop has the version a sandbox updated a game to, a session start drops the sandbox's files that equal the desktop's and keeps mods, settings and saves. It compares for at most 30 s per start and goes on at the next one.

### Fixed

- **Custom Proton without Steam.** A sandbox without Steam, or one that starts on podstage's launcher, links the desktop's custom compatibility tools at every start. A Windows game with such a Proton starts there instead of failing as not installed.
- **Exact frame rate.** The stream to a 59.94 or 119.88 Hz display runs at that rate instead of the rounded one, also for a Moonlight client that asks for it, so no picture is doubled or dropped every few seconds. Run `podstage runtime build` once.
- **Resume over another network.** A client that comes back with another video packet size, as after a change from Wi-Fi to a VPN, resumes its stream instead of being refused.
- **Start after an image build.** The host starts as soon as the session image is built, also when the build ends while podstage looks for the image, instead of up to 30 seconds later.
- **Launcher fills the screen.** Under X11 the launcher sizes its window to the display and follows a mode change, so a compositor that leaves the size to the program shows no black bars. Run `podstage runtime build` once.
- **A Steam pad on the launcher surface.** A pad announced as a Steam controller becomes an Xbox pad there, which the launcher and its games read; on Steam Big Picture it stays a Steam Controller. Run `podstage runtime build` once and restart running sessions.
- **One status for a game's saves.** The games list reads a vault by the rule of the saves page: the conflict of a removed save folder pair no longer counts, and a vault state that does not read shows as a problem.
- **One rule for the language.** CLI, service, client, player and launcher take `PS_LANG`, else the first of `LC_ALL`, `LC_MESSAGES` and `LANG` that is set: German if it starts with `de`, else English. `LANGUAGE` is no longer read.
- **Same words and times in the web UI.** The resolution setting reads *Automatic (from the device)* and *Choose at the start* everywhere. Times take the format of the browser's language.
- **Service file behind a linked home.** Where `/home` is a link to `/var/home`, the doctor no longer calls a current service file outdated: the unit keeps the path it names while that leads to this install.

## [0.11.1] - 2026-12-30

### Changed

- **Setup shows problems first.** Blockers, warnings and notes stand at the top, the passed checks fold into one line, and a long detail opens on *Details*.
- **Setup is tidier.** Notes with nothing to press fold with the passed checks, all cards share one width without stray gaps, and the desktop Steam hint about session controllers is shorter.

### Fixed

- **Sessions page keeps its place.** A tab change elsewhere no longer drops the focus onto a disabled "+", and why "+" adds nothing stands on a line of its own.
- **Devices page holds still.** A late host answer no longer moves Remove, and the lines of a card stand close together.
- **Host name can be reset.** An empty name in Setup or `podstage config host-name ""` goes back to the machine's name.
- **Tray notices.** A stream start is told once, not again on a resume, and a start after a told drop always is. A failed start from the tray is reported with notifications off too.
- **Tray state.** The menu line and tooltip follow a stream change without opening the menu, and a built image is no longer reported missing. The state badge sits in its own cut of the mark, installed beside the menu entry.
- **Loss figure with H.264.** The loss figure no longer reads 0 % for a client that repairs losses with key frames: each request counts the frames the client drops until the key frame.
- **Stream settings match the stream.** The Automatic bitrate figure follows a running stream's mode, and an unknown value in `client.json` costs only its own setting.
- **Codec of a running stream.** The client resumes in the running codec and says so, or asks to end the session when the device cannot decode the stream, instead of failing with RTSP 500. A stream that does not fit otherwise, such as an HDR stream joined by this SDR client, gets the same advice, and the session keeps showing as running.
- **No stale session lines.** "Continue playing" and end or failure lines go with their session, and `podstage-play --ticket` takes any path.
- **Lutris import messages.** A missing game config, an unreadable file and a failed Proton lookup are reported separately.
- **Save sync time.** "Synced" moves forward only when a save pair was compared.
- **Uninstall beside a running setup.** The uninstall holds the setup lock, so a starting copy cannot write the unit or menu entries back while it runs. A held lock says that nothing was removed.
- **Shared prefix lock.** A save path that leaves a shared prefix through `..` no longer drops the prefix lock or lists the shared prefix as a host folder.
- **Clicks during a list change.** A click held while the launcher's games or the client's found hosts or sandboxes change reaches what was pressed, or nothing once it is gone.

## [0.11.0] - 2026-12-29

### Added

- **Several sessions.** One session per sandbox runs at once, up to `host.max_sessions` (3 by default), each on its own network. A second session on the same Steam account needs `same_account`, and a `library_rw` sandbox runs alone.
- **One host.** The host is one Moonlight entry whose apps are the sandboxes, paired once for all of them. Devices live in one register, web and Moonlight alike, with sandbox rights per device.
- **Stream player.** The podstage client streams with its own `podstage-play` (moonlight-common-c, FFmpeg, SDL3) and needs no Moonlight. An overlay on Select+Start+L1+R1 disconnects, shows statistics or ends the session.
- **Play here on Android.** The Android app plays the session in place over a browser stream (WebTransport and WebCodecs). *Open in Moonlight* starts the app named like the sandbox.
- **Stream settings.** The client's menu offers *Stream*: resolution, frame rate, bitrate, codec, audio channels and V-Sync per host, *Automatic* by default. The mode goes to the host's stream request, the rest to `podstage-play` as options (`--bitrate`, `--codec`, `--audio`, `--vsync`).
- **Stream quality.** The Sessions page and the client show frame rate, bitrate, round trip and loss of the running stream. A hint names the part that cannot keep up.
- **Rust host.** The CLI, service and tray are one static program, and the desktop surfaces are the tray and the web UI. `podstage open` shows the web UI as a local session, which can run the root steps behind pkexec and quit podstage.
- **Global games.** One game list serves every sandbox; a game appears in all of them unless hidden. A game running in one sandbox shows as running elsewhere in the others and refuses a second start.
- **Shared prefix.** A game in prefix mode Shared runs one Proton prefix in every sandbox and syncs its saves per scope, Parallel keeps one prefix per sandbox. Switching between them keeps the earlier prefixes as backups until they are deleted.
- **Proton pin.** A Shared game pins its Proton, and a missing tool stops that game with a message instead of falling back to another. A different build than the one that last ran the prefix is marked at session start.
- **Add games.** *Add games ...* adds games from Desktop Steam, Heroic, Lutris and a folder scan, as a copy or in place on the desktop prefix. *Detach from the desktop* copies that prefix and *Update from source* re-reads the record; neither writes into the source.
- **Heroic and Lutris.** Heroic offers GOG and sideloaded games, Epic and Amazon rows are greyed out; Lutris games come from its database. A game run by a Wine build is offered as a copy, with save folders picked from that prefix.
- **Without Steam.** The podstage surface replaces Big Picture with a launcher of its own, chosen on the Sessions page, in the editors, in the client or with `--surface`. The launcher lists, starts and ends games and ends the session.
- **Proton games without Steam.** Native, umu and Proton games run through umu from the launcher, with their prefix, saves and lock as in Big Picture. Steam Input does not apply there.
- **Sandboxes without Steam.** A sandbox created without Steam needs no login or provisioning and has only the podstage surface.
- **Tray.** The panel recolours a monochrome mark with a dot or ring for the state, and the menu lists each session with device, game, fps and Mbit/s and the host's load. Notifications, which can be switched off, tell about access requests, pairing, stream start and drop, failed checks and a finished image.
- **AppImage updates.** The AppImage embeds update information and the release carries its `.zsync`, so AppImageUpdate and Gear Lever can update it from 0.11.0 on.

### Changed

- **License.** Versions up to and including 0.9.5 were released under MIT, later versions are GPL-3.0-or-later, so they stay open and can build on GPL streaming hosts. Code contributed under MIT keeps its notice (`LICENSES/MIT.txt`).
- **Image rebuild.** Run `podstage runtime build` once; the image compiles the streaming host from source, so the build takes longer. The host is built on moonshine for both Steam and the launcher.
- **Moonlight app names.** Moonlight shows one host, and each app tile carries the sandbox's name instead of "Steam Big Picture". Renaming a sandbox gives its app a new id.
- **Set up again.** Every Moonlight device pairs once and web devices sign in again, and settings, sandboxes and games are set up again by hand or with the migration script (`docs/migrating-with-an-agent.md`). Existing sandbox folders and game data are taken over when created again under their names.
- **Steam starts on connect.** A former sunshine sandbox starts Steam with the first connection, not with the session. Its preview stays empty until then.
- **Own network per session.** A session has no LAN broadcast and accepts no inbound LAN connections, and sessions on one host do not find each other in Steam's LAN list. Play together through Steam online or published ports.
- **GPU requirement.** Streaming needs Vulkan Video encode, so GTX cards, AMD before RDNA2 and Intel integrated graphics no longer stream; 0.9.5 keeps working there. AMD and Intel encoding is untested.
- **Client update.** An installed client updates itself once to API level 2. It then streams without Moonlight.
- **Disconnected sessions.** Moonlight no longer marks a disconnected session as running and offers no *Quit* for it. Opening its tile resumes it.
- **Mouse and keyboard.** `host.mouse_keyboard` is on by default and applies to every client: off, a session started after the change drops their mouse and keyboard and `podstage-play` leaves the pointer free, while gamepads, touch and pen pass. The client and the Sessions page say when it is off.
- **Delivery.** podstage ships as one AppImage; the pipx and source installs are gone. Settings live in `podstage.toml`, which does not read `config.toml`.
- **Game commands.** `game copy`, `game takeover` and `game scan` are replaced by `game add --from` and the `game hide` / `game show` pair.
- **Host contract.** The host contract is version 2: a pairing PIN names its request.
- **Dependencies.** Built with Rust 1.101.0 and current crates, base images and vendor pins, among them ksni 0.4, zbus 6, dav1d 1.6.0 and the newest moonlight-common-c. The streaming host builds on moonshine v0.24.0, with tokio-enet 0.3.1 from crates.io instead of a pinned copy.

### Removed

- **sunshine.** Its web UI, live quality, DualSense emulation switch and gamepad reconnect are gone with it.
- **Desktop app.** The PyQt6 window is gone; the tray and the web UI take over.
- **Runtime start modes.** `podstage runtime start --mode desktop|steam|probe` are gone.

### Fixed

- **CPU for the stream.** Each session's network forwarder runs in the slice `podstageforwarder.slice`, which gets CPU before other desktop load. The session and head containers run in `podstage.slice` at the default weight.
- **Autostart game.** The autostart game starts once Big Picture is up, as Steam ignores a non-Steam game on its startup command line. A launch Steam holds at a confirmation the stream does not show is named in the session status.
- **Audio stalls.** The stream player holds about 60 ms of sound with the 512-frame device chunk it asks for, more with larger device chunks, and grows up to 225 ms after a stall, so repeats up to about 200 ms are not heard. A clean network shrinks the buffer again by one phase-matched splice of a few ms at a time.
- **AV1 on the GPU.** The stream player decodes AV1 with VA-API or Vulkan where the GPU takes it. A GPU that refuses the first key frame hands the stream to the next decoder, in the end libdav1d.
- **Ports of a new sandbox.** A sandbox added without a port base no longer gets a block with a port in use on the host, such as the one of another instance's running head. Another instance that is stopped holds no port and is not seen.
- **Connecting while Steam starts.** A first Steam start no longer ends the stream with "No video received from host": the compositor sends a black picture until Steam's first window, and one frame a second while nothing changes.

### Security

- **Bound pairing and streams.** A Moonlight PIN pairs only the waiting request it was typed for, named by a random id and shown with the device's address. A session's video, audio and control traffic go only between it and the address that launched or resumed the stream.
- **Host devices out of games.** Of the host's devices games get only the GPU's nodes, `/dev/fuse`, `/dev/ntsync`, `/dev/dxg` and the session's own pads, from an allowlist by device class and kernel name; every other device stays out, also of a kind the list does not know. A node bound for a device that is unplugged during a session can reach the next device the kernel gives its number.

## [0.9.5] - 2026-12-16

### Fixed

- **Image build on current Arch.** Arch's shadow package now ships
  newuidmap and newgidmap with effective file capabilities, which a rootless
  container cannot exec; the build strips them like labwc's instead of
  failing at the capability guard. wlroots builds with `-Dwerror=false`, so
  the new libinput switch type no longer fails its compile.
- **Image package cache.** Every installing build step empties pacman's
  cache (`pacman -Scc --noconfirm` kept it), about 0.5 GB less per image.
  The changed first step also rebuilds every layer, so no build reuses a
  cached layer whose package database the mirrors no longer serve.

## [0.9.4] - 2026-12-16

### Fixed

- **AppImage on minimal systems.** The AppImage carries the X11 libraries
  Qt's xcb plugin links beyond a minimal X11 system (libxkbcommon-x11,
  libxcb-cursor and the xcb-util family, from Ubuntu 22.04) next to the
  bundled Qt. Where one is missing on the host, Qt cannot load the plugin and
  the desktop app exits without a window and without an error.
- **Client question with three answers.** "Close desktop Steam and start", "Always close" and "Cancel" stack vertically, so no label is cut off with wider fonts.

## [0.9.3] - 2026-12-16

### Added

- **Tray.** The desktop app keeps a tray icon with the session state and
  load, start and stop per sandbox, the pairing PIN, access requests, the
  web UI and *Add device*; closing the window hides it there. *At login* on
  the Setup page, the tray menu and `podstage desktop autostart tray` start
  it hidden at login ([maintain](docs/maintain.md#start-podstage-at-login)).
- **Single instance.** A second start of the desktop app brings up the
  running window instead of opening another one.
- **Desktop entry check.** `podstage doctor` warns when the autostart or menu
  entry starts a file that is gone, which a deleted AppImage leaves behind
  silently; `podstage desktop refresh` points the entries at the running
  install.
- **Fix all.** The Setup page runs the fixes of every failing check with one
  pkexec prompt and reports each item; image builds keep their own button.
  `podstage setup --fix-all` runs the user fixes and prints the root ones as
  one `sudo` line.
- **Client download with host and code.** *Install client* on the invite
  page and in Manage → Devices downloads
  `podstage-client_<host>_<port>_<CODE>.AppImage`, whose assistant reads
  host and code from the name. On Linux the invite page offers the client
  first and folds the browser sign-in behind *Use this browser instead*.
- **Approve a device without a code.** *Request access* in the client or
  on the browser sign-in page asks the host, which answers in the desktop
  app (dialog, tray message or Devices page), in Manage → Devices or with
  `podstage web allow|deny`; both screens show a two-digit check number to
  compare, and a browser gets its token as the HttpOnly cookie only.
  *Allow access requests* (`[web] access_requests`, on by default, also
  after an upgrade) switches it off and denies the pending requests
  ([security](docs/security-guide.md#access-requests)).
- **Web and desktop on par.** Manage gains *Fix all* on Setup (the root
  fixes come back as commands to copy), the NVENC session count on Session
  and *Add file …* for own copies on Games. The desktop Web card sets
  *Listen on* and *Port*, and the desktop game editor has the *Icon*
  artwork slot.
- **AppStream metadata.** The AppImage carries
  `io.github.slooock_dev.podstage.appdata.xml` with description, screenshots
  and release history, so software catalogs and AppImage tools list it with
  its details instead of the bundled Python's.
- **Devices page.** The desktop app lists the signed-in devices and the
  pending access requests with *Revoke*, *Allow* and *Deny* as Manage →
  Devices does, and opens *Add device* from there.
- **Login continues into the library.** Once a streamed login's Steam login
  settles, the client ends that stream, the host restarts the sandbox as its
  regular session with the library provisioned, and the client connects to
  it. The desktop app and the web UI offer *Continue with your library*.
- **Always close for remote starts.** *Always close* on the desktop Steam
  question of the web UI and the client stores `close_desktop_steam_remote`:
  later starts and logins from there close it without asking. The Setup
  page switches it back (*Also for remote starts, without asking*).
- **Keep the AppImage in ~/Applications.** A Setup checkbox, and the
  one-time login offer for an AppImage in Downloads, moves the file to
  `~/Applications` and restarts from it; a running session keeps streaming.

### Changed

- **Shorter hints.** Hints in the desktop app, the web UI and the client
  name the state and leave the action to its button, without mechanics and
  without the CLI as the only way out. Moonlight is spelled as the product
  name everywhere, and the German texts say *Session* throughout.
- **Client assistant signs in before Moonlight.** The host step precedes the
  Moonlight install, so the code does not expire during a flatpak download;
  the done step names the stream exit (L1+R1+Select+Start).
- **Setup first.** The desktop app opens on Setup while a check fails and
  marks it in the sidebar; the Session page offers *Steam login* for a
  sandbox without one.
- **Client start texts.** The client's session screen shows one translated
  step per start phase instead of the host's log lines; a failed start shows
  the last raw line.

### Fixed

- **Text entry in the client.** Return confirms a picker after keyboard
  typing, while pad A, which Steam's desktop layout sends as Return, types
  the focused key. Ctrl+V and the context menu paste into the address, code
  and name fields; a pasted URL leaves its host and port.
- **Moonlight install errors.** A failed install shows flatpak's last line,
  and a missing flatpak has its own message.
- ***Start Steam again* without Steam.** The assistant offers it only where
  a Steam it can start is installed.
- **Invite URLs in web Manage.** Manage opened as `localhost` on the host
  shows invites with the first LAN address instead of a loopback URL no
  device reaches.
- **`curl | sh` on a dead code.** `install.sh` for an expired or used code
  prints that and exits 1 instead of handing `sh` an empty script; the
  console line uses `curl -fSsL`.
- **Moonlight 6 pairing on moonshine from host surfaces.** The desktop app,
  the web UI and `podstage session pair` take the id of the newest Moonlight
  waiting in moonshine's log, since Moonlight 6 keeps a random id per
  install. Without such a line they fall back to the legacy fixed id.
- **Web service after an in-place update.** The desktop app, `podstage
  setup` and `podstage web enable` restart the web unit when its launcher
  was replaced in place (a rebuild, a self-update) and leave it running
  otherwise.
- **Starts that die.** A start waits up to 5 s for a held stream port and
  refuses with `port_busy` instead of starting a session that cannot bind
  it. A container that exits right after its start reports `session_died`.
- **First start of a fresh sandbox.** When Moonlight ends without video
  while Steam bootstraps, the client shows *Steam is getting ready*, waits
  for the first frame and connects once more by itself.
- **Port blocks of removed sandboxes.** A new sandbox gets no port block of
  a removed one (`retired_port_bases`), where Moonlight still holds the old
  host; the editors warn on such a port, and the client names a stale
  Moonlight host.
- **AppImage directory modes.** Directories inside the AppImage are
  world-readable and traversable, so mounts that enforce modes (firejail,
  loop mount) start it instead of failing with "AppRun: Permission denied".
- **`podstage sandbox add` image hint.** It names the image build only while
  the backend's image is missing.

## [0.9.2] - 2026-12-15

### Added

- **Android client (experimental).** `clients/android/` wraps the web UI in a
  WebView and adds *Open in Moonlight* to Play, an explicit intent to
  Moonlight for Android's `ShortcutTrampoline`. Built locally with
  `tools/build_apk.sh`, not in CI or the release ([guide](docs/android.md)).

## [0.9.1] - 2026-12-15

### Added

- **Compose file and Quadlet unit for the control container.**
  `containers/control/compose.yaml` and `podstage.container` run `podstage
  serve` with the flags of the `podman run` line in `docs/container.md`.

### Changed

- **Client framing.** The podstage client is documented and labelled as a
  Linux app with Steam integration made for the Steam Deck;
  [devices](docs/devices.md#use-the-client-on-another-linux-pc) says what
  applies on other Linux PCs.
- **Client download in the web UI.** Manage → Devices offers the client
  AppImage with a link invite for the signed-in browser, whose redeem adds a
  token to that device instead of creating one; a revoke ends all of a
  device's tokens, a logout only the caller's.

### Fixed

- **moonshine pairing from the client.** The client reads its Moonlight's
  per-install `uniqueid` from Moonlight.conf and sends it with the PIN, which
  moonshine accepts only for that id; the host submits the legacy fixed id
  when none is sent, see `docs/troubleshooting.md`.
- **Pairing offer under a translated Moonlight.** The client runs `moonlight list`
  in English, so a German locale no longer turns an unpaired host into
  *Host not reachable* without offering the PIN.
- **Client download on a Linux PC.** Browsers download the client as
  `podstage-client.AppImage`; without arguments AppRun starts the client for
  a file name that contains `client`, on any OS.
- **Client on a Linux desktop.** Off SteamOS the assistant's first step
  writes the menu entry `podstage-client.desktop` (starts `launch.sh`), and a
  later manual start of a set-up client shows the tiles and refreshes the
  placed copy instead of the assistant.
- **Steam flatpak.** The shortcut step is skipped with a note when only the
  Steam flatpak is installed, instead of waiting a minute for a `steam
  -shutdown` that does not exist there.
- **Client update after *Later*.** *Later* postpones the update only until
  the client restarts, and the menu offers *Update to <version>* meanwhile;
  only a failed check or a rollback still blocks a version for good.
- **Blocked client versions.** The client keeps every version whose check
  failed or that was rolled back blocked, not only the last one; 0.9.0's
  single `declined_version` is taken over. A 0.9.0 client that pressed
  *Later* on 0.9.1 stays blocked; see `docs/troubleshooting.md`.
- **Menu update without an update.** *Update to <version>* says so on the
  tiles when the fresh hello offers nothing (host back on this version, no
  package, blocked version).

## [0.9.0] - 2026-12-15

### Added

- **Web service.** `podstage serve` serves the web UI and an HTTP API on port
  47800 as the user unit `podstage-web.service` (on for new installs,
  `podstage web enable|disable|status`), announced over mDNS as
  `_podstage._tcp`. Devices sign in once with a single-use invite code
  (`podstage web invite`) and keep a token the host stores only as a hash;
  `podstage web devices|revoke` manage them.
- **Web UI.** Play is a sofa view for gamepad, touch and mouse: sandbox tiles,
  start, stop, pairing PIN, preview. Manage mirrors the desktop app page for
  page (Session, Sandboxes, Games with takeover, own copies and art upload,
  Setup, Logs, Devices); root steps appear as commands to run on the host.
- **Deck client.** The AppImage started on SteamOS without arguments is a
  Gaming Mode client: a tile per sandbox, one press starts the session and
  Moonlight, with a pointer mode per sandbox. The invite page installs it; its
  assistant sets up Moonlight, the Steam shortcut and a trackpad layout, and
  updates come from the host with a rollback to the previous version.
- **Control container.** `containers/control` runs `podstage serve` in a
  container against the host's podman socket ([guide](docs/container.md)).

### Changed

- **Session lock.** Session start and stop hold a file lock across processes,
  so the desktop app, the CLI and the web service cannot start two sessions
  or stop one mid-start. A second attempt is refused as busy.
- **Locked config writes.** Every `config.toml` change is a locked
  read-modify-write, so concurrent changes from several surfaces all survive.
- **One action layer.** The CLI, the desktop app and the web call the same
  actions in `core/actions`, so refusals and questions are the same on every
  surface.
- **The web service is on for new installs.** `podstage setup` or the first
  start of the desktop app on a new install writes and starts the unit,
  listening on port 47800 of every interface; an existing install is asked
  once by the desktop app and told by `podstage setup`. `podstage web
  disable` turns it off.
- **`podstage uninstall` deletes sandboxes without pkexec.** Container-written
  files go through `podman unshare`; what still needs root is printed as a
  command, like the other root steps.
- **Docs.** The README is an overview; installation, games, backends, the web
  service, the Deck client, security, CLI, configuration and troubleshooting
  each have a file under `docs/`. The screenshots are generated from demo
  data by `tools/screenshots.py`.

### Fixed

- **Uninstall with kept sandboxes deleted them outside a checkout.** The homes
  root and each sandbox's overlay storage now survive the removal of the data
  dir they lie in, and a file that cannot be deleted is reported instead of
  ignored.

## [0.8.1] - 2026-12-15

Rerun `podstage setup` (new udev rules) and rebuild both images (`podstage
runtime build`, then `podstage runtime build --backend moonshine`): the touch
click mode pin is a new script in the image, and the seat shim opens the input
mirror's devices.

### Added

- **Touch and trackpad on a Deck.** Moonlight needs *Optimize mouse for remote
  desktop instead of games* on, and the Moonlight shortcut's Steam Input the
  right trackpad as *As mouse*; taps then hit in Big Picture and MO2.

- **Take over from the desktop.** *Take over from the desktop …* in the game
  editor, the folder scan and `podstage game takeover` turn a desktop Steam
  non-Steam shortcut of a Windows game into an entry that uses the desktop's
  game folder, Wine prefix and compat tool in place, with name, art, `:rw`
  folders, host lock and the Mod Organizer 2 direct start (the desktop's
  other MO2 arguments kept). A shortcut on Steam's own Proton needs a
  `library_rw` sandbox (offered, otherwise not taken over), and folders that
  a mount cannot carry (the home or above, a system path, a `:`) refuse the
  takeover with the reason.
- **Own copies.** Chosen files inside a shared folder stay per sandbox: the
  session sees the sandbox's copy, made once from the desktop file, bound
  over the desktop path and never refreshed from it (editor *Edit*,
  `podstage game own`). Programs that replace the file by rename cannot save
  it in the session, and an edit of the copy during a session applies at the
  next start.
- **Prefix lock.** A desktop process whose `WINEPREFIX` or
  `STEAM_COMPAT_DATA_PATH` names a taken-over game's prefix refuses the
  session start like a host lock match. A forced start leaves that game out
  of the session.
- **Desktop Steam with the sandbox's account.** With *Close the desktop Steam
  when a session starts* off, a session start of a sandbox with taken-over
  games is refused while desktop Steam runs under the same account (*Start
  anyway* and `--force` leave those games out, the streamed login has no
  override); with it on, a failed close refuses the start even when forced.
  Desktop Steam or a taken-over game started on the desktop during a session
  gets a warning on the Session page and in `podstage session status`.
- **`/home` spelling in the session.** Where `/home` links to `/var/home`,
  the container's `/home` holds the same link for the host user, so
  `/home/<user>/…` paths in MO2 INIs, launch options and library paths
  resolve.
- **Doctor checks taken-over games**: the shared prefix, the compat tool
  against the desktop's, own files (a link or a folder on the desktop
  included), the desktop shortcut, a run in the sandbox's own prefix after
  the takeover, the `/home` link and the account rule.

### Changed

- **The GUI tables sort by column** (header click, ascending and descending;
  sizes and counts as numbers). The saved order of folders and variables stays
  the load and add order, not the view's.
- **Every proton game starts through `<id>-wrap.sh`**, which changes into
  the start folder before `%command%` (the session's Steam does not) and
  replaces `<id>-saves.sh`. The launch options of every existing proton
  shortcut therefore change once at the next session start; appid, play
  time and compat tool mapping stay.
- **The touch click mode pin is event-driven.** `podstage-touch-pin` sets
  gamescope's `touch_click_mode` before Steam starts and again whenever
  Steam writes another mode to `STEAM_TOUCH_CLICK_MODE`, replacing the 30 s
  re-pin during which mode 4 dropped pointer motion. It logs to the journal
  on sunshine and to `$XDG_RUNTIME_DIR/app.log` in the container on
  moonshine.
- **A relative `workdir` is a validation error.** One such game entry blocks
  its sandbox's session start until the path is absolute (`~/` and
  `${HOST_HOME}` count).

### Fixed

- **Client input reached the desktop since 0.5.5** (security relevant; rerun
  `podstage setup` and install the rules). sunshine's `libvirtualhid …`
  keyboard, mouse, touch and pen devices are now seat-pinned and owned by
  both udev rules, and doctor fails and a sunshine start refuses, even with
  `--force`, while the installed seat rule lacks a device match.
- **No keyboard, mouse, touch or pen on sunshine with `gamepad_reconnect`
  on.** seatd refused every mirrored `/dev/input` symlink because it resolves
  to `/dev/input-real`, so the seat shim opens those nodes for labwc
  itself.
- **A game folder in both pressure-vessel lists** had no defined access.
  The rows are merged first, as for the container mounts: a folder lands in
  `PRESSURE_VESSEL_FILESYSTEMS_RW` or `_RO`, write access winning, and one
  covered by a listed parent with the same or more access is dropped.

## [0.8.0] - 2026-12-14

Rebuild both images (`podstage runtime build`, then `podstage runtime build
--backend moonshine`): umu games need `umu-run` from the image, save sync
needs the new game-end watcher in the entrypoints.

### Added

- **Non-Steam games per sandbox.** A Games page and `podstage game` keep
  each sandbox's own `proton`, `native` and `umu` entries in the config and
  write them into the sandbox Steam as shortcuts at session start, with
  launchers, art, compat tool, extra folders (listed for pressure-vessel in
  `PRESSURE_VESSEL_FILESYSTEMS_RW/RO`) and an optional autostart. Entries
  copy to other sandboxes, a rename moves the Proton prefix to the new
  shortcut id, and `podstage doctor` checks start files, folders, compat
  tools and `umu-run`.
- **Folder scan.** `game_dirs` (global) lists the folders to scan; every
  game folder becomes a suggestion with its likely start file (Mod Organizer 2
  first in a modlist folder), and only the confirmed ones are added.
- **Host lock.** A per-game regex is matched against desktop process
  command lines before the session starts; the GUI warns and offers to start
  anyway, `podstage session start` aborts unless `--force`; a forced start
  runs the matching games without save sync.
- **Save sync for non-Steam games.** Folder pairs sync at game start and end
  with the host as the truth, a watcher in the container catches game ends
  the launcher misses, and every overwrite is preceded by a snapshot (newest
  10 kept, plus both sides of an open conflict). Changes on both sides
  become a conflict, resolved on the Games page or with `podstage game saves
  … resolve`; *Find save folder* lists a Wine prefix's user folders.
- **moonshine "Keep without client".** A per-profile disconnect grace on the
  Session page (default 10 min, 60 s before) sets moonshine's
  `stream.timeout`; when it runs out, moonshine ends the session and the
  running game with it.

### Removed

- **Focus nudge.** The watchdog (`podstage-focus-nudge`,
  `PS_FOCUS_NUDGE`) no longer attached on the moonshine backend, and Big
  Picture keeps its navigation focus without it.

## [0.7.0] - 2026-12-14

Switching an existing checkout to the AppImage: start the checkout once first
(it writes its `homes/` location into the config), or set the old location on
the Setup page afterwards. Otherwise the AppImage looks in
`~/.local/share/podstage/homes/` and shows none of the existing sandboxes.

### Added

- **AppImage.** Each release carries `podstage-<version>-x86_64.AppImage`
  with its own Python, PyQt6 and the image sources; without arguments it
  starts the GUI, with any argument the CLI. podman and the udev install still
  come from the host.
- **Installs without a checkout.** The wheel carries `containers/`, `host/`
  and `assets/` (`podstage.resources`), so `pipx install` builds the same
  images with the same source hash as a checkout; sandboxes then default to
  `~/.local/share/podstage/homes/`. A checkout keeps `homes/` in the repo and
  writes that location into the config, so a later switch keeps them.

### Changed

- **Desktop entries point at the running install's launcher** (AppImage,
  `podstage-ui` or `ui.sh`), and the GUI rewrites entries whose launcher moved
  at startup.
- **The update check uses the host's CA bundle**, so it works from the
  AppImage on Debian, Arch and SteamOS too.
- **The build backend is hatchling.** `pip install -e .` is unchanged.

## [0.6.1] - 2026-12-14

### Fixed

- **Games uninstalled on the host leave the sandbox.** Sharing only ever
  added, so the sandbox kept their manifests and downloaded them again into
  the host library; provisioning now removes shared entries the host no
  longer has, keeping the prefix and saves.
- **Depot updates the host already has are not downloaded again.** A depot
  from another app (Ubisoft Connect) updates without the game's buildid
  moving, so the sandbox kept the old depot manifest; when the sandbox has
  that update pending and the host is fully installed, the host manifest is
  copied in.

## [0.6.0] - 2026-12-11

Rebuild both images (`podstage runtime build`, then `podstage runtime build
--backend moonshine`), and re-run `podstage setup` for the new udev rule and
the `cuse` module.

### Added

- **Gamepad type and server name are now profile settings.** The pad select
  (auto/x360/xone/xseries/ds4/ds5/switch/generic) joins the encoder knobs on the
  Session page and the name field sits under Backend, both persisted in the
  profile instead of the tmpfs `sunshine.conf`. The name reaches
  `sunshine_name` / `PS_MOONSHINE_NAME` and the host's avahi announcement
  through `runtime.advertised_name`, sanitized the same way the derived one is.
- **Pinning a PlayStation pad mounts the host `/dev`.** A ds4/ds5 pad is a
  kernel HID device built through `/dev/uhid`, not a uinput one, so forcing it
  without the wide mount made sunshine create no pad at all. `session._options`
  derives `PS_NEEDS_UHID` from the pinned pad and the doctor checks
  `/dev/uhid` for those profiles too.

### Changed

- **moonshine v0.22.0.** moonshine starts every application in a bubblewrap
  sandbox of its own instead of a systemd transient unit, so the systemd1 stub
  is gone, and its compositor is ferriscope, whose Vulkan WSI layer is kept
  out of the nested gamescope session (games showed black otherwise).
  Its new control panel stays off, because `config.toml` is regenerated on
  every start and panel edits would be lost.
- **moonshine sessions get a CDI spec without NVIDIA's
  `disable-device-node-modification` hook, and `unmask=/proc/*`.** The hook
  mounts a file over `/proc/driver/nvidia/params`, and like podman's masks it
  stops the sandbox from mounting a fresh procfs, so moonshine refuses to
  start. podstage generates the spec per start with `nvidia-ctk` and passes it
  with `--cdi-spec-dir`; `podstage doctor` probes the nested sandbox under the
  same flags.
- **The udev owner rule grants `/dev/cuse`, and the install loads `cuse`.**
  moonshine binds a per-session CUSE proxy at `/dev/uinput` in its sandbox, and
  without it Steam Input cannot create virtual controllers in the stream. The
  install runs `modprobe cuse` and writes `/etc/modules-load.d/podstage.conf`,
  since the rule never applies to the unloaded module's static node.
- **Runtime image on a current Arch base**, sunshine and wlroots unchanged.

### Fixed

- **The sunshine backend starts on current Arch packages.** labwc ships with
  the file capability `cap_sys_nice=ep`, which a rootless container cannot
  grant, so the kernel refused to exec it and no session came up. The image
  strips it, and the build fails on any other binary with an effective file
  capability.
- **The login button opens the sandbox Steam, not the desktop one.** Steam's
  launcher reads `XDG_DATA_HOME` before `HOME`, so launching with `HOME` alone
  put the bootstrap, the client and `loginusers.vdf` in the desktop profile.
  Every host-side launch now goes through `sandbox.steam_env`, which repoints
  `HOME` and the four XDG dirs while leaving `XDG_RUNTIME_DIR` and the display
  vars on the host.
- **Sandboxes written by that bug are repaired on launch.** Steam also prefers
  an existing `~/.steam/steam` over the XDG data dir, so
  `sandbox.drop_foreign_steam_links` unlinks install links that resolve outside
  the sandbox and the launcher bootstraps a fresh install inside it.
- **ufw hosts are checked and fixed instead of reported as unprotected.** The
  firewall checks read ufw's enabled flag and user rules, also with `ufw` in
  `/usr/sbin` outside a login PATH, and the fixes open each port with
  `ufw allow` instead of running a `firewall-cmd` that is not installed. A rule
  narrowed by source, interface or rate limit, or shadowed by an earlier
  DROP/REJECT, does not count as open.
- **Uninstall deletes exactly the ufw rules podstage opened.** Ownership comes
  from podstage's own fix record, and with the root-only `/etc/ufw/user.rules`
  uninstall emits the `ufw delete allow` lines from that record. `podstage
  setup --applied` records a fix applied outside the GUI, so the check reports
  it as "not verifiable without root" instead of a warning that never clears.
- **The GUI uninstall plans its root steps before it deletes anything.** It
  removed the data and config first, so the firewall ports derived from the
  profiles fell out of the plan and a missing pkexec aborted with the user
  data already gone. `teardown.uninstall()` now owns the order (guard, plan,
  then remove) for both the CLI and the GUI.
- **A failed action no longer closes the GUI.** PyQt6 aborts the process on an
  exception that escapes a slot, so the GUI shows it in a dialog instead, and
  reports a missing `tomli-w` at startup rather than crashing at the first save.
- **The Session page scrolls instead of crushing its rows.** The sunshine
  quality panel made the page taller than the default window, which squeezed
  every field below its height; the name field is now labelled "Server name".

## [0.5.8] - 2026-11-16

Rebuild the runtime image (`podstage runtime build`), its Arch base digest
moved.

### Fixed

- **Steam's UI and 32-bit games fall back to Mesa on NVIDIA.** On Arch the
  32-bit library glob also matched the 64-bit libraries in `/usr/lib`, which
  were bound into `/usr/lib32` and broke 32-bit GL silently. Only ELFCLASS32
  files are bound now, searched in `/usr/lib32`, the Debian i386 multiarch dir
  and `/usr/lib` (thanks @NicolasMunozC).

### Changed

- **Runtime image on a current Arch base**, sunshine and wlroots unchanged.
  CI tests Python 3.11 to 3.15.

## [0.5.7] - 2026-09-22

No image rebuild needed, the runtime image is unchanged.

### Fixed

- **Doctor wakes disabled monitors again on NVIDIA.** CDI specs from
  nvidia-container-toolkit 1.20 carry `/dev/nvidia-modeset` with major/minor and
  silently override the probe's `/dev/null` stand-in, so vulkaninfo probed the
  host connectors on every GUI start. The probe now bind-mounts `/dev/null` over
  the node inside the container before running vulkaninfo.

## [0.5.6] - 2026-09-22

No image rebuild needed, the runtime image is unchanged.

### Fixed

- **Duplicate pairing records lock out the client.** sunshine v2026.914 refuses
  a certificate that sits in more than one paired record, which reaches the user
  as "client is not authorized" (401) and a host that stays locked in moonlight.
  Session start prunes the older records from the sandbox state, a pairing
  removes the duplicate it creates through the API.

- **Pairing on the sunshine backend.** `POST /api/pin` needs the pending
  request's `pairing_id` since sunshine v2026.914, so every attempt after the
  0.5.5 version bump failed with API 400. The PIN now goes out with the id from
  `GET /api/pin`, under a 30 s timeout because the endpoint answers only once
  the handshake resolved.

### Added

- **ntsync passed into the container** (`--device /dev/ntsync`, only when the
  host node exists and is writable for this user), so Proton can use the
  kernel's NT sync primitives instead of fsync/esync. Which games take that path
  stays the Proton build's decision, so podstage exports no ntsync variable;
  doctor reports the node as informational.

## [0.5.5] - 2026-09-21

Needs an image rebuild for both backends (`podstage runtime build`, then
`podstage runtime build --backend moonshine`).

### Added

- **Doctor reports superseded build images**, cleared by `podstage runtime
  prune-images` or the Setup button. Untagged plus the `io.podstage.src-hash`
  label identifies them. Removal needs `-f` (an interrupted build leaves a
  buildah working container pinning the image) and so refuses while a session
  runs.

- **Progress for the image build**: bar, current step and elapsed clock on the
  Setup page, parsed from podman's `STEP n/m` and `--> Using cache`. Steps are
  weighted by kind and the fraction is monotonic. It stays an estimate: a
  long single step parks the bar, which is what the clock is for.

### Changed

- **Pinned versions bumped**: sunshine to v2026.914.233613, moonshine to
  v0.16.1, and the arch base digest. Hence the rebuild.

- **GUI texts shortened.** Tooltips and hint labels explained mechanisms the
  user does not need in order to decide; the requirements and gotchas stay.

### Fixed

- **Type annotations corrected**, found by pyright: the telemetry meters
  declared `int` for a percentage every caller computes as a float, and four
  sites accessed an attribute the checker sees as optional. Runtime behaviour
  is unchanged; `pyright src/podstage` is clean.

- **Scrolling a page no longer rewrites the setting under the cursor.** Qt
  lets a spin box or combo consume any wheel event beneath the pointer, and
  each of these persists on change, so the edit reached config.toml silently.
  `widgets.SpinBox`/`ComboBox` pass the wheel through only while focused;
  `setFocusPolicy` does not cover this, it only decides whether the wheel
  gives focus.

- **Sandbox sizes refresh when a session ends.** They were measured once and
  cached for the life of the GUI, so a sandbox that shrank during a session
  kept its old number until a restart.

- **Orphaned download staging is purged at provisioning.** Steam leaves
  `steamapps/downloading/<appid>` behind on an interrupted commit, tens of GB
  per game. Dropped when the manifest is gone or reports FullyInstalled with
  no update bit. An unreadable manifest counts as a live download.

## [0.5.4] - 2026-08-26

### Fixed

- **Doctor's GPU probe no longer wakes disabled monitors.** The vulkaninfo
  container gets no display access: render nodes instead of all of /dev/dri
  (Mesa), /dev/null as /dev/nvidia-modeset (NVIDIA; a missing node segfaults
  the ICD). vulkaninfo's VK_KHR_display pass otherwise probed the host
  connectors on every doctor run, GUI start and setup recheck included.

## [0.5.3] - 2026-08-24

### Fixed

- **Sandbox size columns report allocated blocks instead of apparent size.**
  Steam preallocates `steamapps/downloading` as sparse files, which roughly
  doubled the displayed sandbox size (`du -sb` → `du -sB1`).

## [0.5.2] - 2026-08-23

Needs an image rebuild for both backends (`podstage runtime build`, then
`podstage runtime build --backend moonshine`).

### Added

- **Per-sandbox `library_rw` option** (profile dialog, `podstage sandbox add
  --library-rw`): mounts the shared Steam libraries plain read/write instead
  of as overlays, so sandbox-side game updates persist to the host library.
  Default stays overlay.
- **Gamepad reconnect** (`gamepad_reconnect` experimental feature, Setup-page
  button, `podstage session gamepad-reconnect`; sunshine only): fakes an
  unplug/replug of the streamed pads, was relevant for the current Stalker 2 release.
## [0.5.1] - 2026-08-10

Needs a moonshine image rebuild (`podstage runtime build --backend
moonshine`); the sunshine backend is unchanged.

### Added

- **The Guide hold time is adjustable** (200-10000 ms) next to the Setup-page
  switch; off stores 0 and re-enabling restores the last value. A hand-set
  `guide_hold_ms` in config.toml now shows up in the GUI instead of being
  overwritten by the toggle.

### Fixed

- **Focus nudge and FPS probe survive reconnects on the moonshine backend.**
  gamescope dies with every stream session there, taking both helpers with it,
  so from the second connection on Big Picture navigation stayed broken after
  game exits and the FPS row stayed empty. The entrypoint now supervises both
  and re-asserts `mangoapp_use_output_timing` per gamescope.

## [0.5.0] - 2026-08-10

### Changed

- **Breaking: sandbox lifecycle moved to `podstage sandbox`.**
  `session add/remove/list/login/setup/clear-overlay` are now
  `sandbox add/remove/list/login/setup/clear-overlay`, matching the GUI's
  Sandboxes/Session split. `podstage session` keeps start/stop/status/pair.
  No aliases; scripts using the old verbs must be updated.

## [0.4.0] - 2026-08-10

Needs an image rebuild for both backends (`podstage runtime build`, then
`podstage runtime build --backend moonshine`).

### Added

- **Hold Select/Back for 2 s to press the Guide button** (Steam menu, e.g.
  to quit a game), on both backends: sunshine's `back_button_timeout` and
  moonshine's built-in `home_button.hold_ms`, wired through
  `PS_GUIDE_HOLD_MS` from a Setup-page switch (default on, 0 = off). Steam
  Deck clients cannot send Guide themselves; the local Steam consumes the
  button.

## [0.3.1] - 2026-08-10

Needs a moonshine image rebuild (`podstage runtime build --backend
moonshine`); the sunshine backend is unchanged.

### Fixed

- **Moving content no longer flickers in Big Picture on the moonshine
  backend.** Without composition gamescope presents client buffers as
  separate subsurface planes (a 1x1 black backing on the root surface, the
  Steam UI on subsurfaces), and moonshine miscomposites that tree: regions
  that move between frames show stale content. gamescope now runs with
  `--force-composition` on moonshine only, committing a single composited
  buffer that moonshine scans out directly. The flag alone is not enough:
  Steam writes `GAMESCOPE_COMPOSITE_FORCE=0` to the X root at startup and
  gamescope adopts it, so the entrypoint re-asserts the convar every 10 s.
  Games were already a single opaque plane and are unaffected.

## [0.3.0] - 2026-08-09

Upgrading from 0.2.4 needs no migration: profiles, sandboxes, overlay storage
and pairings carry over, and the config file gains its new keys with defaults.
Three things to know:

- **Rebuild both images**: `podstage runtime build` and `podstage runtime
  build --backend moonshine`.
- **Reinstall the udev rules for the DualSense feature**: the generated owner
  rule now grants `/dev/uhid`. `doctor` reports it once the feature is on.
- **The sunshine host is listed under a new name**: `<profile>-sunshine`
  instead of the constant "podstage". Pairings survive, moonlight matches on
  the server UUID.

### Added

- **A second streaming backend: moonshine**, per profile (`--backend
  moonshine`, or the profile dialog). Compositor, capture path and GameStream
  server in one process, so the labwc input plumbing (dedicated seat, faked
  udev hotplug, pointer keeper, host mDNS) falls away; gamescope still runs
  nested. Narrower than sunshine: Vulkan Video encode only (no pre-Arc Intel,
  no pre-RDNA2 AMD), an unauthenticated pairing endpoint, and no config API,
  so quality settings apply at the next session start. Own image, built on
  the runtime one from source. Pinned to moonshine v0.15.0.
- **A seccomp profile for the moonshine container**, podman's own default with
  `kcmp(2)` ungated, regenerated when that default changes. moonshine validates
  every cached Vulkan DMA-BUF import with the syscall. `CAP_SYS_PTRACE` would
  unblock it too but lands in the ambient set, which bubblewrap refuses, taking
  every Steam start with it.
- **Stream preview on moonshine.** Its compositor implements no
  wlr-screencopy, so the nested gamescope screenshots its own composited
  output into the same file at the same interval.
- **moonshine renders at the connecting client's resolution.** gamescope takes
  the size moonshine hands the application and re-sizes on every reconnect,
  where sunshine locks the first client's mode until restart.
- **Two moonshine settings per profile**: forward error correction and the
  session keyboard layout (otherwise `us`). Both verified against the server
  by type error, since it ignores unknown keys but rejects a wrong type.
  Untouched, both keep moonshine's defaults.
- **The GUI's backend-specific parts swap with the profile**: encoder presets
  or error correction in the quality card, keyboard fields only where they
  exist.
- **`podstage doctor` gates moonshine**: image present and current, whether
  this GPU can Vulkan-encode, and whether `kcmp(2)` answers in the container.
- **Preflight checks are grouped** by host, streaming and backend, each
  backend group with its own image build button. Every backend is checked
  regardless of use, so "can this machine run moonshine" is answered before
  the choice; use decides severity only, an unused backend reports as grey
  INFO and never turns `doctor` red. The summary counts across all groups.
- **The Setup page re-runs its checks after profile edits** the checks read
  (backend, port), not after its own toggles.
- **Streamed first Steam login** (`podstage session login`, GUI *Streamed
  login*): a fresh sandbox boots into Big Picture's sign-in over the stream,
  QR code included. The visible host login stays for settings Big Picture does
  not expose.
- **Per-profile extra mounts** for non-Steam games and launchers (`--mount
  /path`, `:rw` for launchers that update themselves), started from Big
  Picture as non-Steam shortcuts. Container path equals host path.
- **DualSense emulation (`gamepad_ds5`, experimental).** sunshine emulates a
  DualSense instead of the Xbox pad: gyro and matching glyphs. Not optional
  for a PlayStation controller, since `gamepad = auto` picks that pad anyway
  and fails without `/dev/uhid`; the runtime binds the host `/dev` while it is
  on. Steam Deck needs Steam Input off for moonlight, which costs the
  trackpad-mouse. sunshine only.
- **Container diagnostics in the image**: frame, X11, event-recorder and
  uinput probes.
- **A folder picker for extra mounts**, with a *writable* box deciding
  read-only overlay or `:rw`. The editable list stays, that is how an entry is
  removed.

### Changed

- **A compat tool picked inside the streamed session survives the next start.**
  The host mapping is merged three-way against the block last mirrored, which
  is what tells a session choice from a stale copy; on a conflict the session
  wins, untouched entries still follow the desktop. The baseline lives with the
  sandbox in `.cache/podstage/compat-baseline.vdf`.
- **The Load card reads the whole machine** (`/proc/stat`, `/proc/meminfo`),
  which needs nothing from the container and works on both backends; the
  cgroup was located through labwc, which moonshine does not run. RAM is
  `MemTotal` minus `MemAvailable`.
- **The backend is switchable on the Session page**, editable while stopped
  and showing the running backend while a session is up. The quality panel
  swaps with it.
- **The Sandboxes table has a Backend column**, and its widths follow what a
  column holds: Name and Pairings take the leftover space, the fixed-token
  columns take what they need. Equal stretching spent the same width on a
  dash as on a profile name. Cell tooltips carry the full value.
- **labwc replaces the patched cage kiosk** as the session compositor: popups
  and dialogs render where they belong instead of at 0,0. The generated runner
  became static image scripts, shellcheck'd in CI.
- **Performance metrics are a stable setting**, on by default.
- **Desktop mode is a debug path**, reachable only via `podstage runtime start
  --mode desktop`: the streamed login runs the pipeline, `podstage setup`
  opens Steam on the host.
- `doctor`'s stream-firewall check covers a profile's custom base port.
- `containers/runtime/run.sh` takes `PS_BACKEND` and no longer keeps its own
  copy of the forwarded environment.
- The two spike harnesses are out of the tree.
- **sunshine and moonlight are lower-case everywhere** in docs, GUI and CLI
  output, like podstage and moonshine. Only identifiers keep their spelling:
  the `LizardByte/Sunshine` URLs, the `app.Sunshine.service` unit and the
  `ATTRS{name}=="Sunshine*"` udev match, which matches real device names.

### Fixed

- **Judder on the sunshine backend: games no longer render past the 60 fps
  stream.** wlroots' headless output reports refresh=0 in presentation
  feedback, which the nested gamescope reads as a VRR display; once Steam
  enables adaptive-sync, gamescope completes app frames on every compositor
  wake and vsynced games run uncapped (measured 300+ fps into a 60 fps
  encode). The same output also truncates its frame period to whole
  milliseconds (60 Hz sessions ran at 62.5) and stamps presentation feedback
  with dispatch time, whose jitter walks gamescope's re-based frame clock to
  ~80 fps. The runtime image now builds wlroots with
  `containers/runtime/wlroots-headless-timing.patch`: the timer keeps an
  absolute nanosecond grid and the present event carries the real frame
  period plus the grid tick as timestamp.
- **A host compat mapping naming an uninstalled Proton kept its games from
  starting.** Steam answers a tool it cannot find by running the game's Windows
  binary directly ("cannot execute binary file"). Mirrored entries whose custom
  tool is absent are now skipped and named at session start, so those games run
  on the default Proton; Steam's own tool names pass through.
- **An underscore in the announced name made the session undiscoverable.**
  moonlight-qt receives PTR, SRV, TXT and A, caches them and lists no host,
  silently on every layer; moonlight-android is unaffected, it resolves the
  SRV explicitly. Names pass through `backends.safe_name` (letters, digits and
  `-`), the suffix reads `-sunshine` / `-moonshine`, and the seed profile is
  `sandbox-steam`. Existing profiles keep their name, only the wire form is
  sanitised.
- **A moonlight on the podstage machine itself never found the session.**
  avahi answered with the machine name, which also carries `127.0.0.1` and a
  scope-less link-local IPv6. The service points at its own
  `podstage-stream.local` with the LAN IPv4 only, and falls back to the
  machine name when there is none. Remote clients were never affected.
- **The preview loop no longer fills the session log with errors.** `timeout`
  sends INT before KILL, which wf-recorder handles by finalizing the file,
  instead of one `terminated with signal 9` from labwc every 14 s. The KILL
  fallback stays for the static-output case, where wlr-screencopy delivers no
  frame at all.
- **The error-correction box names its default** ("moonshine default (20 %)").
  One step below it sits 0, which switches FEC off entirely. The profile still
  stores -1 for "leave moonshine's default alone".
- **A profile's two backends are two hosts in the client.** sunshine announced
  the constant "podstage" and moonshine the bare profile name, so nothing said
  which backend a host was, although their pairings are separate. Both
  announce `<profile>-<backend>` from `Backend.advertised_name`.
- **The focus watchdog no longer knocks on the host's X server.** With
  `--network host` the abstract socket namespace is shared, so probing `:0`
  reached the host's X server and was rejected once a second. It only tries
  displays whose socket exists in the container's own `/tmp/.X11-unix`.
- **The client's absolute mouse could go missing.** The seat-shim faked every
  udev monitor, so wlroots' DRM monitor swallowed input hotplugs. It fakes
  only the input monitor now and logs every hotplug.
- **A logged-out Big Picture hung on "Waiting for network".** Its
  NetworkManager client cannot connect without a system bus at all; the
  entrypoint starts an empty stub bus at the system socket path.
- **The streamed cursor stayed on screen.** gamescope never clears the
  delegated cursor image, so the shim remembers it, hides it after
  `PS_CURSOR_IDLE_MS` (3 s) and restores it on motion.
- **A changed runtime image left the moonshine image silently outdated.** Its
  source hash covered only its own directory; the base hash is folded in now,
  and building a derived image brings a missing or stale base up first.
  Documentation under `containers/` is excluded from the hash, so a README fix
  no longer forces a rebuild.
- **The image build is offered whatever backend the profiles use.** An unused
  backend reports its image at INFO, and INFO rows carried no button, so that
  image could not be built from the GUI at all.
- **The profile dialog accepts the names it can actually save.** Its own regex
  allowed a leading `-` or `_`, which `config.validate_client_name` then
  rejected uncaught on save. Both use the same check now.
- **Clicking empty space leaves the focused field**, which also commits a
  typed value, since fields save on focus loss.
- **Spin boxes and combo boxes have visible arrows again.** A stylesheet drops
  Qt's own sub-control rendering and cannot draw a triangle (the CSS border
  trick renders as a filled rectangle), so the arrows are painted at startup
  and cached.
- **A crashing check no longer blanks the whole report**, it becomes a failed
  row of its own.
- **Streamed mouse input stopped warping** when Steam flipped gamescope's
  `touch_click_mode` for touch-advertising clients; the pin is re-asserted
  every 30 s.

## [0.2.4] - 2026-07-26

Needs a runtime image rebuild (`podstage runtime build`): the focus watchdog
changed.

### Fixed

- **An aborted game launch lost the navigation too.** A launch that never opens
  a window (cancelled, or failing between Steam and the game) leaves both the
  focused app and the focused window untouched, so neither existing trigger saw
  it; only the last nudge of an unrelated game exit happened to cover it. The
  watchdog now also watches `GAMESCOPECTRL_BASELAYER_APPID`, Steam's
  focus-control stack, which gains the appid on launch and loses it again on the
  abort. Measured in a live session: that property is the only trace such a
  launch leaves.
- **A nudge can no longer land in a starting game.** With the launch trigger the
  sequence can still be running when a game takes over the focus, and dropping
  the focus then looks like alt-tab to the game. Every shot now re-checks that
  Steam still holds the focus and abandons the rest otherwise.

## [0.2.3] - 2026-07-26

Needs a runtime image rebuild (`podstage runtime build`): both container helpers
changed.

### Fixed

- **The focus watchdog never ran at session start.** It identifies gamescope's X
  display by `GAMESCOPE_FOCUSED_APP`, so the first value it ever sees is already
  the final one and no switch was left to react to. Only game exits were
  covered. It now nudges on attach when Steam already holds the focus, and
  every
  trigger fires a third time after 10 s, since Steam keeps moving its focused
  window while the UI settles.
- **Both helpers gave up after three minutes** waiting for gamescope. With
  dynamic resolution gamescope only starts once the first client connects, which
  can be much later, so the wait is now unbounded (`PS_FOCUS_NUDGE_WAIT_S` and
  `PS_PERF_WAIT_S` bound it again).

## [0.2.2] - 2026-07-26

Needs a runtime image rebuild (`podstage runtime build`): the image gained the
perf probe and the focus watchdog, and the entrypoint starts both.

### Added

- **Game FPS on the Session page** (experimental, *Performance metrics* in
  Setup, off by default): a wayland client in the container asks gamescope for
  the presented frametime of the focused app (`gamescope_control` perf query,
  the source Steam's own overlay uses) and drops the current rate into a tmpfs
  both sides share for the GUI. Compositor-side, so it reads the same on
  NVIDIA, AMD and Intel, unlike the NVIDIA-only encoder counters. The Load card
  is now the Performance card; the FPS row exists only while the feature is on.
  gamescope reports a frametime only for a new present, so a static Big Picture
  page reads "no new frames" rather than a rate. Needs gamescope 3.16+; the
  entrypoint flips its `mangoapp_use_output_timing` ConVar, without which no
  perf query is answered.

### Fixed

- **Big Picture lost its gamepad navigation** after a game exited (and
  occasionally right after session start): controller input still arrived but no
  element could be focused, until pressing B repeatedly opened the side menu.
  Diagnosed live: gamescope's focus, the X input focus and Steam's own
  `STEAM_INPUT_FOCUS` all
  point at the right window, and a dump before and after the B workaround is
  identical, so the stuck state is inside Steam's UI and invisible from outside.
  Dropping the X input focus and handing it straight back heals it, which a new
  watchdog in the container now does whenever gamescope hands the focus back to
  Steam. `PS_FOCUS_NUDGE=disabled` turns it off.
- **DLSS was unavailable in the sandbox.** CDI injects `libnvidia-ngx.so` but
  not the Windows-side NGX DLLs, which Proton looks for next to the loaded
  `libGLX_nvidia.so.0` and copies into the prefix. The host's `nvidia/wine`
  directory is now mounted there; `doctor` reports it when the driver ships
  none.

## [0.2.1] - 2026-07-26

Host-side only: the runtime image stays as it is.

### Added

- **`podstage desktop`**: the application-menu entry and the login autostart
  (so far GUI-only) are now switchable headlessly, `podstage desktop
  [menu|autostart [on|off]]`, on the same files the Setup card writes.

### Fixed

- `podstage uninstall` / Setup → *Remove podstage* left the desktop
  integration behind (menu entry, autostart entry, installed icon) while
  reporting "no residues found"; both are now part of the inventory and the
  removal.

## [0.2.0] - 2026-07-26

Needs a runtime image rebuild (`podstage runtime build`): the cage input
patch and the entrypoint changed.

### Added

- **Mouse & keyboard streaming** (Setup toggle, off by default): pointer +
  keyboard injection into Big Picture. The patched `cage` adds
  pointer-constraints (games lock the mouse, stutter-free mouse look), flat
  1:1 libinput accel, and a baked-in cursor theme. Pointer focus and cursor
  stay inert until deliberate mouse use (motion, click or scroll; the
  client's stream-start nudge is filtered out), and the cursor hides 3 s
  after the last use, so gamepad-only streams never show a parked cursor.
- **Desktop mode** (experimental, `--mode desktop` / Session page): streams
  the Steam desktop UI directly under cage (Steam forces the gamepad UI
  under gamescope). Known limit: X11 dropdowns position wrong.
- **CLI**: `session add/remove/clear-overlay` (headless profile management),
  `session pair` (verified against the sandbox pairing state),
  `experimental list/enable/disable`.

### Changed

- **Dynamic resolution is the default**: the pipeline launches on the first
  connect and renders at that client's resolution + refresh rate (locked
  until restart; other clients get scaled). Previously only the canvas was
  resized. Per-profile toggle (Sandboxes dialog / `session add
  --fixed-resolution`), state visible in the sandbox table; the Session page
  shows the locked client resolution, or that the session still waits for
  the first client; the experimental toggle is gone. "Pick at startup"
  profiles are always fixed (the choice would be meaningless otherwise).
- First use seeds one generic profile (`sandbox_steam`) instead of two.

### Fixed

- The sandbox table's overlay/size columns showed nothing once a session had
  streamed: the kernel-created overlay work dirs are unreadable from the
  host, `du` exits nonzero, and the (valid) total was discarded.
- "Clear overlay" left those work dirs behind for the same reason; removal
  now falls back to `podman unshare`.

## [0.1.4] - 2026-07-25

### Added

- **Stale-image detection**: `podstage runtime build` (new CLI command; the
  GUI's build button uses the same path) stamps a hash of
  `containers/runtime/` into the image as a label. `doctor` and session start
  warn when the sources changed after the build (a plain `podman build`
  without the label counts as stale).
- **Update check on demand**: a Setup-page button queries the GitHub releases
  (only on click, no telemetry), links the release page and flags releases
  whose notes mention an image rebuild.
- **Overlay disk usage and cleanup**: the Sandboxes table shows each
  sandbox's overlay size (its writes onto the shared libraries) next to the
  HOME size; "Clear overlay" discards them after confirmation. Host libraries
  and the sandbox HOME stay untouched.
- **Experimental features card**: every experimental switch lives on the
  Setup page (persisted under `[experimental]` in config.toml, applied at the
  next session start). Current entries:
  - *Follow client resolution*: a sunshine prep-cmd resizes the output to
    the connecting moonlight client's resolution (`wlr-randr` inside the
    container) and restores the profile resolution when the stream ends.
  - *HDR stream* (unverified): gamescope gets `--hdr-enabled`, games see
    `DXVK_HDR=1`; whether the stream carries HDR depends on sunshine's
    capture path and the client.

  Both need a current runtime image (`PS_DYNAMIC_RES`/`PS_HDR` also work as
  plain env overrides).
- **Intel GPU load telemetry**: on Intel the Session page now shows GPU busy
  percent from one `intel_gpu_top -J` sample, when the tool is installed and
  the GPU PMU is readable (i915/xe expose no sysfs counters; VRAM stays
  unavailable).
- **CI job for the GUI**: byte-compiles `src/podstage/ui` and boots the main
  window offscreen with PyQt6 installed; errors there were invisible to the
  PyQt6-less test suite.

### Fixed

- The session preview no longer disappears during static scenes. The capture
  (wlr-screencopy) only delivers frames while the picture changes, and the
  GUI hid the last frame after 45 s without a new one; it now keeps it for
  the rest of the session (frames from a previous session stay excluded). A
  Setup → Streaming toggle restores the strict hiding.
- The GUI's "open in browser" buttons (sunshine web UI, release page) did
  nothing on KDE: `ui.sh` exported `QT_PLUGIN_PATH`, the spawned
  `xdg-open`/`kde-open` inherited it and aborted on the ABI-foreign Qt
  plugins before a browser could open. The plugin dir is now handed over
  privately (`PS_QT_PLUGIN_PATH`) and consumed in-process, so children keep
  a clean environment.
- Editing a profile no longer resets its preview interval to the default.

## [0.1.3] - 2026-07-24

### Added

- **Experimental Intel GPU support**: Intel is detected (PCI `0x8086`) and
  takes the same `/dev/dri` + VAAPI path as AMD; the image bakes in ANV
  Vulkan ICDs and the iHD media driver (`intel-media-driver`, Broadwell+).
  `PS_GPU_VENDOR=intel` forces the path on hybrid machines. Untested on real
  hardware so far; no GPU load/VRAM telemetry (i915/xe expose no sysfs
  counters). Requires an image rebuild.

### Changed

- If the sandbox Steam is open when a stream is started, the GUI offers to
  close it and start, instead of just refusing.

## [0.1.2] - 2026-07-22

### Changed

- The Sandboxes login button reads "Open sandbox Steam" once a sandbox is
  logged in; it doubles as the way to edit sandbox Steam settings on the
  desktop.
- Starting a session requires an actual Steam login in the sandbox (UI, CLI
  and core all check), and refuses while the sandbox Steam is still open on
  the desktop. Opening the sandbox Steam refuses while a session streams.

### Fixed

- The container follows the host timezone (`--tz local`); it previously ran
  on UTC.
- The session preview scales with the window instead of being cropped when
  the window is too small.

## [0.1.1] - 2026-07-22

The host Steam libraries can no longer be modified by a streaming session,
and podstage can now remove itself without residues.

### Added

- **`podstage uninstall`** (CLI) and Setup → *Remove podstage* (GUI):
  detection-based teardown of everything setup created (udev rules,
  firewall ports, runtime image, sandboxes, data, configuration), verified
  by a re-scan. Shared artifacts (mDNS firewall service, NVIDIA CDI spec)
  are kept unless explicitly included.

### Changed

- **Shared libraries are now overlay mounts.** The host `steamapps` (and
  `compatibilitytools.d`) are read-only lowerdirs of podman overlay volumes;
  sandbox writes (game updates, redistributables) land in per-sandbox storage
  under `~/.local/share/podstage/overlays/`. Removes the corruption risk of
  the old rw bind mounts without the `:ro` "Disk write failure" blocker.
  Verified end-to-end: a 1.4 GB Steam-Linux-Runtime update applied in a
  session left the host library untouched.
- **Stale overlay data is purged.** Once the host updates an app past the
  sandbox's state, the provisioner drops the app's overlay files so they
  cannot shadow the newer host library. Overlay storage is deleted with its
  sandbox.
- `doctor` fails on podman < 4 (overlay volume options require it).

### Removed

- `PS_SHARED_LIBS_RO`: obsolete; the host library is always read-only now.
- The `Wolf*` udev matches: the bundled sunshine names its devices
  `Sunshine …` / `… passthrough`; the patterns were a Games-on-Whales
  leftover. Re-running the Setup rules install refreshes them (optional).

## [0.1.0] - 2026-07-21

First public release. End-to-end verified: a game streams to a Steam Deck
while the host desktop runs undisturbed, with audio, controller input
(including Steam Input), and persistent pairing. Verified on both an NVIDIA
host (RTX 4080 SUPER) and an AMD host (Rembrandt iGPU), each streaming to a
Steam Deck.

### Added

- **Containerised runtime.** A self-contained image runs the full pipeline
  (`cage` headless → `gamescope` → Steam Big Picture) captured by a bundled
  sunshine (wlr screencopy, hardware encode via NVENC or VAAPI) with a private
  PipeWire stack.
- **Runs entirely as your user.** No root, no daemons, no system services;
  the container is plain rootless podman (`--userns=keep-id`). Input hotplug
  inside the container is handled in userspace (a `libseat` shim fakes cage's
  udev monitor via inotify; Steam/SDL uses its built-in inotify gamepad
  discovery), and a generated per-user udev OWNER rule grants device access.
  Steam Input works natively; Steam's virtual pad lives on the real
  `/dev/uinput`. The one-time udev rules install is the only elevated step.
- **Per-client sandboxes.** One isolated Steam `$HOME` per client, with shared
  game files (symlinked from the host libraries) but separate prefixes/saves.
  Optional `PS_SHARED_LIBS_RO=enabled` mounts the shared libraries read-only.
- **Input isolation.** The client's virtual controller/keyboard/mouse stay
  on a dedicated seat (udev rules plus the `libseat` shim), isolated from the
  desktop in both directions.
- **Management GUI (PyQt6).** Sidebar pages for Session, Sandboxes, Setup, and
  Logs: one-click (pkexec) setup fixes, sandbox CRUD with a visible Steam-login
  bootstrap, live CPU/GPU/VRAM/encoder telemetry, a stream preview, PIN
  pairing, and encoder quality settings (persisted per profile, applyable
  live). The Session page adapts to the host GPU: NVENC controls and
  `nvidia-smi` telemetry on NVIDIA, VAAPI controls and amdgpu-sysfs telemetry
  on AMD.
- **Bilingual UI.** English (default) and German, following the system locale
  with a Setup-panel selector and a `PS_LANG` override.
- **CLI.** `doctor`, `setup`, `sunshine`, `runtime`, `session`, `provision`,
  all building on a single `core/runtime.py` container definition.
- **Security defaults.** The sunshine web-UI login is generated randomly per
  install (no default credential); the runtime base image is pinned by digest
  and the bundled sunshine package sha256-verified at build time; the README
  documents the trade-offs honestly.
- **AMD support.** Full `/dev/dri` + VAAPI path alongside NVIDIA: the runtime
  selects the VAAPI encoder, and the GUI shows VAAPI controls plus amdgpu-sysfs
  telemetry. sunshine ships as the release's native Arch package (not the
  AppImage, whose bundled libva can't load the image's Mesa VAAPI driver).
  Validated on a Rembrandt iGPU; it still sees far less mileage than NVIDIA.

[0.2.1]: https://github.com/slooock-dev/podstage/releases/tag/v0.2.1
[0.2.0]: https://github.com/slooock-dev/podstage/releases/tag/v0.2.0
[0.1.4]: https://github.com/slooock-dev/podstage/releases/tag/v0.1.4
[0.1.3]: https://github.com/slooock-dev/podstage/releases/tag/v0.1.3
[0.1.2]: https://github.com/slooock-dev/podstage/releases/tag/v0.1.2
[0.1.1]: https://github.com/slooock-dev/podstage/releases/tag/v0.1.1
[0.1.0]: https://github.com/slooock-dev/podstage/releases/tag/v0.1.0
