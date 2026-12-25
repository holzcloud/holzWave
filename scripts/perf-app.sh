#!/bin/sh
# SPDX-FileCopyrightText: 2026 holzcloud.ch
# SPDX-License-Identifier: GPL-3.0-only
# Measure the whole packaged app, all its processes, and the package sizes.
#
#   sh scripts/perf-app.sh [--only macos|linux|size] [--quick] [--launches N] [--scenario NAME] [--no-build]
#
# The macOS part builds the release app with its own identifier (app/src-tauri/tauri.perf.conf.json) and the
# measurement harness (the cargo feature perf-harness, in no shipped build) into target/perf-app, so the release bundle and the installed app are never touched, then starts, observes and stops only
# that build. It needs an unlocked screen for the figures that need painting; without it those are listed as not
# measured. `--quick` is one launch with short windows, a check of the path, never a record (target/perf-app/quick/).
#
# Separate from scripts/perf-check.sh (core, server, web), and no CI file reaches it: a person runs it. The records, the
# lists and their form are described in scripts/perf-app.mjs; the budget gate is scripts/perf-budget.mjs.
#
# Exit status: 0 every chosen figure was measured, 2 something could not be judged.
set -eu

cd "$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"

usage="usage: sh scripts/perf-app.sh [--only macos|linux|size] [--quick] [--launches N] [--scenario NAME] [--no-build]"
only=
quick=
launches=
scenario=
build=yes
while [ $# -gt 0 ]; do
    case "$1" in
        --only)
            case "${2:-}" in macos | linux | size) only=$2 ;; *) echo "$usage" >&2; exit 2 ;; esac
            shift
            ;;
        --quick) quick=--quick ;;
        --launches) launches=${2:?"$usage"}; shift ;;
        --scenario) scenario=${2:?"$usage"}; shift ;;
        --no-build) build=no ;;
        *) echo "$usage" >&2; exit 2 ;;
    esac
    shift
done

# The options that every part takes, as one argument list each.
part_options() {
    printf '%s\n' ${quick:+--quick} ${launches:+--launches "$launches"} ${scenario:+--scenario "$scenario"}
}

# The packaged app as scripts/release-macos.sh builds it, with the measurement overlay and its own target directory.
# Not signed with scripts/sign-macos.sh: that would give it the identifier of the installed app.
build_macos() {
    . scripts/env.sh
    echo "perf-app: building the measurement build (log: target/perf-app/build.log)"
    mkdir -p target/perf-app
    # The Tauri CLI rewrites feature lists in the app's manifest: these bytes go back afterwards.
    manifest=app/src-tauri/Cargo.toml
    saved=$(mktemp)
    cp "$manifest" "$saved"
    trap 'cp "$saved" "$manifest"; rm -f "$saved"' EXIT
    trap 'exit 130' INT TERM
    status=0
    built=$(git rev-parse --short HEAD)
    rm -f target/perf-app/build-commit
    {
        sh scripts/engine.sh build &&
            npm --prefix app ci &&
            npm --prefix app run build &&
            sh scripts/wsh-sidecar.sh "$(uname -m | sed s/arm64/aarch64/)-apple-darwin" &&
            sh scripts/wsh-linux.sh all &&
            CARGO_TARGET_DIR="$PWD/target/perf-app" npm --prefix app run tauri -- build --bundles app \
                --features perf-harness --config src-tauri/tauri.wsh.conf.json --config src-tauri/tauri.perf.conf.json &&
            cargo build --release --locked -p holzwave-perf-probe
    } > target/perf-app/build.log 2>&1 || status=$?
    cp "$saved" "$manifest"
    rm -f "$saved"
    trap - EXIT INT TERM
    if [ "$status" -ne 0 ]; then
        tail -n 40 target/perf-app/build.log >&2
        echo "perf-app: the measurement build failed" >&2
        return 2
    fi
    printf '%s\n' "$built" >target/perf-app/build-commit
}

run_macos() {
    if [ "$(uname -s)" != Darwin ]; then
        echo "perf-app: the macOS part runs on a Mac only" >&2
        return 2
    fi
    if [ "$build" = yes ]; then build_macos || return 2; fi
    # The record names the commit the app was built from, not what HEAD is by now (--no-build).
    if [ ! -f target/perf-app/build-commit ]; then
        echo "perf-app: there is no measurement build of a known commit: run without --no-build" >&2
        return 2
    fi
    HOLZWAVE_PERF_COMMIT=$(cat target/perf-app/build-commit) node scripts/perf-app.mjs $(part_options)
}

run_linux() {
    if [ ! -f scripts/perf-app-linux.sh ]; then
        echo "perf-app: the Linux part (scripts/perf-app-linux.sh) does not exist" >&2
        return 2
    fi
    sh scripts/perf-app-linux.sh $(part_options)
}

run_size() {
    if [ ! -f scripts/perf-size.mjs ]; then
        echo "perf-app: the size part (scripts/perf-size.mjs) does not exist" >&2
        return 2
    fi
    node scripts/perf-size.mjs ${quick:+--quick}
}

case "$only" in
    macos) run_macos ;;
    linux) run_linux ;;
    size) run_size ;;
    "")
        worst=0
        for part in macos linux size; do
            status=0
            "run_$part" || status=$?
            if [ "$status" -gt "$worst" ]; then worst=$status; fi
        done
        exit "$worst"
        ;;
esac
