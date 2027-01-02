# Configuration

The keys of `podstage.toml`, the ports, where podstage keeps its data, and the
environment variables it reads. The web UI and the CLI write the same file;
editing it by hand works too.

## Files

| Path | What |
|---|---|
| `~/.config/podstage/podstage.toml` | settings, sandboxes and games |
| `~/.local/share/podstage/homes/` | sandbox HOMEs; `app.sandbox_root` moves them |
| `~/.local/share/podstage/overlays/` | per-sandbox overlay storage of the shared libraries and read-only folders |
| `~/.local/share/podstage/steam-library/` | the host's own Steam library, where it has [one](games.md#share-games-without-a-desktop-steam); `host.steam_library` names another folder |
| `~/.local/share/podstage/games/` | shared game prefixes |
| `~/.local/share/podstage/saves/` | save sync snapshots and state |
| `~/.local/share/podstage/own/` | own copies of game files |
| `~/.local/share/podstage/art/` | game artwork |
| `~/.local/share/podstage/nvidia/` | NVIDIA's fetched graphics libraries, only on a [server whose driver has none](install.md#nvidia-driver-without-graphics-libraries) |
| `~/.local/share/podstage/host/` | the head's identity (`identity/`), the device register (`devices.json`), the certificate of the browser's stream page with its key (`stream-page.json`) |
| `~/.local/share/podstage/state/` | sessions, web invites and tokens (hashed), Steam leases, the orders for Steam games, pending saves |
| `~/.local/share/podstage/web/client/` | the client package devices download |
| `$XDG_RUNTIME_DIR/podstage-sessions/<sandbox>/` | the folder shared with a running session |
| `$XDG_RUNTIME_DIR/podstage-api/api.sock` | the service's local API socket |
| `$XDG_RUNTIME_DIR/podstage-host/head.sock` | the head's socket |

Writes to `podstage.toml` hold a lock file next to it (`podstage.toml.lock`), so
changes from the web UI and the CLI do not overwrite each other. A file that
does not parse, or holds a key the program does not know, is refused, not
replaced. Settings at their default are not written, except `app.language`;
a `[[sandbox]]` is written with every key. Without the file the program runs
on defaults with one sandbox, `sandbox-steam`, and leaves the desktop Steam open
(`close_desktop_steam = false`), unless an older `config.toml` exists.

An older `config.toml` is not read; the start page says so and links to the
[migration guide](migrating-with-an-agent.md).

`schema = 1` is the first line of the file.

## `[host]`

| Key | Default | Meaning |
|---|---|---|
| `name` | the machine's name | name clients list; no underscore (Moonlight hides such a host). Unset, it is the hostname with `_` as `-`, cut to 63 bytes, else `podstage` |
| `port_base` | `47989` | the head's HTTP port; HTTPS is five below |
| `max_sessions` | `3` | sessions that may run at once |
| `same_account` | `false` | allow two sessions on the same Steam account |
| `close_desktop_steam` | `true` | close the desktop Steam when a session starts; a new install writes `false` |
| `close_desktop_steam_remote` | `false` | close it without asking on starts from the web and the client (*Always close*); only with `close_desktop_steam` on |
| `mouse_keyboard` | `true` | pass the clients' mouse and keyboard into the sessions. Off drops them for every client; gamepads, touch and pen still pass, and a touch acts as a pointer in the session: a tap moves it there and clicks. Applies at the next session start; a running session keeps its value |
| `perf_metrics` | `true` | FPS on the Sessions page |
| `session_lan` | `true` | sessions share a LAN, so LAN games in them find each other ([sandboxes.md](sandboxes.md#hold-a-lan-party-on-one-pc)). Counts from the second sandbox on and applies at the next session start |
| `guide_hold_ms` | `2000` | in Moonlight and the browser, hold Select/Back this long for one short press of Guide; 0 disables, at most 10000. The podstage client has [its own setting](play.md#choose-the-steam-button) |
| `preview_keep_last` | `true` | keep the last preview frame during static scenes |
| `steam_library` | unset | folder of the host's own Steam library, absolute or `~/…` ([games.md](games.md#share-games-without-a-desktop-steam)). Unset, it is the one under [Files](#files) once that is there or the host has no desktop Steam. Set it with `podstage config steam-library`, which makes the folder. One podstage per folder: another one does not see its sessions |

## `[web]`

| Key | Default | Meaning |
|---|---|---|
| `lan` | unset | access from the network; unset means not decided |
| `port` | `47800` | web UI port, outside every sandbox's port block |
| `access_requests` | `true` | devices may ask for access without a code; off denies the pending requests |

See [install.md](install.md#allow-access-from-the-network) and
[devices.md](devices.md).

## `[app]`

| Key | Default | Meaning |
|---|---|---|
| `language` | `"auto"` | `auto`, `en`, `de`: `en` and `de` count for the web UI, tray, notifications, launcher, and the podstage client and its stream while this PC is in front. `auto` is each device's own (a browser's first language, else `PS_LANG` or the first of `LC_ALL`, `LC_MESSAGES`, `LANG` that is set, German for `de…`, English where there is none), and the launcher's is this PC's, or the shell's that started the session with `podstage session start` |
| `sandbox_root` | `""` | where sandbox HOMEs live; empty is `data/homes`. Move them on the Setup page, which also moves the folders |
| `game_dirs` | `[]` | folders *Add games* scans |
| `tray_load` | `"always"` | fps, Mbit/s and CPU, GPU, VRAM in the tray: `always`, `window`, `off` |
| `notifications` | `true` | desktop notifications of the tray |
| `build_image` | `true` | the service builds the session image by itself when an update needs a new one; read at its start |
| `login_start_offered` | `false` | the one-time *Start at login* offer was answered |

## `[experimental]`

| Key | What |
|---|---|
| `hdr` | sessions can stream HDR10 to a device that asks for it, and 64-bit games see an HDR screen then: see [play.md](play.md#stream-hdr) |

`podstage experimental enable hdr` or the Setup page; applied at the next
session start.

## `[[sandbox]]`, one per sandbox

| Key | Default | Meaning |
|---|---|---|
| `name` | required | sandbox name, also its app name in Moonlight |
| `port_base` | required | base of the sandbox's stream port block |
| `home` | `""` | the sandbox HOME: empty is `<sandbox root>/<name>`, a folder name, or a path |
| `resolution` | `"deck"` | `deck` (1280x800@60), `1080p60`, `1080p120`, `1440p60`, `4k60`, `WxH@R`, or `ask`; `podstage sandbox add` writes `1080p60` |
| `dynamic_resolution` | `true` | render at the connecting client's mode; off keeps `resolution` |
| `apps` | `[]` | Steam app ids to share; empty shares the whole installed library |
| `extra_mounts` | `[]` | host folders in the session: `"/path"` read-only overlay, `"/path:rw"` writable |
| `library_rw` | `false` | mount the desktop's Steam libraries read/write, also to [update its games](games.md#update-games-of-the-desktops-steam-without-a-session) while nobody plays; such a sandbox runs alone |
| `steam` | `true` | off runs the sandbox without Steam, on the podstage surface |
| `surface` | `"bigpicture"` | `bigpicture` or `podstage` (the launcher) |
| `autostart_game` | `""` | game outside Steam that starts with the session |
| `autostart_app` | not set | id of the Steam game that starts with the session, on Big Picture only; only one of the two |
| `hidden_games` | `[]` | games this sandbox does not show |
| `preview_interval_s` | `10` | seconds between preview captures, 0 to 300; 0 disables |
| `disconnect_grace_min` | `10` | minutes a session stays without a client, 1 to 240 |
| `fec_percent` | `-1` | forward error correction; -1 keeps the streamer's default |
| `keyboard_layout`, `keyboard_variant` | `""` | XKB layout of the session; empty takes the host's (`localectl`), else `us` |

`extra_mounts`, `library_rw`, the sandbox folder, the game folders, the Steam
library folder, LAN access and the login start can only be changed on the host,
not by a device.

## `[[game]]`

One list for all sandboxes: `id`, `name`, `kind`, `target`, `args`, `workdir`,
`env`, `compat_tool`, `prefix_mode`, `prefix_path`, `mounts`, `art`,
`prefix_base`, `host_lock`, `saves` (`host`, `sandbox`), `own_files`,
`desktop_appid`, `source`, `source_ref`, `proton_drift_ok`, `save_sync`. Their
meaning is in [games.md](games.md) and [saves.md](saves.md).

## Ports

| Port | Protocol | What |
|---|---|---|
| `web.port`, 47800 | TCP | web UI and API over http; over https the API for the podstage client and the page *Play here* opens in a browser |
| `host.port_base`, 47989 | TCP | Moonlight: pairing, app list, launch (HTTP); open with access from the network on or a Moonlight device paired |
| `host.port_base` - 5, 47984 | TCP | the same over HTTPS |
| sandbox `port_base` + 21 | TCP | the session's RTSP |
| sandbox `port_base` + 9, + 10, + 11 | UDP | video, control, audio |
| sandbox `port_base` + 111 | UDP | the browser stream (*Play here* in a browser or the Android app) |
| 5353 | UDP | mDNS discovery: avahi, or the service itself where avahi does not run |

Sandbox port bases step by 300 from 47989: `sandbox-steam` publishes 48010/tcp
and 47998 to 48000 and 48100/udp. A new sandbox without a base skips a block with
a port in use on the host. A session publishes its ports only while it runs. The
fixes of the Setup checks `web firewall`, `stream firewall` and `mdns firewall`
open them in firewalld or ufw.

## Environment variables

| Variable | Effect |
|---|---|
| `PODSTAGE_GPU_VENDOR` | `nvidia`, `amd` or `intel`: override GPU detection |
| `PODSTAGE_INSTANCE` | a name suffix for the unit, containers, image, sockets and desktop entries, to run a second instance; config and data still follow the XDG variables |
| `XDG_CONFIG_HOME`, `XDG_DATA_HOME`, `XDG_RUNTIME_DIR` | move the paths above |

## See also

- [cli.md](cli.md)
- [install.md](install.md#move-the-sandbox-folder)
- [sandboxes.md](sandboxes.md)
