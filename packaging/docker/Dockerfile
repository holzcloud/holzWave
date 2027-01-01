# SPDX-FileCopyrightText: 2026 holzcloud.ch
# SPDX-License-Identifier: GPL-3.0-only
# The image of the holzWave server, built from this tree in three stages: the page, the Rust build, the runtime.
#
#   docker build -f packaging/docker/Dockerfile -t holzwave-server .
#
# Run it as the Compose file in packaging/compose/ or the Helm chart in packaging/helm/holzwave/ do: read-only root, user
# 10001, every capability dropped and exactly CHOWN, KILL, SETGID and SETUID added. The spawn helper is the only file with
# capabilities (the same four, as file capabilities), so the server itself holds none and every person's terminal runs under
# a user id of its own. Do not add the option that stops a process from gaining privileges (`no-new-privileges`,
# `allowPrivilegeEscalation: false`): it would stop the file capabilities of the helper, and the server then refuses to start.
#
# The image makes no key, no certificate, no account and no password. The operator makes the key with `keygen`, brings the
# certificate (or lets the server get one through ACME) and makes the first administrator with the one-time setup token the
# first start prints on standard output.
#
# Build arguments: ZIG_VERSION (the terminal engine needs this exact version of Zig), RUSTUP_VERSION and RUST_VERSION,
# EXTRA_PACKAGES (Debian packages to add to the runtime image, for the tools people want in their terminals, for example
# "git vim-tiny curl"), PERSON_UID_MIN and PERSON_UID_MAX (the first and the last user id that get a name in the image; the same
# two numbers as workers.uid_min and workers.uid_max, 20000 and 29999 by default), VERSION and REVISION (the labels).
#
# Every base image is named by tag and digest. Zig and rustup are checked against a checksum of the repository before they are
# used, the engine's source against its pin and signature, the crates and the npm packages come from the lock files
# (`cargo --locked`, `npm ci`), and the Debian packages come from the repository of the pinned base image's release.

# ---- the page ---------------------------------------------------------------------------------------------------
FROM node:26.15.1-trixie-slim@sha256:a74d637856659a6f5bb7e8e815a0c9c0be1901711ae0d0279c1e8a53e8d0c27e AS page
WORKDIR /app
COPY app/package.json app/package-lock.json ./
RUN --mount=type=cache,id=holzwave-npm,target=/root/.npm \
    npm ci --ignore-scripts --no-audit --no-fund
COPY app/tsconfig.json ./
COPY app/scripts ./scripts
COPY app/vendor-src ./vendor-src
COPY app/src ./src
RUN npm run build

# ---- the Rust build ---------------------------------------------------------------------------------------------
FROM debian:trixie-20261218@sha256:db311a288aef4e4e0a3c2c1de9a948150774c7a16ac449fc117c899faff8902c AS build
ARG TARGETARCH
ARG ZIG_VERSION=0.17.1
ARG RUSTUP_VERSION=1.29.4
ARG RUST_VERSION=1.101.0
ENV DEBIAN_FRONTEND=noninteractive \
    RUSTUP_HOME=/opt/rustup \
    CARGO_HOME=/opt/cargo \
    PATH=/opt/cargo/bin:/usr/local/bin:/usr/bin:/bin \
    CARGO_TERM_COLOR=never

RUN apt-get update \
    && apt-get install -y --no-install-recommends build-essential ca-certificates curl git jq pkg-config xz-utils \
    && rm -rf /var/lib/apt/lists/*

# Zig: fetched from its fixed address on ziglang.org and checked, before the unpacking, against the checksum of
# packaging/engine/zig-pin.txt (reviewed with the code), not against the index of the server that also serves the archive.
COPY packaging/engine/zig-pin.txt /tmp/zig-pin.txt
RUN set -eu; \
    case "$(uname -m)" in aarch64) key=aarch64-linux ;; x86_64) key=x86_64-linux ;; \
        *) echo "unsupported architecture $(uname -m)" >&2; exit 1 ;; esac; \
    sha=$(sed -n "s/^${key}=//p" /tmp/zig-pin.txt); \
    case "$sha" in *[!0-9a-f]* | "") echo "no plain Zig checksum for $key in packaging/engine/zig-pin.txt: $sha" >&2; exit 1 ;; esac; \
    test "${#sha}" -eq 64; \
    curl --proto '=https' --tlsv1.2 -fsSL -o /tmp/zig.tar.xz "https://ziglang.org/download/${ZIG_VERSION}/zig-${key}-${ZIG_VERSION}.tar.xz"; \
    echo "$sha  /tmp/zig.tar.xz" | sha256sum -c -; \
    mkdir /opt/zig; \
    tar -xJf /tmp/zig.tar.xz -C /opt/zig --strip-components=1; \
    rm /tmp/zig.tar.xz /tmp/zig-pin.txt; \
    ln -s /opt/zig/zig /usr/local/bin/zig; \
    test "$(zig version)" = "$ZIG_VERSION"

# Rust: rustup-init of a pinned rustup, checked before it runs against the checksum of packaging/toolchain/pin.txt (reviewed
# with the code), not against one from the server that also serves the file. The build argument has to be the version that the
# pin was written for. Then a pinned toolchain.
COPY packaging/toolchain/pin.txt /tmp/toolchain-pin.txt
RUN set -eu; \
    triple="$(uname -m)-unknown-linux-gnu"; \
    test "$(sed -n 's/^rustup=//p' /tmp/toolchain-pin.txt)" = "$RUSTUP_VERSION"; \
    sha=$(sed -n "s/^rustup-${triple}=//p" /tmp/toolchain-pin.txt); \
    case "$sha" in *[!0-9a-f]* | "") echo "no plain rustup-init checksum for $triple in packaging/toolchain/pin.txt: $sha" >&2; exit 1 ;; esac; \
    test "${#sha}" -eq 64; \
    base="https://static.rust-lang.org/rustup/archive/${RUSTUP_VERSION}/${triple}"; \
    curl --proto '=https' --tlsv1.2 -fsSL -o /tmp/rustup-init "${base}/rustup-init"; \
    echo "$sha  /tmp/rustup-init" | sha256sum -c -; \
    chmod 0755 /tmp/rustup-init; \
    /tmp/rustup-init -y --no-modify-path --profile minimal --default-toolchain "${RUST_VERSION}"; \
    rm /tmp/rustup-init /tmp/toolchain-pin.txt; \
    test "$(rustc --version | cut -d ' ' -f 2)" = "${RUST_VERSION}"

WORKDIR /src
COPY . .
COPY --from=page /app/dist ./app/dist

# The terminal engine, built here for this platform by scripts/engine.sh from the release that packaging/engine/pin.txt
# names (size, SHA-256 and the upstream signature are checked before anything is unpacked); Dockerfile.dockerignore keeps the
# host's build out and lets this step's three files into the context. Then the release build of the server and of the spawn
# helper with the default features: the `in-process-workers` feature, which runs a worker as the server's own user, is not
# in the image. The cache mounts keep the engine's archives (checked again on every build), the registry and the target
# directory between builds; the two binaries are copied out of the cache mount into a normal layer.
RUN --mount=type=cache,id=holzwave-engine-downloads,target=/var/cache/holzwave-engine,sharing=locked \
    --mount=type=cache,id=holzwave-cargo-registry,target=/opt/cargo/registry,sharing=locked \
    --mount=type=cache,id=holzwave-cargo-git,target=/opt/cargo/git,sharing=locked \
    --mount=type=cache,id=holzwave-target-${TARGETARCH},target=/src/target,sharing=locked \
    set -eu; \
    export HOLZWAVE_ENGINE_DOWNLOADS=/var/cache/holzwave-engine; \
    sh scripts/engine.sh build; \
    GHOSTTY_DIR=$(sh scripts/engine.sh path); \
    export GHOSTTY_DIR; \
    cargo build --release --locked -p holzwave-server -p holzwave-spawn-helper; \
    mkdir /out; \
    install -m 0755 target/release/holzwave-server /out/holzwave-server; \
    install -m 0755 target/release/holzwave-spawn-helper /out/holzwave-spawn-helper; \
    strip --strip-unneeded /out/holzwave-server /out/holzwave-spawn-helper

# ---- the runtime ------------------------------------------------------------------------------------------------
FROM debian:trixie-20261218-slim@sha256:faa19aad47c2bab02ff384beff2e98af8a452d6a089015a639b502e123d48979 AS runtime
ARG EXTRA_PACKAGES=""
ARG VERSION=0.0.2
ARG REVISION=unknown
ARG DEBIAN_FRONTEND=noninteractive

# bash for the terminals, ca-certificates for single sign-on and ACME, tini as the first process, libcap2-bin until the file
# capabilities are set. The user and the group 10001 have no home and no login shell. /data is the one volume, and
# /data/homes is the directory the spawn helper keeps the homes of the people in; both are mode 0711 (a person's worker, which
# runs under a user id of its own, walks through them to its own home, and the helper refuses a home directory that others can
# write). A fresh named volume copies both from the image. The key directory is the place a fresh named volume copies its owner
# from; /etc/holzwave and the binaries belong to root. The directory of the licence and the notices is made here with mode
# 0755, because the mode of a COPY below would otherwise be given to the directory it creates (0644, which nobody can enter).
# shellcheck disable=SC2086
RUN set -eu; \
    apt-get update; \
    apt-get install -y --no-install-recommends bash ca-certificates tini libcap2-bin ${EXTRA_PACKAGES}; \
    groupadd --gid 10001 holzwave; \
    useradd --uid 10001 --gid 10001 --no-create-home --home-dir /nonexistent --shell /usr/sbin/nologin holzwave; \
    install -d -o root -g root -m 0755 /etc/holzwave; \
    install -d -o 10001 -g 10001 -m 0700 /etc/holzwave/key /run/holzwave; \
    install -d -o 10001 -g 10001 -m 0711 /data /data/homes; \
    install -d -o root -g root -m 0755 /usr/share/doc/holzwave

# A name for every user id a person's worker can run as. The spawn helper picks the id from a range (workers.uid_min to
# workers.uid_max, 20000 to 29999 by default), sets USER to u<id> and the group id to the same number, and puts the home in
# /data/homes/<id>. Bash, whoami, id and other tools look the id up, and with no entry bash prints "I have no name!". The root
# file system is read-only while the container runs, so the entries cannot be written at start, and the set of ids is known
# before the first start, so they are written here, once, into the two files that belong to root and stay mode 0644. An
# entry has the password field x and there is no shadow line, so it is not a login and holds nothing secret. No library is
# preloaded and no program runs at start. An operator whose range is another one builds the image again with
# --build-arg PERSON_UID_MIN=<first> --build-arg PERSON_UID_MAX=<last>, the same two numbers as in the configuration. The
# build refuses a range that is not whole numbers, that starts below 1000 (the system's ids), that runs the wrong way, that
# is larger than 100000 ids (every program that looks a name up reads these files from the top), that holds 10001 (the
# server's own id) or that holds an id any entry of the image already has.
ARG PERSON_UID_MIN=20000
ARG PERSON_UID_MAX=29999
RUN set -eu; \
    lo="$PERSON_UID_MIN"; hi="$PERSON_UID_MAX"; \
    for v in "$lo" "$hi"; do \
        case "$v" in \
            ''|*[!0-9]*|???????????*) echo "PERSON_UID_MIN and PERSON_UID_MAX must be whole numbers of at most 10 digits, not '$v'" >&2; exit 1;; \
        esac; \
    done; \
    [ "$lo" -ge 1000 ] || { echo "PERSON_UID_MIN $lo is below 1000, the ids that belong to the system" >&2; exit 1; }; \
    [ "$lo" -le "$hi" ] || { echo "PERSON_UID_MIN $lo is above PERSON_UID_MAX $hi" >&2; exit 1; }; \
    [ "$hi" -le 4294967294 ] || { echo "PERSON_UID_MAX $hi is above 4294967294, the largest id a user can have" >&2; exit 1; }; \
    [ $((hi - lo)) -lt 100000 ] || { echo "the range $lo to $hi holds more than 100000 ids" >&2; exit 1; }; \
    if [ "$lo" -le 10001 ] && [ "$hi" -ge 10001 ]; then echo "the range $lo to $hi holds 10001, the id of the server itself" >&2; exit 1; fi; \
    clash=$(awk -F: -v lo="$lo" -v hi="$hi" '$3 + 0 >= lo && $3 + 0 <= hi { print $1; exit }' /etc/passwd /etc/group); \
    [ -z "$clash" ] || { echo "the range $lo to $hi holds the id of the existing entry '$clash'" >&2; exit 1; }; \
    awk -v lo="$lo" -v hi="$hi" 'BEGIN { for (u = lo; u <= hi; u++) printf "u%d:x:%d:%d::/data/homes/%d:/bin/bash\n", u, u, u, u }' >> /etc/passwd; \
    awk -v lo="$lo" -v hi="$hi" 'BEGIN { for (u = lo; u <= hi; u++) printf "u%d:x:%d:\n", u, u }' >> /etc/group; \
    for u in "$lo" "$hi"; do \
        test "$(getent passwd "$u" | cut -d: -f1,3,4,6,7)" = "u$u:$u:$u:/data/homes/$u:/bin/bash"; \
        test "$(getent group "$u" | cut -d: -f1,3)" = "u$u:$u"; \
    done; \
    test "$(stat -c '%U:%G:%a' /etc/passwd /etc/group | sort -u)" = "root:root:644"

# The server is world-executable (the workers of the people run it); the helper is not: root and group 10001 only, so that a
# person cannot execute it. The paths are the defaults of workers.helper_path and workers.worker_path.
COPY --from=build --chown=0:0 --chmod=0755 /out/holzwave-server /usr/local/bin/holzwave-server
COPY --from=build --chown=0:10001 --chmod=0750 /out/holzwave-spawn-helper /usr/local/bin/holzwave-spawn-helper
COPY --chown=0:0 --chmod=0644 LICENSE /usr/share/doc/holzwave/LICENSE
# The third-party notices travel with the image. The copyright files of the Debian packages stay under /usr/share/doc/<package>/ and
# THIRD-PARTY-NOTICES.txt names where their sources are.
COPY --chown=0:0 --chmod=0644 THIRD-PARTY-NOTICES.txt /usr/share/doc/holzwave/THIRD-PARTY-NOTICES.txt

# The file capabilities are set here, after the owner and the mode (a change of owner removes them), so that no build step has
# to carry extended attributes between stages. Then the tool goes, the package index goes, and no file keeps a setuid or setgid
# bit.
RUN set -eu; \
    setcap cap_setuid,cap_setgid,cap_chown,cap_kill=p /usr/local/bin/holzwave-spawn-helper; \
    test "$(getcap /usr/local/bin/holzwave-spawn-helper | wc -l)" = 1; \
    apt-get purge -y --auto-remove libcap2-bin; \
    rm -rf /var/lib/apt/lists/* /var/cache/apt/* /var/log/apt /var/log/dpkg.log /var/log/alternatives.log; \
    find / -xdev -type f \( -perm -4000 -o -perm -2000 \) -exec chmod u-s,g-s {} +; \
    test -z "$(find / -xdev -type f \( -perm -4000 -o -perm -2000 \) -print)"

LABEL org.opencontainers.image.title="holzWave server" \
      org.opencontainers.image.description="The holzWave terminal in the browser: one server, terminals that run under a user id of their own" \
      org.opencontainers.image.source="https://github.com/holzcloud/holzWave" \
      org.opencontainers.image.licenses="GPL-3.0-only" \
      org.opencontainers.image.version="${VERSION}" \
      org.opencontainers.image.revision="${REVISION}"

# The two paths are the only settings the image carries, and they are paths: the operator mounts the files.
ENV LANG=C.UTF-8 \
    HOLZWAVE_SERVER_CONFIG=/etc/holzwave/server.json \
    HOLZWAVE_SERVER_KEY_FILE=/etc/holzwave/key/server.key

USER 10001:10001
VOLUME /data
EXPOSE 8443
ENTRYPOINT ["/usr/bin/tini", "--", "/usr/local/bin/holzwave-server"]
CMD ["serve"]
HEALTHCHECK --interval=30s --timeout=5s --start-period=20s --retries=3 CMD ["/usr/local/bin/holzwave-server", "healthcheck"]
