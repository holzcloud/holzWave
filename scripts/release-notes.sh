#!/bin/sh
# SPDX-FileCopyrightText: 2026 holzcloud.ch
# SPDX-License-Identifier: GPL-3.0-only
# Print the notes of a release: the template packaging/release/notes.md with its markers filled in.
#
#   sh scripts/release-notes.sh <version> <commit> <run-url> <checksums-file> <image>
#
# The markers are @VERSION@, @COMMIT@, @RUN_URL@, @IMAGE@, @CHECKSUMS@ (the lines of the checksums file) and @TEXT@ (the
# release text of the version, packaging/release/<version>.md). The header comment of both files is left out. The values
# reach awk through the environment and are joined as plain text, so no character of them means anything. Needs sh, awk
# and grep.
#
# Exit status: 0 the notes are on standard output; 1 the release text or the checksums file is missing, or a marker is
# left; 2 wrong number of arguments, or the version is not one. Nothing is printed unless the status is 0.

set -eu
LC_ALL=C
export LC_ALL

fail() { # <status> <message>
    echo "release-notes: $2" >&2
    exit "$1"
}

[ "$#" -eq 5 ] || fail 2 "usage: sh scripts/release-notes.sh <version> <commit> <run-url> <checksums-file> <image>"
version=$1
# The version names a file, so it may hold nothing that could leave the directory.
case "$version" in
    '' | *[!0-9a-z.-]* | *..*) fail 2 "that is not a version" ;;
esac

# The checksums file is read before the directory changes, so a relative path means what the caller meant.
[ -f "$4" ] || fail 1 "no checksums file: $4"
checksums=$(cat "$4")

here=$(cd "$(dirname "$0")" && pwd -P)
cd "$here/.."
template=packaging/release/notes.md
text_file=packaging/release/$version.md
[ -s "$text_file" ] || fail 1 "no release text: $text_file"

without_header() { # <file>: the file without its leading HTML comment and the blank lines after it
    awk '
        NR == 1 && /^<!--/ { comment = 1 }
        comment { if (/-->/) comment = 0; next }
        !started && /^[ \t]*$/ { next }
        { started = 1; print }
    ' "$1"
}

body=$(without_header "$template")
text=$(without_header "$text_file")
[ -n "$text" ] || fail 1 "the release text is only a header: $text_file"

# One pass over each line of the template: what is filled in is not looked at again.
out=$(printf '%s\n' "$body" | VERSION=$version COMMIT=$2 RUN_URL=$3 IMAGE=$5 CHECKSUMS=$checksums TEXT=$text awk '
    BEGIN {
        count = split("VERSION COMMIT RUN_URL IMAGE CHECKSUMS TEXT", names, " ")
        for (i = 1; i <= count; i++) value[names[i]] = ENVIRON[names[i]]
    }
    {
        rest = $0
        line = ""
        while (match(rest, /@[A-Z_]+@/)) {
            name = substr(rest, RSTART + 1, RLENGTH - 2)
            filled = (name in value) ? value[name] : substr(rest, RSTART, RLENGTH)
            line = line substr(rest, 1, RSTART - 1) filled
            rest = substr(rest, RSTART + RLENGTH)
        }
        print line rest
    }
')

left=$(printf '%s\n' "$out" | grep -Eo '@[A-Z_]+@' | head -1) || true
[ -z "$left" ] || fail 1 "a marker is left: $left"
printf '%s\n' "$out"
