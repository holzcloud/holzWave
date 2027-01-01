#!/bin/sh
# SPDX-FileCopyrightText: 2026 holzcloud.ch
# SPDX-License-Identifier: GPL-3.0-only
# Inspect a built macOS app bundle for the `wsh` that ships with it.
#
#   sh scripts/bundle-check-macos.sh <path to holzWave.app> [<the wsh sidecar that was built>]
#
# The app puts the folder of its own executable on every pane's PATH when `wsh` is in that folder, so the PATH-entry
# check is: `Contents/MacOS/wsh` sits in the same folder as the executable that `CFBundleExecutable` of Info.plist
# names. Checked, any mismatch fails:
#   - `Contents/MacOS/wsh` exists, is executable, and is beside the app's own executable;
#   - `file` says it is a Mach-O 64-bit executable for arm64 (the Apple Silicon app);
#   - `codesign --verify --strict` passes on it and it is signed as `ch.holzcloud.holzwave.wsh` (`codesign -dv`,
#     `Identifier=`; an ad hoc signature is fine, there is no notarisation); the app is signed as
#     `ch.holzcloud.holzwave`, equal to `CFBundleIdentifier`, and `codesign --verify --strict --deep` passes on the
#     whole app (`sh scripts/sign-macos.sh <app>` sets the identifiers);
#   - the signatures of `wsh` and of the app are ad hoc with the hardened runtime, their flags exactly
#     `0x10002(adhoc,runtime)`; `wsh` has no entitlement and the app has exactly one,
#     `com.apple.security.automation.apple-events`, with its sentence `NSAppleEventsUsageDescription` in Info.plist;
#   - `wsh help` prints a line that starts `usage: wsh` and exits 2 (it runs, it is not a stale or foreign file);
#   - `Contents/Resources/wsh/linux-x86_64` and `linux-aarch64` exist and are static 64-bit ELF files of the right
#     machine (the builds that the app installs on a remote Linux host);
#   - `Contents/Resources/THIRD-PARTY-NOTICES.txt` and `Contents/Resources/LICENSE` exist and are byte-identical to
#     the files of the same names at the repository root (the licence notices every package carries);
#   - neither the app's executable nor `wsh` is world-writable;
#   - with the second argument (the file scripts/wsh-sidecar.sh wrote), `wsh` in the bundle is identical to it with both
#     signatures removed (the bundler and `scripts/sign-macos.sh` replace the signature of the bundled copy), apart from
#     the `__LINKEDIT` vmsize that a removed signature leaves behind (`scripts/macho-same-code.sh`), and the two
#     Linux resources are byte-identical to the files of the same folder (the package holds what was built, not a
#     stale or planted file).
#   - `Contents/Info.plist` holds a non-empty `NSLocalNetworkUsageDescription` (the text of the macOS Local Network
#     question) and the Bonjour type `_holzwave-probe._tcp` in `NSBonjourServices`; both come from
#     `app/src-tauri/Info.plist`, which the Tauri bundler merges into the bundle.
#
# Exit status: 0 and the last line `bundle-check-macos: ok`, 1 when a check failed, 2 for a bad argument or a
# missing tool.

fail() {
    echo "bundle-check-macos: FAILED: $*" >&2
    exit 1
}
need() {
    echo "bundle-check-macos: $*" >&2
    exit 2
}

# The flags of the signature of $1, compared exactly: ad hoc with the hardened runtime and nothing else.
runtime_flags() {
    flags=$(codesign -d -vvv "$1" 2>&1 | sed -n 's/^CodeDirectory .* flags=\([^ ]*\) .*/\1/p' | head -n 1)
    [ "$flags" = "0x10002(adhoc,runtime)" ] ||
        fail "$2 has the signature flags '$flags', not 0x10002(adhoc,runtime): sh scripts/sign-macos.sh <app> sets them"
    echo "bundle-check-macos: $2 has the signature flags $flags"
}

[ $# -ge 1 ] && [ $# -le 2 ] || need "usage: sh scripts/bundle-check-macos.sh <path to holzWave.app> [<built wsh sidecar>]"
app=${1%/}
built=${2:-}
[ -z "$built" ] || [ -f "$built" ] || need "not a file: $built"
[ -d "$app" ] && [ -f "$app/Contents/Info.plist" ] || need "not an app bundle: $1"
for tool in file plutil codesign; do
    command -v "$tool" >/dev/null 2>&1 || need "$tool is missing"
done

exe_name=$(plutil -extract CFBundleExecutable raw -o - "$app/Contents/Info.plist" 2>/dev/null) || fail "no CFBundleExecutable in Info.plist"
[ -n "$exe_name" ] || fail "CFBundleExecutable is empty"
macos="$app/Contents/MacOS"
exe="$macos/$exe_name"
wsh="$macos/wsh"
echo "bundle-check-macos: CFBundleExecutable $exe_name, folder $macos"
[ -f "$exe" ] && [ -x "$exe" ] || fail "the app executable $exe is missing"
[ -f "$wsh" ] || fail "no Contents/MacOS/wsh: a pane would find no wsh"
[ -x "$wsh" ] || fail "Contents/MacOS/wsh is not executable"
[ "$(dirname "$wsh")" = "$(dirname "$exe")" ] || fail "wsh is not beside the app executable"
echo "bundle-check-macos: Contents/MacOS/wsh is beside $exe_name"

wsh_type=$(file -b "$wsh")
echo "bundle-check-macos: wsh: $wsh_type"
case "$wsh_type" in
    "Mach-O 64-bit executable arm64"*) ;;
    *) fail "Contents/MacOS/wsh is not a Mach-O 64-bit arm64 executable" ;;
esac

sig=$(codesign --verify --strict --verbose=2 "$wsh" 2>&1) || fail "the signature of Contents/MacOS/wsh is not valid: $sig"
echo "bundle-check-macos: wsh signature valid"
wsh_id=$(codesign -dv "$wsh" 2>&1 | sed -n 's/^Identifier=//p' | head -n 1)
[ "$wsh_id" = "ch.holzcloud.holzwave.wsh" ] ||
    fail "wsh is signed as '$wsh_id', not ch.holzcloud.holzwave.wsh: sh scripts/sign-macos.sh <app> sets it"
echo "bundle-check-macos: wsh is signed as ch.holzcloud.holzwave.wsh"
runtime_flags "$wsh" "wsh"
granted=$(codesign -d --entitlements - --xml "$wsh" 2>/dev/null) || fail "the entitlements of Contents/MacOS/wsh cannot be read"
[ -z "$granted" ] || fail "wsh has entitlements, it must have none: $granted"
echo "bundle-check-macos: wsh has no entitlements"

out=$("$wsh" help 2>&1)
status=$?
first=$(printf '%s\n' "$out" | head -n 1)
case "$first" in
    "usage: wsh"*) ;;
    *) fail "wsh help printed '$first', not a usage line" ;;
esac
[ "$status" = 2 ] || fail "wsh help exited $status, not 2"
echo "bundle-check-macos: wsh help: $first (exit $status)"

for arch in x86_64 aarch64; do
    res="$app/Contents/Resources/wsh/linux-$arch"
    [ -f "$res" ] || fail "no Contents/Resources/wsh/linux-$arch"
    desc=$(file -b "$res")
    echo "bundle-check-macos: linux-$arch: $desc"
    case "$arch" in
        x86_64) machine="x86-64" ;;
        aarch64) machine="ARM aarch64" ;;
    esac
    case "$desc" in
        *"ELF 64-bit LSB"*"$machine"*) ;;
        *) fail "Contents/Resources/wsh/linux-$arch is not a 64-bit ELF for $machine" ;;
    esac
    case "$desc" in
        *"dynamically linked"*) fail "Contents/Resources/wsh/linux-$arch is dynamically linked" ;;
        *"statically linked"* | *"static-pie linked"*) ;;
        *) fail "Contents/Resources/wsh/linux-$arch is not statically linked" ;;
    esac
done

repo=$(cd "$(dirname "$0")/.." && pwd)
for name in THIRD-PARTY-NOTICES.txt LICENSE; do
    res="$app/Contents/Resources/$name"
    [ -f "$res" ] || fail "no Contents/Resources/$name: the app carries no $name"
    cmp -s "$res" "$repo/$name" || fail "Contents/Resources/$name is not the file of the repository ($repo/$name)"
done
echo "bundle-check-macos: Contents/Resources/THIRD-PARTY-NOTICES.txt and LICENSE are the files of the repository"

if [ -n "$built" ]; then
    # The signature of the bundled copy was replaced, so the code is compared with both signatures removed and the one
    # field that the removed signature leaves behind set aside (scripts/macho-same-code.sh says why).
    same=$(sh "$(dirname "$0")/macho-same-code.sh" "$wsh" "$built" 2>&1) ||
        fail "Contents/MacOS/wsh is not the code of the sidecar that was built ($built): $same"
    for arch in x86_64 aarch64; do
        cmp -s "$app/Contents/Resources/wsh/linux-$arch" "$(dirname "$built")/wsh-linux-$arch" ||
            fail "Contents/Resources/wsh/linux-$arch is not the file that was built"
    done
    echo "bundle-check-macos: wsh is the built code (compared without its signature) and the two Linux resources are the files that were built"
fi

for f in "$exe" "$wsh"; do
    [ -z "$(find "$f" -perm -002 2>/dev/null)" ] || fail "$f is world-writable"
done
echo "bundle-check-macos: the executables are not world-writable"

bundle_id=$(plutil -extract CFBundleIdentifier raw -o - "$app/Contents/Info.plist" 2>/dev/null) ||
    fail "no CFBundleIdentifier in Info.plist"
[ "$bundle_id" = "ch.holzcloud.holzwave" ] || fail "CFBundleIdentifier is '$bundle_id', not ch.holzcloud.holzwave"
app_id=$(codesign -dv "$app" 2>&1 | sed -n 's/^Identifier=//p' | head -n 1)
[ "$app_id" = "$bundle_id" ] ||
    fail "the app is signed as '$app_id', not $bundle_id: a build signed only by the linker carries a new identifier on every build, so macOS treats each build as a new app and the Local Network permission is lost"
echo "bundle-check-macos: the app is signed as $app_id, the same as CFBundleIdentifier"
sig=$(codesign --verify --strict --deep --verbose=2 "$app" 2>&1) || fail "the signature of the app is not valid: $sig"
echo "bundle-check-macos: the app signature is valid (strict, deep)"
runtime_flags "$app" "the app"
granted=$(codesign -d --entitlements - --xml "$app" 2>/dev/null) || fail "the entitlements of the app cannot be read"
[ -n "$granted" ] || fail "the app has no entitlements: com.apple.security.automation.apple-events is missing"
granted=$(printf '%s' "$granted" | plutil -convert json -o - -) || fail "the entitlements of the app are not a property list"
[ "$granted" = '{"com.apple.security.automation.apple-events":true}' ] ||
    fail "the entitlements of the app are $granted, not com.apple.security.automation.apple-events alone"
echo "bundle-check-macos: the app has one entitlement, com.apple.security.automation.apple-events"
events=$(plutil -extract NSAppleEventsUsageDescription raw -o - "$app/Contents/Info.plist" 2>/dev/null) ||
    fail "no NSAppleEventsUsageDescription in Info.plist: macOS would refuse to ask before one app controls another"
[ -n "$events" ] || fail "NSAppleEventsUsageDescription is empty"
echo "bundle-check-macos: Info.plist says why another app would be controlled"

usage=$(plutil -extract NSLocalNetworkUsageDescription raw -o - "$app/Contents/Info.plist" 2>/dev/null) ||
    fail "no NSLocalNetworkUsageDescription in Info.plist: macOS would ask about the local network without a reason"
[ -n "$usage" ] || fail "NSLocalNetworkUsageDescription is empty"
bonjour=$(plutil -extract NSBonjourServices json -o - "$app/Contents/Info.plist" 2>/dev/null) ||
    fail "no NSBonjourServices in Info.plist"
case "$bonjour" in
    *'"_holzwave-probe._tcp"'*) ;;
    *) fail "NSBonjourServices does not name _holzwave-probe._tcp: $bonjour" ;;
esac
echo "bundle-check-macos: Info.plist declares the local network use (usage text, Bonjour type _holzwave-probe._tcp)"
echo "bundle-check-macos: ok"
