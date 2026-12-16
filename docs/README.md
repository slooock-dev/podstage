# podstage documentation

One file per topic; the [README](../README.md) gives the overview and links
here. Start with install, then the page for the surface you use.

| File | Purpose | For |
|---|---|---|
| [install.md](install.md) | AppImage, pipx, source; first setup; start at login; headless; uninstall | everyone |
| [web.md](web.md) | `podstage serve`, devices, the Play and Manage views | everyone |
| [client.md](client.md) | the podstage client (Steam Deck, Linux): install, changes on the device, update, removal | client users |
| [android.md](android.md) | experimental Android client: build, install, limits | advanced |
| [games.md](games.md) | Steam library, non-Steam games, saves, takeover, own copies | everyone |
| [troubleshooting.md](troubleshooting.md) | symptom, cause, fix | everyone |
| [backends.md](backends.md) | sunshine and moonshine compared, image quality | advanced |
| [architecture.md](architecture.md) | layers, session lifecycle, sandboxes, overlays, input isolation | advanced, contributors |
| [security.md](security.md) | trust model, web devices, access requests, the container, supply chain | advanced |
| [cli.md](cli.md) | command overview | advanced |
| [configuration.md](configuration.md) | `config.toml`, data paths, environment variables | advanced |
| [container.md](container.md) | `podstage serve` in a container | advanced |
| [research/](research/2026-11-gpu-keep-id.md) | research notes behind design decisions | contributors |

Contributors: [CONTRIBUTING.md](../CONTRIBUTING.md) and
[containers/runtime/README.md](../containers/runtime/README.md).
