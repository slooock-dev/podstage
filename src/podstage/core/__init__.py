"""podstage core library.

Modules:
  actions       the operations every surface calls (CLI, desktop app, web);
                ``@public`` ones are reachable over the web service
  backends      the streaming backends and what each one implies host side
  steam         locate the desktop Steam install and its library folders
  provisioner   build an isolated streaming Steam HOME with shared game files
  runtime       build + manage the rootless podman runtime container
  sandbox       size, remove and rename a profile's HOME and overlay dirs
  udev          host udev rules (seat isolation + per-user device access)
  session       client profile to runtime container lifecycle
  locks         cross-process file locks: one session start, locked config writes
  jobs          in-memory runner for long actions, one running job per lane
  monitor       one status snapshot per GUI refresh (GPU, host load, FPS)
  games         non-Steam games of a sandbox: shortcuts, launchers, art, mounts
  gamescan      suggest game entries from folders on disk
  savesync      save sync between host and sandbox folders, snapshots, conflicts
  takeover      a sandbox game entry from a desktop Steam shortcut
  hostshortcuts read the desktop Steam's non-Steam shortcuts
  mo2           read a Mod Organizer 2 folder (read-only)
  binvdf        Steam's binary KeyValues (shortcuts.vdf)
  sunshine_api  sunshine's config/pairing HTTPS API
  moonshine_api moonshine's pairing HTTP API
  desktop       .desktop entry and icon for the host menu
  elevate       the one root step, run through pkexec
  update        on-demand check for a newer release
  doctor        environment validation for all of the above
  teardown      detection-based uninstall of everything setup created
  log           progress output of the core, through the ``podstage`` logger
"""
