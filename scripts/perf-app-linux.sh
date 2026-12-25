#!/bin/sh
# SPDX-FileCopyrightText: 2026 holzcloud.ch
# SPDX-License-Identifier: GPL-3.0-only
# Measure the packaged .deb of holzWave in a Linux container (the VM of Docker Desktop on a Mac), with the driver and the
# scenarios of scripts/perf-app.sh, which calls it for `--only linux` and for a full run.
#
#   sh scripts/perf-app-linux.sh [--quick] [--launches N] [--scenario NAME]
#
# THE FIGURES ARE INFORMATION ONLY, no budget depends on them: the display is a virtual X server, everything is drawn in
# software, a wake-up is counted as a voluntary context switch, there is no figure for interrupts, and the VM shares the
# machine with whatever else runs on it. A container is not a Linux desktop.
#
# Two containers. The first has a network and builds the package from the committed HEAD (never the working tree), with
# the measurement overlay and harness. The second has NO network and is removed after the run: it installs that package,
# starts a virtual display and a window manager, turns the sandbox of the web engine off (only there: a container cannot
# nest it), runs the driver and leaves the record, the process list and the list of what was not measured in
# target/perf-app/ (with --quick in target/perf-app/quick/).
#
# It needs Docker and the image holzwave-linux-bundle (made by sh scripts/linux-container-bundle.sh).
#
# Exit status: 0 every chosen figure was measured, 2 something could not be judged.
set -eu

root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$root"
# shellcheck source=scripts/engine-container.sh
. "$root/scripts/engine-container.sh"

usage="usage: sh scripts/perf-app-linux.sh [--quick] [--launches N] [--scenario NAME]"
quick=
launches=
scenario=
while [ $# -gt 0 ]; do
    case "$1" in
        --quick) quick=--quick ;;
        --launches) launches=${2:?"$usage"}; shift ;;
        --scenario) scenario=${2:?"$usage"}; shift ;;
        *) echo "$usage" >&2; exit 2 ;;
    esac
    shift
done

fail() {
    echo "perf-app-linux: $*" >&2
    exit 2
}
command -v docker >/dev/null 2>&1 || fail "docker is missing"
docker info >/dev/null 2>&1 || fail "the Docker daemon does not answer"
docker image inspect holzwave-linux-bundle >/dev/null 2>&1 ||
    fail "the image holzwave-linux-bundle is missing: run sh scripts/linux-container-bundle.sh once"

# Both containers get this commit, also when HEAD moves during the run.
full=$(git rev-parse HEAD)
commit=$(git rev-parse --short "$full")
image=holzwave-perf-app
out=target/perf-app
[ -z "$quick" ] || out=$out/quick
mkdir -p "$out"
rm -f "$out/linux.json" "$out/linux-processes.json" "$out/linux-not-measured.json" "$out/linux-load.json" "$out/linux-facts.json"
log=target/perf-app/linux-build.log

# A virtual X server, a window manager that can minimise, a tool that focuses a window, a second small X program to give
# the focus to, and a session bus. Distribution packages of a throwaway image: nothing of it is shipped.
echo "perf-app-linux: building the image $image (log: $log)"
docker build -t "$image" - >"$log" 2>&1 <<'DOCKERFILE' || { tail -n 30 "$log" >&2; fail "the image build failed"; }
FROM holzwave-linux-bundle
RUN apt-get update \
    && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends xvfb openbox xdotool x11-apps dbus-daemon \
    && rm -rf /var/lib/apt/lists/*
DOCKERFILE

BUILD=$(
    cat <<'BUILD'
set -eu
cd /work/app
npm ci --ignore-scripts --no-audit --no-fund
npm run build
# (if, not case: a case pattern's closing parenthesis inside this $( ) block trips older shells)
if [ "$(uname -m)" = x86_64 ]; then
    host=x86_64-unknown-linux-gnu
elif [ "$(uname -m)" = aarch64 ]; then
    host=aarch64-unknown-linux-gnu
else
    echo "unsupported architecture $(uname -m)" >&2
    exit 2
fi
for t in x86_64 aarch64; do
    rustup target list --installed | grep -qx "$t-unknown-linux-musl" || rustup target add "$t-unknown-linux-musl"
done
sh /work/scripts/wsh-sidecar.sh "$host" >/dev/null
sh /work/scripts/wsh-linux.sh all
rm -rf /work/target/release/bundle/deb
./node_modules/.bin/tauri build --bundles deb --features perf-harness \
    --config '{"build":{"beforeBuildCommand":null}}' --config /work/app/src-tauri/tauri.wsh.conf.json \
    --config /work/app/src-tauri/tauri.perf.conf.json -- --locked
rm -f /deb/*.deb
cp /work/target/release/bundle/deb/*.deb /deb/
BUILD
)

if [ -z "${CARGO_BUILD_JOBS:-}" ]; then
    # The Docker VM of a Mac has 8 GiB by default: with a job per core the linkers fill it.
    memory=$(docker info --format '{{.MemTotal}}' 2>/dev/null)
    case "$memory" in
        "" | *[!0-9]*) ;;
        *) if [ "$memory" -lt 12884901888 ]; then CARGO_BUILD_JOBS=2; fi ;;
    esac
fi

engine_container_prepare native >>"$log" 2>&1 || fail "the engine archives are not there (log: $log)"
echo "perf-app-linux: building the package of commit $commit (changes that are not committed are not in it)"
git archive "$full" |
    engine_container_run --rm -i \
        -v holzwave-linux-cargo-registry:/root/.cargo/registry \
        -v holzwave-linux-cargo-git:/root/.cargo/git \
        -v holzwave-linux-npm:/root/.npm \
        -v holzwave-perf-app-target:/work/target \
        -v holzwave-perf-app-deb:/deb \
        -e CARGO_TERM_COLOR=never \
        ${CARGO_BUILD_JOBS:+-e CARGO_BUILD_JOBS="$CARGO_BUILD_JOBS"} \
        "$image" \
        sh -c 'tar -x --no-same-owner -C /work && cd /work || exit 1
            '"$(engine_container_step)"'
            exec sh -c "$1"' sh "$BUILD" >>"$log" 2>&1 || {
    tail -n 40 "$log" >&2
    fail "the package build failed"
}

# The arguments after the script are those of the driver.
MEASURE=$(
    cat <<'MEASURE'
set -u
dpkg -i /deb/*.deb >/tmp/dpkg.log 2>&1 || { cat /tmp/dpkg.log >&2; exit 2; }
export DISPLAY=:99
Xvfb :99 -screen 0 1920x1200x24 -nolisten tcp >/tmp/xvfb.log 2>&1 &
i=0
until xdotool getmouselocation >/dev/null 2>&1; do
    i=$((i + 1))
    [ "$i" -lt 100 ] || { echo "the virtual display did not start" >&2; cat /tmp/xvfb.log >&2; exit 2; }
    sleep 0.1
done
cpu=$(sed -n "s/^model name[[:space:]]*:[[:space:]]*//p" /proc/cpuinfo | head -n 1 | tr -cd "A-Za-z0-9 ._()@:/+-")
printf 'PERF-MACHINE {"os":"linux","arch":"%s","cpu":"%s","cores":%s}\n' \
    "$(uname -m)" "${cpu:-$(uname -m)}" "$(getconf _NPROCESSORS_ONLN)" >/tmp/machine.log
export HOLZWAVE_PERF_MACHINE_LOG=/tmp/machine.log
status=0
dbus-run-session -- sh -c '
    openbox >/tmp/openbox.log 2>&1 &
    sleep 1
    xlogo -geometry 120x120+1760+1040 >/tmp/xlogo.log 2>&1 &
    sleep 1
    exec node scripts/perf-app.mjs "$@"' sh "$@" || status=$?
dir=target/perf-app
for a in "$@"; do
    [ "$a" != --quick ] || dir=target/perf-app/quick
done
cp "$dir"/linux*.json /out/ || status=2
exit "$status"
MEASURE
)

echo "perf-app-linux: measuring without a network"
status=0
git archive "$full" |
    docker run --rm -i --init --network none \
        -v holzwave-perf-app-deb:/deb:ro \
        -v "$root/$out":/out \
        -e HOLZWAVE_PERF_COMMIT="$commit" \
        -e WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS=1 \
        "$image" \
        sh -c 'mkdir -p /work && tar -x --no-same-owner -C /work && cd /work || exit 2
            script=$1
            shift
            exec sh -c "$script" sh "$@"' sh "$MEASURE" $quick ${launches:+--launches "$launches"} ${scenario:+--scenario "$scenario"} ||
    status=2
exit "$status"
