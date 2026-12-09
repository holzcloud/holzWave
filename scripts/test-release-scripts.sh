#!/bin/sh
# SPDX-FileCopyrightText: 2026 holzcloud.ch
# SPDX-License-Identifier: GPL-3.0-only
# Prove the release scripts on this tree: scripts/release-preflight.sh accepts the version the tree states and refuses
# every other one.
#
#   sh scripts/test-release-scripts.sh
#
# Exit status: 0 everything held, 1 a check failed.

here=$(cd "$(dirname "$0")" && pwd -P)
root=$(cd "$here/.." && pwd -P)
preflight="$here/release-preflight.sh"

checks=0
failures=0
ok() {
    checks=$((checks + 1))
    echo "  ok   $1"
}
bad() {
    checks=$((checks + 1))
    failures=$((failures + 1))
    echo "  FAIL $1" >&2
}

tmp=$(mktemp -d "${TMPDIR:-/tmp}/holzwave-release-scripts.XXXXXX") || exit 1
trap 'rm -rf "$tmp"' EXIT HUP INT TERM

exits() { # <wanted status> <what> <command...>: the command ends with that status
    want=$1
    what=$2
    shift 2
    "$@" >"$tmp/out" 2>"$tmp/err"
    status=$?
    if [ "$status" -eq "$want" ]; then
        ok "$what"
    else
        bad "$what: status $status, wanted $want"
        cat "$tmp/out" "$tmp/err" >&2
    fi
}

version=$(sed -n 's/^ *"version": "\(.*\)",/\1/p' "$root/app/src-tauri/tauri.conf.json" | head -1)
[ -n "$version" ] || { echo "test-release-scripts: no version in tauri.conf.json" >&2; exit 1; }
# Another valid version: the last number of this one, raised by one.
head=${version%"${version##*[!0-9]}"}
other=$head$((${version#"$head"} + 1))

exits 0 "the preflight accepts $version" sh "$preflight" "$version"
if [ "$(tail -1 "$tmp/out")" = "release-preflight: $version ok" ]; then
    ok "the preflight ends with its ok line"
else
    bad "the last line is '$(tail -1 "$tmp/out")'"
fi
exits 1 "the preflight refuses $other, which the tree does not state" sh "$preflight" "$other"
if grep -q "app/src-tauri/tauri.conf.json version says '$version'" "$tmp/err"; then
    ok "a refusal names the file and the value found"
else
    bad "the refusal does not name tauri.conf.json and $version"
fi
exits 2 "the preflight refuses x.y" sh "$preflight" x.y
exits 2 "the preflight refuses no argument" sh "$preflight"
exits 2 "the preflight refuses a version with a second line" sh "$preflight" "$version
x"

echo "release-scripts-test: $checks checks, $failures failed"
[ "$failures" -eq 0 ] || exit 1
echo "release-scripts-test: ok"
