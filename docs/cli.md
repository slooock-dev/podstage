# CLI

An overview of the `podstage` commands, grouped by task.
`podstage <command> --help` is the reference for every option.

With the AppImage, `podstage` is the AppImage file. Without arguments it opens
the web UI, or the client on SteamOS and under a file name that contains
`client`.

## Setup and maintenance

```
podstage doctor                    # validate the machine, name the fixes
podstage setup                     # write the user unit, print the root commands
podstage setup --applied           # record firewall commands the doctor cannot verify as done
podstage setup --fix-all           # run the user fixes, print the root ones as one sudo line
podstage setup --nvidia-graphics   # fetch missing NVIDIA graphics libraries without a question
podstage uninstall [--dry-run] [--yes] [--sandboxes [--sandbox-ids a,b]] [--shared]
podstage experimental list|enable|disable
podstage config mouse-keyboard|perf-metrics|session-lan [on|off]   # without a value: print it
podstage config max-sessions [N]
podstage config same-account [on|off]
podstage config host-name [NAME]                      # "" goes back to the machine's name
podstage config steam-library [FOLDER]                # the host's own Steam library; "" goes back to the default
```

## Service, web and devices

```
podstage serve [--bind lan|127.0.0.1] [--port N]   # foreground
podstage open [--page session|sandboxes|games|setup|logs|devices|quit]
podstage web enable|disable|status        # access from the network
podstage web invite [ACCESS]              # one-time code and addresses
podstage web devices
podstage web revoke <id|name>
podstage web requests                     # devices asking for access, with their check number
podstage web allow <id> [ACCESS]          # refused while access requests are off
podstage web deny <id>
podstage web take-over [ADDRESS] [--sandbox S… | --all-sandboxes] [--manage] [--yes]
                                          # the devices of another podstage; searches without ADDRESS,
                                          # asks before it takes them, not with --yes; --manage: those
                                          # that manage there manage here too
podstage web fetch-client                 # the release AppImage for clients
podstage device list
podstage device pair                      # Moonlights waiting for a PIN
podstage device pair <PIN> [--request ID] [--sandbox S… | --all-sandboxes]
                                          # without ID: a terminal asks to confirm the one waiting
podstage device remove <name>
podstage device allow <name> --all|--sandbox S…
podstage device right <name> play|manage  # what a signed-in device may do
podstage desktop status|menu [on|off]|autostart [on|off|tray]|refresh
```

`ACCESS` is what the new device gets: `--sandbox S` (repeat for more),
`--all-sandboxes` or `--manage`. Without it, and for a pairing without its two
options, the only sandbox is taken; with several the command lists them and does
nothing.

Details: [devices.md](devices.md), [install.md](install.md#keep-the-service-running),
[maintain.md](maintain.md#start-podstage-at-login).

## Images and containers

```
podstage runtime build
podstage runtime prune-images      # images left over from earlier builds
podstage runtime start --home DIR --mode healthcheck|shell [--env K=V]
podstage runtime stop [NAME|--all]
podstage runtime status
```

A session's live log: the web UI's *Logs* page.

## Sandboxes

```
podstage sandbox list
podstage sandbox add <name> [--resolution PRESET|WxH@R|ask] [--port N] [--apps ID,…]
                            [--fixed-resolution] [--mount PATH[:rw]]… [--library-rw]
                            [--no-steam] [--home DIR]      # --home adopts a folder
                            # default resolution 1080p60, the first free port block
podstage sandbox edit <name> [--steam|--no-steam] [--surface bigpicture|podstage]
podstage sandbox login <name>      # first Steam login, over the stream
podstage sandbox setup <name>      # the sandbox's Steam visibly on the host desktop
podstage sandbox remove <name> [--data] [--yes]
podstage sandbox clear-overlay <name>
podstage provision <app_id> <sandbox>
```

Details: [sandboxes.md](sandboxes.md).

## Sessions

```
podstage session start <name> [--resolution WxH@R] [--surface S] [--no-steam] [--app APPID]
                              [--force] [--attach] [--leave-out-taken-over]
                              [--close-desktop-steam] [--always-close-desktop-steam]
                              [--close-sandbox-steam]
podstage session stop|status <name>
podstage session list
podstage session pair <name> [PIN] [--request ID]  # same as device pair --sandbox <name>
```

`--force` starts although a non-Steam game runs on the desktop or the desktop
Steam runs with the same account: a matching game runs without save sync,
taken-over games are left out. Details: [play.md](play.md).

## Steam games

```
podstage steam list [--installed]          # the games the account of a signed-in sandbox owns
podstage steam install <app_id>
podstage steam update [<app_id>]           # without one: every game it may update
podstage steam remove <app_id> [--prefix]  # --prefix: the saves in the sandbox's Proton prefix too
podstage steam status                      # the orders, and why they wait
podstage steam cancel <app_id>
```

`list` says `update waits` as of the last start of a signed-in sandbox's Steam;
`update` without an app id has Steam look after every game podstage installed. A
game of the desktop's Steam is updated only while its update waits and
[the sandbox may](games.md#update-games-of-the-desktops-steam-without-a-session).

Each but `status` and `cancel` takes `--sandbox S`, needed once several
sandboxes are signed in to Steam. The sandbox's own Steam does the work, without
a window, while no session runs and the desktop Steam is closed, one game after
the other. With the service running, Ctrl-C leaves the order to it; without one
the command does the work, and Ctrl-C ends Steam and keeps the order.

## Non-Steam games

```
podstage game list [SANDBOX] [--json]
podstage game add [SANDBOX|NR|DIR] [--from desktop-steam|heroic|lutris|scan] [--pick NR]
                  --name N --target PATH [--kind proton|native|umu]
                  [--mount PATH]… [--save HOST[=SANDBOX]]… [--art SLOT=PATH]…
                  [--host-lock REGEX] [--autostart] [--dry-run]
podstage game edit [SANDBOX] <game>
podstage game hide|show <sandbox> <game>
podstage game remove [SANDBOX] <game> [--delete-prefix] [--yes]
podstage game detach <game>
podstage game update-from-source <game> [--apply]
podstage game backups <game> [delete NR]
podstage game own [SANDBOX] <game> [list | path NR | reset NR]
podstage game saves                                # every game that syncs saves
podstage game saves [SANDBOX] <game> [status | resolve --keep host|sandbox | restore | sync | scan]
podstage game dirs list|add|remove [DIR]
podstage game leftover
```

Details: [games.md](games.md), [saves.md](saves.md).

## Client

```
<AppImage> client [--host HOST] [--code CODE]   # the podstage client under any file name
<AppImage> client --version
```

`--host` and `--code` fill the sign-in; an invite download carries both in its
file name. The stream player `podstage-play` is started by the client with a
single-use ticket and has no use on its own.

## See also

- [configuration.md](configuration.md)
- [install.md](install.md)
- [sandboxes.md](sandboxes.md)
