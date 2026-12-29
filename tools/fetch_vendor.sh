#!/bin/sh
# Fetches the pinned sources of vendor/pins.toml into vendor/src/<name> and
# applies vendor/patches/<name>/NNNN-*.patch in name order.
#
# Each tree is a git repository with one commit per patch, so `git diff` in it
# is the next patch of the series. Its stamp .podstage-applied holds the hashes
# of the pin and of every patch, and the head commit.
#
# A tree with a matching stamp is left as it is. A stale one is removed and
# fetched again, unless it has local changes (edits, new files, commits):
# then the fetch fails and names it, export them and remove the folder.
# --verify fails on a stale or changed tree; without it an edit that no patch
# holds would pass here and be missing from every fresh fetch.
#
# PODSTAGE_VENDOR_CACHE, when set, names a folder that keeps what was
# downloaded under its pinned sha256: a .crate file as it is, a git pin as a
# shallow bare repository <sha256>.git. Runs may share it.
set -eu

usage() {
    cat <<'USAGE'
usage: tools/fetch_vendor.sh [--only NAME]... [--image] [--verify] [--test NAME]

  (no option)    every pin
  --only NAME    this pin; repeatable
  --image        the pins the session image builds
  --verify       check the stamps of the selected pins, no network
  --test NAME    fetch NAME and every .crate pin, then run the tests the
                 patches of NAME add; fails when one of them did not run
USAGE
}

die() {
    echo "fetch_vendor: $*" >&2
    exit 1
}

root=$(cd "$(dirname "$0")/.." && pwd)
pins=$root/vendor/pins.toml
src=$root/vendor/src
tab=$(printf '\t')

# The host's git settings must not change what is archived or applied.
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1

only=""
image=0
verify=0
test_name=""
while [ "$#" -gt 0 ]; do
    case "$1" in
        --only) [ "$#" -ge 2 ] || die "--only needs a name"; only="$only $2"; shift ;;
        --test) [ "$#" -ge 2 ] || die "--test needs a name"; test_name=$2; only="$only $2"; shift ;;
        --image) image=1 ;;
        --verify) verify=1 ;;
        --help | -h) usage; exit 0 ;;
        *) usage >&2; exit 2 ;;
    esac
    shift
done
[ "$verify" = 0 ] || [ -z "$test_name" ] || die "--verify and --test exclude each other"
[ -f "$pins" ] || die "no $pins"

# One line per pin: name url rev commit sha256 image, tab separated. Only
# the subset of TOML the file uses; anything else is an error, so a typo
# never drops a pin silently.
table=$(awk -v tab="$tab" '
    function flush() {
        if (!open) return
        if (name == "" || url == "" || rev == "" || commit == "" || sha == "") {
            print "incomplete pin " name > "/dev/stderr"; bad = 1
        }
        print name tab url tab rev tab commit tab sha tab img
        open = 0
    }
    /^[ \t]*(#.*)?$/ { next }
    /^\[\[pin\]\]$/ { flush(); open = 1; name = url = rev = commit = sha = ""; img = "false"; next }
    open && /^(name|url|rev|commit|sha256) = "[^"]*"$/ {
        key = $1; value = $0; sub(/^[^"]*"/, "", value); sub(/"$/, "", value)
        if (key == "name") name = value
        else if (key == "url") url = value
        else if (key == "rev") rev = value
        else if (key == "commit") commit = value
        else sha = value
        next
    }
    open && /^image = (true|false)$/ { img = $3; next }
    { print "cannot read line " NR ": " $0 > "/dev/stderr"; bad = 1 }
    END { flush(); exit bad }
' "$pins") || die "$pins is not readable"
[ -n "$table" ] || die "$pins holds no pin"

for name in $only; do
    printf '%s\n' "$table" | cut -f1 | grep -qxF -- "$name" || die "no pin named $name"
done

selected() {
    if [ -z "$only" ] && [ "$image" = 0 ]; then
        return 0
    fi
    [ "$image" = 1 ] && [ "$2" = true ] && return 0
    case " $only " in *" $1 "*) return 0 ;; esac
    return 1
}

patches() {
    for p in "$root/vendor/patches/$1"/[0-9]*.patch; do
        if [ -f "$p" ]; then
            printf '%s\n' "$p"
        fi
    done
}

stamp() { # name url rev commit sha256
    printf 'pin %s\n' "$(printf '%s\n' "$@" | sha256sum | cut -d' ' -f1)"
    patches "$1" | while IFS= read -r p; do
        printf 'patch %s %s\n' "${p##*/}" "$(sha256sum <"$p" | cut -d' ' -f1)"
    done
}

stamped() {
    [ -f "$src/$1/.podstage-applied" ] &&
        [ "$(sed '/^head /d' "$src/$1/.podstage-applied")" = "$(stamp "$@")" ]
}

# True only for a tree exactly as its fetch left it. Without its own .git, git
# would answer for the outer repository, so such a tree counts as changed.
pristine() {
    [ -d "$src/$1/.git" ] && [ -f "$src/$1/.podstage-applied" ] || return 1
    head=$(git -C "$src/$1" rev-parse HEAD) || return 1
    [ "head $head" = "$(grep '^head ' "$src/$1/.podstage-applied")" ] || return 1
    status=$(git -C "$src/$1" status --porcelain --untracked-files=all) || return 1
    [ -z "$status" ]
}

commit() { # dir message
    git -C "$1" -c user.name=vendor -c user.email=vendor@localhost commit -q --allow-empty -m "$2"
}

checksum() {
    sha256sum <"$1" | cut -d' ' -f1
}

# Moves $part to the cache entry $1. A repository another run stored first
# stays: mv does not replace a folder with content.
publish() { # entry name
    mv -T -f "$part" "$1" 2>/dev/null && return 0
    rm -rf --one-file-system -- "${part:?}"
    [ -e "$1" ] || echo "fetch_vendor: $2: cannot write the cache" >&2
}

# Leaves the pin's .crate file at $work/$1.crate, its sha256 checked: from the
# cache, else downloaded and put there.
crate_file() { # name url rev commit sha256
    file=$work/$1.crate
    entry=${cache:+$cache/$5}
    if [ -n "$entry" ] && [ -f "$entry" ]; then
        # The copy is checked, so another run cannot change what is used. A
        # failed copy says nothing about the entry.
        if ! cp "$entry" "$file"; then
            echo "fetch_vendor: $1: cannot read the cache" >&2
        elif [ "$(checksum "$file")" = "$5" ]; then
            echo "fetch_vendor: $1 from the cache"
            return
        else
            echo "fetch_vendor: $1: the cache entry $5 is corrupt, fetching again" >&2
            rm -f "$entry"
        fi
        rm -f "$file"
    fi
    curl --fail --silent --show-error --location --user-agent fetch_vendor \
        --output "$file" "$2" || die "$1: cannot download $2"
    got=$(checksum "$file")
    [ "$got" = "$5" ] || die "$1: sha256 is $got, pinned $5"
    [ -n "$entry" ] || return 0
    # Renamed into place: another run never reads a partial entry.
    if part=$(mktemp "$cache/.part.XXXXXX") && cp "$file" "$part"; then
        publish "$entry" "$1"
    else
        echo "fetch_vendor: $1: cannot write the cache" >&2
    fi
}

# Makes $1 a repository with commit $4, fetched as $3 from $2, checked out,
# and checks its archive against sha256 $5. git hashes every object it
# receives, so a cached repository cannot pass with other content.
checkout_pin() { # dir url ref commit sha256 name
    git init -q "$1" || { why="cannot make a repository"; return 1; }
    git -C "$1" fetch -q --depth 1 "$2" "$3" || { why="cannot fetch $3 from $2"; return 1; }
    got=$(git -C "$1" rev-parse 'FETCH_HEAD^{commit}') || { why="$3 is no commit"; return 1; }
    [ "$got" = "$4" ] || { why="$3 is commit $got, pinned $4"; return 1; }
    git -C "$1" -c advice.detachedHead=false checkout -q "$4" || { why="cannot check out $4"; return 1; }
    git -C "$1" -c tar.umask=0002 archive --format=tar --output="$work/$6.tar" HEAD ||
        { why="cannot archive $4"; return 1; }
    got=$(checksum "$work/$6.tar")
    [ "$got" = "$5" ] || { why="sha256 is $got, pinned $5"; return 1; }
}

# Leaves the pin's commit checked out in $dir: from the cache, else from its
# url and put there.
git_tree() { # name url rev commit sha256
    entry=${cache:+$cache/$5.git}
    if [ -n "$entry" ] && [ -d "$entry" ]; then
        if checkout_pin "$dir" "$entry" refs/heads/pin "$4" "$5" "$1"; then
            echo "fetch_vendor: $1 from the cache"
            return
        fi
        rm -rf --one-file-system -- "${dir:?}"
        mkdir "$dir"
        # A sound entry stays: the failure is this run's (a full disk).
        if git -C "$entry" fsck --full >/dev/null 2>&1 &&
            [ "$(git -C "$entry" rev-parse -q --verify refs/heads/pin)" = "$4" ]; then
            echo "fetch_vendor: $1: cannot use the cache: $why" >&2
        else
            echo "fetch_vendor: $1: the cache entry $5.git is corrupt, fetching again" >&2
            rm -rf --one-file-system -- "${entry:?}"
        fi
    fi
    checkout_pin "$dir" "$2" "$3" "$4" "$5" "$1" || die "$1: $why"
    [ -n "$entry" ] && [ ! -d "$entry" ] || return 0
    if part=$(mktemp -d "$cache/.part.XXXXXX") && git init -q --bare "$part" &&
        git -C "$part" fetch -q --depth 1 "$dir" HEAD:refs/heads/pin; then
        publish "$entry" "$1"
    else
        echo "fetch_vendor: $1: cannot write the cache" >&2
    fi
}

# A .crate url is a registry package: sha256 is the file's checksum (the one
# Cargo.lock records), commit the one the package names. Any other url is a
# git repository: rev is fetched, must be commit, and sha256 is the checksum
# of `git archive` of it. A git tree keeps the upstream commit as its base:
# builds take their version string from it (FFmpeg, SDL3, dav1d).
fetch() { # name url rev commit sha256
    dir=$work/$1
    mkdir "$dir"
    case "$2" in
        *.crate)
            crate_file "$@"
            # -m: the package's own file times are older than any output, so
            # cargo would take a stale one for fresh, silently.
            tar -xzmf "$work/$1.crate" --strip-components=1 -C "$dir"
            grep -q "\"sha1\": *\"$4\"" "$dir/.cargo_vcs_info.json" ||
                die "$1: the package is not commit $4"
            git -C "$dir" init -q
            git -C "$dir" add -A -f
            commit "$dir" "$1 $3"
            ;;
        *) git_tree "$@" ;;
    esac
    # Each tree is a repository of its own: without one, `git apply` takes the
    # paths relative to the outer repository and skips every hunk, exit 0.
    patches "$1" >"$work/$1.patches"
    while IFS= read -r p; do
        git -C "$dir" apply --index --whitespace=nowarn "$p" || die "$1: ${p##*/} does not apply"
        commit "$dir" "${p##*/}"
    done <"$work/$1.patches"
    mkdir -p "$dir/.git/info"
    echo .podstage-applied >>"$dir/.git/info/exclude"
    head=$(git -C "$dir" rev-parse HEAD)
    {
        stamp "$@"
        echo "head $head"
    } >"$dir/.podstage-applied"
    mv "$dir" "$src/$1"
    echo "fetch_vendor: $1 $3"
}

work=""
if [ "$verify" = 0 ]; then
    mkdir -p "$src"
    work=$(mktemp -d "$src/.fetch.XXXXXX")
    trap 'rm -rf "$work"' EXIT
    trap 'exit 1' INT TERM
fi

# Without a writable cache every pin is downloaded.
cache=""
if [ "$verify" = 0 ] && [ -n "${PODSTAGE_VENDOR_CACHE:-}" ]; then
    if mkdir -p "$PODSTAGE_VENDOR_CACHE"; then
        cache=$PODSTAGE_VENDOR_CACHE
        # What a killed run left; a younger one may be another run's.
        find "$cache" -mindepth 1 -maxdepth 1 -ignore_readdir_race -name '.part.*' -mmin +60 \
            -exec rm -rf --one-file-system -- {} +
    else
        echo "fetch_vendor: cannot use the cache $PODSTAGE_VENDOR_CACHE" >&2
    fi
fi

failed=0
refuse() { # name reason
    echo "fetch_vendor: $1: vendor/src/$1 $2" >&2
    failed=1
}
while IFS="$tab" read -r name url rev commit sha img; do
    if ! selected "$name" "$img"; then
        # --test builds NAME against every vendored package (see below); a
        # tree not fetched yet would let it build against the unpatched
        # registry package, silently.
        [ -n "$test_name" ] || continue
        case "$url" in
            *.crate) ;;
            *) continue ;;
        esac
    fi
    matches=0
    stamped "$name" "$url" "$rev" "$commit" "$sha" && matches=1
    if [ "$verify" = 1 ]; then
        if [ "$matches" = 0 ]; then
            refuse "$name" "does not match its pin and patches, run tools/fetch_vendor.sh"
        elif ! pristine "$name"; then
            refuse "$name" "has local changes that no patch holds"
        fi
    elif [ "$matches" = 0 ]; then
        if [ -e "$src/$name" ] && ! pristine "$name"; then
            refuse "$name" "is stale and has local changes: export them as a patch, then remove the folder"
            continue
        fi
        # A tree that no longer matches must not survive a failed fetch.
        rm -rf "${src:?}/$name"
        fetch "$name" "$url" "$rev" "$commit" "$sha" </dev/null
    fi
done <<PINS
$table
PINS
[ "$failed" = 0 ] || exit 1
[ -n "$test_name" ] || exit 0

# The test functions on added lines, each after the file it is in: an added
# test attribute, then the next added `fn`.
found=$(patches "$test_name" | while IFS= read -r p; do
    awk -v tab="$tab" '
        /^\+\+\+ b\// { file = substr($0, 7); next }
        /^\+[ \t]*#\[(tokio::)?test[](]/ { want = 1; next }
        want && /^\+.*fn [A-Za-z0-9_]+/ {
            sub(/^.*fn /, ""); sub(/[^A-Za-z0-9_].*$/, ""); print file tab $0; want = 0
        }
    ' "$p"
done)
names=$(printf '%s\n' "$found" | cut -f2)
if [ -z "$found" ]; then
    echo "fetch_vendor: no tests added by the patches of $test_name"
    exit 0
fi

# Outside the workspace the crate resolves its dependencies itself: point it
# at the other vendored packages so it builds against their patches.
set --
while IFS="$tab" read -r name url _; do
    case "$url" in
        *.crate) ;;
        *) continue ;;
    esac
    if [ "$name" != "$test_name" ]; then
        set -- "$@" --config "patch.crates-io.$name.path=\"$src/$name\""
    fi
done <<PINS
$table
PINS

# cargo rewrites the tree's lock file, which would count as a local change.
lock=$src/$test_name/Cargo.lock
if [ -f "$lock" ]; then
    cp "$lock" "$work/Cargo.lock"
    trap 'cp "$work/Cargo.lock" "$lock"; rm -rf "$work"' EXIT
else
    trap 'rm -f "$lock"; rm -rf "$work"' EXIT
fi

# The package of each file a test was added to: a patch may add tests to
# another package of the tree's workspace (the stream library's web
# panel), and only the root package runs without -p.
package_of() {
    dir=$(dirname "$1")
    while :; do
        manifest=$src/$test_name/$dir/Cargo.toml
        if [ -f "$manifest" ] && grep -q '^\[package\]' "$manifest"; then
            awk -F'"' '/^\[package\]/ { p = 1; next } /^\[/ { p = 0 } p && /^name *=/ { print $2; exit }' "$manifest"
            return
        fi
        [ "$dir" != . ] || die "$test_name: $1 is in no package"
        dir=$(dirname "$dir")
    done
}
for package in $(printf '%s\n' "$found" | cut -f1 | while IFS= read -r file; do package_of "$file"; done | sort -u); do
    set -- -p "$package" "$@"
done

export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$root/target}/vendor"
# The filters are substrings, and a filter that matches nothing passes with
# "running 0 tests": a test a rebased patch renamed, put behind a feature
# or lost would pass unseen. Each name must report "ok".
{
    # shellcheck disable=SC2086 # one filter per name
    if cargo test --manifest-path "$src/$test_name/Cargo.toml" --no-default-features "$@" -- $names; then
        echo 0 >"$work/status"
    else
        echo "$?" >"$work/status"
    fi
} 2>&1 | tee "$work/test.out"
status=$(cat "$work/status")
[ "$status" = 0 ] || exit "$status"
missing=""
for name in $names; do
    grep -Eq "^test (.*::)?$name \.\.\. ok\$" "$work/test.out" || missing="$missing $name"
done
[ -z "$missing" ] || die "$test_name: these tests of its patches did not run:$missing"
echo "fetch_vendor: $test_name: $(printf '%s\n' "$names" | wc -l) tests of its patches passed"
