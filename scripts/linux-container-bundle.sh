#!/bin/sh
# SPDX-FileCopyrightText: 2026 holzcloud.ch
# SPDX-License-Identifier: GPL-3.0-only
# Build the Linux packages (deb and rpm, then the AppImage as a try) in a Docker container, from the Mac, and inspect
# them there.
#
#   sh scripts/linux-container-bundle.sh
#
# The page is built on the host first (`npm --prefix app run build`); the container gets the working tree (without
# target, .git, node_modules and .planning), runs `npm ci` for the Linux build of the Tauri CLI (the CLI binary in
# the Mac's node_modules is for macOS), and runs `tauri build --bundles deb,rpm` with the page's beforeBuildCommand
# removed, so the host-built app/dist is used. That the CLI merges tauri.linux.conf.json over tauri.conf.json is
# proven by this run: the desktop file in the package has the categories of the template, which the default
# template does not give.
#
# wsh is part of every package: the container builds the sidecar for its own triple (scripts/wsh-sidecar.sh) and the two
# static Linux builds (scripts/wsh-linux.sh, zig cc), and every `tauri build` gets the overlay
# app/src-tauri/tauri.wsh.conf.json, which installs `wsh` beside the app binary (/usr/bin/wsh, the folder a pane's PATH
# gets) and the two Linux builds as resources. The overlay is merged after the one that removes beforeBuildCommand.
#
# Inspected, any mismatch fails the script: the deb depends on WebKitGTK 4.1 and GTK 3, lists the binary, the desktop
# file and the icons, its desktop file has `Categories=System;TerminalEmulator;`, and it has no maintainer script
# (T-2.2-26); the rpm requires the matching libraries, lists the same files and has no script. Both hold `/usr/bin/wsh`,
# byte-identical to the sidecar that was built, and the two Linux wsh resources. Then the AppImage is
# tried with APPIMAGE_EXTRACT_AND_RUN=1 (a container has no FUSE) and its result is printed: `appimage: built` or
# `appimage: not built, <first error line>`. A build that fails does not fail the script (unless the AppImage is
# required, below): the AppImage is judged on the owner's machines.
#
# The tools that make the AppImage are pinned (packaging/appimage/pin.txt). scripts/appimage-tools.sh downloads and
# checks them on the host, the container gets them read-only and places them in the cache of Tauri's bundler before the
# first `tauri` call, and a mirror address on a closed port stands in for GitHub, so that nothing else can be fetched.
# Two gates fail the script whether or not the AppImage is required: a release download in the log of the AppImage step,
# and an AppImage that does not start with the pinned runtime.
#
# The image `holzwave-linux-bundle` is the image of scripts/linux-container-test.sh plus the packaging tools and
# Node (nodejs.org, verified against the sha256 of packaging/toolchain/pin.txt for the container's architecture). The cargo
# volumes of that script are reused, so a second run does not start from nothing; `docker volume rm
# holzwave-linux-npm` forgets the npm cache. The container is arm64 on an Apple Silicon Mac: a proxy for x86_64
# (package structure and dependencies, not the CPU). The packages are copied to target/linux-bundle/ (target is
# not in the repository); nothing is tagged, signed or published.
#
# The terminal engine is built for Linux inside the container by scripts/engine.sh, from the archives the Mac fetched and
# checked (see scripts/engine-container.sh); nothing downloads a Zig package, and the engine of the Mac never enters the
# container. Cargo on the Mac is needed for the check of the archives.
#
# Exit status: 0 when every inspection passed (the last line is "bundle-check: ok"), 1 when a build, a download or
# an inspection failed, 2 when a tool (Docker, npm, curl, sha256sum or shasum) is missing. A missing tool is a failed
# gate, never a skip.

NODE_VERSION=26.15.1

# HOLZWAVE_LINUX_ARCH=amd64 builds the packages as linux/amd64 (emulated on an Apple Silicon Mac, see
# scripts/linux-container-test.sh): the images, the target volume and the output directory (target/linux-bundle-amd64)
# get an -amd64 suffix. HOLZWAVE_BUNDLE_APPIMAGE=required makes a missing AppImage a failure (exit 1) instead of a
# printed result: scripts/release-linux-container.sh sets both.
PLATFORM=
SUFFIX=
case "${HOLZWAVE_LINUX_ARCH:-}" in
    "") ;;
    amd64)
        PLATFORM=linux/amd64
        SUFFIX=-amd64
        ;;
    *)
        echo "bundle-check: HOLZWAVE_LINUX_ARCH must be unset or amd64" >&2
        exit 2
        ;;
esac
REQUIRE_APPIMAGE=0
[ "${HOLZWAVE_BUNDLE_APPIMAGE:-}" = required ] && REQUIRE_APPIMAGE=1
# The architecture of the container, which is the one of the AppImage tools.
TOOLS_ARCH=x86_64
if [ -z "$PLATFORM" ]; then
    case "$(uname -m)" in
        x86_64 | amd64) ;;
        arm64 | aarch64) TOOLS_ARCH=aarch64 ;;
        *)
            echo "bundle-check: no AppImage tools are pinned for $(uname -m)" >&2
            exit 2
            ;;
    esac
fi
BASE_IMAGE=holzwave-linux-test$SUFFIX
IMAGE=holzwave-linux-bundle$SUFFIX

here=$(cd "$(dirname "$0")" && pwd)
root=$(dirname "$here")
# shellcheck source=scripts/engine-container.sh
. "$here/engine-container.sh"

if [ $# -gt 0 ]; then
    echo "usage: sh scripts/linux-container-bundle.sh" >&2
    exit 2
fi
for tool in docker npm; do
    if ! command -v "$tool" >/dev/null 2>&1; then
        echo "bundle-check: $tool is missing" >&2
        exit 2
    fi
done
if ! docker info >/dev/null 2>&1; then
    echo "bundle-check: the Docker daemon does not answer: start Docker Desktop" >&2
    exit 2
fi

# The AppImage tools, checked against their pins before anything is built.
tools="$root/target/appimage-tools/$TOOLS_ARCH"
echo "+ sh scripts/appimage-tools.sh fetch $TOOLS_ARCH target/appimage-tools/$TOOLS_ARCH"
sh "$here/appimage-tools.sh" fetch "$TOOLS_ARCH" "$tools" || exit $?

# The base image is the one of the test script (build tools, GTK and WebKitGTK headers, rustup, Zig).
sh "$here/linux-container-test.sh" image || {
    echo "bundle-check: the base image $BASE_IMAGE could not be built" >&2
    exit 1
}

# The SHA-256 of rustup-init or of a Node archive, from packaging/toolchain/pin.txt (the image build has no copy of the tree). A
# missing or malformed value stops the reader; the image build refuses an empty one too.
toolchain_pinned() {
    sha=$(sed -n "s/^$1=//p" "$root/packaging/toolchain/pin.txt")
    case "$sha" in
        *[!0-9a-f]* | "")
            echo "bundle-check: packaging/toolchain/pin.txt has no plain checksum for $1: '$sha'" >&2
            return 1
            ;;
    esac
    [ "${#sha}" -eq 64 ] || {
        echo "bundle-check: packaging/toolchain/pin.txt has a checksum of the wrong length for $1" >&2
        return 1
    }
    printf '%s\n' "$sha"
}

# On top of it: what the bundlers and the inspections need, and Node. The tarball is checked against the sha256 of
# packaging/toolchain/pin.txt before it is unpacked; nothing downloaded here enters the repository.
build_image() {
    echo "+ docker build -t $IMAGE (Dockerfile from stdin)"
    docker build ${PLATFORM:+--platform "$PLATFORM"} -t "$IMAGE" --build-arg "BASE_IMAGE=$BASE_IMAGE" --build-arg "NODE_VERSION=$NODE_VERSION" \
        --build-arg "NODE_SHA256_X64=$(toolchain_pinned node-linux-x64)" --build-arg "NODE_SHA256_ARM64=$(toolchain_pinned node-linux-arm64)" - <<'DOCKERFILE'
ARG BASE_IMAGE
FROM ${BASE_IMAGE}
ARG NODE_VERSION
ARG NODE_SHA256_X64
ARG NODE_SHA256_ARM64
ENV DEBIAN_FRONTEND=noninteractive
RUN apt-get update \
    && apt-get install -y --no-install-recommends cpio desktop-file-utils dpkg-dev file patchelf rpm squashfs-tools \
        librsvg2-dev xdg-utils \
    && rm -rf /var/lib/apt/lists/*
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
    ln -s /opt/node/bin/npx /usr/local/bin/npx; \
    test "$(node --version)" = "v${NODE_VERSION}"
DOCKERFILE
}

# An image built on the base keeps the Zig and Rust labels of the base it was built on. When the base was built again for
# another Zig or Rust, the image on top of it is built again too (the old image stays, untagged) and does not carry the old ones.
label() { docker image inspect -f "{{index .Config.Labels \"ch.holzcloud.holzwave.$2\"}}" "$1" 2>/dev/null; }
build=no
if ! docker image inspect "$IMAGE" >/dev/null 2>&1; then
    build=yes
elif [ "$(label "$IMAGE" zig)" != "$(label "$BASE_IMAGE" zig)" ] || [ "$(label "$IMAGE" rust)" != "$(label "$BASE_IMAGE" rust)" ]; then
    echo "bundle-check: $IMAGE was built on an older base image: building it again"
    build=yes
fi
if [ "$build" = yes ]; then
    build_image || {
        echo "bundle-check: the image build failed" >&2
        exit 1
    }
fi

echo "+ npm --prefix app run build"
(cd "$root" && npm --prefix app run build) || exit 1

out="$root/target/linux-bundle$SUFFIX"
rm -rf "$out"
mkdir -p "$out" || exit 1

# What runs in the container: build, copy out, inspect, try the AppImage. The working tree is already in /work.
INNER=$(
    cat <<'INNER'
set -u
fail() {
    echo "bundle-check: FAILED: $*" >&2
    exit 1
}
have() { printf '%s\n' "$2" | grep -q -- "$1"; }
# The log of the AppImage step names no release download: a tool the pins do not know was not even asked for.
downloaded_nothing() {
    [ -r "$1" ] && ! grep -q 'releases/download/' "$1"
}
# The AppImage $1 starts with the runtime $2. The tool that makes it writes only a digest of 16 bytes into that part.
same_runtime() {
    size=$(wc -c <"$2" | tr -d '[:space:]') || return 1
    [ "$size" -gt 0 ] && [ "$(wc -c <"$1" | tr -d '[:space:]')" -ge "$size" ] || return 1
    differences=$(head -c "$size" "$1" | cmp -l - "$2" | wc -l | tr -d '[:space:]')
    [ "$differences" -le 16 ]
}

cd /work/app || exit 1
npm ci --ignore-scripts --no-audit --no-fund || fail "npm ci"
# The page is the host's app/dist: no beforeBuildCommand (null removes the key from the merged configuration).
# The overlay of wsh follows it (the CLI merges the configurations in the order given).
tauri() { ./node_modules/.bin/tauri build --config '{"build":{"beforeBuildCommand":null}}' --config /work/app/src-tauri/tauri.wsh.conf.json "$@" -- --locked; }

# wsh: the sidecar for this container's own triple, and the two static Linux builds (they need their Rust targets).
# (if, not case: a case pattern's closing parenthesis inside this $( ) block trips older shells)
if [ "$(uname -m)" = x86_64 ]; then
    host=x86_64-unknown-linux-gnu
elif [ "$(uname -m)" = aarch64 ]; then
    host=aarch64-unknown-linux-gnu
else
    fail "unsupported architecture $(uname -m)"
fi
for t in x86_64 aarch64; do
    rustup target list --installed | grep -qx "$t-unknown-linux-musl" || rustup target add "$t-unknown-linux-musl" || fail "rustup target add $t-unknown-linux-musl"
done
sidecar=$(sh /work/scripts/wsh-sidecar.sh "$host" | tail -n 1) && [ -f "/work/$sidecar" ] || fail "building the wsh sidecar for $host"
sidecar=/work/$sidecar
sh /work/scripts/wsh-linux.sh all || fail "building the static Linux wsh"

# The target volume keeps the packages of earlier runs (and of earlier versions): the inspections below read the first
# file they find, so only what this run builds may be there, or an old package without wsh is inspected and shipped.
rm -rf /work/target/release/bundle/deb /work/target/release/bundle/rpm /work/target/release/bundle/appimage

# The tools of the AppImage: only the pinned files, checked again here, in the cache where the bundler looks first.
tools_arch=$(uname -m)
cache=/root/.cache/tauri
sh /work/scripts/appimage-tools.sh seed "$tools_arch" /appimage-tools "$cache" || fail "the pinned AppImage tools"
# Bytes 8 to 10 mark a file as an AppImage, and the emulation of x86_64 does not start a file that carries the mark. The
# bundler clears them in its copy of linuxdeploy, not in its copy of the output plugin, so the plugin is cleared here.
plugin="$cache/linuxdeploy-plugin-appimage-$tools_arch/linuxdeploy-plugin-appimage.AppImage"
dd if=/dev/zero of="$plugin" bs=1 count=3 seek=8 conv=notrunc status=none || fail "clearing the AppImage mark of the plugin"
# The plugin would download the runtime of the AppImage by itself: it gets the pinned one. And GitHub is replaced by a
# closed port, so that a tool the pins do not know cannot be fetched.
export LDAI_RUNTIME_FILE="$cache/runtime-$tools_arch"
export TAURI_BUNDLER_TOOLS_GITHUB_MIRROR=http://127.0.0.1:9

tauri --bundles deb,rpm || fail "tauri build --bundles deb,rpm"

bundle=/work/target/release/bundle
deb=$(ls "$bundle"/deb/*.deb 2>/dev/null | head -n 1)
rpm=$(ls "$bundle"/rpm/*.rpm 2>/dev/null | head -n 1)
[ -n "$deb" ] || fail "no .deb was built"
[ -n "$rpm" ] || fail "no .rpm was built"
cp "$deb" "$rpm" /out/ || fail "copying the packages out"

# ---- deb -------------------------------------------------------------------------------------------------------
echo "== deb: $(basename "$deb")"
info=$(dpkg-deb -I "$deb") || fail "dpkg-deb -I"
echo "$info"
depends=$(printf '%s\n' "$info" | grep -i '^ *Depends:')
have 'libwebkit2gtk-4\.1' "$depends" || fail "the deb does not depend on libwebkit2gtk-4.1"
have 'libgtk-3' "$depends" || fail "the deb does not depend on libgtk-3"
files=$(dpkg-deb -c "$deb") || fail "dpkg-deb -c"
echo "$files"
# dpkg-deb -c prints the paths with or without a leading ./, depending on how the package was made.
bin=$(printf '%s\n' "$files" | grep -E ' (\./)?usr/bin/[^/]+$' | head -n 1)
[ -n "$bin" ] || fail "the deb lists no binary in usr/bin"
# The member name as the archive spells it, to read the file back (the bundler writes no leading ./).
# wsh beside the app binary, the same file that was built, and the two static Linux builds as resources.
printf '%s\n' "$files" | grep -qE ' (\./)?usr/bin/wsh$' || fail "the deb does not list usr/bin/wsh: a pane would find no wsh"
for arch in x86_64 aarch64; do
    printf '%s\n' "$files" | grep -qE " (\./)?usr/lib/[^ ]*/wsh/linux-$arch\$" || fail "the deb does not list the wsh resource linux-$arch"
done
wsh_member=$(dpkg-deb --fsys-tarfile "$deb" | tar -t | grep -E '(^|/)usr/bin/wsh$' | head -n 1)
dpkg-deb --fsys-tarfile "$deb" | tar -xO "$wsh_member" | cmp -s - "$sidecar" || fail "usr/bin/wsh in the deb is not the sidecar that was built"
echo "-- deb: usr/bin/wsh is the sidecar that was built, and the two Linux wsh resources are listed"
desktop=$(dpkg-deb --fsys-tarfile "$deb" | tar -t | grep -E '(^|/)usr/share/applications/[^/]+\.desktop$' | head -n 1)
[ -n "$desktop" ] || fail "the deb lists no desktop file"
have 'usr/share/icons/hicolor/.*\.png' "$files" || fail "the deb lists no icon"
dpkg-deb --fsys-tarfile "$deb" | tar -xO "$desktop" >/tmp/deb.desktop || fail "reading the desktop file of the deb"
echo "-- $desktop"
cat /tmp/deb.desktop
grep -qx 'Categories=System;TerminalEmulator;' /tmp/deb.desktop || fail "the deb's desktop file has no Categories=System;TerminalEmulator; line"
grep -q '^Keywords=terminal;shell;console;' /tmp/deb.desktop || fail "the deb's desktop file has no Keywords line"
grep -q '^StartupWMClass=ch.holzcloud.holzwave' /tmp/deb.desktop || fail "the deb's desktop file has no StartupWMClass"
desktop-file-validate /tmp/deb.desktop || fail "desktop-file-validate rejects the deb's desktop file"
control=$(dpkg-deb --ctrl-tarfile "$deb" | tar -t)
echo "-- control files: $(printf '%s' "$control" | tr '\n' ' ')"
if printf '%s\n' "$control" | grep -qE '(^|/)(preinst|postinst|prerm|postrm)$'; then
    fail "the deb has a maintainer script (T-2.2-26)"
fi

# ---- rpm -------------------------------------------------------------------------------------------------------
echo "== rpm: $(basename "$rpm")"
requires=$(rpm -qpR "$rpm") || fail "rpm -qpR"
echo "$requires"
have 'webkit2gtk4\.1\|libwebkit2gtk-4\.1' "$requires" || fail "the rpm does not require WebKitGTK 4.1"
have 'gtk3\|libgtk-3' "$requires" || fail "the rpm does not require GTK 3"
rfiles=$(rpm -qpl "$rpm") || fail "rpm -qpl"
echo "$rfiles"
printf '%s\n' "$rfiles" | grep -qE '^/usr/bin/[^/]+$' || fail "the rpm lists no binary in /usr/bin"
printf '%s\n' "$rfiles" | grep -qx '/usr/bin/wsh' || fail "the rpm does not list /usr/bin/wsh: a pane would find no wsh"
for arch in x86_64 aarch64; do
    printf '%s\n' "$rfiles" | grep -qE "^/usr/lib/[^ ]*/wsh/linux-$arch\$" || fail "the rpm does not list the wsh resource linux-$arch"
done
rpm2cpio "$rpm" | cpio -i --to-stdout ./usr/bin/wsh 2>/dev/null | cmp -s - "$sidecar" || fail "/usr/bin/wsh in the rpm is not the sidecar that was built"
echo "-- rpm: /usr/bin/wsh is the sidecar that was built, and the two Linux wsh resources are listed"
rdesktop=$(printf '%s\n' "$rfiles" | grep -E '^/usr/share/applications/.*\.desktop$' | head -n 1)
[ -n "$rdesktop" ] || fail "the rpm lists no desktop file"
have 'usr/share/icons/hicolor/.*\.png' "$rfiles" || fail "the rpm lists no icon"
rpm2cpio "$rpm" | cpio -i --to-stdout ".$rdesktop" >/tmp/rpm.desktop 2>/dev/null || fail "reading the desktop file of the rpm"
grep -qx 'Categories=System;TerminalEmulator;' /tmp/rpm.desktop || fail "the rpm's desktop file has no Categories=System;TerminalEmulator; line"
scripts=$(rpm -qp --scripts "$rpm")
[ -z "$scripts" ] || fail "the rpm has install scripts (T-2.2-26): $scripts"
echo "-- rpm scripts: none"

ls -l /out
# ---- AppImage (a failed build is only a result; the two gates on the tools are not) ------------------------------
echo "== AppImage (best effort, APPIMAGE_EXTRACT_AND_RUN=1)"
if APPIMAGE_EXTRACT_AND_RUN=1 tauri --bundles appimage >/tmp/appimage.log 2>&1; then
    image=$(ls "$bundle"/appimage/*.AppImage 2>/dev/null | head -n 1)
    if [ -n "$image" ]; then
        same_runtime "$image" "$LDAI_RUNTIME_FILE" || fail "the AppImage does not start with the pinned runtime"
    fi
    if [ -n "$image" ] && cp "$image" /out/; then
        echo "appimage: built ($(basename "$image"))"
        # A note, not a gate: does the squashfs behind the ELF runtime hold usr/bin/wsh?
        off=$(readelf -h "$image" | awk '/Start of section headers/{s=$5} /Size of section headers/{z=$5} /Number of section headers/{n=$5} END{print s+z*n}')
        if unsquashfs -o "$off" -l "$image" 2>/dev/null | grep -q 'usr/bin/wsh$'; then
            echo "appimage: holds usr/bin/wsh"
        else
            echo "appimage: note: usr/bin/wsh was not found in the AppImage"
        fi
    else
        echo "appimage: not built, the build succeeded but left no .AppImage"
    fi
else
    reason=$(grep -iE 'error|failed' /tmp/appimage.log | head -n 1)
    echo "appimage: not built, ${reason:-$(tail -n 1 /tmp/appimage.log)}"
fi
downloaded_nothing /tmp/appimage.log || {
    grep 'releases/download/' /tmp/appimage.log >&2
    fail "the bundler tried to download a tool that packaging/appimage/pin.txt does not pin"
}
if [ "${REQUIRE_APPIMAGE:-0}" = 1 ] && ! ls /out/*.AppImage >/dev/null 2>&1; then
    fail "the AppImage was required and is missing (see above)"
fi
exit 0
INNER
)

# The working tree as a tar stream. COPYFILE_DISABLE keeps macOS from adding ._ files; .engine is the engine of the Mac.
# The Docker VM of a Mac has 8 GiB by default: with a job per core the linkers fill it, so the jobs are two below 12 GiB.
if [ -z "${CARGO_BUILD_JOBS:-}" ]; then
    memory=$(docker info --format '{{.MemTotal}}' 2>/dev/null)
    case "$memory" in
        "" | *[!0-9]*) ;;
        *)
            if [ "$memory" -lt 12884901888 ]; then
                CARGO_BUILD_JOBS=2
                echo "bundle-check: the Docker VM has less than 12 GiB of memory: CARGO_BUILD_JOBS=2"
            fi
            ;;
    esac
fi

engine_container_prepare "${HOLZWAVE_LINUX_ARCH:-native}" || exit 1

echo "+ docker run $IMAGE (build and inspect)"
COPYFILE_DISABLE=1 tar -c -C "$root" --exclude target --exclude .git --exclude node_modules --exclude .planning --exclude .engine . |
    engine_container_run --rm -i ${PLATFORM:+--platform "$PLATFORM"} \
        -v holzwave-linux-cargo-registry:/root/.cargo/registry \
        -v holzwave-linux-cargo-git:/root/.cargo/git \
        -v holzwave-linux-target$SUFFIX:/work/target \
        -v holzwave-linux-npm:/root/.npm \
        -v "$out":/out \
        -v "$tools":/appimage-tools:ro \
        -e CARGO_TERM_COLOR=never \
        ${CARGO_BUILD_JOBS:+-e CARGO_BUILD_JOBS="$CARGO_BUILD_JOBS"} \
        -e REQUIRE_APPIMAGE="$REQUIRE_APPIMAGE" \
        "$IMAGE" \
        sh -c 'tar -x --no-same-owner -C /work && cd /work || exit 1
            '"$(engine_container_step)"'
            exec sh -c "$1"' sh "$INNER"
status=$?

if [ "$status" != 0 ]; then
    echo "bundle-check: FAILED (docker exit $status)" >&2
    exit 1
fi
echo "bundle-check: packages are in target/linux-bundle$SUFFIX/"
ls -l "$out"
echo "bundle-check: ok"
