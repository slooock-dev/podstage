# Configuration

The keys of `config.toml`, where podstage keeps its data, and the environment
variables it reads. The desktop app, the web Manage view and the CLI write
the same file; editing it by hand works too.

## Files

| Path | What |
|---|---|
| `~/.config/podstage/config.toml` | settings, sandboxes and their games |
| `~/.local/share/podstage/homes/` | sandbox HOMEs (`homes/` in a checkout); `sessions_home_root` moves them |
| `~/.local/share/podstage/overlays/` | per-sandbox overlay storage of the shared libraries and read-only folders |
| `~/.local/share/podstage/saves/` | save sync snapshots and state |
| `~/.local/share/podstage/own/` | own copies of game files |
| `~/.local/share/podstage/art/` | game artwork |
| `~/.local/share/podstage/web/` | hashed invite and device tokens, pending access requests, the fetched client package |
| `~/.local/share/podstage/runtime/` | state of the running session (`state.json`), sunshine web credentials |
| `$XDG_RUNTIME_DIR/podstage/` | the performance probe's fps sample of the running session |
| `$XDG_RUNTIME_DIR/podstage-ui/` | the desktop app's single-instance lock and socket |

Writes to `config.toml` hold a lock file next to it (`config.toml.lock`), so
changes from the desktop app, the web service and the CLI do not overwrite
each other. A file that does not parse is refused, not replaced.

## Top level

| Key | Default | Meaning |
|---|---|---|
| `language` | `"auto"` | desktop app language: `auto`, `en`, `de`; the web UI follows it when set |
| `sessions_home_root` | `""` | where sandbox HOMEs live; empty is the default above |
| `close_desktop_steam` | `true` | close the desktop Steam when a session starts; off lets a second account stream while the desktop Steam keeps running |
| `close_desktop_steam_remote` | `false` | close it without asking on starts and logins from the web and the client (*Always close*); only with `close_desktop_steam` on |
| `preview_keep_last` | `true` | keep the last preview frame during static scenes |
| `mouse_keyboard` | `false` | stream the client's mouse and keyboard (sunshine) |
| `perf_metrics` | `true` | game FPS from the compositor on the Session page |
| `guide_hold_ms` | `2000` | hold Select/Back this long to press Guide; 0 disables |
| `game_dirs` | `[]` | folders the non-Steam game scan looks through |
| `experimental` | `{}` | enabled experimental features, see below |
| `tray_load` | `"always"` | fps, GPU and CPU in the tray: `always`, `window` (while the window is open), `off` |
| `login_start_offered` | `false` | the one-time *Start at login* offer was answered |
| `retired_port_bases` | `[]` | Moonlight base ports of removed sandboxes, kept by podstage: a new sandbox avoids them, the editors warn on one; read-only in web Manage |

## `[web]`

| Key | Default | Meaning |
|---|---|---|
| `enabled` | `true` on a new install | run the web unit; unset means not decided |
| `bind` | `"lan"` | `"lan"` or `"127.0.0.1"` |
| `port` | `47800` | port of the web service |
| `access_requests` | `true` | devices may ask for access without a code; switched off on the Setup page (desktop or web) it denies the pending requests, a hand edit leaves them until they expire |

See [web.md](web.md).

## `[[sessions]]`, one per sandbox

| Key | Default | Meaning |
|---|---|---|
| `name` | required | sandbox name |
| `resolution` | `"deck"` | `deck`, `1080p60`, `1080p120`, `1440p60`, `4k60`, `WxH@R`, or `ask` |
| `dynamic_resolution` | `true` | render at the connecting client's mode; off keeps `resolution` |
| `backend` | `"sunshine"` | `sunshine` or `moonshine` |
| `sunshine_port_base` | `47989` | Moonlight base port of the sandbox's port block, both backends |
| `home` | `""` | the sandbox HOME; empty is `<sessions_home_root>/<name>` |
| `app_ids` | `[]` | Steam app ids to share; empty shares the whole installed library |
| `extra_mounts` | `[]` | host folders in the session: `"/path"` read-only overlay, `"/path:rw"` writable |
| `library_rw` | `false` | mount the host Steam libraries read/write instead of as overlays |
| `stream_name` | `""` | name Moonlight shows; empty is `<name>-<backend>` |
| `preview_interval_s` | `10` | seconds between preview captures; 0 disables |
| `sunshine_extra` | `{}` | extra `sunshine.conf` lines, e.g. `{ nvenc_preset = "1" }` |
| `moonshine_fec_percent` | `-1` | moonshine forward error correction; -1 keeps moonshine's default |
| `moonshine_keyboard_layout`, `moonshine_keyboard_variant` | `""` | XKB layout of the session; empty is `us` |
| `moonshine_disconnect_grace_min` | `10` | minutes moonshine keeps a session without a client; then Steam and the game end |

Non-Steam games are `[[sessions.games]]` tables (`id`, `name`, `kind`,
`target`, `args`, `workdir`, `env`, `compat_tool`, `prefix`, `mounts`, `art`,
`host_lock`, `autostart`, `saves`, `shared_prefix`, `own_files`,
`desktop_appid`), save pairs `[[sessions.games.saves]]`. Their meaning is in
[games.md](games.md).

## Experimental features

Toggled on the Setup page or with `podstage experimental`; applied at the
next session start.

| Key | What |
|---|---|
| `hdr` | HDR in the compositor; whether the stream carries it is unverified |
| `gamepad_ds5` | a DualSense pad instead of an Xbox pad (sunshine) |
| `gamepad_reconnect` | reconnect the streamed pads mid-game (sunshine, Xbox pad) |

## Environment variables

| Variable | Effect |
|---|---|
| `PS_LANG` | desktop app language when `language = "auto"` |
| `PS_QT_PYTHON` | interpreter `ui.sh` uses for the desktop app |
| `PS_GPU_VENDOR` | `nvidia`, `amd` or `intel`: override GPU detection |
| `PS_IMAGE` | runtime image for `podstage runtime start` |
| `PS_WEB_USER`, `PS_WEB_PASS` | fixed credentials for sunshine's web UI instead of generated ones |

## See also

- [cli.md](cli.md)
- [install.md](install.md#sandbox-location)
- [games.md](games.md)
