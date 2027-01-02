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

## License

Contributions are accepted under GPL-3.0-or-later. Versions up to and
including 0.9.5 were released under the MIT License, later versions are
GPL-3.0-or-later; code contributed under MIT keeps its notice in
`LICENSES/MIT.txt`.

## Development setup

Builds and tests run in a pinned development container; it needs podman, and
the network on the first run. The host's cargo is not used.

```bash
git clone https://github.com/slooock-dev/podstage && cd podstage
tools/gate.sh                                  # the full gate, as CI runs it
tools/gate.sh --run cargo test -p podstage-cli # one crate
tools/gate.sh --run python3 -m unittest discover -s tools/migrate   # the migration script
```

The development image (`containers/dev/Containerfile`) holds the Rust
toolchain, chromium for the browser tests and the build dependencies of the
stream crates. `tools/gate.sh` tags it with the hash of the file and builds it
when that tag is missing. Its cargo cache is the volume `podstage-dev-cargo`,
and all worktrees build into one target directory, the volume
`podstage-dev-target` (not `target/`); runs on it wait for each other. A change
of toolchain empties it, also when branches with different toolchains take
turns. Clear it with `podman volume rm podstage-dev-target`. With `THELAB_RUN=1`
(a build server that runs worktrees side by side) each worktree builds into its
own `target/gate` instead and takes compiled crates from the sccache volume
`podstage-sccache`. Downloaded vendor sources are cached in the volume
`podstage-vendor-cache`; clear it with `podman volume rm podstage-vendor-cache`.

`cargo xtask dev-image` (host, podman) builds the session image's development
variant from `containers/session/Containerfile.fake`: testkit's `fake-streamer`
as its streamer, for starts and stops without a stream.

The gate's last step, `advisories`, checks the locked crates against the RustSec
database (`cargo deny check advisories`) and needs the network. It fetches the
database and the crates.io index on every run and fails when it cannot, so an
offline run reports every other step and then fails as unchecked. A new advisory
can fail a commit that changed no dependency: update the crate, or ignore the
advisory by id in `deny.toml` with its reason.

For a live check of a running session, `enet-probe` (`crates/testkit`) connects
to its control port without the session key and reports whether the streamer
refuses the peer or keeps it silent; `--help` lists the options.

## Workspace

| Path | Responsibility |
|------|----------------|
| `crates/core` | what is decided: sessions, podman, sandboxes, games, saves, setup, doctor |
| `crates/cli` | the `podstage` binary |
| `crates/service` | `podstage serve`: HTTP routes, device auth, companion, tray |
| `crates/host` | `podstage-host`: the head and session streamer of the image, on the vendored stream library |
| `crates/launcher` | the in-session launcher (the podstage surface) |
| `crates/remote` | `podstage-remote`, the podstage client |
| `crates/play` | `podstage-play`, the client's stream player |
| `crates/sdlui` | the SDL toolkit of client and launcher |
| `crates/proto`, `crates/client` | wire types and the API client |
| `crates/testkit`, `xtask` | test support and the gate's checks |
| `web` | the web UI, static, no build step |
| `containers/session` | the session image |
| `containers/control-rs`, `containers/dev` | the control container, the development image |
| `clients/android` | the Android app |
| `i18n` | catalogs, English source as key |
| `design` | design tokens |

Design: [docs/architecture.md](docs/architecture.md). A dedicated runtime user
was considered and rejected; the reasons are under
[Rejected designs](docs/architecture.md#rejected-designs).

## Contracts

The files in `contracts/` are the interfaces between the parts; the gate checks
code against them.

| File | What |
|---|---|
| `client-v2.json` | the HTTP API: routes and objects, read by web UI and client |
| `host-v3.json` | the messages between the service and the streamer |
| `session-files-v1.json` | the files shared with a session container |
| `surface.toml` | every page, action and field each front end offers |
| `features.toml` | the feature inventory; every test names the ids it covers |

A change of a public interface is a contract change: a test that declares each
route, a handler and the surface entry go in the same commit.

A route edit in `client-v2.json` changes the router: `cargo xtask routes
--write` regenerates the route table `crates/proto/src/api/routes.rs` from it,
and the `contracts` gate step fails while that file is stale.

## Vendored sources

`vendor/pins.toml` pins the sources the image and the client are built from
(url, commit, sha256); `vendor/patches/<name>/NNNN-*.patch` changes them.
`tools/fetch_vendor.sh` fetches into `vendor/src/<name>` and applies the patches,
one commit per patch, so `git diff` in that tree is the next patch of the
series. The patch of `sdl3` is in the client `tools/build_play.sh` builds alone: a
workspace build draws with the system's SDL, where SDR content in an HDR stream
looks washed out. The gate runs the tests of the patched stream library. A compiler
warning fails it, in these sources as in podstage's own.

## Building the artifacts

- **Session image**: `podstage runtime build`; rebuild it after a change under
  `containers/session/`, `crates/core`, `crates/host`, `crates/launcher` or
  `vendor/`. A podstage from the checkout compiles the stream host in the
  recipe's stage `host-source`. The recipe's `BASE` and `ARCH_DATE` fix the
  packages; move both together, the build refuses a base newer than the archive.
- **AppImage**: `tools/build_appimage.sh` builds
  `dist/podstage-<version>-x86_64.AppImage` with CLI, client, player and the
  files `host-source` compiles, which `podstage runtime build` then takes. It
  needs podman and about 15 GB of disk; the stage stays as
  `localhost/podstage-host-source`, so the next build compiles only after a
  change. `podman rmi localhost/podstage-host-source` clears it, `podman image
  prune` the ones of earlier sources, which have no name. Its tool pins sit at
  the top with their sha256. `tools/build_play.sh` builds the player and
  client alone. Publishing a GitHub release attaches the AppImage, its `.sha256`
  and `.zsync`, and the migration script with its `.sha256`
  (`.github/workflows/release.yml`).
- **Android**: `tools/build_apk.sh`, see [docs/android.md](docs/android.md).

## Translations (i18n)

Every sentence a user sees has its English source as the key and a German entry
in `i18n/de.toml`, added in the same commit; the gate's `catalog` check fails
otherwise. `cargo xtask catalog --emit` writes the files the web UI loads.

## Conventions

- Keep the core dependency-light. Every external program goes through `Runner`.
- Add checks to the doctor whenever a new external dependency is introduced.
  Doctor detail strings are English technical diagnostics and are not
  translated.
- Every test names the inventory ids it covers (`contracts/features.toml`).
- The integration tests of `podstage-core` and `podstage-service` are one
  binary per crate: a new file in `tests/` gets its `mod` line in
  `tests/all.rs`, or a `[[test]]` of its own when it cannot share the
  process (`autotests = false`).
- A golden file under `tests/golden` changes in the commit that changes the
  behaviour, together with its `MANIFEST` (command in
  [tests/golden/README.md](tests/golden/README.md)).

## Docs

Every task has one home: the README gives the overview and links into `docs/`
(index: [docs/README.md](docs/README.md)); the files there do not repeat each
other.

- **Task pages** (`install`, `devices`, `play`, `sandboxes`, `games`, `saves`,
  `maintain`): each task is an `##` heading in the imperative and stays
  short: what holds, the path in the web UI, the CLI line, what breaks. A task
  with several cases (a table, a list of rules, numbered steps) runs longer;
  split it once it holds two tasks. A new feature becomes a new task or a line
  in one; it gets no page of its own.
- **The walkthrough** (`first-stream-on-a-deck.md`) names each step once and
  links to the task for depth.
- **Reference pages** (`cli`, `configuration`, `architecture`, `security`,
  `troubleshooting`) hold tables and facts, no procedures.
- Each page starts with a two-sentence purpose and ends with "See also".
- Links are relative (`docs/saves.md#resolve-a-conflict`, never a GitHub URL
  into this repo), so they hold in tags and forks. The gate's `links` check
  fails on a missing file or heading.
- `docs/migrating-with-an-agent.md`, `docs/troubleshooting.md` and
  `docs/android.md` are named by code, tests or templates and keep their paths.
- Screenshots come from fixtures (the offscreen shot tests, the web harness),
  never from a real install; look at every image before it ships.
- After a behaviour change, grep the docs for the old claim, not only for
  identifiers.

## Releases

1. Set `version` in `Cargo.toml`, move the `[Unreleased]` section of
   `CHANGELOG.md` under the new version and add its `<release>` on top in
   `packaging/metainfo.xml` (same date).
2. Run `tools/gate.sh`.
3. Commit, `git tag vX.Y.Z`, push both.
4. Create the release with only that version's CHANGELOG section as notes:

   ```bash
   awk '/^## \[X\.Y\.Z\]/{f=1;next} /^## \[/{if(f)exit} f' CHANGELOG.md > notes.md
   gh release create vX.Y.Z --notes-file notes.md
   ```

   Put two lines above the section: the AppImage to download and how to
   check it against its `.sha256`. `release.yml` then attaches the files, the
   AppImage last; until it is there, podstage shows the release without the
   update by button.

**What every version keeps**, because the version before an update is its judge
and the way back:

- `<AppImage> --version` prints `podstage <version>` and `serve` runs the service;
- the service answers `hello` on the local socket with a `version`;
- `update-watch --reads` ends with 0 if the version can read the settings and
  devices that lie there. The version before asks that before an update, and is
  asked before *Back to*;
- the rest of `state/` stays readable for the version before: an update copies
  only the config and the device store, by the older version's list. A format
  that breaks this raises the `schema` of the config, and *Back to* is refused
  then.

`crates/cli/tests/update_watch.rs` pins the first three. An update that changes
the unit's own keys reaches the unit at the next *Setup*, not by the update.
