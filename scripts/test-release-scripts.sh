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
if grep -q "core/src/whats_new.json newest published release says '$version'" "$tmp/err"; then
    ok "a refusal names the notes entry that is not the version"
else
    bad "the refusal does not name whats_new.json and $version"
fi
exits 2 "the preflight refuses x.y" sh "$preflight" x.y
exits 2 "the preflight refuses no argument" sh "$preflight"
exits 2 "the preflight refuses a version with a second line" sh "$preflight" "$version
x"

# A pre-release: the metainfo writes it with a tilde (AppStream sorts a hyphen after the release). A scratch copy of the
# version sources states the next version as a beta.
beta=$other-beta1
tree="$tmp/tree"
metainfo=packaging/flatpak/ch.holzcloud.holzwave.metainfo.xml
pattern=$(printf '%s\n' "$version" | sed 's/\./\\./g')
for file in Cargo.toml Cargo.lock app/package.json app/package-lock.json app/src-tauri/tauri.conf.json \
    app/src-tauri/tauri.android.conf.json core/src/whats_new.json packaging/helm/holzwave/Chart.yaml \
    packaging/docker/Dockerfile "$metainfo" scripts/release-preflight.sh scripts/android-version-code.sh; do
    mkdir -p "$tree/$(dirname "$file")"
    case $file in
        "$metainfo") sed "s/$pattern/$other~beta1/g" "$root/$file" >"$tree/$file" ;;
        scripts/*) cp "$root/$file" "$tree/$file" ;;
        *) sed "s/$pattern/$beta/g" "$root/$file" >"$tree/$file" ;;
    esac
done
code=$(sh "$here/android-version-code.sh" "$beta")
sed "s/\(\"versionCode\": *\)[0-9][0-9]*/\1$code/" "$root/app/src-tauri/tauri.android.conf.json" >"$tree/app/src-tauri/tauri.android.conf.json"
exits 0 "the preflight accepts $beta with $other~beta1 in the metainfo" sh "$tree/scripts/release-preflight.sh" "$beta"
sed "s/$other~beta1/$beta/g" "$tree/$metainfo" >"$tmp/metainfo" && cp "$tmp/metainfo" "$tree/$metainfo"
exits 1 "the preflight refuses $beta written with a hyphen in the metainfo" sh "$tree/scripts/release-preflight.sh" "$beta"
if grep -q "$metainfo newest release says '$beta', not '$other~beta1'" "$tmp/err"; then
    ok "the refusal names the form the metainfo needs"
else
    bad "the refusal does not name $other~beta1"
fi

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

# scripts/engine-advisories.sh with a fake gh: no network, canned answers. The fake answers the advisory list from
# $FAKE_GH_LIST (the tab-separated rows the script asks gh for), each compare from a line "<fix> <answer>" of
# $FAKE_GH_COMPARE, and writes every call to $FAKE_GH_LOG. FAKE_GH_FAIL=1 makes every call fail.
advisories="$here/engine-advisories.sh"
fakebin="$tmp/fakebin"
mkdir "$fakebin"
cat >"$fakebin/gh" <<'FAKE'
#!/bin/sh
printf '%s\n' "$*" >>"$FAKE_GH_LOG"
[ "${FAKE_GH_FAIL:-0}" = 1 ] && { echo "gh: fake failure" >&2; exit 1; }
for arg in "$@"; do
    case $arg in
    *security-advisories*) cat "$FAKE_GH_LIST"; exit 0 ;;
    *compare/*)
        range=${arg#*compare/}
        fix=${range%%...*}
        while read -r want answer; do
            [ "$want" = "$fix" ] && { printf '%s\n' "$answer"; exit 0; }
        done <"$FAKE_GH_COMPARE"
        echo "gh: no canned compare for $fix" >&2
        exit 1
        ;;
    esac
done
echo "gh: unexpected call: $*" >&2
exit 1
FAKE
chmod +x "$fakebin/gh"
export FAKE_GH_LIST="$tmp/gh-list" FAKE_GH_COMPARE="$tmp/gh-compare" FAKE_GH_LOG="$tmp/gh-log"

tab=$(printf '\t')
fixa=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa
fixb=bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb
pinned=cccccccccccccccccccccccccccccccccccccccc
ida=GHSA-aaaa-aaaa-aaaa
idb=GHSA-bbbb-bbbb-bbbb
idc=GHSA-cccc-cccc-cccc
rev="$tmp/advisories.txt"
adv() { # <expected exit> <what> [options]: run the script on the fake gh and the files of this test
    want=$1
    what=$2
    shift 2
    : >"$FAKE_GH_LOG"
    PATH="$fakebin:$PATH" sh "$advisories" --advisories "$rev" --commit "$pinned" "$@" >"$tmp/out" 2>"$tmp/err"
    status=$?
    if [ "$status" -eq "$want" ]; then
        ok "$what"
    else
        bad "$what: status $status, wanted $want"
        cat "$tmp/out" "$tmp/err" >&2
    fi
}
row() { # <id> <status text>: a line of the last output holds both
    if grep -F -- "$1" "$tmp/out" | grep -Fq -- "$2"; then ok "$1 is $2"; else bad "$1 is not $2 in the output"; cat "$tmp/out" >&2; fi
}

printf '%s\n' "# a test copy" \
    "$ida${tab}library${tab}$fixa${tab}first" \
    "$idb${tab}app${tab}-${tab}second" >"$rev"
printf '%s\n' "$ida${tab}medium${tab}libghostty-vt" "$idb${tab}low${tab}ghostty" >"$FAKE_GH_LIST"
printf '%s\n' "$fixa ahead" >"$FAKE_GH_COMPARE"
adv 0 "a fix the pin is ahead of passes"
row "$ida" FIXED
row "$idb" NOT-IN-LIBRARY
if grep -Fq "compare/$fixa...$pinned" "$FAKE_GH_LOG"; then ok "the compare is fix...pinned commit"; else bad "the compare call is wrong"; cat "$FAKE_GH_LOG" >&2; fi
if grep -Fq "$fixb" "$FAKE_GH_LOG"; then bad "an app advisory was compared"; else ok "an app advisory is not compared"; fi
printf '%s\n' "$fixa identical" >"$FAKE_GH_COMPARE"
adv 0 "an identical commit is fixed"
row "$ida" FIXED

printf '%s\n' "$fixa behind" >"$FAKE_GH_COMPARE"
adv 1 "a fix the pin is behind stops"
row "$ida" MISSING
printf '%s\n' "$fixa diverged" >"$FAKE_GH_COMPARE"
adv 1 "a diverged fix stops"
row "$ida" MISSING
printf '%s\n' "$fixa ahead" >"$FAKE_GH_COMPARE"

printf '%s\n' "$ida${tab}medium${tab}libghostty-vt" "$idb${tab}low${tab}ghostty" "$idc${tab}high${tab}ghostty" >"$FAKE_GH_LIST"
adv 1 "an advisory that is not reviewed stops"
row "$idc" UNREVIEWED
row "$ida" FIXED

printf '%s\n' "$ida${tab}medium${tab}libghostty-vt" "$idb${tab}low${tab}ghostty,libghostty-vt" >"$FAKE_GH_LIST"
adv 1 "an app scope on an advisory that names the library stops"
row "$idb" UNREVIEWED

: >"$FAKE_GH_LIST"
adv 2 "an empty advisory list is an error"
printf '%s\n' "$ida${tab}medium${tab}libghostty-vt" >"$FAKE_GH_LIST"
FAKE_GH_FAIL=1
export FAKE_GH_FAIL
adv 2 "a gh failure is an error"
unset FAKE_GH_FAIL
printf '%s\n' "$fixa maybe" >"$FAKE_GH_COMPARE"
adv 2 "a compare answer that is no status is an error"
printf '%s\n' "$fixa ahead" >"$FAKE_GH_COMPARE"
printf '%s\n' "not-an-id${tab}medium${tab}ghostty" >"$FAKE_GH_LIST"
adv 2 "a malformed advisory id is an error"
printf '%s\n' "$ida${tab}severe${tab}ghostty" >"$FAKE_GH_LIST"
adv 2 "an unknown severity is an error"
printf '%s\n' "$ida${tab}medium${tab}libghostty-vt" >"$FAKE_GH_LIST"
adv 2 "a malformed commit on the command line is an error" --commit abc123
printf '%s\n' "$ida${tab}library${tab}${fixa%a}${tab}short" >"$rev"
adv 2 "a malformed fix commit in the file is an error"
printf '%s\n' "$ida${tab}library${tab}$(printf '%s' "$fixa" | tr a A)${tab}upper" >"$rev"
adv 2 "an upper-case fix commit in the file is an error"
printf '%s\n' "$ida${tab}library${tab}$fixa${tab}one" "$ida${tab}app${tab}-${tab}again" >"$rev"
adv 2 "an advisory listed twice is an error"
printf '%s\n' "$ida${tab}other${tab}$fixa${tab}scope" >"$rev"
adv 2 "an unknown scope in the file is an error"

# The file in the tree: every line parses, and a gh that says every fix is contained and every library advisory is
# listed makes the script pass.
rev="$root/packaging/engine/advisories.txt"
: >"$FAKE_GH_LIST"
: >"$FAKE_GH_COMPARE"
while IFS="$tab" read -r id scope fix _; do
    case $id in '' | '#'*) continue ;; esac
    if [ "$scope" = library ]; then pkg=libghostty-vt; else pkg=ghostty; fi
    printf '%s\n' "$id${tab}medium${tab}$pkg" >>"$FAKE_GH_LIST"
    [ "$scope" = library ] && printf '%s\n' "$fix ahead" >>"$FAKE_GH_COMPARE"
done <"$rev"
adv 0 "the reviewed list of the tree is well formed and passes when every fix is contained"
for id in GHSA-w9q4-5jvv-mcv4 GHSA-jqr7-69mm-v35h; do
    if grep -q "^$id${tab}library${tab}[0-9a-f]\{40\}${tab}" "$rev"; then ok "$id is a reviewed library advisory with a fix commit"; else bad "$id is not reviewed as a library advisory"; fi
done
if grep -Eq 'GH_TOKEN|GITHUB_TOKEN|GH_ENTERPRISE_TOKEN|auth token' "$advisories"; then bad "the script names a token"; else ok "the script reads no token"; fi

echo "release-scripts-test: $checks checks, $failures failed"
[ "$failures" -eq 0 ] || exit 1
echo "release-scripts-test: ok"
