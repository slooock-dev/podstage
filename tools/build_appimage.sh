#!/usr/bin/env bash
# Build dist/podstage-<version>-x86_64.AppImage and its .zsync: the static
# `podstage` (the web UI is built into it), the client programs
# `podstage-remote` and `podstage-play` (tools/build_play.sh), the compiled
# files of the session image, the icons, the license texts and the metadata.
# The license texts are the files of LICENSES/ that git tracks and the
# generated notices of the linked Rust crates and packages; an AppImage is not
# packaged without the latter.
#
# The files of the session image are the stream host, the launcher and the
# Vulkan layer. The image recipe itself compiles them, from the folder this
# `podstage` stages (`podstage runtime recipe`) and in its own stage
# host-source, so they are what an image build on the user's machine would
# compile. Their stamp names that folder's source hash and the sha256 of each
# file; `podstage runtime build` compiles anew when anything of it is off, so
# the packaged podstage must take them here or nothing is packaged. The stage
# stays as localhost/podstage-host-source for the next build.
#
# The host binary is built in the development container (tools/gate.sh), or with
# cargo when this runs inside a container (that one, a toolbox, a
# distrobox), and must be static. A file that holds the builder's home path or
# login is never packaged, a given one and those of the session image included
# (a login that names a source folder aside). appimagetool and the AppImage
# runtime are pinned by sha256; a mismatch stops the build. appimagetool runs
# extracted, so no FUSE is needed; it brings its own mksquashfs and zsyncmake.
set -euo pipefail

usage() {
    cat <<'USAGE'
usage: tools/build_appimage.sh [--binary <file>] [--play <file> --remote <file>]
                               [--session <dir>] [--notices <dir>] [--out <dir>]
       tools/build_appimage.sh [...] --appdir-only <dir>

  --binary <file>       package this podstage instead of building one
  --play, --remote      package these client programs instead of running
                        tools/build_play.sh (which needs podman); both or none
  --session <dir>       package these compiled files of the session image and
                        their stamp instead of building them (which needs
                        podman)
  --notices <dir>       the notices of given binaries: podstage/ (of the host
                        binary), client/ (tools/build_play.sh's notices) and
                        session/ (of the session image's files)
  --out <dir>           where the AppImage goes (default: dist)
  --appdir-only <dir>   assemble the AppDir in <dir> and stop; without
                        --session it holds no files of the session image

APPIMAGETOOL and APPIMAGE_RUNTIME name local files in place of the pinned
downloads.
USAGE
}

binary=
play=
remote=
session=
notices=
out=
appdir=
while [ $# -gt 0 ]; do
    case $1 in
        --binary | --play | --remote | --session | --notices | --out | --appdir-only)
            [ $# -ge 2 ] || { usage >&2; exit 2; }
            case $1 in
                --binary) binary=$2 ;;
                --play) play=$2 ;;
                --remote) remote=$2 ;;
                --session) session=$2 ;;
                --notices) notices=$2 ;;
                --out) out=$2 ;;
                --appdir-only) appdir=$2 ;;
            esac
            shift 2
            ;;
        -h | --help) usage; exit 0 ;;
        *) usage >&2; exit 2 ;;
    esac
done

need() {
    local tool
    for tool in "$@"; do
        command -v "$tool" >/dev/null || { echo "missing tool: $tool" >&2; exit 1; }
    done
}
need chmod cp dirname find git grep id install ln mkdir mktemp mv rm sed tr

# Absolute before the change of folder.
absolute() { case $1 in /*) echo "$1" ;; *) echo "$PWD/$1" ;; esac; }
[ -z "$binary" ] || binary=$(absolute "$binary")
[ -z "$out" ] || out=$(absolute "$out")
[ -z "$play" ] || play=$(absolute "$play")
[ -z "$remote" ] || remote=$(absolute "$remote")
[ -z "$session" ] || session=$(absolute "$session")
[ -z "$notices" ] || notices=$(absolute "$notices")
if [ -n "$play$remote" ] && { [ -z "$play" ] || [ -z "$remote" ]; }; then
    usage >&2
    exit 2
fi
[ -z "$appdir" ] || appdir=$(absolute "$appdir")

root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
cd "$root"

version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml)
[ -n "$version" ] || { echo "no version in Cargo.toml" >&2; exit 1; }
name=podstage-$version-x86_64.AppImage
cache=$root/build/appimage-rs-cache

TOOL_URL=https://github.com/AppImage/appimagetool/releases/download/1.9.1/appimagetool-x86_64.AppImage
TOOL_SHA256=ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0
# Without a runtime file appimagetool downloads the newest one, unpinned.
RUNTIME_URL=https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-x86_64
RUNTIME_SHA256=2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d

fetch() { # url file sha256
    need curl sha256sum
    if [ -f "$2" ] && echo "$3  $2" | sha256sum -c --status -; then
        return
    fi
    curl -fL --retry 3 -o "$2.part" "$1"
    echo "$3  $2.part" | sha256sum -c --status - || {
        echo "sha256 of $1 does not match the pin" >&2
        rm -f "$2.part"
        exit 1
    }
    mv "$2.part" "$2"
    chmod +x "$2"
}

# Given binaries come with their notices. An AppDir alone ships to nobody.
if [ -z "$appdir" ] && [ -z "$notices" ] && [ -n "$binary$play$session" ]; then
    echo "--binary, --play and --session need --notices: nothing ships without its license notices" >&2
    exit 2
fi

work=$(mktemp -d)
container=
cleanup() {
    [ -z "$container" ] || podman rm -f "$container" >/dev/null 2>&1 || :
    rm -rf "$work"
}
trap cleanup EXIT

# The folder an image build of $1 (a podstage) hands podman, written to $2.
# Prints the source hash and the way that build takes. The builder's own
# config and data stay out of it.
recipe() {
    env XDG_CONFIG_HOME="$work/config" XDG_DATA_HOME="$work/data" "$1" runtime recipe "$2"
}

HOST_SOURCE=localhost/podstage-host-source

# Compiles the files of the session image into $session with their stamp, and
# their notices into $session_notices.
build_session() {
    local hash
    need podman cut sha256sum sort xargs
    rm -rf "$root/target/session"
    session=$root/target/session/out
    session_notices=$root/target/session/notices
    mkdir -p "$session"
    hash=$(recipe "$binary" "$work/recipe" | sed -n 1p)
    podman build --target host-source --tag "$HOST_SOURCE" --iidfile "$work/iid" "$work/recipe" >&2
    container=$(podman create "$(cat "$work/iid")" true)
    podman cp "$container:/out/." "$session"
    podman rm "$container" >/dev/null
    container=
    (
        cd "$session"
        find . -type f -printf '%P\n' | LC_ALL=C sort | xargs sha256sum >"$work/sums"
        { echo "$hash"; cat "$work/sums"; } >stamp
    )
    # ferriscope's layer is built from its own workspace and lock.
    "$root/tools/gate.sh" --run sh -c '
        cargo xtask notices --target x86_64-unknown-linux-gnu \
            --package podstage-host --package podstage-launcher \
            --out target/session/notices/rust-crates.txt \
            --std target/session/notices/rust-std.html &&
        cargo xtask notices --target x86_64-unknown-linux-gnu \
            --manifest-path vendor/src/ferriscope/Cargo.toml --package ferriscope-wsi \
            --out target/session/notices/ferriscope-crates.txt'
}

generated=
built=
if [ -z "$binary" ]; then
    built=1
    # rustc keeps source paths in panic locations through `strip`. The
    # registry and the checkout are remapped to fixed names, so a CARGO_HOME
    # or a checkout below the builder's home leaves no trace of it. Spelled
    # where cargo runs: the container's paths are not the host's.
    # CARGO_ENCODED_RUSTFLAGS wins over every other source of flags.
    # `xtask embedded` first: a file git does not track in a folder the
    # binary embeds (an editor's swap file, a backup) would ship in it.
    # shellcheck disable=SC2016 # expanded by the shell that runs cargo
    build='cargo xtask embedded && env CARGO_ENCODED_RUSTFLAGS="$(printf "%s\037%s" \
            "--remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo" \
            "--remap-path-prefix=$PWD=/podstage")" \
        cargo build --release --locked --config profile.release.strip=true \
            --target x86_64-unknown-linux-musl -p podstage-cli --bin podstage &&
        cargo xtask notices --target x86_64-unknown-linux-musl --package podstage-cli \
            --out "${CARGO_TARGET_DIR:-target}/notices/podstage/rust-crates.txt" \
            --std "${CARGO_TARGET_DIR:-target}/notices/podstage/rust-std.html"'
    if [ -f /run/.containerenv ] && command -v cargo >/dev/null; then
        target=${CARGO_TARGET_DIR:-$root/target}
        # A notice of an earlier build never ships.
        rm -rf "$target/notices/podstage"
        sh -c "$build"
    else
        need podman
        # The container builds into the target all worktrees share: binary
        # and notices are copied to the worktree while the run holds it.
        target=$root/target/appimage
        rm -rf "$target"
        bin=x86_64-unknown-linux-musl/release/podstage
        # shellcheck disable=SC2016 # expanded by the shell that runs cargo
        "$root/tools/gate.sh" --run sh -c 'rm -rf "$CARGO_TARGET_DIR/notices/podstage" && '"$build"' &&
            install -D "$CARGO_TARGET_DIR/'"$bin"'" target/appimage/'"$bin"' &&
            cp -R "$CARGO_TARGET_DIR/notices" target/appimage/notices'
    fi
    binary=$target/x86_64-unknown-linux-musl/release/podstage
    generated=$target/notices
fi
[ -f "$binary" ] || { echo "no binary at $binary" >&2; exit 1; }

# The release build is musl and static: a dynamic one runs only beside the
# builder's libc, and nothing later in packaging notices. A --binary is
# packaged as given.
if [ -n "$built" ]; then
    need file
    case $(file -b "$binary") in
        *"statically linked"* | *"static-pie linked"*) ;;
        *) echo "$binary is not a static executable: not packaged" >&2; exit 1 ;;
    esac
fi

[ -z "$notices" ] || session_notices=$notices/session
if [ -z "$session" ] && [ -z "$appdir" ]; then
    build_session
fi
[ -z "$session" ] || [ -f "$session/stamp" ] || { echo "no stamp in $session" >&2; exit 1; }

if [ -z "$play" ]; then
    client=$root/target/play/out
    "$root/tools/build_play.sh" --out "$client"
    client_notices=$client/notices
    play=$client/podstage-play
    remote=$client/podstage-remote
fi
[ -f "$play" ] || { echo "no binary at $play" >&2; exit 1; }
[ -f "$remote" ] || { echo "no binary at $remote" >&2; exit 1; }
if [ -n "$notices" ]; then
    host_notices=$notices/podstage
    client_notices=$notices/client
else
    host_notices=${generated:+$generated/podstage}
fi

# The builder's home and login never ship: a path below the home left in the
# binary (a registry, a checkout, a target folder the remap above does not
# name, any --binary) puts the login into a public asset, silently. The
# login counts as a path part only: a bare login such as "steam" is a word
# of the program itself. A login that also names a folder of the source tree
# (a CI's "runner") is no mark: the program holds its own source paths.
folders() { # the source tree's folder names, one a line
    local files
    if [ -e "$root/.git" ] && files=$(git -C "$root" ls-files 2>/dev/null); then
        printf '%s\n' "$files" | sed -n 's|/[^/]*$||p' | tr / '\n'
    else
        find "$root" -mindepth 1 \( -name target -o -name dist \) -prune -o -type d -printf '%f\n'
    fi
}
login=$(id -un 2>/dev/null) || login=${USER:-}
# No grep -q: its early exit fails the pipeline under pipefail.
if [ -n "$login" ] && folders | grep -x -F -- "$login" >/dev/null; then
    login=
fi
shipped=("$binary" "$play" "$remote")
if [ -n "$session" ]; then
    while IFS= read -r -d '' file; do
        shipped+=("$file")
    done < <(find "$session" -type f -print0)
fi
for mark in "${HOME:+${HOME%/}/}" "${login:+/$login/}"; do
    case $mark in "" | /) continue ;; esac
    for file in "${shipped[@]}"; do
        if LC_ALL=C grep -a -q -F -- "$mark" "$file"; then
            echo "$file holds the builder's home or login ($mark): not packaged" >&2
            exit 1
        fi
    done
done

if [ -z "$appdir" ]; then
    appdir=$work/AppDir
    only=
else
    only=1
    if [ -d "$appdir" ] && [ -n "$(find "$appdir" -mindepth 1 -print -quit)" ]; then
        echo "$appdir is not empty" >&2
        exit 1
    fi
fi

share=$appdir/usr/share
mkdir -p "$appdir/usr/bin" "$share/metainfo" "$share/licenses/podstage" \
    "$share/icons/hicolor/scalable/apps" "$share/icons/hicolor/symbolic/apps"
install -m755 packaging/AppRun "$appdir/AppRun"
install -m755 "$binary" "$appdir/usr/bin/podstage"
install -m755 "$play" "$appdir/usr/bin/podstage-play"
install -m755 "$remote" "$appdir/usr/bin/podstage-remote"
if [ -n "$session" ]; then
    mkdir -p "$appdir/usr/lib/podstage"
    cp -R "$session/." "$appdir/usr/lib/podstage/"
fi
cp packaging/podstage.desktop packaging/podstage.svg "$appdir/"
ln -s podstage.svg "$appdir/.DirIcon"
cp packaging/podstage.svg "$share/icons/hicolor/scalable/apps/"
cp packaging/podstage-symbolic.svg packaging/podstage-badged-symbolic.svg "$share/icons/hicolor/symbolic/apps/"
# Tracked files only: a stray file of LICENSES/ never ships.
licenses=$(git -C "$root" ls-files -- 'LICENSES/*.txt')
[ -n "$licenses" ] || { echo "git lists no license texts in $root/LICENSES" >&2; exit 1; }
# shellcheck disable=SC2086 # one word a tracked file, none with blanks
cp LICENSE NOTICE $licenses "$share/licenses/podstage/"
for part in "podstage:${host_notices:-}" "client:${client_notices:-}" \
    "session:${session:+${session_notices:-}}"; do
    from=${part#*:}
    [ -n "$from" ] || continue
    files="rust-crates.txt rust-std.html"
    # The client links Debian's libraries statically (tools/build_play.sh).
    [ "${part%%:*}" != client ] || files="$files debian-packages.txt build-manifest.txt"
    [ "${part%%:*}" != session ] || files="$files ferriscope-crates.txt"
    for file in $files; do
        [ -f "$from/$file" ] || { echo "no notice at $from/$file" >&2; exit 1; }
    done
    mkdir -p "$share/licenses/podstage/${part%%:*}"
    cp "$from"/* "$share/licenses/podstage/${part%%:*}/"
done
cp packaging/metainfo.xml "$share/metainfo/io.github.slooock_dev.podstage.appdata.xml"
# A mount that enforces modes (firejail, a loop mount) refuses AppRun to
# others without this; an owner's FUSE mount hides it.
chmod -R u+rwX,go+rX,go-w "$appdir"

[ -z "$only" ] || exit 0

# Files the packaged podstage turns down would make every user's machine
# compile, silently.
way=$(recipe "$appdir/usr/bin/podstage" "$work/check" | sed -n 2p)
[ "$way" = prebuilt ] || {
    echo "the packaged podstage does not take the files of the session image: not packaged" >&2
    exit 1
}

if command -v appstreamcli >/dev/null; then
    appstreamcli validate --no-net "$share/metainfo/io.github.slooock_dev.podstage.appdata.xml" >&2
else
    echo "appstreamcli not found: metainfo not validated" >&2
fi

mkdir -p "$cache"
tool=${APPIMAGETOOL:-}
if [ -z "$tool" ]; then
    tool=$cache/appimagetool.AppImage
    fetch "$TOOL_URL" "$tool" "$TOOL_SHA256"
fi
runtime=${APPIMAGE_RUNTIME:-}
if [ -z "$runtime" ]; then
    runtime=$cache/runtime-x86_64
    fetch "$RUNTIME_URL" "$runtime" "$RUNTIME_SHA256"
fi

# Update information for AppImageUpdate. zsyncmake writes the .zsync into the
# current folder. appimagetool embeds the information even when it writes no
# .zsync: the AppImage would then point at a file that was never built.
update="gh-releases-zsync|slooock-dev|podstage|latest|podstage-*-x86_64.AppImage.zsync"
(cd "$work" && ARCH=x86_64 "$tool" --appimage-extract-and-run --no-appstream \
    --runtime-file "$runtime" -u "$update" "$appdir" "$work/$name" >/dev/null)
[ -f "$work/$name.zsync" ] || { echo "appimagetool wrote no $name.zsync" >&2; exit 1; }

out=${out:-$root/dist}
mkdir -p "$out"
mv "$work/$name" "$work/$name.zsync" "$out/"
echo "$out/$name"
