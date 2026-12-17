#!/bin/sh
# SPDX-FileCopyrightText: 2026 holzcloud.ch
# SPDX-License-Identifier: GPL-3.0-only
# Fetch, check and build the terminal engine (libghostty-vt) that holzWave links, from the official source release.
#
#   sh scripts/engine.sh fetch                 download the two archives and their signatures, and check them
#   sh scripts/engine.sh build [rust-triple]   build the static library for this machine, or for a target
#   sh scripts/engine.sh path [rust-triple]    print the folder of a finished build, exit 1 when there is none
#
# Everything about the release comes from packaging/engine/pin.txt: the version, the two archives with their sizes and
# SHA-256 values, the Zig version and the optimize mode. Nothing can override the optimize mode. tools/engine-verify
# checks each archive against the pin and the upstream minisign signature before anything unpacks it. An archive with a
# link, a special file or a name that leads outside is refused as well. The Zig build reads its dependencies from the
# checked archive with an empty cache.
#
# `build` writes include/, lib/ and the stamp file holzwave-engine.txt into .engine/<version>-<optimize>/<name>, where
# <name> is `native` without an argument and the Rust triple with one. Shared libraries are removed, so only the static
# library can be linked. When the stamp of a finished build matches the pin, `build` does nothing. The last line of
# `build` and `path` on standard output is that folder; all messages go to standard error.
#
# Targets: aarch64-apple-darwin, x86_64-apple-darwin, x86_64-unknown-linux-gnu, aarch64-unknown-linux-gnu,
# x86_64-pc-windows-gnu, x86_64-pc-windows-msvc, aarch64-pc-windows-msvc. The two MSVC targets need a Windows host.
#
# Environment:
#   HOLZWAVE_ENGINE_DOWNLOADS  the folder of the archives (default .engine/downloads/<version>)
#   HOLZWAVE_ENGINE_ROOT       the folder of the finished builds (default .engine)
#   HOLZWAVE_ENGINE_OFFLINE=1  download nothing; the files must be in the downloads folder, which is only read
#
# Needs Zig (exactly the pinned version), cargo, tar, and curl to download.
#
# Exit status: 0 on success, 1 when a check, a download or the build fails, 2 for a bad argument, an unknown target or a
# missing tool.

set -eu
LC_ALL=C
export LC_ALL

fail() {
    echo "engine: FAILED: $*" >&2
    exit 1
}
need() {
    echo "engine: $*" >&2
    exit 2
}
note() {
    echo "engine: $*" >&2
}

targets="aarch64-apple-darwin, x86_64-apple-darwin, x86_64-unknown-linux-gnu, aarch64-unknown-linux-gnu, \
x86_64-pc-windows-gnu, x86_64-pc-windows-msvc, aarch64-pc-windows-msvc"
usage="usage: sh scripts/engine.sh fetch | build [rust-triple] | path [rust-triple]"

here=$(CDPATH='' cd "$(dirname "$0")" && pwd)
repo=$(CDPATH='' cd "$here/.." && pwd)
# shellcheck source=/dev/null
. "$here/env.sh"
pin="$repo/packaging/engine/pin.txt"

# The one value of a key in the pin. The characters are limited, so a value can be used in a path or an address.
pin_value() {
    value=$(sed -n "s/^$1=//p" "$pin") || fail "cannot read $pin"
    case "$value" in
        "" | *[!A-Za-z0-9._:/+=-]*) fail "$pin needs exactly one plain value for $1" ;;
    esac
    printf '%s\n' "$value"
}

plain_name() {
    case "$1" in
        */* | -* | .*) fail "$pin holds '$1' where a plain file name belongs" ;;
    esac
}

absolute() {
    case "$1" in
        /*) printf '%s\n' "$1" ;;
        *) printf '%s\n' "$PWD/$1" ;;
    esac
}

read_pin() {
    version=$(pin_value version)
    optimize=$(pin_value optimize)
    zig_version=$(pin_value zig)
    base_url=$(pin_value base-url)
    source_file=$(pin_value source-file)
    source_bytes=$(pin_value source-bytes)
    source_sha=$(pin_value source-sha256)
    deps_file=$(pin_value deps-file)
    deps_bytes=$(pin_value deps-bytes)
    deps_sha=$(pin_value deps-sha256)
    for plain in "$version" "$optimize" "$source_file" "$deps_file"; do
        plain_name "$plain"
    done
    case "$base_url" in
        https://*/) ;;
        *) fail "the base-url in $pin must be an https address that ends in a slash" ;;
    esac
    downloads=$(absolute "${HOLZWAVE_ENGINE_DOWNLOADS:-$repo/.engine/downloads/$version}")
    root=$(absolute "${HOLZWAVE_ENGINE_ROOT:-$repo/.engine}")
}

native_triple() {
    case "$(uname -s)-$(uname -m)" in
        Darwin-arm64) echo aarch64-apple-darwin ;;
        Darwin-x86_64) echo x86_64-apple-darwin ;;
        Linux-x86_64) echo x86_64-unknown-linux-gnu ;;
        Linux-aarch64 | Linux-arm64) echo aarch64-unknown-linux-gnu ;;
        *) need "no native engine build for $(uname -s) $(uname -m); name a target: $targets" ;;
    esac
}

# The oldest macOS the app runs on, so that the engine is built for it too.
macos_minimum() {
    minimum=$(sed -n 's/.*"minimumSystemVersion"[[:space:]]*:[[:space:]]*"\([0-9][0-9.]*\)".*/\1/p' \
        "$repo/app/src-tauri/tauri.conf.json")
    case "$minimum" in
        "" | *[!0-9.]*) fail "app/src-tauri/tauri.conf.json needs exactly one minimumSystemVersion" ;;
    esac
    printf '%s\n' "$minimum"
}

# Sets name, triple, zig_target, library and prefix from an optional Rust triple.
select_target() {
    if [ -n "${1:-}" ]; then
        name=$1
        triple=$1
    else
        name=native
        triple=$(native_triple)
    fi
    library=libghostty-vt.a
    case "$triple" in
        aarch64-apple-darwin) zig_target="aarch64-macos.$(macos_minimum)" ;;
        x86_64-apple-darwin) zig_target="x86_64-macos.$(macos_minimum)" ;;
        x86_64-unknown-linux-gnu) zig_target=x86_64-linux-gnu ;;
        aarch64-unknown-linux-gnu) zig_target=aarch64-linux-gnu ;;
        x86_64-pc-windows-gnu) zig_target=x86_64-windows-gnu ;;
        x86_64-pc-windows-msvc) zig_target=x86_64-windows-msvc ;;
        aarch64-pc-windows-msvc) zig_target=aarch64-windows-msvc ;;
        *) need "unknown target '$triple'; the targets are: $targets" ;;
    esac
    # Zig names the static archive differently on Windows, where ghostty-vt.lib belongs to the DLL.
    case "$triple" in
        *-windows-*) library=ghostty-vt-static.lib ;;
    esac
    prefix="$root/$version-$optimize/$name"
}

stamp() {
    printf 'version=%s\noptimize=%s\nzig=%s\ntarget=%s\nsource-sha256=%s\ndeps-sha256=%s\n' \
        "$version" "$optimize" "$zig_version" "$zig_target" "$source_sha" "$deps_sha"
}

is_current() {
    [ -f "$prefix/holzwave-engine.txt" ] &&
        [ "$(cat "$prefix/holzwave-engine.txt")" = "$(stamp)" ] &&
        [ -f "$prefix/lib/$library" ] &&
        [ -f "$prefix/include/ghostty/vt.h" ]
}

# Every folder this run made only for itself is removed on every way out.
work=''
part=''
staged=''
cleanup() {
    [ -z "$work" ] || rm -rf "$work"
    [ -z "$part" ] || rm -rf "$part"
    [ -z "$staged" ] || rm -rf "$staged"
}
trap cleanup EXIT
trap 'exit 1' HUP INT TERM

# The archive $2 and its signature in the folder $1. The verifier takes the name to check from the path, so the file
# must be there under its pinned name.
verify() {
    (cd "$repo" && cargo run --quiet --locked -p holzwave-engine-verify -- "$pin" "$1/$2" "$1/$2.minisig") >&2 ||
        fail "$2 in $1 was not accepted; nothing was unpacked"
}

# Puts the archive $1 of at most $2 bytes and its signature into the downloads folder, or checks the ones there.
fetch_one() {
    if [ -f "$downloads/$1" ] && [ -f "$downloads/$1.minisig" ]; then
        verify "$downloads" "$1"
        return 0
    fi
    [ "${HOLZWAVE_ENGINE_OFFLINE:-}" != 1 ] ||
        fail "HOLZWAVE_ENGINE_OFFLINE is 1 and $downloads does not hold $1 and $1.minisig"
    command -v curl >/dev/null 2>&1 || need "curl is missing"
    mkdir -p "$downloads" || fail "cannot create $downloads"
    # A folder of its own instead of a temporary file name: the file is checked under its pinned name.
    part=$(mktemp -d "$downloads/.part.XXXXXX") || fail "no folder for the download in $downloads"
    note "downloading $base_url$1"
    curl --proto '=https' --tlsv1.2 -fsSL --max-filesize "$2" -o "$part/$1" "$base_url$1" ||
        fail "the download of $base_url$1 failed"
    curl --proto '=https' --tlsv1.2 -fsSL --max-filesize 4096 -o "$part/$1.minisig" "$base_url$1.minisig" ||
        fail "the download of $base_url$1.minisig failed"
    verify "$part" "$1"
    mv -f "$part/$1.minisig" "$downloads/$1.minisig" || fail "cannot write to $downloads"
    mv -f "$part/$1" "$downloads/$1" || fail "cannot write to $downloads"
    rmdir "$part" || fail "cannot remove $part"
    part=''
}

# Lists an archive before it is unpacked: it may hold only plain files and folders whose names stay inside the folder
# they are unpacked into. Links are refused too, because a later entry can be written through one.
check_archive() {
    listed=$(tar -tzf "$1") || fail "$1 cannot be listed; nothing was unpacked"
    [ -n "$listed" ] || fail "$1 holds no entry; nothing was unpacked"
    if printf '%s\n' "$listed" | grep -Eq '^/|(^|/)\.\.(/|$)'; then
        fail "$1 holds an entry with an absolute path or a '..' part; nothing was unpacked"
    fi
    listed=$(tar -tvzf "$1") || fail "$1 cannot be listed; nothing was unpacked"
    if printf '%s\n' "$listed" | grep -qv '^[-d]'; then
        fail "$1 holds a link or a special file; nothing was unpacked"
    fi
}

fetch() {
    command -v cargo >/dev/null 2>&1 || need "cargo is missing"
    fetch_one "$source_file" "$source_bytes"
    fetch_one "$deps_file" "$deps_bytes"
}

build() {
    if is_current; then
        printf '%s\n' "$prefix"
        return 0
    fi
    command -v tar >/dev/null 2>&1 || need "tar is missing"
    command -v zig >/dev/null 2>&1 || need "zig is missing (see scripts/install-zig.sh)"
    have=$(zig version) || have=''
    [ "$have" = "$zig_version" ] ||
        fail "the engine is built with Zig $zig_version and 'zig version' says '$have' (see scripts/install-zig.sh)"
    fetch

    mkdir -p "$repo/.engine/work" || fail "cannot create $repo/.engine/work"
    work=$(mktemp -d "$repo/.engine/work/build.XXXXXX") || fail "no work folder"
    mkdir "$work/in" "$work/source" "$work/deps" || fail "no work folder"
    # What is checked is what is unpacked: copies that nothing else writes to.
    for archive in "$source_file" "$deps_file"; do
        cp "$downloads/$archive" "$downloads/$archive.minisig" "$work/in/" || fail "cannot copy $archive"
        verify "$work/in" "$archive"
    done
    check_archive "$work/in/$source_file"
    check_archive "$work/in/$deps_file"
    tar -xzf "$work/in/$source_file" -C "$work/source" --no-same-owner || fail "unpacking $source_file failed"
    tar -xzf "$work/in/$deps_file" -C "$work/deps" --no-same-owner || fail "unpacking $deps_file failed"
    source_dir="$work/source/libghostty-vt-$version"
    [ -f "$source_dir/build.zig" ] || fail "$source_file does not hold libghostty-vt-$version/build.zig"
    packages="$work/deps/libghostty-vt-$version-deps"
    [ -d "$packages" ] || fail "$deps_file does not hold libghostty-vt-$version-deps"

    mkdir -p "$root/$version-$optimize" || fail "cannot create $root/$version-$optimize"
    staged=$(mktemp -d "$root/$version-$optimize/.staged.XXXXXX") || fail "no folder for the build"
    note "building libghostty-vt $version ($optimize) for $zig_target"
    # The source is a release archive, not a checkout. Its build asks git for a version, and without the ceiling git walks
    # up into the repository around the work folder: a release tag on its HEAD ends the build, and a tree without history
    # (a container) fails it.
    (
        cd "$source_dir" || exit 1
        unset ZIG_LOCAL_CACHE_DIR ZIG_LOCAL_PKG_DIR GIT_DIR GIT_WORK_TREE
        GIT_CEILING_DIRECTORIES="$work" ZIG_GLOBAL_CACHE_DIR="$work/zig-cache" zig build \
            -Demit-lib-vt=true -Doptimize="$optimize" -Dcpu=baseline \
            -Demit-xcframework=false -Dapp-runtime=none -Dtarget="$zig_target" \
            --system "$packages" --prefix "$staged"
    ) >&2 || fail "zig build for $triple failed"

    find "$staged" \( -name '*.dylib' -o -name '*.so' -o -name '*.so.*' -o -name '*.dll' \) -exec rm -f {} + ||
        fail "cannot remove the shared libraries"
    # On Windows the import library of the removed DLL stays behind under the name a linker looks for first.
    case "$triple" in
        *-windows-*) rm -f "$staged/lib/ghostty-vt.lib" ;;
    esac
    # The pkg-config and CMake files name the temporary folder and the removed shared library; nothing here reads them.
    rm -rf "$staged/lib/pkgconfig" "$staged/lib/cmake" "$staged/share/pkgconfig" ||
        fail "cannot remove the package files of the build"
    [ -f "$staged/lib/$library" ] || fail "the build for $triple made no lib/$library"
    [ -f "$staged/include/ghostty/vt.h" ] || fail "the build for $triple made no include/ghostty/vt.h"
    stamp >"$staged/holzwave-engine.txt" || fail "cannot write the stamp"
    chmod 755 "$staged" || fail "cannot open the folder of the build"

    rm -rf "$prefix" || fail "cannot remove the old $prefix"
    mv "$staged" "$prefix" || fail "cannot move the build to $prefix"
    staged=''
    printf '%s\n' "$prefix"
}

command=${1:-}
[ "$#" -ge 1 ] || need "$usage"
shift
case "$command" in
    fetch)
        [ "$#" -eq 0 ] || need "$usage"
        read_pin
        fetch
        note "both archives are in $downloads and match the pin"
        ;;
    build)
        [ "$#" -le 1 ] || need "$usage"
        read_pin
        select_target "${1:-}"
        build
        ;;
    path)
        [ "$#" -le 1 ] || need "$usage"
        read_pin
        select_target "${1:-}"
        is_current || fail "no current build of the engine in $prefix; run: sh scripts/engine.sh build ${1:-}"
        printf '%s\n' "$prefix"
        ;;
    # Not in the usage line: the listing step of `build` alone, to try it on any archive.
    check-archive)
        [ "$#" -eq 1 ] || need "usage: sh scripts/engine.sh check-archive <file>"
        command -v tar >/dev/null 2>&1 || need "tar is missing"
        check_archive "$(absolute "$1")"
        note "$1 holds only files and folders that stay inside"
        ;;
    *) need "$usage" ;;
esac
