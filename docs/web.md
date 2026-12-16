# Web service

`podstage serve` puts podstage on the LAN: a browser on a phone, laptop or TV
plays and manages sessions, and the [podstage client](client.md) talks to
the same API. This page covers running the service, signing in devices and
what the web UI can and cannot do.

- [Running the service](#running-the-service)
- [Devices](#devices)
- [Play](#play)
- [Manage](#manage)
- [Limits of the web UI](#limits-of-the-web-ui)
- [Settings](#settings)

## Running the service

The service runs as the systemd user unit `podstage-web.service`. A new
install switches it on; an existing install asks once in the desktop app,
and `podstage setup` names it.

```bash
podstage web enable       # write and start the unit, print the URLs
podstage web status       # on/off, unit state, listen address, URL
podstage web disable      # remove the unit, record enabled = false
podstage serve            # run in the foreground instead (no unit)
podstage serve --bind 127.0.0.1 --port 47900
```

- **Port** 47800/tcp by default. The Setup page and `podstage doctor` check
  that it is free and open in the firewall (firewalld or ufw, fix offered);
  a loopback bind needs no rule.
- **Discovery**: the service announces `_podstage._tcp` over mDNS (through
  `avahi-publish-service`, TXT `version` and `api`). The podstage client lists
  the hosts it finds; an address typed by hand always works.
- **Linger**: without `loginctl enable-linger` the user manager, and with it
  the unit, runs only while you are logged in. `podstage doctor` reports
  it.
- The unit starts `podstage serve` of the install that last enabled it; the
  desktop app and `podstage setup` move it to their own install when the
  launcher moved (an AppImage update), and restart it when the launcher was
  replaced in place (a rebuild, a self-update); `podstage web enable` does
  the same. That restart waits while a session start, stop or login or a
  web job runs; the next of these calls does it. A changed `bind` or `port`
  (Setup, *Listen on* and *Port*, desktop or web) applies after
  `systemctl --user restart podstage-web`; `access_requests`
  applies at once. A stop or restart of the
  unit leaves a running session and its Moonlight announcement up (both
  run in scopes of their own); a host Steam login it opened closes.
- In a container: [container.md](container.md).

## Devices

A device signs in once with an invite code and keeps a token.

```bash
podstage web invite       # one code, valid 15 minutes, single use
podstage web devices      # id, date, name of every signed-in device
podstage web revoke phone # by id or name; applies to the next request
```

`web invite` prints a URL per host address, `http://<host>:47800/i/<code>`.
Opening it shows *Add this device*: on Linux with a client package the
client install first and the browser sign-in behind *Use this browser
instead*, elsewhere the sign-in with the client folded (see
[client.md](client.md#install)). The AppImage is its own client package; a
pipx or source install gets one with `podstage web fetch-client` (the
release AppImage, checked against its `.sha256`). `/login` takes the code
by hand, or asks for access without one (*Request access*, below).

The desktop app's Setup page, tray and Devices page (*Add device*) and
Manage → Devices create a code the same way and revoke devices. The desktop dialog lists a URL per host
address; Manage shows the address the browser used, or for a browser on the
host itself (`localhost`) the first LAN address. *Download client* on
Manage → Devices opens a dialog with *Install client* (the client named
after host, port and code: make it executable, then start it), the console
line and a link invite: a client signing in with its code becomes another
token of the browser's device, and a revoke of that device ends both.

**Access requests**: a client, or a browser with *Request access* on
`/login`, can ask for access without a code (see
[security.md](security.md#access-requests)). Manage → Devices and the
desktop Devices page list a pending request with its check number, *Allow*
and *Deny*; the desktop app also asks in a dialog or a tray message;
`podstage web requests` and `podstage web allow|deny <id>` do the same.
*Allow access requests* on the Setup page
(`[web] access_requests`) switches them off.

<p align="center">
  <img src="images/web-invite.png" width="49%" alt="Invite page: add this device">
  <img src="images/web-login.png" width="49%" alt="Sign-in with a code or an access request">
</p>
<p align="center">
  <img src="images/app-devices.png" width="49%" alt="Desktop app: Devices page with a pending request">
</p>

- A code is 6 characters, letters and digits without look-alikes. One invite
  is live at a time; five wrong tries void it.
- The token is a cookie (`podstage_token`, HttpOnly, SameSite=Strict, one
  year) for browsers, a bearer token for the podstage client. The host stores
  only sha256 hashes of codes and tokens, under
  `~/.local/share/podstage/web/` (mode 0600).
- A signed-in device can do everything the desktop app can, as your user.
  See [security.md](security.md#web-devices).

## Play

The Play view is for the couch: big tiles, a gamepad (browser Gamepad API),
touch or mouse. A tile per sandbox shows whether it runs; opening it starts
the session or shows the running one with the game, FPS, load, the preview
and the Moonlight server name. *Pair a device* opens a PIN pad for the PIN
Moonlight shows; holding Y (or the stop button) stops the session.

<p align="center">
  <img src="images/web-play-tiles.png" width="49%" alt="Play: sandbox tiles">
  <img src="images/web-play-session.png" width="49%" alt="Play: a running session">
</p>

Questions before a start appear as their own screen: the desktop Steam that
would be closed, a host lock, the resolution for a sandbox set to `ask`, and
for a sandbox with taken-over games *Start without the taken-over games*
(see [games.md](games.md#take-over-from-the-desktop)). A phone in portrait
gets one column:

<p align="center">
  <img src="images/web-play-phone.png" width="30%" alt="Play on a phone">
</p>

The top bar switches between Play and Manage; the browser remembers the
choice.

## Manage

Manage is the desktop app in the browser, page for page:

| Page | What it does |
|---|---|
| Session | start, stop, pair, gamepad reconnect, backend settings, preview, performance |
| Sandboxes | create, edit, delete, clear overlay; Steam login over the stream or on the host |
| Games | cover grid and editor, folder scan, copy, takeover, saves, own copies, art upload |
| Setup | doctor checks with fixes and *Fix all*, settings, experimental features, image builds, uninstall |
| Logs | the runtime container's journal |
| Devices | invite a device, answer access requests, revoke a device, download the client |

<p align="center">
  <img src="images/web-manage-session.png" width="49%" alt="Manage: Session">
  <img src="images/web-manage-games.png" width="49%" alt="Manage: Games">
</p>
<p align="center">
  <img src="images/web-manage-setup.png" width="49%" alt="Manage: Setup">
  <img src="images/web-manage-devices.png" width="49%" alt="Manage: Devices">
</p>

- **Takeover** lists the desktop Steam's shortcuts, previews the entry and
  takes it over in place, as in the desktop app.
- **Own copies**: *Add file …* lists a file in a folder the session shares
  live; the copies are editable in the browser, text files up to 500 KiB.
- **Art** uploads take PNG or JPEG up to 16 MiB.
- **Steam login on the host** opens the sandbox's Steam on the host's
  display. It needs a `DISPLAY` whose X socket exists, so the unit must run
  inside your graphical session; it asks before closing a running desktop
  Steam and is refused while a session runs.

## Limits of the web UI

- **Root steps are shown as commands.** udev rules and firewall fixes need
  root; the web UI prints the command to run on the host instead of opening
  pkexec. *Fix all* runs the other fixes and prints the root ones. The same
  applies to the root part of an uninstall.
- **Host file access is limited.** The folder picker lists only your home,
  the configured `game_dirs` and the host Steam libraries; sandbox HOMEs and
  dot folders are not listed. Artwork a game entry names is served from the
  same roots, dot folders included: a taken-over game's art lies in the
  desktop Steam's grid folder.
- **Host-only switches.** `[web] enabled` and the doctor fix that runs
  `podstage web enable` are refused from the web: the service would rewrite
  or stop its own unit. Switch it off in the desktop app (Setup, *Web
  service*) or with `podstage web disable`.
- **One request body is at most 1 MiB**, an art upload at most 16 MiB.
- **Plain http.** Use it on a LAN you trust; see
  [security.md](security.md).

## Settings

`[web]` in `~/.config/podstage/config.toml`:

| Key | Default | Meaning |
|---|---|---|
| `enabled` | `true` on a new install | run the unit; unset means not decided yet |
| `bind` | `"lan"` | `"lan"`: every interface; `"127.0.0.1"`: loopback only |
| `port` | `47800` | TCP port of the service and the invite URLs |
| `access_requests` | `true` | devices may ask for access without a code; switched off on the Setup page (desktop or web) it denies the pending requests, a hand edit leaves them until they expire |

## See also

- [client.md](client.md)
- [security.md](security.md)
- [troubleshooting.md](troubleshooting.md#web-service)
