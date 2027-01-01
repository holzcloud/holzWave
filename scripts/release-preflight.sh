#!/bin/sh
# SPDX-FileCopyrightText: 2026 holzcloud.ch
# SPDX-License-Identifier: GPL-3.0-only
# Check that every file of the tree that states the current version states the given one. It reads only.
#
#   sh scripts/release-preflight.sh 0.0.1
#
# The version sources: Cargo.toml, the workspace crates in Cargo.lock, app/package.json, app/package-lock.json,
# tauri.conf.json, the Android versionCode (derived by scripts/android-version-code.sh), the release list of the AppStream
# metainfo, the newest published entry of the short release notes (core/src/whats_new.json), the Helm chart and the
# version label default of the server image. Needs sh, awk, sed, grep and node.
#
# Exit status: 0 every source agrees, 1 a source says something else (each one is named with what it says), 2 no version
# or not a version.

set -eu
LC_ALL=C
export LC_ALL

here=$(cd "$(dirname "$0")" && pwd -P)
cd "$here/.."

refuse() {
    echo "release-preflight: $1" >&2
    exit 2
}

[ "$#" -eq 1 ] || refuse "usage: sh scripts/release-preflight.sh <version>, for example 0.0.1"
version=$1
# The character test comes first: grep looks at one line at a time, so it alone would let a second line through.
case "$version" in
    '' | *[!0-9a-z.-]*) refuse "that is not a version" ;;
esac
printf '%s\n' "$version" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+(-(alpha|beta|rc)[0-9]+)?$' || refuse "'$version' is not a version"
code=$(sh scripts/android-version-code.sh "$version") || refuse "'$version' has no Android versionCode"

failed=0
expect() { # <file and field> <value found> <value wanted>
    if [ "$2" != "$3" ]; then
        echo "release-preflight: $1 says '$2', not '$3'" >&2
        failed=1
    fi
}

expect "Cargo.toml [workspace.package] version" "$(awk '
    /^\[/ { inside = ($0 == "[workspace.package]") }
    inside && /^version[ \t]*=/ { split($0, part, "\""); print part[2]; exit }
' Cargo.toml)" "$version"

# The packages without a source line are the crates of this workspace.
crates=$(awk '
    function done_with_package() { if (name != "" && !remote) print name, number; name = ""; number = ""; remote = 0 }
    /^\[\[package\]\]/ { done_with_package(); next }
    /^name = / { split($0, part, "\""); name = part[2] }
    /^version = / { split($0, part, "\""); number = part[2] }
    /^source = / { remote = 1 }
    END { done_with_package() }
' Cargo.lock)
[ -n "$crates" ] || expect "Cargo.lock workspace crates" "none found" "$version"
while read -r crate number; do
    [ -n "$crate" ] || continue
    expect "Cargo.lock package $crate" "$number" "$version"
done <<EOF
$crates
EOF

json() { # <file> <JavaScript member access>: print that value of a JSON file
    node -p "require('./$1')$2"
}
expect "app/package.json version" "$(json app/package.json .version)" "$version"
expect "app/package-lock.json version" "$(json app/package-lock.json .version)" "$version"
expect 'app/package-lock.json packages[""].version' "$(json app/package-lock.json '.packages[""].version')" "$version"

expect "app/src-tauri/tauri.conf.json version" \
    "$(sed -n 's/^ *"version": "\(.*\)",/\1/p' app/src-tauri/tauri.conf.json | head -1)" "$version"
expect "app/src-tauri/tauri.android.conf.json versionCode" \
    "$(sed -n 's/^ *"versionCode": *\([0-9][0-9]*\).*/\1/p' app/src-tauri/tauri.android.conf.json | head -1)" "$code"

# AppStream sorts a hyphen after the release, so the metainfo writes a pre-release with a tilde: 0.0.1-beta4 is 0.0.1~beta4.
metainfo=packaging/flatpak/ch.holzcloud.holzwave.metainfo.xml
listed=$(printf '%s\n' "$version" | sed 's/-/~/')
if ! grep -Fq "<release version=\"$listed\"" "$metainfo"; then
    newest=$(sed -n 's/.*<release version="\([^"]*\)".*/\1/p' "$metainfo" | head -1)
    expect "$metainfo newest release" "$newest" "$listed"
fi

# The short notes of the What's new window: the first entry that is not a draft must be this version, so a release
# cannot go out with the notes of an older one. A file that cannot be read counts as none.
notes=$(node -p "try { const r = require('./core/src/whats_new.json').releases.find((x) => !x.draft); r ? String(r.version) : 'none' } catch (e) { 'none' }" 2>/dev/null) || notes=none
expect "core/src/whats_new.json newest published release" "$notes" "$version"

chart=packaging/helm/holzwave/Chart.yaml
expect "$chart version" "$(sed -n 's/^version: *"\{0,1\}\([^"]*\)"\{0,1\} *$/\1/p' "$chart")" "$version"
expect "$chart appVersion" "$(sed -n 's/^appVersion: *"\{0,1\}\([^"]*\)"\{0,1\} *$/\1/p' "$chart")" "$version"

expect "packaging/docker/Dockerfile ARG VERSION" "$(sed -n 's/^ARG VERSION=//p' packaging/docker/Dockerfile)" "$version"

[ "$failed" -eq 0 ] || exit 1
echo "release-preflight: $version ok"
