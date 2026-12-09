#!/bin/sh
# SPDX-FileCopyrightText: 2026 holzcloud.ch
# SPDX-License-Identifier: GPL-3.0-only
# Compare the code of two thin 64-bit Mach-O files (the wsh sidecar as built and as bundled) without their signatures.
#
#   sh scripts/macho-same-code.sh <a> <b>
#
# Both files are copied, `codesign --remove-signature` takes the signature off each copy, and the copies are compared
# byte for byte, with one field set aside: the `vmsize` of the `__LINKEDIT` segment. The removal cuts the signature off
# and shrinks the segment's `filesize`, but it leaves `vmsize` as it was, rounded up to a page for the signature that
# was there. The bundled copy (an ad hoc signature) and the built one (the linker's, larger) therefore differ in that
# field and nowhere else. The field is found by walking the load commands; it must sit at the same place in both files,
# and in each it must still be a whole number of pages that covers the segment. Every other byte, the code, the UUID
# and every other load command included, must be equal.
#
# Exit status: 0 and the line `macho-same-code: the same code ...` when the code is the same, 1 when it differs, 2 for
# a bad argument, a missing tool or a file that is not a thin 64-bit Mach-O.

fail() {
    echo "macho-same-code: $*" >&2
    exit 1
}
need() {
    echo "macho-same-code: $*" >&2
    exit 2
}

[ $# -eq 2 ] || need "usage: sh scripts/macho-same-code.sh <a> <b>"
for f in "$1" "$2"; do
    [ -f "$f" ] || need "not a file: $f"
done
for tool in codesign od dd cmp mktemp; do
    command -v "$tool" >/dev/null 2>&1 || need "$tool is missing"
done

# An unsigned 32-bit or 64-bit number at a byte offset, in the order of this Mac (little-endian, like the Mach-O files of
# arm64 and x86_64; a file of the other order fails the magic check).
u32() {
    od -An -t u4 -j "$2" -N 4 "$1" | tr -d ' \n'
}
u64() {
    od -An -t u8 -j "$2" -N 8 "$1" | tr -d ' \n'
}

# The offset of the `vmsize` field of the one `__LINKEDIT` segment, or a failure when the file is not a thin 64-bit
# Mach-O, its load commands run past their declared size, or it has no or more than one such segment.
linkedit_vmsize_at() {
    [ "$(u32 "$1" 0)" = 4277009103 ] || return 1 # MH_MAGIC_64, 0xfeedfacf
    ncmds=$(u32 "$1" 16)
    sizeofcmds=$(u32 "$1" 20)
    [ -n "$ncmds" ] && [ -n "$sizeofcmds" ] || return 1
    end=$((32 + sizeofcmds))
    off=32
    i=0
    found=
    while [ "$i" -lt "$ncmds" ]; do
        [ $((off + 8)) -le "$end" ] || return 1
        cmd=$(u32 "$1" "$off")
        size=$(u32 "$1" $((off + 4)))
        [ -n "$size" ] && [ "$size" -ge 8 ] && [ $((off + size)) -le "$end" ] || return 1
        # LC_SEGMENT_64 (0x19) named `__LINKEDIT`, padded with zero bytes to 16.
        if [ "$cmd" = 25 ] && [ "$size" -ge 72 ]; then
            name=$(od -An -t x1 -j $((off + 8)) -N 16 "$1" | tr -d ' \n')
            if [ "$name" = 5f5f4c494e4b45444954000000000000 ]; then
                [ -z "$found" ] || return 1
                found=$((off + 32))
            fi
        fi
        off=$((off + size))
        i=$((i + 1))
    done
    [ -n "$found" ] || return 1
    echo "$found"
}

for f in "$1" "$2"; do
    linkedit_vmsize_at "$f" >/dev/null || need "not a thin 64-bit Mach-O with one __LINKEDIT segment: $f"
done

tmp=$(mktemp -d) || need "mktemp failed"
trap 'rm -rf "$tmp"' EXIT
cp "$1" "$tmp/a" && cp "$2" "$tmp/b" || need "could not copy the files to $tmp"
for copy in a b; do
    # A file without a signature has nothing to remove.
    if codesign -d "$tmp/$copy" >/dev/null 2>&1; then
        out=$(codesign --remove-signature "$tmp/$copy" 2>&1) || need "could not remove the signature of $copy: $out"
    fi
done

at_a=$(linkedit_vmsize_at "$tmp/a") || fail "$1 is no Mach-O once its signature is removed"
at_b=$(linkedit_vmsize_at "$tmp/b") || fail "$2 is no Mach-O once its signature is removed"
[ "$at_a" = "$at_b" ] || fail "the load commands differ: __LINKEDIT vmsize at byte $at_a and at byte $at_b"
for copy in a b; do
    # The field that is set aside must still hold what a signature leaves: whole pages that cover the segment's bytes.
    vmsize=$(u64 "$tmp/$copy" "$at_a")
    filesize=$(u64 "$tmp/$copy" $((at_a + 16)))
    [ -n "$vmsize" ] && [ -n "$filesize" ] && [ "$vmsize" -ge "$filesize" ] && [ $((vmsize % 4096)) -eq 0 ] ||
        fail "the __LINKEDIT vmsize of $copy ($vmsize) is not whole pages that cover its $filesize bytes"
    dd if=/dev/zero of="$tmp/$copy" bs=1 seek="$at_a" count=8 conv=notrunc 2>/dev/null ||
        need "could not set the __LINKEDIT vmsize of $copy aside"
done
if ! cmp -s "$tmp/a" "$tmp/b"; then
    first=$(cmp "$tmp/a" "$tmp/b" 2>&1 | head -n 1)
    fail "the code differs without the signatures: $first"
fi
echo "macho-same-code: the same code (signatures removed, the __LINKEDIT vmsize they leave set aside)"
