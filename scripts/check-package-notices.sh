#!/bin/sh
# SPDX-FileCopyrightText: 2026 holzcloud.ch
# SPDX-License-Identifier: GPL-3.0-only
# Check that a built package carries the licence notices of the repository, byte for byte, without running anything
# from the package.
#
#   sh scripts/check-package-notices.sh <package> [<package> ...]
#   sh scripts/check-package-notices.sh --tree <directory>
#
# A package is a .deb, a .rpm, an .AppImage or a -setup.exe (the kind comes from the name). Each one is unpacked into a
# scratch directory and then checked like a tree: at least one file named THIRD-PARTY-NOTICES.txt exists and every file of
# that name equals THIRD-PARTY-NOTICES.txt of the repository root; at least one file named LICENSE equals LICENSE of the
# repository root (libraries bundled in an AppImage may carry other files called LICENSE, and those are not compared).
# Unpacking only reads the archive: a deb is opened with dpkg-deb -x, an rpm with rpm2cpio and cpio, an AppImage as the
# squashfs behind its ELF runtime (the offset is the end of the ELF section header table, as scripts/release-linux-container.sh
# computes it; only the files named like a notice are extracted) and the NSIS installer with 7-Zip. Nothing of a package is
# executed and no installer is run.
#
# The macOS app is checked by scripts/bundle-check-macos.sh, the same two files in the same places.
#
# Needs, per kind: dpkg-deb (deb), rpm2cpio and cpio (rpm), readelf and unsquashfs (AppImage), 7z or 7zz (installer), and
# cmp and find for all. A missing tool is a failed gate and never a silent pass.
#
# Exit status: 0 and the last line `check-package-notices: ok` when every package carries both notices unchanged, 1 when a
# check failed (the message names the package and the file), 2 for a bad argument, a file that is not there, a name
# of an unknown kind or a missing tool.

set -eu
LC_ALL=C
export LC_ALL

fail() {
    echo "check-package-notices: FAILED: $*" >&2
    failed=1
}
need() {
    echo "check-package-notices: $*" >&2
    exit 2
}

usage="usage: sh scripts/check-package-notices.sh <package.deb|.rpm|.AppImage|-setup.exe> ...  |  --tree <directory>"
[ "$#" -ge 1 ] || need "$usage"

for tool in cmp find mktemp; do
    command -v "$tool" >/dev/null 2>&1 || need "$tool is missing"
done
here=$(cd "$(dirname "$0")" && pwd -P)
root=$(dirname "$here")
for name in LICENSE THIRD-PARTY-NOTICES.txt; do
    [ -f "$root/$name" ] || need "$root/$name is missing: nothing to compare with"
done

scratch=$(mktemp -d "${TMPDIR:-/tmp}/holzwave-notices.XXXXXX") || need "no scratch directory"
trap 'rm -rf "$scratch"' EXIT HUP INT TERM
failed=0

# The check of one unpacked tree. $1 is the directory, $2 what to call it in a message.
check_tree() {
    dir=$1
    label=$2
    list="$scratch/files.list"

    find "$dir" -type f -name THIRD-PARTY-NOTICES.txt >"$list" 2>/dev/null || true
    count=0
    while IFS= read -r file; do
        count=$((count + 1))
        if ! cmp -s "$file" "$root/THIRD-PARTY-NOTICES.txt"; then
            fail "$label: ${file#"$dir"/} is not THIRD-PARTY-NOTICES.txt of the repository"
        fi
    done <"$list"
    [ "$count" -gt 0 ] || fail "$label has no THIRD-PARTY-NOTICES.txt"

    find "$dir" -type f -name LICENSE >"$list" 2>/dev/null || true
    same=0
    while IFS= read -r file; do
        if cmp -s "$file" "$root/LICENSE"; then
            same=$((same + 1))
        fi
    done <"$list"
    [ "$same" -gt 0 ] || fail "$label has no LICENSE equal to the one of the repository"
}

# The squashfs of an AppImage starts where its ELF runtime ends: the end of the section header table.
appimage_offset() {
    readelf -h "$1" | awk '
        /Start of section headers/ { s = $5 }
        /Size of section headers/ { z = $5 }
        /Number of section headers/ { n = $5 }
        END { print s + z * n }'
}

# Needs one of 7z and 7zz; prints the name of the one that exists.
seven_zip() {
    if command -v 7z >/dev/null 2>&1; then
        echo 7z
    elif command -v 7zz >/dev/null 2>&1; then
        echo 7zz
    fi
}

check_package() {
    package=$1
    case "$package" in
        *.deb) kind=deb ;;
        *.rpm) kind=rpm ;;
        *.AppImage) kind=appimage ;;
        *-setup.exe) kind=installer ;;
        *) need "not a package I know (.deb, .rpm, .AppImage, -setup.exe): $package" ;;
    esac
    [ -f "$package" ] || need "not a file: $package"
    case "$kind" in
        deb) command -v dpkg-deb >/dev/null 2>&1 || need "dpkg-deb is missing: cannot open $package (apt-get install dpkg)" ;;
        rpm)
            command -v rpm2cpio >/dev/null 2>&1 || need "rpm2cpio is missing: cannot open $package (apt-get install rpm)"
            command -v cpio >/dev/null 2>&1 || need "cpio is missing: cannot open $package"
            ;;
        appimage)
            command -v readelf >/dev/null 2>&1 || need "readelf is missing: cannot open $package (apt-get install binutils)"
            command -v unsquashfs >/dev/null 2>&1 || need "unsquashfs is missing: cannot open $package (apt-get install squashfs-tools)"
            ;;
        installer) [ -n "$(seven_zip)" ] || need "neither 7z nor 7zz is on the PATH: cannot open $package (apt-get install 7zip)" ;;
    esac

    base=$(basename "$package")
    out="$scratch/unpacked"
    rm -rf "$out"
    mkdir "$out" || need "no scratch directory"
    # An absolute path of the package, for the commands that change directory.
    case "$package" in
        /*) abs=$package ;;
        *) abs="$PWD/$package" ;;
    esac

    case "$kind" in
        deb)
            dpkg-deb -x "$abs" "$out" || {
                fail "$base: dpkg-deb could not unpack it"
                return 0
            }
            ;;
        rpm)
            # --no-absolute-filenames: the payload of a package must stay under the scratch directory.
            if ! (cd "$out" && rpm2cpio "$abs" | cpio --quiet -idm --no-absolute-filenames); then
                fail "$base: rpm2cpio and cpio could not unpack it"
                return 0
            fi
            ;;
        appimage)
            offset=$(appimage_offset "$abs")
            case "$offset" in
                "" | *[!0-9]*)
                    fail "$base: no section header table to find the squashfs by ($offset)"
                    return 0
                    ;;
            esac
            names="$scratch/names.list"
            # `unsquashfs -l` prints squashfs-root/<path> for every entry; only the files named like a notice are wanted.
            if ! unsquashfs -o "$offset" -l "$abs" 2>/dev/null |
                sed -n 's|^squashfs-root/||p' |
                awk -F/ '$NF == "THIRD-PARTY-NOTICES.txt" || $NF == "LICENSE"' >"$names"; then
                fail "$base: unsquashfs could not list it"
                return 0
            fi
            if [ ! -s "$names" ]; then
                fail "$base holds no THIRD-PARTY-NOTICES.txt and no LICENSE"
                return 0
            fi
            set --
            while IFS= read -r entry; do
                set -- "$@" "$entry"
            done <"$names"
            # -f: the destination directory exists already; the names are the paths inside the image.
            if ! unsquashfs -o "$offset" -f -d "$out/image" "$abs" "$@" >/dev/null 2>&1; then
                fail "$base: unsquashfs could not extract the notice files"
                return 0
            fi
            ;;
        installer)
            if ! "$(seven_zip)" x -y -bd "-o$out" "$abs" >/dev/null 2>&1; then
                fail "$base: 7-Zip could not unpack it"
                return 0
            fi
            ;;
    esac
    check_tree "$out" "$base"
    echo "check-package-notices: $base checked"
}

if [ "$1" = "--tree" ]; then
    [ "$#" -eq 2 ] || need "$usage"
    [ -d "$2" ] || need "not a directory: $2"
    check_tree "$2" "$2"
else
    for package in "$@"; do
        case "$package" in
            -*) need "$usage" ;;
        esac
        check_package "$package"
    done
fi

if [ "$failed" -ne 0 ]; then
    exit 1
fi
echo "check-package-notices: ok"
