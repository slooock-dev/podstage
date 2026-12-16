# Contributing to podstage

Thanks for your interest! podstage is early and the architecture is still
solidifying. Issues and design discussion are especially welcome.

podstage is developed with AI coding assistants under human direction. The
design, the architecture and the concepts behind them are human: what gets
built, how the pieces fit, which trade-offs are acceptable and what is rejected
are decisions made by a person, and the assistants implement against them.
Changes are reviewed, tested and verified on real hardware before they land.
What could not be verified is marked as such in the CHANGELOG. Contributions
are held to the same bar, whatever tooling produced them.

## Development setup

```bash
git clone https://github.com/slooock-dev/podstage && cd podstage
python3 -m venv .venv && . .venv/bin/activate
pip install -e '.[ui,dev]'
podstage doctor        # confirm your machine can stream
pytest
```

The runtime is a container. Build it once to exercise the full pipeline:

```bash
podstage runtime build
```

This stamps a hash of `containers/runtime/` into the image; `doctor` flags an
image whose sources changed since the build (a plain `podman build` counts as
stale because it lacks the label).

The moonshine backend has its own image, built on top of that one and only
needed if you work on that path (it compiles moonshine from source, so expect
a long first build):

```bash
podstage runtime build --backend moonshine
```

## Architecture at a glance

| Layer | Package | Responsibility |
|-------|---------|----------------|
| GUI | `podstage.ui` | PyQt6 desktop app (session, sandboxes, games, setup, logs) |
| CLI | `podstage.cli` | scriptable surface; `doctor`, `setup`, `runtime`, `sandbox`, `session`, `game`, `serve`, `web`, … |
| Actions | `podstage.core.actions` | the operations every surface calls, with their rules and refusals; `@public` ones are reachable over the web |
| Core | `podstage.core` | `backends`, `runtime`, `udev`, `provisioner`, `monitor`, `sandbox`, `games`, `savesync`, `takeover`, `locks`, `doctor`, `elevate`, `sunshine_api`, `moonshine_api`, `steam`, `session`, `teardown` |
| Web | `podstage.web` | `podstage serve`: stdlib HTTP server, `/api/v1` routes, device auth, the user unit, the client package |
| Web front end | `assets/web` | the Play and Manage views (HTML, CSS, ES modules, no build step) |
| Client | `podstage.client` | the Linux client made for the Steam Deck, over `/api/v1`, Moonlight, the Steam shortcut, self-update |
| Client assets | `assets/client` | artwork, `install.sh` (served by the invite page), `launch.sh` (the shortcut's target, rollback) |
| Image | `containers/runtime` | the self-contained streaming sandbox (labwc → gamescope → Steam + sunshine) |
| Image | `containers/moonshine` | the alternative backend image (moonshine → gamescope → Steam), built FROM the one above |

**`core/runtime.py` is the single source of truth** for the `podman run`
invocation. The CLI, the GUI and the web service build the container command
from it, so they cannot drift. Change container flags there.

**`podstage.client` imports nothing from `podstage.core` or `podstage.config`
except `podstage.core.binvdf`**, and nothing outside `client/ui/` imports
PyQt6: the client runs on the Deck or another PC, where neither the host's core nor its
config exists. `tests/test_client_imports.py` holds both rules.

**Non-Python files are resolved through `podstage.resources.ROOT`**: the repo
root in a checkout, `podstage/_assets` in a wheel or the AppImage
(`force-include` in `pyproject.toml`). Both carry `containers/`, `host/` and
`assets/` with the same relative layout, so a new file under one of those dirs
ships without further changes, and the image source hash is identical. A file
outside them is not packaged. Root cannot read the AppImage's FUSE mount:
copy anything a pkexec step reads into the staging dir first, as
`udev.stage()` does.

### Design

Sandboxes, the overlay library, provisioning, input isolation and the
session lifecycle are described in
[docs/architecture.md](docs/architecture.md). A dedicated runtime user was
considered and rejected; the reasons are under
[Rejected designs](docs/architecture.md#rejected-designs). One session runs at
a time, by design.

## The GUI needs a Qt-capable Python

pytest and the CLI/core run under any Python ≥ 3.11, but **the GUI imports
PyQt6**, which may live in a different interpreter than your system Python (on the
reference host it is Homebrew's). `./ui.sh` locates a Python with PyQt6 and points
Qt at its plugin path. `PS_QT_PYTHON` overrides the interpreter.

**Consequence for testing:** `pytest` does **not** import the `ui.*` widget
modules (no PyQt6 under the system Python), so a syntax error there stays green in
pytest. When you touch `src/podstage/ui/`, also run:

```bash
ruff check src/ tests/                                     # lint (must be clean)
python -m compileall src/podstage/ui                       # catches syntax errors
QT_QPA_PLATFORM=offscreen <qt-python> tools/gui_smoke.py   # boots the window, visits every page
```

CI runs the same two steps in its `gui-smoke` job. For interactive poking,
`QT_QPA_PLATFORM=offscreen PS_QT_PYTHON=<qt-python> ./ui.sh` plus an offscreen
`win.grab().save("out.png")` verifies a page renders without a display.

## Translations (i18n)

The GUI is English-source with a lightweight dict-based translation layer: no
build step, no binary catalogs. To add or edit a language:

- Wrap every user-facing string in `tr("English source")` (`from ..i18n import
  tr`); interpolate with named fields: `tr("Saved '{name}'.", name=x)`.
- Add/extend a catalog in `src/podstage/ui/translations/<code>.py` as a plain
  `{english_source: translation}` dict and register it in `translations/__init__.py`.
- `tests/test_i18n.py` runs under the system Python and guards catalog integrity
  (no orphan keys, matching placeholders). Keep it green.

Language selection: `config.language` (`auto`/`en`/`de`, set in the Setup panel)
→ `PS_LANG` env → system locale → English.

## Conventions

- Python ≥ 3.11, standard library first. Keep the core dependency-light.
- **A new feature is one action in `core/actions`, one route, and one thin
  piece per front end; `tests/test_web_parity.py` fails otherwise.** The
  rules live in the action, once for the CLI, the desktop app and the web
  service. An action registered with `@public` needs a route naming it, a
  play or manage route names a public action, and a Manage page module
  under `assets/web/js/manage/` is imported by `shell.mjs`.
- Add checks to `core/doctor.py` whenever a new external dependency is introduced.
  Doctor detail strings are English technical diagnostics (shared with the CLI)
  and are intentionally not translated.
- Experimental features live in exactly one place: the `EXPERIMENTAL_FEATURES`
  registry in `config.py` (key → container env) plus labels/tooltips in
  `ui/pages/setup_page.py` (Setup → *Experimental features*). Add new switches
  there, drop the entry when a feature stabilizes or dies. No experimental
  toggles anywhere else.
- Run `pytest` and `ruff check` before opening a PR. Touch the GUI → also do
  the offscreen smoke test above.
- CI type-checks with a pinned pyright (`npx pyright@1.1.414`, settings in
  `[tool.pyright]`). Run it against a venv that has PyQt6 from PyPI
  (`pip install -e '.[ui]'`). A PyQt6 from elsewhere may ship no `.pyi`
  stubs, and pyright then skips every Qt-typed check and reports a clean run
  that CI does not agree with. Check with
  `find <prefix> -name QtWidgets.pyi`.
- After changing `containers/runtime/`, rebuild the image (Setup → *Build
  image* or `podstage runtime build`). The next start picks it up directly
  from your user's image store. `doctor` warns while the image is stale. Each
  backend hashes its own `containers/<x>/`, so the two do not invalidate each
  other, but the moonshine image is layered on the runtime one and needs a
  rebuild after a base change.
- **`core/backends.py` holds everything that differs between the two
  streaming backends** (image, port env, whether the host publishes mDNS,
  whether there is a live config API). Add a backend trait there and read it in
  `core/runtime.py`. Do not branch on the backend name at call sites.
- **Updating the pinned versions**: `tools/bump_pins.py` compares the
  Containerfile pins (Arch base digest, sunshine release) against upstream.
  `--apply` writes them. Then `podstage runtime build`, `podstage doctor`,
  and one real stream before committing. The AppImage's pins (Python
  AppImage, appimagetool, PyQt6) sit at the top of `tools/build_appimage.sh`
  with their sha256.
- **AppImage**: `tools/build_appimage.sh` builds
  `dist/podstage-<version>-x86_64.AppImage` (needs curl and network, no FUSE).
  CI builds it on every change; publishing a GitHub release attaches it and
  its `.sha256` (`.github/workflows/release.yml`). Without arguments it
  starts the client on SteamOS (`ID=steamos` in `/etc/os-release`) and
  the GUI elsewhere; `client` starts the client anywhere, any other
  argument runs the CLI.

## Docs

Every topic has one home: the README gives the overview in a few sentences
and links into `docs/` (index: [docs/README.md](docs/README.md)); the files
there do not repeat each other. Each starts with a two-sentence purpose and
ends with "See also". Links are relative (`docs/games.md#saves`, never a
GitHub URL into this repo), so they hold in tags and forks.
`tests/test_docs_links.py` checks every relative link, anchor and image path
in the README, CONTRIBUTING and `docs/*.md`; a renamed heading breaks it.
After a behaviour change, grep the docs for the old claim, not only for
identifiers.

## Screenshots

The images under `docs/images/` are generated, never taken by hand:

```bash
QT_QPA_PLATFORM=offscreen PYTHONPATH=src <qt-python> tools/screenshots.py   # all
... tools/screenshots.py --only web       # one surface: app, web, deck
python tools/screenshots.py --check      # surfaces whose sources changed
```

- Needs PyQt6 with QtWebEngine (`pip install PyQt6-WebEngine`).
- All data comes from `tools/demo_fixture.py`: host `gaming-pc`, sandboxes
  `living-room`, `handheld`, `guest`, games "Example Game", "Demo Racer",
  "Sample Quest", "ExampleList", drawn artwork. Nothing from your machine.
- The run re-executes itself in a user, mount and network namespace: your
  home and the checkout's `homes/` are empty tmpfs mounts, only loopback
  exists, HOME and every XDG directory point at a temp tree, and host probes
  return fixture answers. In the Python code an audit hook refuses
  subprocesses, connections other than the service on 127.0.0.1:47801 and
  reads of the real home, `homes/` and `/run/user`; every text shown, field
  contents included, is checked against your user name, host name and home.
  Any hit writes nothing. `--no-namespace` (CI) has no network namespace.
- The clock is fixed and the secrets seeded (`demo_fixture.freeze`, TZ=UTC),
  so a rerun on the same machine gives byte-identical PNGs; a changed image
  is a changed UI.
- It writes the PNGs (1 px border, no metadata), `manifest.json` (a source
  hash per surface) and a contact sheet to the temp dir. Look at the contact
  sheet, and every changed image, before committing.
- Regenerate when a UI surface changes and before every release (`--check`
  lists stale surfaces; `tests/test_docs_images.py` warns). A new image must
  be referenced from a doc; [social-preview.png](docs/images/social-preview.png)
  (1280x640) is uploaded by hand under the repository's Settings → Social
  preview.
- CI's `screenshots` job runs the pipeline and uploads the images as an
  artifact; it compares nothing and commits nothing.

## Releases

1. Bump `__version__` in `src/podstage/__init__.py` (single source), move
   the `[Unreleased]` section of `CHANGELOG.md` under the new version and
   add its `<release>` on top in
   `host/io.github.slooock_dev.podstage.metainfo.xml` (same date;
   `tests/test_metainfo.py` checks both).
2. `tools/screenshots.py --check`; regenerate and review if stale.
3. Commit, `git tag vX.Y.Z`, push both.
4. Create the release with only that version's CHANGELOG section as notes:

   ```bash
   awk '/^## \[X\.Y\.Z\]/{f=1;next} /^## \[/{if(f)exit} f' CHANGELOG.md > notes.md
   gh release create vX.Y.Z --notes-file notes.md
   ```

   Put two lines above the section: the AppImage to download and how to
   check it against its `.sha256`. `release.yml` then attaches both files.
