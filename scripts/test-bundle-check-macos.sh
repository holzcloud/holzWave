#!/bin/sh
# SPDX-FileCopyrightText: 2026 holzcloud.ch
# SPDX-License-Identifier: GPL-3.0-only
# Run scripts/bundle-check-macos.sh on a built app in both directions of its sidecar comparison and of its signature:
#
#   sh scripts/test-bundle-check-macos.sh [<path to holzWave.app> [<the wsh sidecar that was built>]]
#
# The defaults are the bundle of a local build, target/release/bundle/macos/holzWave.app, and the sidecar that
# scripts/wsh-sidecar.sh wrote, app/src-tauri/binaries/wsh-aarch64-apple-darwin (with wsh-linux-x86_64 and
# wsh-linux-aarch64 beside it). The app is only read: the check runs on it as it is, with a copy of the built sidecar,
# and must pass; then it runs with a copy of the sidecar whose code (one byte of its `__text` section) was changed, and
# must fail with the words of the code comparison. Then copies of the app are signed again in ways the check must refuse:
# the app without the hardened runtime, `wsh` without it, the app with a further entitlement, and `wsh` with one. Nothing
# is built and nothing in the bundle is written.
#
# Exit status: 0 and the last line `test-bundle-check-macos: ok`, 1 when a direction did not hold, 2 for a bad argument
# or a missing tool or file.

fail() {
    echo "test-bundle-check-macos: FAILED: $*" >&2
    exit 1
}
need() {
    echo "test-bundle-check-macos: $*" >&2
    exit 2
}

[ $# -le 2 ] || need "usage: sh scripts/test-bundle-check-macos.sh [<path to holzWave.app> [<built wsh sidecar>]]"
repo=$(cd "$(dirname "$0")/.." && pwd)
app=${1:-$repo/target/release/bundle/macos/holzWave.app}
built=${2:-$repo/app/src-tauri/binaries/wsh-aarch64-apple-darwin}
[ -d "$app" ] || need "not an app bundle: $app"
[ -f "$built" ] || need "not a file: $built"
for arch in x86_64 aarch64; do
    [ -f "$(dirname "$built")/wsh-linux-$arch" ] || need "no wsh-linux-$arch beside $built"
done
for tool in otool od dd mktemp codesign; do
    command -v "$tool" >/dev/null 2>&1 || need "$tool is missing"
done

tmp=$(mktemp -d) || need "mktemp failed"
trap 'rm -rf "$tmp"' EXIT
mkdir "$tmp/same" "$tmp/changed" || need "mkdir failed"
for dir in same changed; do
    cp "$built" "$tmp/$dir/wsh" || need "could not copy $built"
    for arch in x86_64 aarch64; do
        cp "$(dirname "$built")/wsh-linux-$arch" "$tmp/$dir/wsh-linux-$arch" || need "could not copy wsh-linux-$arch"
    done
done

# One byte of the code: the 17th byte of the `__text` section, set to a value it does not have.
text=$(otool -l "$tmp/changed/wsh" | awk '/sectname __text$/ { found = 1 } found && $1 == "offset" { print $2; exit }')
[ -n "$text" ] || need "no __text section in $built"
at=$((text + 16))
was=$(od -An -t u1 -j "$at" -N 1 "$tmp/changed/wsh" | tr -d ' \n')
if [ "$was" = 1 ]; then byte='\002'; else byte='\001'; fi
printf '%b' "$byte" | dd of="$tmp/changed/wsh" bs=1 seek="$at" count=1 conv=notrunc 2>/dev/null || need "could not change the copy"
cmp -s "$built" "$tmp/changed/wsh" && need "the copy was not changed"

out=$(sh "$repo/scripts/bundle-check-macos.sh" "$app" "$tmp/same/wsh" 2>&1)
status=$?
[ "$status" = 0 ] || fail "the check of the bundle with the built sidecar exited $status: $out"
case "$out" in
    *"wsh is the built code"*"bundle-check-macos: ok") ;;
    *) fail "the check passed without comparing the code: $out" ;;
esac
echo "test-bundle-check-macos: the bundle and the built sidecar pass"

out=$(sh "$repo/scripts/bundle-check-macos.sh" "$app" "$tmp/changed/wsh" 2>&1)
status=$?
[ "$status" = 1 ] || fail "the check with a changed sidecar exited $status, not 1: $out"
case "$out" in
    *"Contents/MacOS/wsh is not the code of the sidecar that was built"*"the code differs"*) ;;
    *) fail "the check with a changed sidecar failed for another reason: $out" ;;
esac
echo "test-bundle-check-macos: a sidecar with one changed byte of code fails"

entitlements="$repo/app/src-tauri/Entitlements.plist"
[ -f "$entitlements" ] || need "not a file: $entitlements"
more="$tmp/more.plist"
cp "$entitlements" "$more" && plutil -insert 'com\.apple\.security\.cs\.allow-jit' -bool true "$more" ||
    need "could not write the further entitlement"

# sign <file or app> <identifier> [further arguments of codesign]: ad hoc, over the signature of a copy.
sign() {
    target=$1
    identifier=$2
    shift 2
    codesign --force --sign - --identifier "$identifier" "$@" "$target" >/dev/null 2>&1 || need "could not sign $target"
}

# refused <name> <words of the failure>: the check of the copy $tmp/<name> must fail with these words.
refused() {
    out=$(sh "$repo/scripts/bundle-check-macos.sh" "$tmp/$1/holzWave.app" 2>&1)
    status=$?
    [ "$status" = 1 ] || fail "the check of the copy '$1' exited $status, not 1: $out"
    case "$out" in
        *"FAILED: $2"*) ;;
        *) fail "the check of the copy '$1' failed for another reason: $out" ;;
    esac
    echo "test-bundle-check-macos: $3 fails"
}

for name in app-plain wsh-plain app-more wsh-more; do
    mkdir "$tmp/$name" && cp -R "$app" "$tmp/$name/holzWave.app" || need "could not copy $app"
done

copy="$tmp/app-plain/holzWave.app"
sign "$copy" ch.holzcloud.holzwave --entitlements "$entitlements"
refused app-plain "the app has the signature flags '0x2(adhoc)'" "an app without the hardened runtime"

copy="$tmp/wsh-plain/holzWave.app"
sign "$copy/Contents/MacOS/wsh" ch.holzcloud.holzwave.wsh
sign "$copy" ch.holzcloud.holzwave --options runtime --entitlements "$entitlements"
refused wsh-plain "wsh has the signature flags '0x2(adhoc)'" "a wsh without the hardened runtime"

copy="$tmp/app-more/holzWave.app"
sign "$copy" ch.holzcloud.holzwave --options runtime --entitlements "$more"
refused app-more "the entitlements of the app are " "an app with a further entitlement"

copy="$tmp/wsh-more/holzWave.app"
sign "$copy/Contents/MacOS/wsh" ch.holzcloud.holzwave.wsh --options runtime --entitlements "$entitlements"
sign "$copy" ch.holzcloud.holzwave --options runtime --entitlements "$entitlements"
refused wsh-more "wsh has entitlements" "a wsh with an entitlement"
echo "test-bundle-check-macos: ok"
