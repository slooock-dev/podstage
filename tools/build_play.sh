#!/usr/bin/env bash
# Build the client programs podstage-play and podstage-remote into dist/ (or
# --out <dir>) in a pinned container. FFmpeg, dav1d, SDL3 and SDL3_ttf (at
# the pins of vendor/pins.toml) and every library they and the client need beyond
# glibc, libva, libdrm and the Vulkan loader (loaded at run time) are linked
# statically. The script fails on a binary that needs anything else or a
# newer glibc than GLIBC_MAX. packaging/bundled.list names what is linked from
# the distribution.
#
# Beside the binaries, <out>/notices gets the license notices of the linked
# Rust crates and distribution packages and the build manifest (base image,
# snapshot, package versions).
#
# Needs podman and network access. The build tree and the cargo cache stay in
# target/play; the static libraries are rebuilt only when this script, the
# pins, the list or a package version change. No image is built or tagged.
set -euo pipefail

# The base of containers/dev/Containerfile (Debian trixie with Rust).
IMAGE=docker.io/library/rust@sha256:5acc77a1b13f4770295cabb9bec92ad15fea1f773af2e468a26af954b2fb31be
# Every package comes from the archive as it was at this time, the one the
# base image was made from.
SNAPSHOT=20261218T000000Z
# The newest glibc a binary may ask for: SteamOS 3.7 carries it.
GLIBC_MAX=2.40
ALLOWED_LIBS='libc.so.6 libm.so.6 libdl.so.2 libpthread.so.0 librt.so.1 libgcc_s.so.1 ld-linux-x86-64.so.2 libva.so.2 libva-drm.so.2 libdrm.so.2'

usage() {
    cat <<'USAGE'
usage: tools/build_play.sh [--out <dir>]

  --out <dir>   where podstage-play and podstage-remote go (default: dist)
USAGE
}

root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)

host_side() {
    local out=$root/dist gitdir
    while [ $# -gt 0 ]; do
        case $1 in
            --out)
                [ $# -ge 2 ] || { usage >&2; exit 2; }
                case $2 in /*) out=$2 ;; *) out=$PWD/$2 ;; esac
                shift 2
                ;;
            -h | --help) usage; exit 0 ;;
            *) usage >&2; exit 2 ;;
        esac
    done
    command -v podman >/dev/null || { echo "missing tool: podman" >&2; exit 1; }
    # A linked worktree keeps its repository outside the tree; `cargo xtask
    # embedded` asks git for the file list.
    gitdir=$(git -C "$root" rev-parse --path-format=absolute --git-common-dir)
    # Root in the rootless container is the calling user: target/play stays
    # theirs.
    podman run --rm \
        --security-opt label=disable \
        --volume "$root:/work" \
        --volume "$gitdir:$gitdir:ro" \
        --workdir /work \
        "$IMAGE" tools/build_play.sh --inside
    mkdir -p "$out"
    install -m755 "$root/target/play/bin/podstage-play" \
        "$root/target/play/bin/podstage-remote" "$out/"
    rm -rf "$out/notices"
    cp -R "$root/target/play/notices" "$out/notices"
    echo "$out/podstage-play"
    echo "$out/podstage-remote"
}

# ---- inside the container ----------------------------------------------------

# The rows of packaging/bundled.list of one kind.
rows() { # kind
    awk -F'|' -v kind="$1" '!/^#/ && $3 == kind' "$root/packaging/bundled.list"
}

# The packages linked statically, one a line.
linked_packages() {
    { rows deb; rows runtime; } | cut -d'|' -f4 | sort -u
}

packages() {
    export DEBIAN_FRONTEND=noninteractive
    # The snapshot only: apt checks the archive's signature, and its old
    # release files are past their date by design.
    rm -f /etc/apt/sources.list /etc/apt/sources.list.d/*
    cat >/etc/apt/sources.list.d/snapshot.sources <<SOURCES
Types: deb
URIs: http://snapshot.debian.org/archive/debian/$SNAPSHOT
Suites: trixie trixie-updates
Components: main
Signed-By: /usr/share/keyrings/debian-archive-keyring.pgp
Check-Valid-Until: no

Types: deb
URIs: http://snapshot.debian.org/archive/debian-security/$SNAPSHOT
Suites: trixie-security
Components: main
Signed-By: /usr/share/keyrings/debian-archive-keyring.pgp
Check-Valid-Until: no
SOURCES
    apt-get -o Acquire::Retries=5 update -qq
    # shellcheck disable=SC2046 # one word a package
    apt-get -o Acquire::Retries=5 install -y -qq --no-install-recommends \
        clang libclang-dev cmake make meson ninja-build pkg-config nasm \
        libva-dev libdrm-dev libvulkan-dev \
        libasound2-dev libpulse-dev libpipewire-0.3-dev libudev-dev libdbus-1-dev \
        libx11-dev libxext-dev libxrandr-dev libxcursor-dev libxfixes-dev libxi-dev libxss-dev \
        libxtst-dev libxkbcommon-dev libwayland-dev wayland-protocols libdecor-0-dev \
        libegl-dev libgl-dev libgles-dev libgbm-dev \
        $(linked_packages) >/dev/null
}

# What the build used.
manifest() {
    echo "base image: $IMAGE"
    echo "packages from snapshot.debian.org at $SNAPSHOT:"
    # shellcheck disable=SC2016 # dpkg-query's own format
    dpkg-query -W -f='${Package} ${Version}\n' | sort
}

# The license notices of what the two programs link, beside them.
notices() {
    local out=$play/notices package
    rm -rf "$out"
    mkdir -p "$out"
    manifest >"$out/build-manifest.txt"
    for package in $(linked_packages); do
        printf '%s\n%s\n\n' "========================================================================" \
            "Debian package $package"
        cat "/usr/share/doc/$package/copyright"
        echo
    done >"$out/debian-packages.txt"
    cargo xtask notices --target x86_64-unknown-linux-gnu \
        --package podstage-play --package podstage-remote \
        --out "$out/rust-crates.txt" --std "$out/rust-std.html"
}

# A distribution library linked statically: its .a and a .pc of ours under
# the prefix. pkg-config's users (the crates and FFmpeg) link statically only
# from a folder outside /usr. The dependencies are public: sdl3-sys and
# sdl3-ttf-sys do not ask pkg-config for the private ones, and the link would
# fail on their symbols.
vendor_static() { # pc-name archive [libs it needs] [packages it needs]
    local name=$1 lib=$2 more=${3:-} requires=${4:-} version
    version=$(pkg-config --modversion "$name")
    cp "/usr/lib/x86_64-linux-gnu/lib$lib.a" "$deps/lib/"
    local cflags
    cflags=$(pkg-config --cflags "$name")
    cat >"$deps/lib/pkgconfig/$name.pc" <<PC
libdir=$deps/lib

Name: $name
Description: static $name
Version: $version
Requires: $requires
Libs: -L\${libdir} -l$lib $more
Cflags: $cflags
PC
}

static_libs() {
    local stamp name lib libs requires
    stamp=$({
        sha256sum tools/build_play.sh vendor/pins.toml packaging/bundled.list \
            vendor/patches/sdl3/*.patch
        manifest
    } | sha256sum | cut -d' ' -f1)
    if [ -f "$deps/stamp" ] && [ "$(cat "$deps/stamp")" = "$stamp" ]; then
        return
    fi
    # cargo does not see a changed .pc or .a and would keep the old link lines.
    rm -rf "$deps" "$play/build" "$play/target"
    mkdir -p "$deps/lib/pkgconfig" "$play/build/ffmpeg"

    # The system's .pc files are read here, ours come first afterwards.
    while IFS='|' read -r _ _ _ _ name lib libs requires; do
        vendor_static "$name" "$lib" "$libs" "$requires"
    done < <(rows deb)
    # SDL3 asks for libatomic: from the prefix it links statically.
    while IFS='|' read -r _ _ _ _ _ lib _ _; do
        cp "$(gcc -print-file-name="lib$lib.a")" "$deps/lib/"
    done < <(rows runtime)

    meson setup "$play/build/dav1d" vendor/src/dav1d --prefix="$deps" --libdir=lib \
        --buildtype=release --default-library=static \
        -Denable_tools=false -Denable_tests=false >/dev/null
    ninja -C "$play/build/dav1d" >/dev/null
    ninja -C "$play/build/dav1d" install >/dev/null
    (
        cd "$play/build/ffmpeg"
        "$root/vendor/src/ffmpeg/configure" \
            --prefix="$deps" --pkg-config-flags=--static \
            --enable-static --disable-shared --enable-pic \
            --disable-autodetect --disable-programs --disable-doc --disable-everything \
            --disable-network --disable-avdevice --disable-avformat --disable-avfilter \
            --disable-swscale --disable-swresample \
            --enable-libdav1d --enable-vaapi --enable-vulkan --enable-libdrm --disable-xlib \
            --enable-decoder=h264,hevc,av1,libdav1d \
            --enable-parser=h264,hevc,av1 \
            --enable-hwaccel=h264_vaapi,hevc_vaapi,av1_vaapi,h264_vulkan,hevc_vulkan,av1_vulkan
        make -s -j"$(nproc)"
        make -s install
    )
    cmake -S vendor/src/sdl3 -B "$play/build/sdl3" -DCMAKE_BUILD_TYPE=Release \
        -DCMAKE_INSTALL_PREFIX="$deps" -DCMAKE_INSTALL_LIBDIR=lib \
        -DSDL_STATIC=ON -DSDL_SHARED=OFF -DSDL_TEST_LIBRARY=OFF -DSDL_TESTS=OFF \
        -DSDL_VULKAN=ON >/dev/null
    cmake --build "$play/build/sdl3" --parallel >/dev/null
    cmake --install "$play/build/sdl3" >/dev/null
    cmake -S vendor/src/sdl3-ttf -B "$play/build/sdl3-ttf" -DCMAKE_BUILD_TYPE=Release \
        -DCMAKE_INSTALL_PREFIX="$deps" -DCMAKE_INSTALL_LIBDIR=lib -DCMAKE_PREFIX_PATH="$deps" \
        -DBUILD_SHARED_LIBS=OFF -DSDLTTF_VENDORED=OFF -DSDLTTF_HARFBUZZ=OFF \
        -DSDLTTF_PLUTOSVG=OFF -DSDLTTF_SAMPLES=OFF >/dev/null
    cmake --build "$play/build/sdl3-ttf" --parallel >/dev/null
    cmake --install "$play/build/sdl3-ttf" >/dev/null
    # The same for FreeType: it is a private requirement as installed.
    sed -i -e 's/^Requires: \(.*\)/Requires: \1, freetype2/' -e '/^Requires.private:/d' \
        "$deps/lib/pkgconfig/sdl3-ttf.pc"
    echo "$stamp" >"$deps/stamp"
}

check_binary() { # file
    local lib worst
    for lib in $(readelf -d "$1" | sed -n 's/.*(NEEDED).*\[\(.*\)\]/\1/p'); do
        case " $ALLOWED_LIBS " in
            *" $lib "*) ;;
            *) echo "$1 needs $lib, which is not among the run-time libraries" >&2; exit 1 ;;
        esac
    done
    worst=$(objdump -T "$1" | grep -o 'GLIBC_[0-9.]*' | sed 's/GLIBC_//' | sort -V | tail -1)
    if [ "$(printf '%s\n%s\n' "$worst" "$GLIBC_MAX" | sort -V | tail -1)" != "$GLIBC_MAX" ]; then
        echo "$1 needs glibc $worst, newer than $GLIBC_MAX" >&2
        exit 1
    fi
    echo "$1: glibc $worst, $(readelf -d "$1" | grep -c NEEDED) shared libraries"
}

inside() {
    play=$root/target/play
    deps=$play/deps
    cd "$root"
    packages
    mkdir -p "$play/bin"
    tools/fetch_vendor.sh
    export CARGO_HOME=$play/cargo CARGO_TARGET_DIR=$play/target
    rustup toolchain install --no-self-update >/dev/null
    # A file git does not track in an embedded folder would ship.
    cargo xtask embedded
    static_libs
    # rustc keeps source paths in panic locations; the last match wins.
    CARGO_ENCODED_RUSTFLAGS=$(printf '%s\037%s' \
        "--remap-path-prefix=$root=/podstage" \
        "--remap-path-prefix=$CARGO_HOME=/cargo")
    export CARGO_ENCODED_RUSTFLAGS
    export PKG_CONFIG_LIBDIR=$deps/lib/pkgconfig:/usr/lib/x86_64-linux-gnu/pkgconfig:/usr/share/pkgconfig
    export PKG_CONFIG_ALL_STATIC=1
    cargo build --release --locked --config profile.release.strip=true \
        -p podstage-play -p podstage-remote
    for name in podstage-play podstage-remote; do
        check_binary "$CARGO_TARGET_DIR/release/$name"
        install -m755 "$CARGO_TARGET_DIR/release/$name" "$play/bin/$name"
    done
    notices
}

if [ "${1:-}" = --inside ]; then
    inside
else
    host_side "$@"
fi
