#!/bin/sh
# SPDX-FileCopyrightText: 2026 holzcloud.ch
# SPDX-License-Identifier: GPL-3.0-only
# Install Zig 0.17.1 for a build on macOS or Linux, the way docs/build-linux.md describes it by hand.
#
#   sh scripts/install-zig.sh 0.17.1
#
# The terminal engine (the libghostty-vt 1.1.0 source release, built by scripts/engine.sh) builds only with exactly the Zig
# that packaging/engine/pin.txt names, 0.17.1, so any other version is refused (exit 2). The archive is fetched from its fixed
# address on ziglang.org and its SHA-256 is compared BEFORE anything is unpacked with the one in the repository
# (packaging/engine/zig-pin.txt, a file that is reviewed and versioned with the code), not with a value that the same server
# publishes next to the archive. The compiler is unpacked into $HOME/.holzwave/zig-0.17.1, the folder scripts/env.sh looks
# in; an existing folder is never overwritten, and `zig version` must print exactly 0.17.1 before the script says it is done.
#
# Machines with a Zig build here: macOS on Apple Silicon (aarch64-macos), Linux x86_64 and Linux aarch64. Needs curl, tar
# with xz support, and sha256sum or shasum.
#
# Exit status: 0 and the last line `install-zig: ok` when Zig 0.17.1 is in place, 1 when the download, the checksum or the
# unpacked compiler is wrong, 2 for a bad argument, a machine without a build here or a missing tool.

set -eu
LC_ALL=C
export LC_ALL

fail() {
    echo "install-zig: FAILED: $*" >&2
    exit 1
}
need() {
    echo "install-zig: $*" >&2
    exit 2
}

[ "$#" -eq 1 ] || need "usage: sh scripts/install-zig.sh 0.17.1"
version=$1
[ "$version" = "0.17.1" ] || need "only Zig 0.17.1 is installed: the terminal engine of packaging/engine/pin.txt needs exactly that version, not '$version'"

case "$(uname -s)-$(uname -m)" in
    Darwin-arm64) key=aarch64-macos ;;
    Linux-x86_64) key=x86_64-linux ;;
    Linux-aarch64 | Linux-arm64) key=aarch64-linux ;;
    *) need "no Zig build is wired up for $(uname -s) $(uname -m); download Zig $version yourself from https://ziglang.org/download/" ;;
esac
for tool in curl tar; do
    command -v "$tool" >/dev/null 2>&1 || need "$tool is missing"
done
if command -v sha256sum >/dev/null 2>&1; then
    sha_of() { sha256sum "$1" | awk '{print $1}'; }
elif command -v shasum >/dev/null 2>&1; then
    sha_of() { shasum -a 256 "$1" | awk '{print $1}'; }
else
    need "neither sha256sum nor shasum is available"
fi
[ -n "${HOME:-}" ] || need "HOME is not set"

target="$HOME/.holzwave/zig-$version"
if [ -e "$target" ]; then
    have=$("$target/zig" version 2>/dev/null || true)
    [ "$have" = "$version" ] || fail "$target exists and is not Zig $version (it says '$have'); it is left alone, remove it yourself to install again"
    echo "install-zig: $target holds Zig $version already and is left alone"
    echo "install-zig: ok"
    exit 0
fi

work=$(mktemp -d "${TMPDIR:-/tmp}/holzwave-zig.XXXXXX") || need "no scratch directory"
trap 'rm -rf "$work"' EXIT
trap 'exit 1' HUP INT TERM

here=$(CDPATH='' cd "$(dirname "$0")" && pwd) || need "cannot find the folder of this script"
zig_pin="$here/../packaging/engine/zig-pin.txt"
[ -f "$zig_pin" ] || need "$zig_pin is missing"
sha=$(sed -n "s/^$key=//p" "$zig_pin")
case "$sha" in
    *[!0-9a-f]* | "") fail "$zig_pin has no plain checksum for $key: '$sha'" ;;
esac
[ "${#sha}" -eq 64 ] || fail "$zig_pin has a checksum of the wrong length for $key: '$sha'"
url="https://ziglang.org/download/$version/zig-$key-$version.tar.xz"

echo "install-zig: downloading $url"
curl --proto '=https' --tlsv1.2 -fsSL -o "$work/zig.tar.xz" "$url" || fail "the download failed"
have_sha=$(sha_of "$work/zig.tar.xz")
[ "$have_sha" = "$sha" ] || fail "the SHA-256 of the download is $have_sha, packaging/engine/zig-pin.txt says $sha; nothing was unpacked"
echo "install-zig: the SHA-256 matches packaging/engine/zig-pin.txt"

mkdir "$work/unpacked" || fail "no scratch directory"
tar -xJf "$work/zig.tar.xz" -C "$work/unpacked" --strip-components=1 || fail "unpacking failed"
got=$("$work/unpacked/zig" version 2>/dev/null || true)
[ "$got" = "$version" ] || fail "the unpacked compiler says '$got', not $version; nothing was installed"

mkdir -p "$HOME/.holzwave" || fail "cannot create $HOME/.holzwave"
mv "$work/unpacked" "$target" || fail "cannot move Zig to $target"
final=$("$target/zig" version 2>/dev/null || true)
[ "$final" = "$version" ] || fail "$target/zig says '$final', not $version"
echo "install-zig: Zig $version is in $target"
echo "install-zig: ok"
