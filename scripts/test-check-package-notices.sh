#!/bin/sh
# SPDX-FileCopyrightText: 2026 holzcloud.ch
# SPDX-License-Identifier: GPL-3.0-only
# Prove scripts/check-package-notices.sh on generated trees and, where the tools exist on this machine, on generated
# packages: identical notices pass, a notice that differs by one byte or is missing fails, and every refusal has its exit
# status. The last line names the package formats this machine could not exercise.
#
#   sh scripts/test-check-package-notices.sh
#
# Exit status: 0 everything held, 1 a check failed.

here=$(cd "$(dirname "$0")" && pwd -P)
root=$(dirname "$here")
script="$here/check-package-notices.sh"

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

tmp=$(mktemp -d "${TMPDIR:-/tmp}/holzwave-check-notices-test.XXXXXX") || exit 1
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

mentions() { # <what> <file> <text>: the file holds the text
    if grep -qF -- "$3" "$2"; then
        ok "$1"
    else
        bad "$1: '$3' is not in $2"
        cat "$2" >&2
    fi
}

# A tree with both notices where they belong, copied from the repository.
tree() { # <name>
    dir="$tmp/$1"
    mkdir -p "$dir/usr/share/doc/holzwave" || exit 1
    cp "$root/LICENSE" "$dir/usr/share/doc/holzwave/LICENSE"
    cp "$root/THIRD-PARTY-NOTICES.txt" "$dir/usr/share/doc/holzwave/THIRD-PARTY-NOTICES.txt"
}

tree good
exits 0 "a tree with both notices passes" sh "$script" --tree "$tmp/good"
mentions "the success line ends the output" "$tmp/out" "check-package-notices: ok"

tree changed
printf 'x' >>"$tmp/changed/usr/share/doc/holzwave/THIRD-PARTY-NOTICES.txt"
exits 1 "THIRD-PARTY-NOTICES.txt changed by one byte fails" sh "$script" --tree "$tmp/changed"
mentions "the failure names the file" "$tmp/err" "THIRD-PARTY-NOTICES.txt"

tree nonotices
rm "$tmp/nonotices/usr/share/doc/holzwave/THIRD-PARTY-NOTICES.txt"
exits 1 "THIRD-PARTY-NOTICES.txt missing fails" sh "$script" --tree "$tmp/nonotices"
mentions "the failure says what is missing" "$tmp/err" "has no THIRD-PARTY-NOTICES.txt"

tree nolicence
rm "$tmp/nolicence/usr/share/doc/holzwave/LICENSE"
exits 1 "LICENSE missing fails" sh "$script" --tree "$tmp/nolicence"
mentions "the failure names LICENSE" "$tmp/err" "LICENSE"

tree licence-changed
printf 'x' >>"$tmp/licence-changed/usr/share/doc/holzwave/LICENSE"
exits 1 "a LICENSE that is not the repository's, alone, fails" sh "$script" --tree "$tmp/licence-changed"

tree two
mkdir -p "$tmp/two/opt/second"
cp "$root/THIRD-PARTY-NOTICES.txt" "$tmp/two/opt/second/THIRD-PARTY-NOTICES.txt"
printf 'x' >>"$tmp/two/opt/second/THIRD-PARTY-NOTICES.txt"
exits 1 "two copies of the notices where one differs fails" sh "$script" --tree "$tmp/two"

tree library
mkdir -p "$tmp/library/usr/lib/other"
printf 'a library licence\n' >"$tmp/library/usr/lib/other/LICENSE"
exits 0 "another file called LICENSE next to the real one is not compared" sh "$script" --tree "$tmp/library"

# A tree is a directory with a name that may hold a space.
tree "with space"
exits 0 "a directory name with a space" sh "$script" --tree "$tmp/with space"

exits 2 "no argument gives exit 2" sh "$script"
exits 2 "--tree without a directory gives exit 2" sh "$script" --tree
exits 2 "--tree of a directory that is not there gives exit 2" sh "$script" --tree "$tmp/not-there"
: >"$tmp/unknown.zip"
exits 2 "an unknown suffix gives exit 2" sh "$script" "$tmp/unknown.zip"
exits 2 "a package that is not a file gives exit 2" sh "$script" "$tmp/missing.deb"
exits 2 "an option that is not --tree gives exit 2" sh "$script" --nonsense

# A missing tool is a failed gate. The PATH holds only what the script needs before it looks for the tool of the kind.
mkdir "$tmp/bin"
for tool in cmp find mktemp dirname basename rm sed awk cat; do
    found=$(command -v "$tool" 2>/dev/null) && [ -x "$found" ] && ln -s "$found" "$tmp/bin/$tool"
done
shell=$(command -v sh)
: >"$tmp/fake.deb"
: >"$tmp/fake.rpm"
: >"$tmp/fake.AppImage"
: >"$tmp/fake-setup.exe"
for package in fake.deb fake.rpm fake.AppImage fake-setup.exe; do
    exits 2 "a missing tool for $package gives exit 2" env PATH="$tmp/bin" "$shell" "$script" "$tmp/$package"
done
mentions "the refusal names the tool" "$tmp/err" "cannot open"

# The package formats, where this machine has the tools to make one.
skipped=""
if command -v dpkg-deb >/dev/null 2>&1; then
    deb="$tmp/deb-src"
    mkdir -p "$deb/DEBIAN" "$deb/usr/share/doc/holzwave"
    cp "$root/LICENSE" "$root/THIRD-PARTY-NOTICES.txt" "$deb/usr/share/doc/holzwave/"
    printf 'Package: holzwave-test\nVersion: 1\nArchitecture: all\nMaintainer: test <test@example.invalid>\nDescription: test\n' >"$deb/DEBIAN/control"
    dpkg-deb --build "$deb" "$tmp/good.deb" >/dev/null 2>&1
    exits 0 "a deb with both notices passes" sh "$script" "$tmp/good.deb"
    printf 'x' >>"$deb/usr/share/doc/holzwave/THIRD-PARTY-NOTICES.txt"
    dpkg-deb --build "$deb" "$tmp/bad.deb" >/dev/null 2>&1
    exits 1 "a deb with a changed notice fails" sh "$script" "$tmp/bad.deb"
else
    skipped="$skipped deb"
fi
if command -v 7z >/dev/null 2>&1 || command -v 7zz >/dev/null 2>&1; then
    sz=$(command -v 7z || command -v 7zz)
    # 7-Zip tells a format by its content, not by the name: a 7z archive called -setup.exe stands in for the installer.
    (cd "$tmp/good" && "$sz" a -bd "$tmp/good-setup.exe" usr >/dev/null 2>&1)
    exits 0 "an installer archive with both notices passes" sh "$script" "$tmp/good-setup.exe"
    (cd "$tmp/changed" && "$sz" a -bd "$tmp/bad-setup.exe" usr >/dev/null 2>&1)
    exits 1 "an installer archive with a changed notice fails" sh "$script" "$tmp/bad-setup.exe"
else
    skipped="$skipped installer"
fi
command -v rpm2cpio >/dev/null 2>&1 && command -v cpio >/dev/null 2>&1 && command -v rpmbuild >/dev/null 2>&1 || skipped="$skipped rpm"
command -v readelf >/dev/null 2>&1 && command -v unsquashfs >/dev/null 2>&1 && command -v mksquashfs >/dev/null 2>&1 || skipped="$skipped AppImage"

echo
if [ -n "$skipped" ]; then
    echo "test-check-package-notices: not exercised on this machine (the tools are missing):$skipped"
fi
echo "test-check-package-notices: the rpm and AppImage branches are not exercised here even when their tools exist; they run for the first time in the notices job of the release workflow."
if [ "$failures" -ne 0 ]; then
    echo "test-check-package-notices: $failures of $checks checks failed" >&2
    exit 1
fi
echo "test-check-package-notices: $checks checks passed"
