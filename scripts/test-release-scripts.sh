#!/bin/sh
# SPDX-FileCopyrightText: 2026 holzcloud.ch
# SPDX-License-Identifier: GPL-3.0-only
# Prove the release scripts on this tree: scripts/release-preflight.sh accepts the version the tree states and refuses
# every other one, and scripts/release-notes.sh fills every marker of the template, passes values through unchanged and
# stops when something is missing.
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
    printf '  ok   %s\n' "$1"
}
bad() {
    checks=$((checks + 1))
    failures=$((failures + 1))
    printf '  FAIL %s\n' "$1" >&2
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

notes="$here/release-notes.sh"
sums="$tmp/sums"
printf '%s\n' 'aaaa  first.deb' 'bbbb  second.rpm' >"$sums"

says() { # <what> <fixed text>: the last output holds that text
    if grep -Fq -- "$2" "$tmp/out"; then ok "$1"; else bad "$1: '$2' is not in the output"; fi
}
silent() { # <what>: the last command printed nothing on standard output
    if [ -s "$tmp/out" ]; then bad "$1: something was printed"; else ok "$1"; fi
}

exits 0 "the notes of $version render" sh "$notes" "$version" abc123 https://example.invalid/run "$sums" ghcr.io/example/image
if grep -Eq '@[A-Z_]+@' "$tmp/out"; then bad "a marker is left in the notes"; else ok "no marker is left in the notes"; fi
if grep -q -e '<!--' -e 'SPDX-' "$tmp/out"; then bad "a header comment is in the notes"; else ok "no header comment is in the notes"; fi
if head -1 "$tmp/out" | grep -q '^DRAFT:'; then ok "the first line is the DRAFT line"; else bad "the first line is not the DRAFT line"; fi
says "the version is filled in" "holzWave $version"
says "the commit is filled in" abc123
says "the run is filled in" https://example.invalid/run
says "the image is filled in" ghcr.io/example/image
says "the first checksum line is filled in" 'aaaa  first.deb'
says "the second checksum line is filled in" 'bbbb  second.rpm'
says "the version text is filled in" '## Not tested'

printf '%s\n' 'cc&c  a/b\c.deb \1 \n' >"$sums"
exits 0 "values with &, / and \ render" sh "$notes" "$version" 'a&b\c' 'x/y\1&z' "$sums" 'i\\m&g'
says "the commit passes unchanged" 'a&b\c'
says "the run address passes unchanged" 'x/y\1&z'
says "the image passes unchanged" 'i\\m&g'
says "a checksum line passes unchanged" 'cc&c  a/b\c.deb \1 \n'

exits 1 "no release text, no notes" sh "$notes" "$other" abc u "$sums" img
silent "a refused rendering prints nothing"
exits 1 "no checksums file, no notes" sh "$notes" "$version" abc u "$tmp/missing" img
exits 1 "a marker that is left stops the rendering" sh "$notes" "$version" abc u "$sums" '@LEFT@'
silent "notes with a marker left are not printed"
exits 2 "the renderer refuses four arguments" sh "$notes" "$version" abc u "$sums"
exits 2 "the renderer refuses six arguments" sh "$notes" "$version" abc u "$sums" img extra
exits 2 "the renderer refuses a version that is a path" sh "$notes" ../../README abc u "$sums" img

echo "release-scripts-test: $checks checks, $failures failed"
[ "$failures" -eq 0 ] || exit 1
echo "release-scripts-test: ok"
