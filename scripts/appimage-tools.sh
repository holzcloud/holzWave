#!/bin/sh
# SPDX-FileCopyrightText: 2027 holzcloud.ch
# SPDX-License-Identifier: GPL-3.0-only
# Download and check the tools that make the AppImage, and place them where Tauri's bundler looks for them, so that it
# downloads none of them itself.
#
#   sh scripts/appimage-tools.sh fetch ARCH DIR         download the four files of ARCH into DIR and check them
#   sh scripts/appimage-tools.sh seed ARCH DIR CACHE    check the files in DIR again and place them below CACHE
#
# ARCH is x86_64 or aarch64. CACHE is the bundler's tools folder, "${XDG_CACHE_HOME:-$HOME/.cache}/tauri". Everything about a
# file comes from packaging/appimage/pin.txt: its path below CACHE, size, SHA-256 and address. In DIR a file has the last
# part of its address as its name. `fetch` keeps a file that already matches, and gives a download its name only after the
# size and the hash agree. `seed` places all four files, replacing what is there, or none of them.
#
# Needs sha256sum or shasum, and curl to download.
#
# Exit status: 0 on success, 1 when a check or a download fails, 2 for a bad argument or a missing tool.

set -eu
LC_ALL=C
export LC_ALL

fail() {
    echo "appimage-tools: FAILED: $*" >&2
    exit 1
}
need() {
    echo "appimage-tools: $*" >&2
    exit 2
}
note() {
    echo "appimage-tools: $*" >&2
}

usage="usage: sh scripts/appimage-tools.sh fetch ARCH DIR | seed ARCH DIR CACHE (ARCH: x86_64 or aarch64)"

here=$(CDPATH='' cd "$(dirname "$0")" && pwd)
pin="$here/../packaging/appimage/pin.txt"

if command -v sha256sum >/dev/null 2>&1; then
    sha256() { sha256sum <"$1" | cut -d' ' -f1; }
elif command -v shasum >/dev/null 2>&1; then
    sha256() { shasum -a 256 <"$1" | cut -d' ' -f1; }
else
    need "sha256sum or shasum is missing"
fi

# matches FILE BYTES SHA256: a file of that size and hash.
matches() {
    [ -f "$1" ] && [ "$(wc -c <"$1" | tr -d '[:space:]')" = "$2" ] && [ "$(sha256 "$1")" = "$3" ]
}

# Sets `rows` to the four rows of the architecture, each field checked before it is used in a path or a command.
read_rows() {
    [ -r "$pin" ] || fail "cannot read $pin"
    rows=$(awk -v arch="$1" '$1 == arch' "$pin")
    count=0
    while read -r _ path bytes hash url rest; do
        [ -n "$path" ] || continue
        case "$path" in
            /* | *..* | *[!A-Za-z0-9._/-]*) fail "$pin holds '$path' where a path below the cache belongs" ;;
        esac
        case "$bytes" in
            "" | *[!0-9]*) fail "$pin holds no size for $path" ;;
        esac
        case "$hash" in
            *[!0-9a-f]*) fail "$pin holds no SHA-256 for $path" ;;
        esac
        [ "${#hash}" = 64 ] || fail "$pin holds no SHA-256 for $path"
        case "$url" in
            *[!A-Za-z0-9._:/-]* | */ | */.*) fail "$pin holds no plain address for $path" ;;
            https://*) ;;
            *) fail "$pin needs an https address for $path" ;;
        esac
        [ -z "$rest" ] || fail "$pin has more than five fields in the row of $path"
        count=$((count + 1))
    done <<ROWS
$rows
ROWS
    [ "$count" = 4 ] || fail "$pin needs four rows for $1, it has $count"
}

fetch() {
    command -v curl >/dev/null 2>&1 || need "curl is missing"
    mkdir -p "$1" || fail "cannot create $1"
    while read -r _ _ bytes hash url; do
        name=${url##*/}
        if matches "$1/$name" "$bytes" "$hash"; then
            note "$name is there and matches its pin"
            continue
        fi
        part="$1/$name.part"
        rm -f "$1/$name" "$part"
        echo "+ curl $url" >&2
        curl --proto '=https' --tlsv1.2 -fsSL --max-filesize "$bytes" -o "$part" "$url" </dev/null || {
            rm -f "$part"
            fail "cannot download $name"
        }
        matches "$part" "$bytes" "$hash" || {
            rm -f "$part"
            fail "the download of $name has another size or SHA-256 than its pin"
        }
        mv -f "$part" "$1/$name" || fail "cannot name $1/$name"
    done <<ROWS
$rows
ROWS
}

# The temporary copies of `seed`, removed when it ends early.
copies=
cache=
drop_copies() {
    for copy in $copies; do
        rm -f "$cache/$copy.seed-$$"
    done
}

seed() {
    # All four are checked before anything is created below the cache.
    while read -r _ _ bytes hash url; do
        name=${url##*/}
        matches "$1/$name" "$bytes" "$hash" || fail "$1/$name is missing or has another size or SHA-256 than its pin"
    done <<ROWS
$rows
ROWS
    cache=$2
    trap drop_copies EXIT
    # Each copy is checked too, and only when all four are good does one of them get its name.
    while read -r _ path bytes hash url; do
        name=${url##*/}
        [ ! -d "$cache/$path" ] || fail "$cache/$path is a folder"
        mkdir -p "$(dirname "$cache/$path")" || fail "cannot create the folder of $cache/$path"
        copies="$copies $path"
        cp "$1/$name" "$cache/$path.seed-$$" || fail "cannot copy $name"
        matches "$cache/$path.seed-$$" "$bytes" "$hash" || fail "the copy of $name does not match its pin"
    done <<ROWS
$rows
ROWS
    while read -r _ path _ _ _; do
        chmod 755 "$cache/$path.seed-$$" || fail "cannot set the mode of $path"
        mv -f "$cache/$path.seed-$$" "$cache/$path" || fail "cannot place $path"
    done <<ROWS
$rows
ROWS
    note "placed the four tools in $cache"
}

case "${2:-}" in
    x86_64 | aarch64) ;;
    *) need "$usage" ;;
esac
case "${1:-}:$#" in
    fetch:3)
        read_rows "$2"
        fetch "$3"
        ;;
    seed:4)
        read_rows "$2"
        seed "$3" "$4"
        ;;
    *) need "$usage" ;;
esac
