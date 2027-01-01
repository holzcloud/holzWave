#!/bin/sh
# SPDX-FileCopyrightText: 2026 holzcloud.ch
# SPDX-License-Identifier: GPL-3.0-only
# The Flatpak of holzWave: check its three files from a Mac, build and install it on a Linux machine.
#
#   sh scripts/build-flatpak.sh --check            validate the manifest, the AppStream file and the desktop file (Docker)
#   sh scripts/build-flatpak.sh --container-build  build the Flatpak in a privileged Docker container (slow, Docker)
#   sh scripts/build-flatpak.sh --engine-offline   build the terminal engine with the network cut, from the declared files (Docker)
#   sh scripts/build-flatpak.sh --app-cli-free     build the app with plain cargo and compare it with the Tauri CLI's build (Docker)
#   sh scripts/build-flatpak.sh                    build the Flatpak and install it for the user (a Linux machine)
#
# Status: unverified. Flatpak ships in 0.0.1 only if it builds on the owner's Linux machine and runs there,
# which has not happened yet (docs/flatpak.md).
#
# --check runs in a Docker container (image `holzwave-flatpak-check`: Ubuntu 26.04 with flatpak-builder, appstream and
# desktop-file-utils, built on the first run, `docker rmi holzwave-flatpak-check` forgets it). The three files are
# mounted read-only. Three validators must pass, and the script prints `flatpak-check: ok` as its last line only then:
#
#   flatpak-builder --show-manifest    parses the manifest; it exits 0 for a manifest it cannot fully read and only
#                                      prints a warning, so any output on stderr fails the check, and the parsed
#                                      manifest must still name the application id and the host-command permission
#   appstreamcli validate --no-net     the AppStream file (a warning fails it, not only an error)
#   desktop-file-validate              the desktop file
#
# That proves the files are well-formed. It does not prove that the Flatpak builds (runtime and extensions available,
# network at build time, the Zig, Rust and engine downloads inside the sandbox) or runs: that needs a Linux machine.
#
# --container-build tries the real build from a Mac: in the same image, in a privileged container (flatpak-builder needs
# bubblewrap, which needs the privilege; Docker Desktop's Linux VM gives it), it installs the GNOME runtime, the SDK and
# the two extensions from Flathub into the Docker volume `holzwave-flatpak-data` (about 3 GB, kept between runs), builds the
# manifest with the working tree as source (without target, .git, node_modules, .planning) into the volume
# `holzwave-flatpak-build`, and checks the result: the binary and the three desktop files are installed, Zig is not, and
# `ldd` finds every library of the binary inside the runtime. The build step has NO network: flatpak-builder first downloads
# every declared source (the two Zig archives, the two Rust archives, the four engine release files, the Cargo crates and the npm
# packages, each pinned by a hash or a commit) on the host side, and then runs each module in a sandbox that has no network, because no module
# asks for it. A build that succeeds shows that nothing in the build step needed the network; one more inspection looks at the
# log: between the start of the holzwave module and the end of its build there must be no line of cargo or npm that downloads
# (`Downloading`, `Fetching`, `Updating crates.io index`, `Updating git repository`), and only then is `flatpak-container-build:
# offline` printed. The script prints `flatpak-container-build: ok` as its last line only when every inspection passed. The
# container has the architecture of the Docker VM (arm64 on an Apple Silicon Mac), so it builds with the aarch64 Zig archive of
# the manifest: it proves the manifest, the runtime and the SDK extensions, the offline sources and the source build, not the
# x86_64 archive (Flathub builds that) and not a run (no display, no host to spawn on). Nothing is exported, signed or published.
# On a Docker VM with less than 12 GiB of memory the container sees four CPUs (HOLZWAVE_FLATPAK_CPUS=<n> chooses, 0 means all), because
# the engine build and cargo start one job per CPU.
# The build takes a quarter of an hour or more on a cold cache; `docker volume rm holzwave-flatpak-build holzwave-flatpak-data`
# forgets everything.
#
# --engine-offline is the proof that the terminal engine (libghostty-vt) builds the way the Flatpak builds it: by
# scripts/engine.sh, from the four declared release files of the manifest (the source archive, the archive of its
# dependencies and the signature of each, with the names and SHA-256 values of packaging/engine/pin.txt), with no network.
# Flathub forbids network access during a build, so every file is named and hashed in advance. The mode generates no file.
# Stage A has the network: it downloads the four files from the addresses of the manifest into target/flatpak-engine/downloads,
# compares each with the SHA-256 value of the manifest before anything else reads it (what flatpak-builder does before it
# cuts the network), and fetches the Cargo crates (`cargo fetch --locked`) in a container of the image of
# scripts/linux-container-test.sh; the verifier of scripts/engine.sh is built from those crates. Stage B runs
# `docker run --network none` and first tries to reach the release host, which must fail. Then it runs `sh scripts/engine.sh
# build` with HOLZWAVE_ENGINE_OFFLINE=1 over the four files, which are mounted read-only (the script checks each file against
# the pin and the upstream signature again before it unpacks anything, and builds the engine with Zig), and `cargo build
# --locked --offline --release -p libghostty-vt-sys` must link against the prefix that `sh scripts/engine.sh path` prints,
# which must hold lib/libghostty-vt.a and include/ghostty/vt.h. The prefix is copied to
# target/flatpak-engine/stage-b/engine-prefix for --app-cli-free. It prints `flatpak-engine-offline: ok` as its last line only
# then. Only the architecture of the Docker VM is built (arm64 on an Apple Silicon Mac): Zig 0.17 crashes in the emulated
# amd64 container, so the x86_64 engine build is not run and is untried. It does not build the app, run a Flatpak or run
# flatpak-builder. It writes only below target/flatpak-engine/ and into the cargo volumes of scripts/linux-container-test.sh;
# it publishes and signs nothing.
#
# --app-cli-free answers a question of the Flatpak build: whether the app can be compiled with plain cargo, without the
# Tauri CLI (a prebuilt native npm package), and still be the real app with its page embedded and not a development build
# that waits for a dev server. It needs the engine prefix that --engine-offline leaves (run that first) and mounts it read-only
# as GHOSTTY_DIR. In one container (image `holzwave-flatpak-app`: the image of scripts/linux-container-test.sh plus Node from nodejs.org, checked against the sha256 of
# packaging/toolchain/pin.txt) it builds the app twice into separate target folders of the volume `holzwave-flatpak-app-target`, with the network
# on: once through the CLI the way the release scripts do it (`tauri build --no-bundle -v -- --locked`, whose verbose output
# prints the cargo command it runs and the page step it runs first) and once with the page built without the CLI
# (`npm run build`) and plain cargo with the flags of that printed command, plus `--offline` and `-p holzwave-app`, with the
# engine of that prefix. In both builds the output file of the app's build script must carry the check-cfg line of the Tauri build script and lack the line `cargo:rustc-cfg=dev` (Tauri sets it for a development build). It
# prints `app-cli-free: ok` as its last line only when it is absent in both, and then writes the plain command, with the CLI's own
# command in comment lines above it, to packaging/flatpak/generated/app-build-command.txt (GENERATED by this mode: do not
# edit it, the owner may regenerate it by running the mode again). Otherwise it fails and says which of the two commands made
# a development build. Only the architecture of the Docker VM is built (arm64 on an Apple Silicon Mac); the app is not
# started, and the plain build is not run with the network cut (the cargo volumes are warm, so it fetches nothing, but nothing
# proves that). It writes only below target/flatpak-app/, the one generated file and the Docker volumes; it publishes and signs
# nothing.
#
# The default mode is for the owner's Linux machine: it checks that `flatpak` and `flatpak-builder` exist and that the
# GNOME runtime, SDK and the two SDK extensions of the manifest are installed (and says how to install them), then
# builds with `flatpak-builder --user --install --force-clean` and prints how to run the result. flatpak-builder downloads the
# declared sources first (that is the only use of the network); the build steps themselves have none. It writes only
# below target/ (the build directory and flatpak-builder's state directory) and into the user's Flatpak installation;
# it pushes, signs, tags and publishes nothing.
#
# Exit status: 0 when it passed (--check) or built, 1 when a validator failed or the build failed, 2 when a tool is
# missing (Docker, flatpak, flatpak-builder, a runtime) or the usage is wrong. A missing tool is a failed gate, never a
# skip.

APP_ID=ch.holzcloud.holzwave
RUNTIME_VERSION=51
EXTENSION_VERSION=26.08
IMAGE=holzwave-flatpak-check
BASE_IMAGE=ubuntu:26.04

here=$(cd "$(dirname "$0")" && pwd)
root=$(dirname "$here")
dir="$root/packaging/flatpak"
manifest="$dir/$APP_ID.yml"

mode=build
case "${1:-}" in
    "") ;;
    --check) mode=check ;;
    --container-build) mode=container ;;
    --engine-offline) mode=engine ;;
    --app-cli-free) mode=appcli ;;
    *)
        echo "usage: sh scripts/build-flatpak.sh [--check | --container-build | --engine-offline | --app-cli-free]" >&2
        exit 2
        ;;
esac
if [ $# -gt 1 ]; then
    echo "usage: sh scripts/build-flatpak.sh [--check | --container-build | --engine-offline | --app-cli-free]" >&2
    exit 2
fi

for file in "$APP_ID.yml" "$APP_ID.metainfo.xml" "$APP_ID.desktop"; do
    if [ ! -f "$dir/$file" ]; then
        echo "flatpak: packaging/flatpak/$file is missing" >&2
        exit 2
    fi
done

# ---- --check ---------------------------------------------------------------------------------------------------

build_image() {
    echo "+ docker build -t $IMAGE (Dockerfile from stdin)"
    docker build -t "$IMAGE" --build-arg "BASE_IMAGE=$BASE_IMAGE" - <<'DOCKERFILE'
ARG BASE_IMAGE=ubuntu:26.04
FROM ${BASE_IMAGE}
ENV DEBIAN_FRONTEND=noninteractive
RUN apt-get update \
    && apt-get install -y --no-install-recommends appstream binutils ca-certificates desktop-file-utils elfutils flatpak \
        flatpak-builder git jq libarchive-tools patch xz-utils zstd \
    && rm -rf /var/lib/apt/lists/*
RUN flatpak remote-add --system --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo
DOCKERFILE
}

# What runs in the container: the three validators. `fail` stops the run, so the end is reached only when all passed.
CHECK=$(
    cat <<'CHECK'
set -u
fail() {
    echo "flatpak-check: FAILED: $*" >&2
    exit 1
}
id=ch.holzcloud.holzwave
cd /tmp || exit 1

echo "== flatpak-builder --show-manifest"
flatpak-builder --show-manifest "/pk/$id.yml" >manifest.json 2>manifest.err || fail "flatpak-builder cannot read the manifest: $(cat manifest.err)"
[ ! -s manifest.err ] || fail "flatpak-builder warns about the manifest: $(cat manifest.err)"
jq -e --arg id "$id" '.id == $id' manifest.json >/dev/null || fail "the parsed manifest has another application id"
jq -e '.["finish-args"] | index("--talk-name=org.freedesktop.Flatpak")' manifest.json >/dev/null || fail "the parsed manifest has no host-command permission"
jq -e '(.modules | length) >= 2' manifest.json >/dev/null || fail "the parsed manifest has fewer modules than expected"
echo "manifest: ok ($(jq -r '.runtime + "//" + .["runtime-version"]' manifest.json))"

echo "== appstreamcli validate --no-net"
appstreamcli validate --no-net "/pk/$id.metainfo.xml" || fail "appstreamcli validate"

echo "== desktop-file-validate"
desktop-file-validate "/pk/$id.desktop" || fail "desktop-file-validate"
echo "desktop file: ok"
CHECK
)

check() {
    if ! command -v docker >/dev/null 2>&1; then
        echo "flatpak-check: docker is missing: install Docker Desktop" >&2
        exit 2
    fi
    if ! docker info >/dev/null 2>&1; then
        echo "flatpak-check: the Docker daemon does not answer: start Docker Desktop" >&2
        exit 2
    fi
    if ! docker image inspect "$IMAGE" >/dev/null 2>&1; then
        build_image || {
            echo "flatpak-check: the image build failed" >&2
            exit 1
        }
    fi
    echo "+ docker run $IMAGE (three validators)"
    docker run --rm -v "$dir":/pk:ro "$IMAGE" sh -c "$CHECK" || {
        echo "flatpak-check: FAILED" >&2
        exit 1
    }
    echo "flatpak-check: ok"
}

# ---- --container-build -----------------------------------------------------------------------------------------

# What runs in the privileged container, with the working tree unpacked to /work.
BUILD=$(
    cat <<'BUILD'
set -u
fail() {
    echo "flatpak-container-build: FAILED: $*" >&2
    exit 1
}
id=ch.holzcloud.holzwave
ext=26.08
gnome=51
# The working tree is the standard input; it is read first and to the end.
mkdir -p /work && tar -x --no-same-owner -C /work 2>/dev/null || fail "unpacking the working tree"
echo "+ flatpak install (the runtime and the SDK extensions; kept in the volume)"
flatpak install --system -y --noninteractive flathub "org.gnome.Platform//$gnome" "org.gnome.Sdk//$gnome" \
    "org.freedesktop.Sdk.Extension.rust-stable//$ext" "org.freedesktop.Sdk.Extension.node26//$ext" </dev/null || fail "installing the runtime and the extensions"
echo "+ flatpak-builder (the declared sources are downloaded first; the build steps have no network; a quarter of an hour on a cold cache)"
{
    flatpak-builder --disable-rofiles-fuse --state-dir=/build/state --force-clean /build/out "/work/packaging/flatpak/$id.yml"
    echo $? >/tmp/flatpak-builder.status
} 2>&1 | tee /build/build.log
[ "$(cat /tmp/flatpak-builder.status)" = 0 ] || fail "flatpak-builder (the last lines of its output are above)"

echo "== the result"
out=/build/out/files
[ -x "$out/bin/holzwave-app" ] || fail "no binary in /app/bin"
for file in "share/applications/$id.desktop" "share/metainfo/$id.metainfo.xml" "share/icons/hicolor/128x128/apps/$id.png"; do
    [ -f "$out/$file" ] || fail "$file is not installed"
done
[ ! -e "$out/opt/zig" ] || fail "Zig is still in the app (a build tool must not ship)"
ls -l "$out/bin/holzwave-app"
missing=$(flatpak-builder --disable-rofiles-fuse --state-dir=/build/state --run /build/out "/work/packaging/flatpak/$id.yml" ldd /app/bin/holzwave-app 2>&1 | grep 'not found')
[ -z "$missing" ] || fail "libraries the runtime does not have: $missing"
echo "ldd: every library of the binary is in the runtime"

# The log of the holzwave module, from its start to the end of its build commands: cargo and npm must not have downloaded
# anything there. (The sources were downloaded before, by flatpak-builder; those lines lie outside this part of the log.)
awk '/^Building module holzwave in /{on=1} on{print} on&&/^Cleaning up|^Committing stage build|^Pruning cache/{exit}' /build/build.log >/tmp/holzwave-module.log
[ -s /tmp/holzwave-module.log ] || fail "the log has no part for the holzwave module"
grep -q 'cargo build' /tmp/holzwave-module.log || fail "the log of the holzwave module shows no cargo build (is the log complete?)"
downloads=$(grep -E '(^|[[:space:]])(Downloading|Fetching|Updating crates\.io index|Updating git repository)([[:space:]]|$)' /tmp/holzwave-module.log || true)
[ -z "$downloads" ] || fail "the holzwave module downloaded during its build: $downloads"
echo "the log of the holzwave module ($(wc -l </tmp/holzwave-module.log | tr -d ' ') lines) has no download line"
echo "flatpak-container-build: offline"
BUILD
)

container_build() {
    if ! command -v docker >/dev/null 2>&1; then
        echo "flatpak-container-build: docker is missing: install Docker Desktop" >&2
        exit 2
    fi
    if ! docker info >/dev/null 2>&1; then
        echo "flatpak-container-build: the Docker daemon does not answer: start Docker Desktop" >&2
        exit 2
    fi
    if ! docker image inspect "$IMAGE" >/dev/null 2>&1; then
        build_image || {
            echo "flatpak-container-build: the image build failed" >&2
            exit 1
        }
    fi
    # The build compiles the engine with Zig and the app with cargo, and both start as many jobs as they see CPUs. On a Docker VM
    # with less than 12 GiB that is too much memory, so the container sees four CPUs there (HOLZWAVE_FLATPAK_CPUS=<n> chooses another
    # number, and a value of 0 leaves the container all of them).
    cpus=${HOLZWAVE_FLATPAK_CPUS:-}
    if [ -z "$cpus" ]; then
        memory=$(docker info --format '{{.MemTotal}}' 2>/dev/null || echo 0)
        if [ "${memory:-0}" -gt 0 ] 2>/dev/null && [ "$memory" -lt 12884901888 ]; then
            cpus=4
            echo "flatpak-container-build: the Docker VM has less than 12 GiB of memory: the container sees $cpus CPUs"
        fi
    fi
    case "$cpus" in
        '' | 0) cpuset= ;;
        *[!0-9]*) echo "flatpak-container-build: HOLZWAVE_FLATPAK_CPUS must be a number: $cpus" >&2; exit 2 ;;
        *) cpuset="--cpuset-cpus=0-$((cpus - 1))" ;;
    esac
    echo "+ docker run --privileged $IMAGE (install the runtime, build, inspect)"
    code=$(mktemp "${TMPDIR:-/tmp}/holzwave-flatpak-code.XXXXXX") || exit 2
    COPYFILE_DISABLE=1 tar -c -C "$root" --exclude ./target --exclude ./.git --exclude node_modules --exclude ./.planning \
        --exclude ./app/dist . 2>/dev/null |
        {
            docker run --rm -i --privileged ${cpuset:+"$cpuset"} \
                -v holzwave-flatpak-data:/var/lib/flatpak \
                -v holzwave-flatpak-build:/build \
                "$IMAGE" sh -c "$BUILD"
            echo $? >"$code"
        }
    status=$(cat "$code")
    rm -f "$code"
    if [ "$status" != 0 ]; then
        echo "flatpak-container-build: FAILED (docker exit $status)" >&2
        exit 1
    fi
    echo "flatpak-container-build: ok"
}

# ---- --engine-offline ------------------------------------------------------------------------------------------

ENGINE_IMAGE=holzwave-linux-test

# The sha256 of a file, with the tool this machine has.
file_sha256() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$1" | cut -d' ' -f1
    else
        shasum -a 256 "$1" | cut -d' ' -f1
    fi
}

# The value of a key of the engine pin (packaging/engine/pin.txt).
engine_pin() {
    sed -n "s/^$1=//p" "$root/packaging/engine/pin.txt"
}

# The engine files that the manifest declares: one `url<TAB>sha256` line for each `type: file` source whose dest is
# engine-downloads.
engine_declared() {
    awk '
        function flush() {
            if (kind == "file" && dest == "engine-downloads") print url "\t" sha
            kind = ""; url = ""; sha = ""; dest = ""
        }
        /^      - / { flush() }
        /^      - type: / { kind = $3 }
        /^        url: / { url = $2 }
        /^        sha256: / { sha = $2 }
        /^        dest: / { dest = $2 }
        /^    build-commands:/ { flush() }
        END { flush() }
    ' "$manifest"
}

# Stage A, with the network: the Cargo crates of the verifier and of the binding go into the cargo volumes. The working tree
# is the standard input.
STAGE_A=$(
    cat <<'STAGE_A'
set -u
fail() {
    echo "flatpak-engine-offline: FAILED: stage A: $*" >&2
    exit 1
}
tar -x --no-same-owner --warning=no-unknown-keyword -C /work || fail "unpacking the working tree"
cd /work || exit 1
host=$(rustc -vV | sed -n 's/^host: //p')
echo "+ cargo fetch --locked (warms the cargo volumes for stage B)"
cargo fetch --locked --target "$host" || fail "cargo fetch"
STAGE_A
)

# Stage B, with the network cut: the engine from the four declared files only. A container that could still reach the network
# would not prove anything, so it is tried first. The four files are at /engine-downloads (read-only), the results go to /out.
STAGE_B=$(
    cat <<'STAGE_B'
set -u
fail() {
    echo "flatpak-engine-offline: FAILED: stage B: $*" >&2
    exit 1
}
if curl --silent --show-error --max-time 5 --output /dev/null https://release.files.ghostty.org/ 2>/dev/null; then
    fail "the network is not cut"
fi
echo "stage B: the network is cut (no connection to release.files.ghostty.org)"
tar -x --no-same-owner --warning=no-unknown-keyword -C /work || fail "unpacking the working tree"
cd /work || exit 1
export HOLZWAVE_ENGINE_DOWNLOADS=/engine-downloads HOLZWAVE_ENGINE_OFFLINE=1 HOLZWAVE_ENGINE_ROOT=/work/engine-root
export CARGO_NET_OFFLINE=true CARGO_TARGET_DIR=/tmp/engine-target
echo "+ sh scripts/engine.sh build (HOLZWAVE_ENGINE_OFFLINE=1, no network)"
sh scripts/engine.sh build >/tmp/engine-build.out || fail "scripts/engine.sh build"
GHOSTTY_DIR=$(sh scripts/engine.sh path) || fail "scripts/engine.sh path"
export GHOSTTY_DIR
[ "$GHOSTTY_DIR" = "$(tail -n 1 /tmp/engine-build.out)" ] || fail "build and path name different folders: $GHOSTTY_DIR"
[ -s "$GHOSTTY_DIR/lib/libghostty-vt.a" ] || fail "the engine prefix has no lib/libghostty-vt.a"
[ -f "$GHOSTTY_DIR/include/ghostty/vt.h" ] || fail "the engine prefix has no include/ghostty/vt.h"
ls -l "$GHOSTTY_DIR/lib/libghostty-vt.a"
echo "+ cargo build --locked --offline --release -p libghostty-vt-sys (GHOSTTY_DIR=$GHOSTTY_DIR)"
cargo build --locked --offline --release -p libghostty-vt-sys || fail "the binding does not build against the engine prefix"
rm -rf /out/engine-prefix
cp -a "$GHOSTTY_DIR" /out/engine-prefix || fail "copying the engine prefix out"
echo "stage B: the engine was built from the four declared files with no network, and the binding links it"
STAGE_B
)

# The working tree as a tar stream (as scripts/linux-container-test.sh sends it, without .git and without .engine).
engine_tree_stream() {
    COPYFILE_DISABLE=1 tar -c -C "$root" --exclude target --exclude .git --exclude node_modules --exclude .planning --exclude .engine .
}

# Run one stage in a container: engine_container <stage> <script> <docker arguments...>. The cargo volumes are those of
# scripts/linux-container-test.sh; the target directory of the build is inside the container, so each stage builds from nothing.
engine_container() {
    stage=$1
    script=$2
    shift 2
    code=$(mktemp "${TMPDIR:-/tmp}/holzwave-engine-code.XXXXXX") || exit 2
    engine_tree_stream | {
        docker run --rm -i --init \
            -v holzwave-linux-cargo-registry:/root/.cargo/registry \
            -v holzwave-linux-cargo-git:/root/.cargo/git \
            -e CARGO_TERM_COLOR=never \
            "$@" \
            "$ENGINE_IMAGE" sh -c "$script"
        echo $? >"$code"
    }
    status=$(cat "$code")
    rm -f "$code"
    if [ "$status" != 0 ]; then
        echo "flatpak-engine-offline: FAILED: stage $stage (docker exit $status)" >&2
        exit 1
    fi
}

engine_offline() {
    for tool in docker curl tar awk; do
        if ! command -v "$tool" >/dev/null 2>&1; then
            echo "flatpak-engine-offline: $tool is missing" >&2
            exit 2
        fi
    done
    if ! docker info >/dev/null 2>&1; then
        echo "flatpak-engine-offline: the Docker daemon does not answer: start Docker Desktop" >&2
        exit 2
    fi
    started=$(date +%s)
    work="$root/target/flatpak-engine"
    downloads="$work/downloads"
    base=$(engine_pin base-url)
    source_file=$(engine_pin source-file)
    source_sha=$(engine_pin source-sha256)
    deps_file=$(engine_pin deps-file)
    deps_sha=$(engine_pin deps-sha256)
    declared=$(engine_declared)
    if [ -z "$base" ] || [ -z "$source_file" ] || [ -z "$deps_file" ] || [ "$(printf '%s\n' "$declared" | grep -c .)" != 4 ]; then
        echo "flatpak-engine-offline: FAILED: the manifest must declare exactly four engine files (dest engine-downloads), and the pin must name the release" >&2
        exit 1
    fi

    echo "== stage A (network on): the four declared files, each checked against the manifest, and the cargo crates"
    rm -rf "$downloads" "$work/stage-b"
    mkdir -p "$downloads" "$work/stage-b" || exit 1
    tab=$(printf '\t')
    names=''
    while IFS="$tab" read -r url sha; do
        name=${url##*/}
        case "$url" in
            "$base"*) ;;
            *)
                echo "flatpak-engine-offline: FAILED: $url is not below the release folder of the pin ($base)" >&2
                exit 1
                ;;
        esac
        case "$name" in
            "" | .* | */*)
                echo "flatpak-engine-offline: FAILED: an odd file name in $url" >&2
                exit 1
                ;;
        esac
        if [ "${#sha}" != 64 ] || [ -n "$(printf '%s' "$sha" | tr -d '0-9a-f')" ]; then
            echo "flatpak-engine-offline: FAILED: the manifest has no sha256 of 64 lower-case hex digits for $name" >&2
            exit 1
        fi
        echo "+ curl $url"
        curl --proto '=https' --tlsv1.2 -fsSL --max-filesize 20000000 -o "$downloads/$name" "$url" || {
            echo "flatpak-engine-offline: FAILED: the download of $url failed" >&2
            exit 1
        }
        got=$(file_sha256 "$downloads/$name")
        if [ "$got" != "$sha" ]; then
            echo "flatpak-engine-offline: FAILED: sha256 of $url is $got, the manifest says $sha" >&2
            exit 1
        fi
        echo "$name: sha256 is the one of the manifest"
        names="$names $name"
    done <<EOF
$declared
EOF
    # The manifest and the pin name the same four files, and the two archives have the pinned hash.
    for name in "$source_file" "$source_file.minisig" "$deps_file" "$deps_file.minisig"; do
        case " $names " in
            *" $name "*) ;;
            *)
                echo "flatpak-engine-offline: FAILED: the manifest does not declare $name of the pin" >&2
                exit 1
                ;;
        esac
    done
    if [ "$(file_sha256 "$downloads/$source_file")" != "$source_sha" ] || [ "$(file_sha256 "$downloads/$deps_file")" != "$deps_sha" ]; then
        echo "flatpak-engine-offline: FAILED: an archive of the manifest has another sha256 than packaging/engine/pin.txt" >&2
        exit 1
    fi

    # The image with Rust and Zig 0.17.1, always the native architecture (no amd64 emulation: Zig crashes in it).
    HOLZWAVE_LINUX_ARCH= sh "$here/linux-container-test.sh" image || {
        echo "flatpak-engine-offline: the image $ENGINE_IMAGE could not be built" >&2
        exit 1
    }
    echo "+ docker run $ENGINE_IMAGE (stage A: cargo fetch, network on)"
    engine_container A "$STAGE_A"

    echo "== stage B (--network none): scripts/engine.sh over the four files, then the binding against the prefix"
    echo "+ docker run --network none $ENGINE_IMAGE (stage B)"
    engine_container B "$STAGE_B" --network none -v "$downloads":/engine-downloads:ro -v "$work/stage-b":/out
    [ -s "$work/stage-b/engine-prefix/lib/libghostty-vt.a" ] && [ -f "$work/stage-b/engine-prefix/include/ghostty/vt.h" ] || {
        echo "flatpak-engine-offline: FAILED: the engine prefix is not in target/flatpak-engine/stage-b/engine-prefix" >&2
        exit 1
    }
    finished=$(date +%s)
    echo "engine build: arm64 only ($(docker run --rm "$ENGINE_IMAGE" uname -m)); the x86_64 engine build was not run"
    echo "time: $((finished - started)) seconds for the whole mode"
    echo "flatpak-engine-offline: ok"
}

# ---- --app-cli-free --------------------------------------------------------------------------------------------

APP_IMAGE=holzwave-flatpak-app
NODE_VERSION=26.15.1

# The SHA-256 of rustup-init or of a Node archive, from packaging/toolchain/pin.txt (the image build has no copy of the tree). A
# missing or malformed value stops the reader; the image build refuses an empty one too.
toolchain_pinned() {
    sha=$(sed -n "s/^$1=//p" "$root/packaging/toolchain/pin.txt")
    case "$sha" in
        *[!0-9a-f]* | "")
            echo "app-cli-free: packaging/toolchain/pin.txt has no plain checksum for $1: '$sha'" >&2
            return 1
            ;;
    esac
    [ "${#sha}" -eq 64 ] || {
        echo "app-cli-free: packaging/toolchain/pin.txt has a checksum of the wrong length for $1" >&2
        return 1
    }
    printf '%s\n' "$sha"
}

# The image of the engine build plus Node (nodejs.org, checked against the sha256 of packaging/toolchain/pin.txt for the
# container's architecture), for the page build and the Tauri CLI. Nothing downloaded here enters the repository.
build_app_image() {
    echo "+ docker build -t $APP_IMAGE (Dockerfile from stdin)"
    docker build -t "$APP_IMAGE" --build-arg "BASE_IMAGE=$ENGINE_IMAGE" --build-arg "NODE_VERSION=$NODE_VERSION" \
        --build-arg "NODE_SHA256_X64=$(toolchain_pinned node-linux-x64)" --build-arg "NODE_SHA256_ARM64=$(toolchain_pinned node-linux-arm64)" - <<'DOCKERFILE'
ARG BASE_IMAGE
FROM ${BASE_IMAGE}
ARG NODE_VERSION
ARG NODE_SHA256_X64
ARG NODE_SHA256_ARM64
RUN set -eu; \
    case "$(uname -m)" in aarch64) arch=arm64 ;; x86_64) arch=x64 ;; \
        *) echo "unsupported architecture $(uname -m)" >&2; exit 1 ;; esac; \
    case "$arch" in arm64) sha="$NODE_SHA256_ARM64" ;; x64) sha="$NODE_SHA256_X64" ;; esac; \
    case "$sha" in *[!0-9a-f]* | "") echo "no plain Node checksum for $arch: $sha" >&2; exit 1 ;; esac; \
    test "${#sha}" -eq 64; \
    name="node-v${NODE_VERSION}-linux-${arch}.tar.xz"; \
    base="https://nodejs.org/dist/v${NODE_VERSION}"; \
    curl --proto '=https' --tlsv1.2 -fsSL -o "/tmp/$name" "$base/$name"; \
    echo "$sha  /tmp/$name" | sha256sum -c -; \
    mkdir /opt/node; \
    tar -xJf "/tmp/$name" -C /opt/node --strip-components=1; \
    rm "/tmp/$name"; \
    ln -s /opt/node/bin/node /usr/local/bin/node; \
    ln -s /opt/node/bin/npm /usr/local/bin/npm; \
    test "$(node --version)" = "v${NODE_VERSION}"
LABEL ch.holzcloud.holzwave.node="${NODE_VERSION}"
DOCKERFILE
}

# What runs in the container, with the working tree unpacked to /work, the engine prefix of --engine-offline at /engine-prefix
# (GHOSTTY_DIR, read-only), the target folders in the volume /target-store and the results in /out. Build 1 is the Tauri CLI's,
# build 2 is plain cargo with the flags of the first.
APP_INNER=$(
    cat <<'APP_INNER'
set -u
fail() {
    echo "app-cli-free: FAILED: $*" >&2
    exit 1
}
cd /work || exit 1
cp app/src-tauri/Cargo.toml /tmp/Cargo.toml.orig
cp Cargo.lock /tmp/Cargo.lock.orig
export CARGO_TERM_COLOR=never
echo "+ npm ci (the Tauri CLI is an npm package with a native binary)"
(cd app && npm ci --ignore-scripts --no-audit --no-fund) || fail "npm ci"

# The output file of the app's own build script holds the line `cargo:rustc-cfg=dev` exactly when Tauri was told this is a
# development build. The check-cfg line proves that the file is the one of the Tauri build script and not another.
dev_check() { # dev_check <label> <target folder>
    file=$(ls -t "$2"/release/build/holzwave-app-*/output 2>/dev/null | head -n 1)
    [ -n "$file" ] || fail "$1: no output file of the app's build script below $2"
    grep -qx 'cargo:rustc-check-cfg=cfg(dev)' "$file" || fail "$1: $file is not the output of the Tauri build script"
    if grep -qx 'cargo:rustc-cfg=dev' "$file"; then
        echo "$1: DEVELOPMENT build (the build script output has cargo:rustc-cfg=dev)"
        return 1
    fi
    echo "$1: not a development build (no cargo:rustc-cfg=dev in $file)"
    return 0
}

echo "== build 1: the Tauri CLI, as the release scripts run it (tauri build --no-bundle -v)"
CARGO_TARGET_DIR=/target-store/cli npm --prefix app run tauri -- build --no-bundle -v -- --locked >/tmp/cli-build.log 2>&1 || {
    tail -n 30 /tmp/cli-build.log >&2
    fail "tauri build (the whole log is target/flatpak-app/cli-build.log)"
}
cp /tmp/cli-build.log /out/cli-build.log
commands=$(sed -n 's/^ *Running \[tauri_cli\] Command `\(cargo build [^`]*\)`$/\1/p' /tmp/cli-build.log | sort -u)
[ -n "$commands" ] && [ "$(printf '%s\n' "$commands" | wc -l | tr -d ' ')" = 1 ] || fail "the CLI printed no single cargo build command: see target/flatpak-app/cli-build.log"
printf '%s\n' "$commands" >/out/cli-command.txt
sed -n 's/^ *Running \[tauri_cli::helpers\] beforeBuildCommand `\(.*\)`$/\1/p' /tmp/cli-build.log >/out/cli-page-command.txt
# The CLI rewrites the manifest of the app (it adds an empty feature list); the copy is put back for build 2.
diff -u /tmp/Cargo.toml.orig app/src-tauri/Cargo.toml >/out/cli-manifest-rewrite.diff
cp /tmp/Cargo.toml.orig app/src-tauri/Cargo.toml
cp /tmp/Cargo.lock.orig Cargo.lock
echo "the CLI ran: $commands"
cli_ok=0
dev_check "build 1 (CLI)" /target-store/cli || cli_ok=1

echo "== build 2: plain cargo, the page without the CLI, the flags of the CLI's command, --offline, -p holzwave-app"
rm -rf app/dist
npm --prefix app run build >/tmp/page-build.log 2>&1 || {
    tail -n 30 /tmp/page-build.log >&2
    fail "the page build without the CLI (npm run build: tsc, the copy script, the editor vendoring script)"
}
[ -f app/dist/index.html ] || fail "the page build left no app/dist/index.html"
plain="$commands --offline -p holzwave-app"
printf '%s\n' "$plain" >/out/plain-command.txt
echo "+ $plain"
# The environment of the command: GHOSTTY_DIR is the engine prefix of the offline engine build (set for the container, so the
# CLI build used it too); the cargo home is the volume that the CLI build filled.
if ! env CARGO_TARGET_DIR=/target-store/plain GHOSTTY_DIR=/engine-prefix \
    sh -c "$plain" >/tmp/plain-build.log 2>&1; then
    tail -n 40 /tmp/plain-build.log >&2
    fail "the plain cargo build (the whole log is target/flatpak-app/plain-build.log)"
fi
cp /tmp/plain-build.log /out/plain-build.log
plain_ok=0
dev_check "build 2 (plain cargo)" /target-store/plain || plain_ok=1
ls -l /target-store/cli/release/holzwave-app /target-store/plain/release/holzwave-app
if [ "$cli_ok" = 0 ] && [ "$plain_ok" = 0 ]; then
    echo ok >/out/verdict.txt
else
    echo "cli=$cli_ok plain=$plain_ok" >/out/verdict.txt
fi
APP_INNER
)

app_cli_free() {
    for tool in docker tar; do
        if ! command -v "$tool" >/dev/null 2>&1; then
            echo "app-cli-free: $tool is missing" >&2
            exit 2
        fi
    done
    if ! docker info >/dev/null 2>&1; then
        echo "app-cli-free: the Docker daemon does not answer: start Docker Desktop" >&2
        exit 2
    fi
    prefix="$root/target/flatpak-engine/stage-b/engine-prefix"
    if [ ! -f "$prefix/lib/libghostty-vt.a" ] || [ ! -f "$prefix/include/ghostty/vt.h" ]; then
        echo "app-cli-free: the engine prefix is missing: run  sh scripts/build-flatpak.sh --engine-offline  first" >&2
        exit 2
    fi
    HOLZWAVE_LINUX_ARCH= sh "$here/linux-container-test.sh" image || {
        echo "app-cli-free: the image $ENGINE_IMAGE could not be built" >&2
        exit 1
    }
    # The image is derived from the engine image, so it is built again when Node or the Rust or Zig of its base changed (it
    # carries the labels of the base it was built on).
    label() { docker image inspect -f "{{index .Config.Labels \"ch.holzcloud.holzwave.$2\"}}" "$1" 2>/dev/null; }
    app_image_current=0
    if [ "$(label "$APP_IMAGE" node)" = "$NODE_VERSION" ]; then
        app_image_current=1
        for tool in rust zig; do
            [ -n "$(label "$ENGINE_IMAGE" "$tool")" ] && [ "$(label "$APP_IMAGE" "$tool")" = "$(label "$ENGINE_IMAGE" "$tool")" ] || app_image_current=0
        done
    fi
    [ "$app_image_current" = 1 ] ||
        build_app_image || {
        echo "app-cli-free: the image $APP_IMAGE could not be built" >&2
        exit 1
    }
    out="$root/target/flatpak-app"
    rm -rf "$out"
    mkdir -p "$out" || exit 1
    echo "+ docker run $APP_IMAGE (two builds of the app, network on)"
    code=$(mktemp "${TMPDIR:-/tmp}/holzwave-app-code.XXXXXX") || exit 2
    engine_tree_stream | {
        docker run --rm -i --init \
            -v holzwave-linux-cargo-registry:/root/.cargo/registry \
            -v holzwave-linux-cargo-git:/root/.cargo/git \
            -v holzwave-flatpak-app-target:/target-store \
            -v holzwave-linux-npm:/root/.npm \
            -v "$prefix":/engine-prefix:ro \
            -v "$out":/out \
            -e GHOSTTY_DIR=/engine-prefix \
            -e CARGO_TERM_COLOR=never \
            ${CARGO_BUILD_JOBS:+-e CARGO_BUILD_JOBS="$CARGO_BUILD_JOBS"} \
            "$APP_IMAGE" sh -c 'mkdir -p /work && tar -x --no-same-owner --warning=no-unknown-keyword -C /work && exec sh -c "$1"' sh "$APP_INNER"
        echo $? >"$code"
    }
    status=$(cat "$code")
    rm -f "$code"
    if [ "$status" != 0 ]; then
        echo "app-cli-free: FAILED (docker exit $status)" >&2
        exit 1
    fi
    cli_command=$(cat "$out/cli-command.txt")
    plain_command=$(cat "$out/plain-command.txt")
    if [ "$(cat "$out/verdict.txt")" != ok ]; then
        echo "app-cli-free: FAILED: a build is a development build ($(cat "$out/verdict.txt")); the CLI ran: $cli_command; plain cargo ran: $plain_command" >&2
        echo "app-cli-free: the Flatpak build then needs the Tauri CLI (a pinned npm package)" >&2
        exit 1
    fi
    generated="$dir/generated"
    mkdir -p "$generated" || exit 1
    {
        echo "# GENERATED by scripts/build-flatpak.sh --app-cli-free: do not edit by hand. The owner may regenerate it by running"
        echo "# that mode again (Docker, network on, after --engine-offline)."
        echo "#"
        echo "# The Tauri CLI, run as \`tauri build --no-bundle -v -- --locked\`, printed this cargo command for the app (copied from"
        echo "# its verbose output):"
        echo "#   Command \`$cli_command\`"
        echo "# Its page step, run first, was: \`$(cat "$out/cli-page-command.txt")\`; the same page build runs without the CLI as \`npm --prefix app run build\`."
        echo "# The command below is that command with --offline and -p holzwave-app (the build is run from the repository root)."
        echo "# The build script output of the app has no cargo:rustc-cfg=dev line in either build, so the page is embedded and the"
        echo "# app does not wait for a development server."
        echo "# Environment the build needs: CARGO_HOME (a folder inside the build directory) and GHOSTTY_DIR (the engine prefix that"
        echo "# \`sh scripts/engine.sh build\` writes and \`sh scripts/engine.sh path\` prints)."
        echo "$plain_command"
    } >"$generated/app-build-command.txt.new" || exit 1
    mv "$generated/app-build-command.txt.new" "$generated/app-build-command.txt" || exit 1
    echo "the CLI ran:  $cli_command"
    echo "plain cargo:  $plain_command"
    echo "wrote packaging/flatpak/generated/app-build-command.txt (arm64 only; the app was not started and not built with the network cut)"
    echo "app-cli-free: ok"
}

# ---- the owner's Linux machine ---------------------------------------------------------------------------------

build() {
    if [ "$(uname -s)" != Linux ]; then
        echo "flatpak: this builds on Linux; on another system run: sh scripts/build-flatpak.sh --check" >&2
        exit 2
    fi
    for tool in flatpak flatpak-builder; do
        if ! command -v "$tool" >/dev/null 2>&1; then
            echo "flatpak: $tool is missing: install it with your package manager (https://flatpak.org/setup/)" >&2
            exit 2
        fi
    done
    missing=""
    for ref in "org.gnome.Platform//$RUNTIME_VERSION" "org.gnome.Sdk//$RUNTIME_VERSION" \
        "org.freedesktop.Sdk.Extension.rust-stable//$EXTENSION_VERSION" "org.freedesktop.Sdk.Extension.node26//$EXTENSION_VERSION"; do
        flatpak info "$ref" >/dev/null 2>&1 || missing="$missing $ref"
    done
    if [ -n "$missing" ]; then
        echo "flatpak: the runtime or an SDK extension of the manifest is not installed:$missing" >&2
        echo "  add Flathub once:  flatpak remote-add --user --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo" >&2
        echo "  then install:      flatpak install --user flathub$missing" >&2
        exit 2
    fi

    state="$root/target/flatpak-state"
    out="$root/target/flatpak-build"
    mkdir -p "$state" || exit 1
    echo "+ flatpak-builder --user --install --force-clean (the declared sources are downloaded first; the build steps have no network)"
    flatpak-builder --user --install --force-clean --state-dir="$state" "$out" "$manifest" || {
        echo "flatpak: the build failed: see the message above; if the Flatpak cannot be built, it moves out of 0.0.1 (docs/flatpak.md)" >&2
        exit 1
    }
    echo
    echo "flatpak: built and installed for the user. Run it with:"
    echo "  flatpak run $APP_ID"
    echo "then check the shell, job control, the SSH agent and the Secret Service by hand."
}

case "$mode" in
    check) check ;;
    container) container_build ;;
    engine) engine_offline ;;
    appcli) app_cli_free ;;
    *) build ;;
esac
