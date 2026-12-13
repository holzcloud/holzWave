#!/bin/sh
# SPDX-FileCopyrightText: 2026 holzcloud.ch
# SPDX-License-Identifier: GPL-3.0-only
# Writes the fixtures of the engine verifier's tests next to this file. Run it again with:
#
#   sh tools/engine-verify/tests/fixtures/make-fixtures.sh
#
# It makes two throwaway Ed25519 keys in a scratch folder, signs a small fixed file in the format the minisign
# documentation describes (https://jedisct1.github.io/minisign/, "Signature format") and deletes the folder with the
# keys. Only public material is written here: the file, one public key and the signatures. A new run makes new keys, so
# every output changes and is committed together.
#
# The signatures are not named *.minisig and the key not *.pub: the repository keeps those names for release signing
# material, and a test refuses a tracked file of either kind.
#
# Needs OpenSSL 3 or later (LibreSSL does not do it); set OPENSSL to its path if the first one on PATH is another.
set -eu
LC_ALL=C
export LC_ALL

here=$(cd "$(dirname "$0")" && pwd)
openssl=${OPENSSL:-openssl}
case "$("$openssl" version 2>/dev/null)" in
    "OpenSSL "[3-9].* | "OpenSSL "[1-9][0-9].*) ;;
    *)
        echo "make-fixtures: OpenSSL 3 or later is needed, set OPENSSL to its path" >&2
        exit 2
        ;;
esac

work=$(mktemp -d "${TMPDIR:-/tmp}/holzwave-fixtures.XXXXXX")
trap 'rm -rf "$work"' EXIT
trap 'exit 1' HUP INT TERM

# new_key <name>: a key pair, its raw public key and a random key id of 8 bytes.
new_key() {
    "$openssl" genpkey -algorithm ed25519 -out "$work/$1.pem"
    "$openssl" pkey -in "$work/$1.pem" -pubout -outform DER | tail -c 32 >"$work/$1.pk"
    "$openssl" rand -out "$work/$1.id" 8
}

ed25519() { # ed25519 <key> <message file> <signature file>
    "$openssl" pkeyutl -sign -rawin -inkey "$work/$1.pem" -in "$2" -out "$3"
}

# sign <key> <key id of> <ED prehashed | Ed legacy> <trusted comment> <output name>
sign() {
    if [ "$3" = ED ]; then
        "$openssl" dgst -blake2b512 -binary -out "$work/message" "$here/good.bin"
    else
        cp "$here/good.bin" "$work/message"
    fi
    ed25519 "$1" "$work/message" "$work/signature"
    # The global signature covers the signature and the trusted comment.
    printf '%s' "$4" | cat "$work/signature" - >"$work/global-message"
    ed25519 "$1" "$work/global-message" "$work/global"
    {
        echo 'untrusted comment: a throwaway test key of holzwave-engine-verify'
        { printf '%s' "$3" && cat "$work/$2.id" "$work/signature"; } | "$openssl" base64 -A
        echo
        printf 'trusted comment: %s\n' "$4"
        "$openssl" base64 -A -in "$work/global"
        echo
    } >"$here/$5"
}

# One line without a line feed, so that no checkout converts a line ending and changes the signed bytes.
: >"$here/good.bin"
for n in 1 2 3 4 5 6; do
    printf 'holzWave engine verifier fixture, sentence %s of 6, fixed text. ' "$n" >>"$here/good.bin"
done

new_key pinned
new_key other

{ printf 'Ed' && cat "$work/pinned.id" "$work/pinned.pk"; } | "$openssl" base64 -A >"$here/test-key.base64"
echo >>"$here/test-key.base64"

tab=$(printf '\t')
comment="timestamp:1700000000${tab}file:good.bin${tab}hashed"
sign pinned pinned ED "$comment" good.signature
sign other other ED "$comment" other-key.signature
# Claims the pinned key id but is made by the other key.
sign other pinned ED "$comment" claimed-key-id.signature
sign pinned pinned Ed "timestamp:1700000000${tab}file:good.bin" legacy.signature
sign pinned pinned ED "timestamp:1700000000${tab}file:other.bin${tab}hashed" other-name.signature
sign pinned pinned ED "timestamp:1700000000${tab}file:good.bin.old${tab}hashed" prefix-name.signature

echo "make-fixtures: ok"
