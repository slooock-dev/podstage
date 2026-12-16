# CLI

An overview of the `podstage` commands, one line each, grouped by task.
`podstage <command> --help` is the reference for every option.

## Setup and maintenance

```
podstage doctor                    # validate the machine, name the fixes
podstage setup [--applied]         # stage the udev rules, print the (sudo) commands
podstage setup --fix-all           # run the user fixes, print the root ones as one sudo line
podstage uninstall [--keep-sandboxes] [--all] [--dry-run] [--yes]
podstage experimental [list | enable <feature> | disable <feature>]
podstage config mouse-keyboard|perf-metrics [on|off]
podstage desktop [status|menu|autostart] [on|off|tray]   # tray: autostart only
podstage desktop refresh           # point the entries at this install
```

`desktop autostart tray` starts the desktop app hidden in the tray at login;
`on` opens the window. Details: [install.md](install.md#start-at-login).

## Images and the container

```
podstage runtime build [--backend sunshine|moonshine]
podstage runtime prune-images      # images left over from earlier builds
podstage runtime start --home DIR [--resolution WxH@R] [--mode M]
podstage runtime stop|status
```

`runtime start` drives the container by HOME dir, without a sandbox profile;
`containers/runtime/run.sh` wraps it. Live container logs:
`journalctl -f CONTAINER_NAME=podstage-runtime`.

## Sandboxes

```
podstage sandbox list
podstage sandbox add <name> [--resolution PRESET|WxH@R|ask] [--port N] [--backend B]
                            [--apps ID,…] [--fixed-resolution] [--mount PATH[:rw]]… [--library-rw]
podstage sandbox login <name>      # first Steam login, over the stream
podstage sandbox setup <name>      # the sandbox's Steam visibly on the host desktop
podstage sandbox remove <name> [--data] [--yes]
podstage sandbox clear-overlay <name>
podstage provision <app_id> <sandbox>
```

## Sessions

```
podstage session start <name> [--resolution WxH@R] [--app APPID] [--force] [--attach]
podstage session stop|status <name>
podstage session pair <name> <PIN> [--device NAME]
podstage session gamepad-reconnect [--hold-ms MS]   # sunshine, gamepad_reconnect switch
```

`--force` starts although a non-Steam game runs on the desktop or the desktop
Steam runs with the same account: a matching game runs without save sync,
taken-over games are left out.

## Non-Steam games

```
podstage game list <sandbox>
podstage game add <sandbox> --name N --target PATH [--kind proton|native|umu]
                  [--mount PATH[:rw]]… [--save HOST[=SANDBOX]]… [--art SLOT=PATH]…
                  [--host-lock REGEX] [--autostart]
podstage game edit|remove <sandbox> <game>
podstage game copy <sandbox> <game> <to>
podstage game scan [DIR…] [--sandbox S] [--add NR…]
podstage game takeover <sandbox> [NR|APPID|NAME] [--start TITLE|window] [--library-rw] [--dry-run]
podstage game own <sandbox> <game> [list | path NR | reset NR]
podstage game saves <sandbox> <game> [resolve --keep host|sandbox | restore <snapshot> | sync]
podstage game dirs list|add|remove [DIR]
```

`edit` takes the `add` options plus `--unsave HOST`, `--own|--unown PATH` and
`--shared-prefix PATH|--no-shared-prefix`. Details: [games.md](games.md).

## Web service

```
podstage serve [--bind lan|127.0.0.1] [--port N]   # foreground
podstage web enable|disable|status
podstage web invite
podstage web devices
podstage web revoke <id|name>
podstage web requests             # devices asking for access, with their check number
podstage web allow|deny <id>      # allow is refused while [web] access_requests is off
podstage web fetch-client          # the release AppImage for clients
```

Details: [web.md](web.md).

## See also

- [configuration.md](configuration.md)
- [install.md](install.md)
- [web.md](web.md)
