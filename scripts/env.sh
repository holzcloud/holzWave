# SPDX-FileCopyrightText: 2026 holzcloud.ch
# SPDX-License-Identifier: GPL-3.0-only
# Toolchain environment for local builds and tests of holzWave. Source it, do not run it:
#
#   . scripts/env.sh
#
# What it does: puts the stable Rust toolchain and Zig 0.17 on PATH, so that `cargo build`, `cargo test` and the
# libghostty-vt build step work from a fresh shell. Each directory is added only when it exists and is not on PATH
# yet, so sourcing the file twice changes nothing.
#
# Zig must be exactly 0.17.1. The terminal engine is the libghostty-vt 1.1.0 source release (packaging/engine/pin.txt), whose
# build.zig.zon says minimum_zig_version 0.17.0; scripts/engine.sh builds it and refuses any Zig but the version the pin
# names, so the build does not depend on what a newer Zig does to the sources.
# Homebrew's versioned formula `zig@0.17` is the one to install: it keeps 0.17 when the plain `zig` moves on.
# Where Zig 0.17.1 is looked for, the first one winning: $HOLZWAVE_ZIG_DIR, $HOME/.holzwave/zig-0.17.1 (where
# scripts/env.ps1 -InstallZig puts it on Windows and where docs/build-linux.md unpacks it on Linux), then Homebrew's
# keg. A directory that does not exist is skipped. Whatever is found, `zig version` must print exactly 0.17.1: a
# distribution's Zig is usually the newest and is wrong for this project.
#
# This file is sourced into the interactive shell: it never calls `exit` and never sets `set -e`. It is plain POSIX
# sh and also works when sourced from bash or zsh.

_hw_prepend() {
    [ -d "$1" ] || return 0
    case ":$PATH:" in
        *":$1:"*) ;;
        *) PATH="$1:$PATH" ;;
    esac
}

# Order matters: the last directory prepended wins, so the rustup toolchain comes first on PATH.
_hw_prepend "$HOME/.cargo/bin"
_hw_prepend "/opt/homebrew/opt/zig@0.17/bin"
_hw_prepend "$HOME/.holzwave/zig-0.17.1"
if [ -n "${HOLZWAVE_ZIG_DIR:-}" ]; then
    _hw_prepend "$HOLZWAVE_ZIG_DIR"
fi

# The stable toolchain directory is named stable-<host triple>. It is found by listing the directory instead of a
# glob, so a shell that errors on an unmatched glob (zsh) behaves like one that does not.
if [ -d "$HOME/.rustup/toolchains" ]; then
    _hw_names=$(ls "$HOME/.rustup/toolchains" 2>/dev/null)
    while IFS= read -r _hw_name; do
        case "$_hw_name" in
            stable-*) _hw_prepend "$HOME/.rustup/toolchains/$_hw_name/bin" ;;
        esac
    done <<EOF
$_hw_names
EOF
    unset _hw_names _hw_name
fi

unset -f _hw_prepend 2>/dev/null || unset _hw_prepend
export PATH
