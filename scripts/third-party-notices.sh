#!/bin/sh
# SPDX-FileCopyrightText: 2026 holzcloud.ch
# SPDX-License-Identifier: GPL-3.0-only
# Generate THIRD-PARTY-NOTICES.txt: the licence texts and copyright notices of the Rust crates of the build graph
# (cargo-about) plus the hand-written part of packaging/notices/about.hbs for what Cargo does not see.
#
#   sh scripts/third-party-notices.sh            write THIRD-PARTY-NOTICES.txt at the repository root
#   sh scripts/third-party-notices.sh --check    exit 1 if the committed file differs from a fresh run
#
# Offline and pinned: cargo-about must be exactly 0.9.3 and runs with --frozen (locked and offline), so the licence
# files come from the crate sources Cargo already downloaded and the output is the same on every machine. Run it after
# any change of Cargo.lock, the Ghostty pin, the page's packages or the Android dependencies.
#
# Licence files that a crate's package lacks are kept byte for byte below packaging/notices/vendor/ (provenance and
# SHA-256 in SOURCES.tsv there). about.toml names them with @VENDOR@, which this script replaces with the absolute path
# of that folder in a temporary copy of the configuration, and it checks their SHA-256 before cargo-about runs.
set -eu
LC_ALL=C
export LC_ALL

ROOT=$(cd "$(dirname "$0")/.." && pwd)
cd "$ROOT"

# $ROOT goes into a sed replacement and a TOML string below: refuse the characters that would break either.
NL='
'
case "$ROOT" in
  *\"*|*\\*|*'|'*|*'&'*|*"$NL"*)
    echo "the path of the checkout contains a double quote, a backslash, | or & or a newline: $ROOT" >&2
    echo "move the checkout to a path without these characters; they would break the vendored-file path of the configuration" >&2
    exit 1
    ;;
esac

WANT_VERSION=0.9.3
OUT=THIRD-PARTY-NOTICES.txt
REGEN="sh scripts/third-party-notices.sh"

MODE=write
case "${1:-}" in
  "") ;;
  --check) MODE=check ;;
  *) echo "usage: $REGEN [--check]" >&2; exit 2 ;;
esac

if ! command -v cargo-about >/dev/null 2>&1; then
  echo "cargo-about $WANT_VERSION is required: brew install cargo-about" >&2
  exit 1
fi
HAVE_VERSION=$(cargo about --version | awk '{print $2}')
if [ "$HAVE_VERSION" != "$WANT_VERSION" ]; then
  echo "cargo-about $WANT_VERSION is required, found $HAVE_VERSION: brew install cargo-about" >&2
  exit 1
fi

TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT INT TERM

# The vendored licence files: SOURCES.tsv has 12 tab-separated fields per row (# lines and blank lines are comments)
# and the SHA-256 of every vendored file is what the row says.
SOURCES=packaging/notices/vendor/SOURCES.tsv
TAB=$(printf '\t')
awk -F'\t' '
  /^#/ || /^[[:space:]]*$/ { next }
  NF != 12 { print FILENAME ":" NR ": " NF " fields, not 12"; bad = 1; next }
  $3 != "vendored" && $3 != "none" { print FILENAME ":" NR ": status \"" $3 "\" is neither vendored nor none"; bad = 1 }
  END { exit bad }
' "$SOURCES" > "$TMP/sources-bad.txt" || {
  cat "$TMP/sources-bad.txt" >&2
  echo "$SOURCES is malformed (see the header of the file for the 12 fields)" >&2
  exit 1
}
sha256_of() {
  if command -v sha256sum >/dev/null 2>&1; then sha256sum "$1" | awk '{print $1}'; else shasum -a 256 "$1" | awk '{print $1}'; fi
}
awk -F'\t' '!/^#/ && !/^[[:space:]]*$/ && $3 == "vendored" { print $10 "\t" $11 }' "$SOURCES" > "$TMP/vendored.txt"
while IFS="$TAB" read -r WANT_SHA FILE; do
  if [ ! -f "packaging/notices/vendor/$FILE" ]; then
    echo "packaging/notices/vendor/$FILE is listed in $SOURCES but does not exist: fetch it again at its commit" >&2
    exit 1
  fi
  HAVE_SHA=$(sha256_of "packaging/notices/vendor/$FILE")
  if [ "$HAVE_SHA" != "$WANT_SHA" ]; then
    echo "packaging/notices/vendor/$FILE has SHA-256 $HAVE_SHA, but $SOURCES records $WANT_SHA" >&2
    echo "the vendored file must be fetched again at its commit (git fetch the commit, git cat-file -p the blob of the row)" >&2
    exit 1
  fi
done < "$TMP/vendored.txt"

# cargo-about reads a clarification file relative to the crate unless its path is absolute: about.toml writes
# @VENDOR@ for the vendored folder and this copy has the real path.
sed "s|@VENDOR@|$ROOT/packaging/notices/vendor|g" packaging/notices/about.toml > "$TMP/about.toml"

cargo about generate --frozen --workspace --all-features --fail \
  -c "$TMP/about.toml" -o "$TMP/generated.txt" packaging/notices/about.hbs

# The third-party set of Cargo.lock: every [[package]] with a source line, as "name version".
awk '
  /^\[\[package\]\]/ { if (name != "" && src) print name " " ver; name = ""; ver = ""; src = 0; next }
  /^name = / { gsub(/"/, "", $3); name = $3; next }
  /^version = / { gsub(/"/, "", $3); ver = $3; next }
  /^source = / { src = 1; next }
  END { if (name != "" && src) print name " " ver }
' Cargo.lock | sort -u > "$TMP/lock.txt"

# The crates the output names, as "name version".
grep '^    crate: ' "$TMP/generated.txt" | awk '{print $2 " " $3}' | sort -u > "$TMP/crates.txt"

if [ ! -s "$TMP/crates.txt" ]; then
  echo "the generated notices name no crate" >&2
  exit 1
fi
EXTRA=$(comm -13 "$TMP/lock.txt" "$TMP/crates.txt")
if [ -n "$EXTRA" ]; then
  echo "the notices name crates that are not in Cargo.lock:" >&2
  echo "$EXTRA" >&2
  exit 1
fi
comm -23 "$TMP/lock.txt" "$TMP/crates.txt" > "$TMP/lockonly.txt"

# The crates that got the standard text of their licence (the template marks them) must be exactly the crates
# that SOURCES.tsv records as having no licence file, each with its reason.
awk '/^    crate: /{c=$2" "$3} /^        no licence file found: standard text$/{print c}' "$TMP/generated.txt" | sort -u > "$TMP/standard.txt"
awk -F'\t' '!/^#/ && !/^[[:space:]]*$/ && $3 == "none" { print $1 " " $2 }' "$SOURCES" | sort -u > "$TMP/none.txt"
UNRECORDED=$(comm -23 "$TMP/standard.txt" "$TMP/none.txt")
STALE=$(comm -13 "$TMP/standard.txt" "$TMP/none.txt")
if [ -n "$UNRECORDED$STALE" ]; then
  if [ -n "$UNRECORDED" ]; then
    echo "these crates get the standard text of their licence, but $SOURCES has no none row for them:" >&2
    echo "$UNRECORDED" | sed 's/^/  /' >&2
    echo "find the licence file in the package or in the repository at the commit of its .cargo_vcs_info.json and add a clarification" >&2
    echo "(vendored file, see packaging/notices/about.toml), or record a none row with the reason there is no licence file" >&2
  fi
  if [ -n "$STALE" ]; then
    echo "these none rows of $SOURCES name a crate that no longer gets the standard text or is no longer in the build graph:" >&2
    echo "$STALE" | sed 's/^/  /' >&2
    echo "remove the row" >&2
  fi
  exit 1
fi

{
  cat "$TMP/generated.txt"
  echo "================================================================================"
  echo "CARGO.LOCK ENTRIES OUTSIDE THE BUILD GRAPH"
  echo "================================================================================"
  echo
  echo "Cargo.lock also records the packages below. They are not part of the build graph of any"
  echo "holzWave crate with all features: Cargo records them (for example as optional dependencies of"
  echo "dependencies), but no build of holzWave compiles them, so no notice applies."
  echo
  awk '{print "    lock-only: " $1 " " $2}' "$TMP/lockonly.txt"
} > "$TMP/final.txt"

# No absolute path of this checkout may reach a shipped file.
if grep -F "$ROOT" "$TMP/final.txt" > /dev/null; then
  echo "the generated notices contain the path of the checkout ($ROOT): the template must not print source paths" >&2
  exit 1
fi

if [ "$MODE" = check ]; then
  if [ -f "$OUT" ] && cmp -s "$TMP/final.txt" "$OUT"; then
    echo "$OUT is up to date"
    exit 0
  fi
  echo "$OUT is stale: run $REGEN" >&2
  exit 1
fi

cp "$TMP/final.txt" "$OUT"
echo "wrote $OUT ($(wc -l < "$OUT" | tr -d ' ') lines, $(wc -l < "$TMP/crates.txt" | tr -d ' ') crates, $(wc -l < "$TMP/lockonly.txt" | tr -d ' ') lock-only)"
