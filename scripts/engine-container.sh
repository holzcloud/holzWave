# SPDX-FileCopyrightText: 2026 holzcloud.ch
# SPDX-License-Identifier: GPL-3.0-only
# shellcheck shell=sh
# The terminal engine for a cargo build inside a Linux container. Source it, do not run it; the caller sets `root` (the
# repository) before it calls a function, streams the tree to /work without .engine, and builds there.
#
#   engine_container_prepare <native|amd64>   on the host, once, before the first docker run
#   engine_container_run <docker run args>    `docker run` with the engine's mount and environment in front of the arguments
#   engine_container_step                     prints the shell step that runs first inside the container, in /work
#
# The engine of the host never enters a container. Where the container has the host's architecture it builds its own engine
# with scripts/engine.sh, from the archives the host fetched and checked (mounted read-only, nothing is downloaded inside),
# into the target volume, so a second run reuses the build. For an amd64 container on another host, where Zig crashes under
# emulation, the host builds the Linux engine for x86_64-unknown-linux-gnu and only that one folder is mounted, read-only.

engine_downloads=
engine_host_prefix=
engine_host_mount=

# `root` is the caller's.
# shellcheck disable=SC2154
# $1 is `native` for a container of the host's architecture, or `amd64`. Returns the status of scripts/engine.sh.
engine_container_prepare() {
    engine_downloads=
    engine_host_prefix=
    engine_host_mount=
    case "$1" in
        native | amd64) ;;
        *)
            echo "engine-container: the architecture must be native or amd64, not '$1'" >&2
            return 2
            ;;
    esac
    echo "+ sh scripts/engine.sh fetch" >&2
    sh "$root/scripts/engine.sh" fetch || return $?
    case "$1-$(uname -m)" in
        amd64-x86_64 | amd64-amd64 | native-*)
            # engine.sh has just checked the pin, so the version is a plain name.
            engine_version_name=$(sed -n 's/^version=//p' "$root/packaging/engine/pin.txt")
            engine_downloads=${HOLZWAVE_ENGINE_DOWNLOADS:-$root/.engine/downloads/$engine_version_name}
            case "$engine_downloads" in
                /*) ;;
                *) engine_downloads=$PWD/$engine_downloads ;;
            esac
            ;;
        *)
            echo "+ sh scripts/engine.sh build x86_64-unknown-linux-gnu" >&2
            engine_built=$(sh "$root/scripts/engine.sh" build x86_64-unknown-linux-gnu) || return $?
            engine_host_prefix=$(printf '%s\n' "$engine_built" | tail -n 1)
            # The path inside the container names the version and the optimize mode, so cargo links again when they change.
            engine_host_mount=/engine-host/$(basename "$(dirname "$engine_host_prefix")")/$(basename "$engine_host_prefix")
            ;;
    esac
}

engine_container_run() {
    if [ -n "$engine_host_prefix" ]; then
        docker run --mount "type=bind,source=$engine_host_prefix,target=$engine_host_mount,readonly" "$@"
    else
        [ -n "$engine_downloads" ] || {
            echo "engine-container: engine_container_prepare has not run" >&2
            return 2
        }
        docker run --mount "type=bind,source=$engine_downloads,target=/engine-downloads,readonly" \
            -e HOLZWAVE_ENGINE_DOWNLOADS=/engine-downloads -e HOLZWAVE_ENGINE_OFFLINE=1 \
            -e HOLZWAVE_ENGINE_ROOT=/work/target/engine "$@"
    fi
}

# The step ends the shell when it fails, so a caller can put it anywhere in its `sh -c` script. It sets GHOSTTY_DIR, which
# wins over the folder of the host's build that .cargo/config.toml names.
# shellcheck disable=SC2016 # the step is expanded by the shell in the container, not here
engine_container_step() {
    if [ -n "$engine_host_prefix" ]; then
        printf 'export GHOSTTY_DIR=%s\n' "$engine_host_mount"
    else
        printf '%s\n' '{ sh scripts/engine.sh build >/dev/null && GHOSTTY_DIR=$(sh scripts/engine.sh path) && export GHOSTTY_DIR; } || exit 1'
    fi
}
