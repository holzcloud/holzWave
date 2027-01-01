#!/bin/sh
# SPDX-FileCopyrightText: 2026 holzcloud.ch
# SPDX-License-Identifier: GPL-3.0-only
# A stand-in of a real deployment of the holzWave server, on one computer, for the network cases that no test in the tree can
# reach: a proxy that goes silent, a server that is gone behind the proxy, a restart of the container under load.
#
#   sh scripts/server-standin.sh up                      build the server image from the committed tree, start the stand-in
#   sh scripts/server-standin.sh down                    remove everything it made (containers, network, volumes, state)
#   sh scripts/server-standin.sh status
#   sh scripts/server-standin.sh people setup            make the throwaway administrator (in Chromium) and turn on the two switches
#   sh scripts/server-standin.sh approve CODE            sign the person in and approve the code of a device
#   sh scripts/server-standin.sh watch SESSION [--limit SECONDS]
#                                                        a tab that shows one session and says every change of its header
#   sh scripts/server-standin.sh drive ROW               run one row of host/tests/standin.rs on a headless Linux desktop
#                                                        (tracer, frozen-proxy, server-gone, restart-under-load, phase-checks)
#   sh scripts/server-standin.sh pause-proxy | unpause-proxy | stop-server | start-server | restart-server
#   sh scripts/server-standin.sh answer 502|503|504|429|off
#   sh scripts/server-standin.sh selftest                up, prove every control through the proxy, down
#
# This is a stand-in, not a public proxy or CA: Caddy on this computer in front of one server container, a certificate
# authority made for this run and thrown away with it, and the network of Docker. It shows what the server and the app do behind a
# proxy of that kind. It proves nothing about a real proxy of yours, a public certificate authority, a second computer, a real
# network or the macOS certificate verifier, and no text may say it does.
#
# What it makes. `up` refuses a tree with uncommitted changes (a stand-in must test what is committed), builds the image of
# packaging/docker/Dockerfile with REVISION set to the commit, makes a certificate authority whose name constraints permit
# nothing but hw.localtest.me and a certificate for that name, writes the server's configuration (`proxy` mode, the one address of
# Caddy as the only trusted proxy, passwords with a code), makes a key with the image's own `keygen`, starts the server the way
# the Compose file does (user 10001, read-only root, every capability dropped but CHOWN, KILL, SETGID and SETUID, no
# no-new-privileges) on a private network, and starts Caddy in front of it. The one published port is bound to 127.0.0.1 and is the
# same inside the network and on this computer, so https://hw.localtest.me:<port> is one origin for the browser here and for the
# Linux desktop. Everything it makes is named hwstandin-... and removed by exact name, never by a prune, on every exit path of a
# command that started something. The state (the authority, the person's secrets, the control directory) is in
# target/server-standin/, mode 0700, and goes with `down`.
#
# The person. `people setup` makes the first administrator through the page's own set-up screen with the one-time token the server
# printed (read from its log into a file, never shown), turns on `Remote sessions` and `Sync target`, and keeps the password and the
# secret of the authenticator in the state directory (mode 0600). They are never printed and never in an argument list.
#
# The desktop. `drive ROW` streams the tree into the `holzwave-linux-test` image (made by scripts/linux-container-test.sh when it
# is missing), puts the throwaway authority into that container's system store, and runs the ignored test of that name from
# host/tests/standin.rs on the stand-in's network, with the cargo volumes of linux-container-test.sh. The test prints one line per
# event: `STANDIN CODE <code>` (this script has the person approve it), `STANDIN STEP <name>` (this script does it to the stand-in
# and writes the answer into the control directory) and `STANDIN RESULT <row> ok|fail <facts>`. The test never touches Docker. Every
# STANDIN line is passed to standard output with the rest of the output kept in target/server-standin/drive-ROW.log.
#
# Exit status. `drive`: 0 when the row's result line says ok, 1 when it says fail (a finding), 2 when the harness itself failed
# (no result line, a missing tool, a step that could not be done). `selftest`: 0 when every check held, 1 when one did not, 2 when
# the harness failed. Every other command: 0 done, 1 failed, 2 a tool is missing, Docker does not answer, the tree is not clean or a
# call is wrong. A missing tool is a failed gate, never a skip.
#
# Needs: Docker (the daemon must answer), curl, openssl, git, node and, for the person and the desktop, app/node_modules (npm ci in
# app/) and Chromium for the playwright-core of app/package.json. The first `up` builds the server image from nothing, which takes
# some minutes; the first `drive` builds the Rust test on Linux, which takes longer. Every wait is bounded.
#
# Defaults that are decisions (each is one place to change):
#   HOLZWAVE_STANDIN_PORT    8443         the one port, on 127.0.0.1 and inside the network
#   HOLZWAVE_STANDIN_SUBNET  172.31.88    the first three numbers of the private /24 (the server is .10, Caddy is .20)
#   HOLZWAVE_CADDY_IMAGE     caddy:2.11.9 pinned by the digest below; Caddy is Apache-2.0 per its image label. It and the Ubuntu
#                            base of the Linux test image are test tools in containers: neither is in the repository or in the
#                            image of the server.
# The server image is hwstandin-server:local and stays after `down` (it is the build cache of the next `up`; remove it with
# docker rmi hwstandin-server:local). The Ubuntu base of holzwave-linux-test is pinned by tag and digest in scripts/linux-container-test.sh.

PORT=${HOLZWAVE_STANDIN_PORT:-8443}
NET_PREFIX=${HOLZWAVE_STANDIN_SUBNET:-172.31.88}
CADDY_IMAGE=${HOLZWAVE_CADDY_IMAGE:-caddy:2.11.9@sha256:ba5419d52b77fc3e52d78418342ed27f009d9d36dbae790d12a5dfbbde1b4ab7}
LINUX_IMAGE=holzwave-linux-test
IMAGE=hwstandin-server:local

HOST=hw.localtest.me
SERVER=hwstandin-server
CADDY=hwstandin-caddy
DRIVER=hwstandin-driver
NET=hwstandin-net
VOL_DATA=hwstandin-data
VOL_KEY=hwstandin-key
VOL_CONF=hwstandin-conf

# The way the Compose file starts the server: no root, nothing writable but the volumes and the tmpfs, no capability but the four
# the spawn helper needs. The option that stops a process from gaining privileges is left out on purpose: it would stop the file
# capabilities of the helper.
# Each tmpfs has the size of the Compose file: writing past it fails for the writer, and it counts for the container's memory.
TMPFS="--tmpfs /run/holzwave:rw,nosuid,nodev,noexec,uid=10001,gid=10001,mode=0700,size=16m --tmpfs /tmp:rw,nosuid,nodev,noexec,mode=1777,size=256m"
HARDEN="--read-only --user 10001:10001 --cap-drop ALL --cap-add CHOWN --cap-add KILL --cap-add SETGID --cap-add SETUID $TMPFS"
CONFINED="--read-only --user 10001:10001 --cap-drop ALL $TMPFS"

here=$(cd "$(dirname "$0")" && pwd)
root=$(dirname "$here")
# shellcheck source=scripts/engine-container.sh
. "$here/engine-container.sh"
STATE=$root/target/server-standin
ORIGIN=https://$HOST:$PORT

TEARDOWN=no
DRIVER_STARTED=no
CTL_AT=0
CTL_DETAIL=
WATCH_PID=
TAB=$(printf '\t')

say() { echo "server-standin: $*"; }
fail() {
    echo "server-standin: FAILED: $*" >&2
    exit 1
}
die2() {
    echo "server-standin: $*" >&2
    exit 2
}
need() {
    command -v "$1" >/dev/null 2>&1 || die2 "$1 is not installed ($2)"
}

# ---- what every exit path removes ---------------------------------------------------------------------------------------------

# Removes every Docker object this script makes, by its exact name, and the state directory. Idempotent. It never touches an image,
# a volume or a container it did not name, and never prunes.
down_all() {
    for container in "$DRIVER" "$CADDY" "$SERVER"; do
        docker rm -f -v "$container" >/dev/null 2>&1
    done
    docker network rm "$NET" >/dev/null 2>&1
    for volume in "$VOL_DATA" "$VOL_KEY" "$VOL_CONF"; do
        docker volume rm -f "$volume" >/dev/null 2>&1
    done
    case "$STATE" in
        */target/server-standin) rm -rf "$STATE" ;;
        *) echo "server-standin: refusing to remove an unexpected state directory $STATE" >&2 ;;
    esac
}

# Whether anything of the stand-in exists: a container, the network, a volume or the state directory.
leftovers() {
    for container in "$DRIVER" "$CADDY" "$SERVER"; do
        docker container inspect "$container" >/dev/null 2>&1 && return 0
    done
    docker network inspect "$NET" >/dev/null 2>&1 && return 0
    for volume in "$VOL_DATA" "$VOL_KEY" "$VOL_CONF"; do
        docker volume inspect "$volume" >/dev/null 2>&1 && return 0
    done
    [ -e "$STATE" ]
}

cleanup() {
    if [ -n "$WATCH_PID" ]; then
        kill "$WATCH_PID" 2>/dev/null
    fi
    if [ "$DRIVER_STARTED" = yes ]; then
        docker rm -f -v "$DRIVER" >/dev/null 2>&1
    fi
    if [ "$TEARDOWN" = yes ]; then
        down_all
    fi
    return 0
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

# ---- small helpers ------------------------------------------------------------------------------------------------------------

# Milliseconds of a clock that only runs forward and is the same for every process on this computer, so that the time of a control
# can be compared with the time a tab saw its header change (scripts/server-standin-people.mjs uses the same clock).
now_ms() {
    node -e 'process.stdout.write(String(process.hrtime.bigint() / 1000000n))'
}

need_docker() {
    need docker "the containers run in Docker"
    docker info >/dev/null 2>&1 || die2 "Docker does not answer (is the daemon or Docker Desktop running?)"
}

need_up() {
    need_docker
    if [ ! -d "$STATE" ] || ! docker container inspect "$SERVER" >/dev/null 2>&1 || ! docker container inspect "$CADDY" >/dev/null 2>&1; then
        die2 "the stand-in is not up: run sh scripts/server-standin.sh up"
    fi
}

check_settings() {
    case "$PORT" in
        "" | *[!0-9]*) die2 "HOLZWAVE_STANDIN_PORT is not a number" ;;
    esac
    [ "$PORT" -ge 1024 ] && [ "$PORT" -le 65535 ] || die2 "HOLZWAVE_STANDIN_PORT must be between 1024 and 65535"
    case "$NET_PREFIX" in
        *[!0-9.]* | "" | *.*.*.*) die2 "HOLZWAVE_STANDIN_SUBNET is not the first three numbers of a network, such as 172.31.88" ;;
        *.*.*) ;;
        *) die2 "HOLZWAVE_STANDIN_SUBNET is not the first three numbers of a network, such as 172.31.88" ;;
    esac
}

banner() {
    say "this is a stand-in, not a public proxy or CA: Caddy on this computer in front of one server container,"
    say "a certificate authority made for this run, and the network of Docker. It says nothing about a real proxy,"
    say "a public certificate authority, a second computer or a real network."
}

# The status of a request through the proxy, 000 when none came back. $1 method, $2 path, $3 the longest wait in seconds.
status_of() {
    curl -sS --max-time "${3:-5}" -X "$1" -o /dev/null -w '%{http_code}' --cacert "$STATE/ca/ca.crt" \
        --resolve "$HOST:$PORT:127.0.0.1" ${4:+-d "$4"} "$ORIGIN$2" 2>/dev/null
}

# Copies files of a directory into /etc/caddy of the proxy container, owned by root (the container's own user: Caddy reads them
# without any capability to read the files of others). $1 the directory, then the names.
to_caddy() {
    from=$1
    shift
    COPYFILE_DISABLE=1 tar -c -C "$from" --uid 0 --gid 0 "$@" 2>/dev/null | docker cp - "$CADDY:/etc/caddy" >/dev/null 2>&1
}

# Waits until the proxy answers 200 for the sign-in state. $1 the longest wait in seconds.
wait_through_proxy() {
    waited_from=$(date +%s)
    while :; do
        [ "$(status_of GET /api/session 5)" = 200 ] && return 0
        [ $(($(date +%s) - waited_from)) -lt "$1" ] || return 1
        sleep 1
    done
}

# ---- the files ----------------------------------------------------------------------------------------------------------------

# The throwaway authority and the certificate of the stand-in. The authority may name nothing but $HOST; its key never leaves the
# state directory and is never installed anywhere on this computer. A certificate for another name under it must fail, which is
# proved here with a second one.
make_ca() {
    ca=$STATE/ca
    (
        umask 077
        mkdir -p "$ca"
        cat >"$ca/ca.cnf" <<EOF
[req]
distinguished_name = dn
prompt = no
x509_extensions = v3_ca
[dn]
CN = holzWave stand-in throwaway CA
[v3_ca]
basicConstraints = critical,CA:TRUE,pathlen:0
keyUsage = critical,keyCertSign,cRLSign
subjectKeyIdentifier = hash
nameConstraints = critical,permitted;DNS:$HOST
EOF
        for name in leaf other; do
            if [ "$name" = leaf ]; then names=$HOST; else names=example.org; fi
            cat >"$ca/$name.ext" <<EOF
basicConstraints = critical,CA:FALSE
keyUsage = critical,digitalSignature
extendedKeyUsage = serverAuth
subjectAltName = DNS:$names
authorityKeyIdentifier = keyid
subjectKeyIdentifier = hash
EOF
        done
        openssl req -x509 -config "$ca/ca.cnf" -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -days 3 \
            -keyout "$ca/ca.key" -out "$ca/ca.crt" 2>/dev/null || exit 1
        for name in leaf other; do
            if [ "$name" = leaf ]; then names=$HOST; else names=example.org; fi
            openssl req -new -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -subj "/CN=$names" \
                -keyout "$ca/$name.key" -out "$ca/$name.csr" 2>/dev/null &&
                openssl x509 -req -in "$ca/$name.csr" -CA "$ca/ca.crt" -CAkey "$ca/ca.key" -CAcreateserial -days 2 \
                    -extfile "$ca/$name.ext" -out "$ca/$name.crt" 2>/dev/null || exit 1
        done
    ) || fail "the throwaway certificate authority could not be made (openssl)"
    openssl verify -CAfile "$ca/ca.crt" "$ca/leaf.crt" >/dev/null 2>&1 || fail "the certificate of $HOST does not verify under its authority"
    if openssl verify -CAfile "$ca/ca.crt" "$ca/other.crt" >/dev/null 2>&1; then
        fail "the authority signed a certificate for example.org that verifies: its name constraints do not hold"
    fi
    rm -f "$ca/other.crt" "$ca/other.key" "$ca/other.csr" "$ca/other.ext"
    # What Chromium is told to accept: the hash of the public key of this one certificate and nothing else.
    openssl x509 -in "$ca/leaf.crt" -pubkey -noout | openssl pkey -pubin -outform der | openssl dgst -sha256 -binary |
        openssl base64 -A >"$ca/leaf.spki" || fail "the key hash of the certificate could not be made"
    # Public, and read by the container of the desktop and by Chromium's call: the certificate of the authority and the key hash.
    chmod 0644 "$ca/ca.crt" "$ca/leaf.spki"
    say "a throwaway authority (P-256, 3 days, permits only $HOST) and a certificate for $HOST (2 days); a certificate for example.org under it does not verify"
}

# The Caddyfile for `proxy` (the proxy as it is) or for a status that every request is answered with; for 429 only the start of a
# device sign-in is, the rest goes through. $1 the mode.
write_caddyfile() {
    mkdir -p "$STATE/caddy"
    case "$1" in
        proxy | 502 | 503 | 504 | 429) ;;
        *) die2 "no Caddyfile for '$1'" ;;
    esac
    {
        printf '{\n\tauto_https off\n\tservers {\n\t\tprotocols h1 h2\n\t}\n}\n\n'
        printf 'https://%s:%s {\n\ttls /etc/caddy/leaf.crt /etc/caddy/leaf.key\n' "$HOST" "$PORT"
        case "$1" in
            proxy) proxy_lines "$TAB" ;;
            429)
                printf '\t@start {\n\t\tmethod POST\n\t\tpath /api/device/code\n\t}\n'
                printf '\thandle @start {\n\t\theader Retry-After 60\n\t\trespond 429\n\t}\n'
                printf '\thandle {\n'
                proxy_lines "$TAB$TAB"
                printf '\t}\n'
                ;;
            *) printf '\trespond %s\n' "$1" ;;
        esac
        printf '}\n'
    } >"$STATE/caddy/Caddyfile"
}

# The reverse proxy to the server, as every real deployment has it: the WebSocket upgrades (/ws and /ws/device) pass, nothing is
# buffered, and an upgraded connection that is open stays open for ten minutes when the configuration is reloaded. $1 the indent.
proxy_lines() {
    printf '%sreverse_proxy %s:8443 {\n%s\tflush_interval -1\n%s\tstream_close_delay 10m\n%s\ttransport http {\n%s\t\tdial_timeout 3s\n%s\t}\n%s}\n' \
        "$1" "$SERVER" "$1" "$1" "$1" "$1" "$1" "$1"
}

# The server's configuration, in the volume the server mounts: `proxy` mode with Caddy's address as the one trusted proxy.
write_server_config() {
    docker volume create "$VOL_CONF" >/dev/null || fail "the configuration volume could not be made"
    printf '{\n  "public_url": "%s",\n  "listen": "0.0.0.0:8443",\n  "tls": {\n    "mode": "proxy",\n    "trusted_proxies": ["%s.20"]\n  },\n  "auth": {\n    "password_totp": true\n  }\n}\n' \
        "$ORIGIN" "$NET_PREFIX" |
        docker run --rm -i --user 0:0 --entrypoint sh -v "$VOL_CONF":/m "$IMAGE" \
            -c 'cat >/m/server.json && chmod 0755 /m && chmod 0644 /m/server.json' || fail "the server configuration could not be written"
}

# ---- up / down ----------------------------------------------------------------------------------------------------------------

do_up() {
    banner
    need_docker
    need curl "the script waits for the proxy with it"
    need openssl "the certificate authority is made with it"
    need git "the image is built from the committed tree"
    need node "the person and the clock use it"
    check_settings
    [ -z "$(git -C "$root" status --porcelain 2>/dev/null)" ] ||
        die2 "the tree has uncommitted changes: commit them first, so that the stand-in tests what is committed (git status --porcelain lists them)"
    if leftovers; then
        die2 "a stand-in exists already: run sh scripts/server-standin.sh down first"
    fi
    TEARDOWN=yes

    mkdir -p "$root/target"
    if ! (umask 077 && mkdir -p "$STATE/ctl"); then fail "the state directory could not be made"; fi
    chmod 0700 "$STATE" "$STATE/ctl"

    revision=$(git -C "$root" rev-parse HEAD) || fail "git does not know the commit"
    version=$(sed -n 's/^version = "\(.*\)"$/\1/p' "$root/Cargo.toml" | head -n 1)
    say "building $IMAGE from the commit $revision (the first build takes some minutes; the log is $STATE/build.log)"
    docker build -t "$IMAGE" -f "$root/packaging/docker/Dockerfile" --build-arg "VERSION=$version" --build-arg "REVISION=$revision" \
        "$root" >"$STATE/build.log" 2>&1 || {
        tail -n 40 "$STATE/build.log" >&2
        fail "the image build failed (packaging/docker/Dockerfile)"
    }
    built=$(docker image inspect -f '{{index .Config.Labels "org.opencontainers.image.revision"}}' "$IMAGE" 2>/dev/null)
    [ "$built" = "$revision" ] || fail "the image says it was built from '$built', not from $revision"
    say "server image $IMAGE: id $(docker image inspect -f '{{.Id}}' "$IMAGE"), revision $built"
    say "proxy image $CADDY_IMAGE"

    make_ca
    write_server_config

    for volume in "$VOL_DATA" "$VOL_KEY"; do
        docker volume create "$volume" >/dev/null || fail "the volume $volume could not be made"
    done
    # shellcheck disable=SC2086 # CONFINED is a list of options
    docker run --rm $CONFINED -v "$VOL_KEY":/etc/holzwave/key "$IMAGE" keygen >/dev/null || fail "keygen did not make the server key"
    docker network create --subnet "$NET_PREFIX.0/24" "$NET" >/dev/null ||
        die2 "the network $NET could not be made (does $NET_PREFIX.0/24 overlap another network? set HOLZWAVE_STANDIN_SUBNET)"

    # shellcheck disable=SC2086 # HARDEN is a list of options
    docker run -d --name "$SERVER" --network "$NET" --ip "$NET_PREFIX.10" $HARDEN --stop-timeout 30 \
        --health-interval 2s --health-start-period 0s \
        -v "$VOL_DATA":/data -v "$VOL_KEY":/etc/holzwave/key:ro -v "$VOL_CONF":/etc/holzwave/conf:ro \
        -e HOLZWAVE_SERVER_CONFIG=/etc/holzwave/conf/server.json "$IMAGE" >/dev/null || fail "the server container did not start"
    waited_from=$(date +%s)
    until docker exec "$SERVER" holzwave-server healthcheck >/dev/null 2>&1; do
        [ "$(docker inspect -f '{{.State.Running}}' "$SERVER")" = true ] || {
            docker logs --tail 40 "$SERVER" >&2
            fail "the server container stopped"
        }
        [ $(($(date +%s) - waited_from)) -lt 90 ] || fail "the server did not become healthy within 90 seconds"
        sleep 1
    done
    say "the server is healthy ($NET_PREFIX.10, proxy mode, trusted proxy $NET_PREFIX.20)"

    write_caddyfile proxy
    # The binary of the image carries a file capability for low ports, which needs that one capability in the container's set; the
    # tmpfs mounts keep the volumes the image declares from becoming anonymous volumes.
    docker create --name "$CADDY" --network "$NET" --ip "$NET_PREFIX.20" -p "127.0.0.1:$PORT:$PORT" --cap-drop ALL \
        --cap-add NET_BIND_SERVICE --tmpfs /data --tmpfs /config "$CADDY_IMAGE" >/dev/null || fail "the proxy container could not be made (is $CADDY_IMAGE pulled?)"
    to_caddy "$STATE/ca" leaf.crt leaf.key || fail "the certificate could not be copied into the proxy"
    to_caddy "$STATE/caddy" Caddyfile || fail "the Caddyfile could not be copied into the proxy"
    docker start "$CADDY" >/dev/null ||
        die2 "the proxy did not start (is port $PORT on 127.0.0.1 in use? set HOLZWAVE_STANDIN_PORT)"
    wait_through_proxy 60 || {
        docker logs --tail 40 "$CADDY" >&2
        fail "the server did not answer through the proxy within 60 seconds"
    }
    say "the proxy answers: $ORIGIN (127.0.0.1 only)"

    # The one-time token of the first administrator, from the server's log into a file only this user can read.
    (
        umask 077
        docker logs "$SERVER" 2>/dev/null | grep -o 'hwb_[A-Za-z0-9_-]*' | head -n 1 >"$STATE/setup.token"
    )
    [ -s "$STATE/setup.token" ] || fail "the server's log holds no setup token"
}

up() {
    do_up
    TEARDOWN=no
    say "up: next, make the person with: sh scripts/server-standin.sh people setup"
    say "up: remove everything with: sh scripts/server-standin.sh down"
}

down() {
    need_docker
    if leftovers; then
        down_all
        if leftovers; then
            fail "something of the stand-in is still there (docker ps -a, docker network ls, docker volume ls: names hwstandin-...)"
        fi
        say "down: containers, network, volumes and state removed (the image $IMAGE stays as the build cache)"
    else
        say "down: nothing to remove"
    fi
}

status() {
    need_docker
    if ! leftovers; then
        say "status: not up"
        return 0
    fi
    for container in "$CADDY" "$SERVER" "$DRIVER"; do
        state=$(docker container inspect -f '{{.State.Status}}' "$container" 2>/dev/null) || state=absent
        say "status: $container $state"
    done
    say "status: $ORIGIN, state in $STATE"
    if [ -f "$STATE/ca/ca.crt" ]; then
        say "status: the authority's certificate: $STATE/ca/ca.crt"
    fi
    say "status: the code answers $(status_of GET /api/session 5) for /api/session through the proxy"
}

# ---- the person ---------------------------------------------------------------------------------------------------------------

run_people() {
    need node "the person is driven with it"
    [ -d "$root/app/node_modules/playwright-core" ] || die2 "playwright-core is not installed: run npm ci in app/"
    people_command=$1
    shift
    node "$here/server-standin-people.mjs" "$people_command" --state "$STATE" --origin "$ORIGIN" --spki "$(cat "$STATE/ca/leaf.spki")" "$@"
}

people() {
    need_up
    case "${1:-}" in
        setup) run_people setup ;;
        *) die2 "usage: sh scripts/server-standin.sh people setup" ;;
    esac
}

approve() {
    need_up
    [ -n "${1:-}" ] || die2 "usage: sh scripts/server-standin.sh approve CODE"
    run_people approve "$1"
}

watch_session() {
    need_up
    [ -n "${1:-}" ] || die2 "usage: sh scripts/server-standin.sh watch SESSION [--limit SECONDS]"
    session=$1
    shift
    run_people watch "$@" "$session"
}

# ---- the controls -------------------------------------------------------------------------------------------------------------
# Each prints what it did and when (now_ms) and sets CTL_AT; an answer to a step is written from CTL_AT.

ctl_done() {
    CTL_AT=$(now_ms)
    say "$1 at $CTL_AT ms"
}

ctl_pause_proxy() {
    docker pause "$CADDY" >/dev/null 2>&1 || return 1
    ctl_done "pause-proxy: $CADDY paused (a network that goes silent)"
}

ctl_unpause_proxy() {
    docker unpause "$CADDY" >/dev/null 2>&1 || return 1
    ctl_done "unpause-proxy: $CADDY unpaused"
}

ctl_stop_server() {
    docker stop -t 30 "$SERVER" >/dev/null 2>&1 || return 1
    ctl_done "stop-server: $SERVER stopped (the proxy now answers 502)"
}

ctl_start_server() {
    docker start "$SERVER" >/dev/null 2>&1 || return 1
    ctl_done "start-server: $SERVER started"
}

ctl_restart_server() {
    docker restart -t 30 "$SERVER" >/dev/null 2>&1 || return 1
    ctl_done "restart-server: $SERVER restarted (as docker compose restart does)"
}

# Every request is answered with the status, or with 429 for the start of a device sign-in only; `off` puts the proxy back.
# Caddy reloads its configuration without a restart. An upgraded connection that is open stays open for ten minutes.
ctl_answer() {
    case "$1" in
        502 | 503 | 504 | 429) mode=$1 ;;
        off) mode=proxy ;;
        *) die2 "usage: sh scripts/server-standin.sh answer 502|503|504|429|off" ;;
    esac
    write_caddyfile "$mode"
    to_caddy "$STATE/caddy" Caddyfile || return 1
    reloaded=$(docker exec "$CADDY" caddy reload --config /etc/caddy/Caddyfile --adapter caddyfile 2>&1) || {
        echo "$reloaded" | tail -n 5 >&2
        return 1
    }
    ctl_done "answer: the proxy answers $1 (reloaded without a restart)"
}

control() {
    need_up
    case "$1" in
        pause-proxy) ctl_pause_proxy ;;
        unpause-proxy) ctl_unpause_proxy ;;
        stop-server) ctl_stop_server ;;
        start-server) ctl_start_server ;;
        restart-server) ctl_restart_server ;;
        answer) ctl_answer "${2:-}" ;;
    esac || fail "$1 did not work (docker ps -a shows what runs)"
}

# A tab of the person that shows session $1 and says every change of its header, started in the background; its lines go to
# ctl/watch.log, which the desktop in the container can read. Returns when the tab has printed its first line, so the session is
# attached before the step is answered. Only one at a time; the tab ends by itself on `Session ended`, or after 240 seconds.
start_watch() {
    case "$1" in
        "" | *[!0-9]*) return 1 ;;
    esac
    [ -z "$WATCH_PID" ] || return 1
    rm -f "$STATE/ctl/watch.log"
    node "$here/server-standin-people.mjs" watch --state "$STATE" --origin "$ORIGIN" --spki "$(cat "$STATE/ca/leaf.spki")" --limit 240 "$1" \
        >"$STATE/ctl/watch.log" 2>&1 </dev/null &
    WATCH_PID=$!
    waited_from=$(date +%s)
    until grep -q '^watch: ' "$STATE/ctl/watch.log" 2>/dev/null; do
        kill -0 "$WATCH_PID" 2>/dev/null || return 1
        [ $(($(date +%s) - waited_from)) -lt 90 ] || return 1
        sleep 1
    done
    CTL_AT=$(now_ms)
}

# Waits for the watching tab to end (it does when its pane says `Session ended`); a tab that is still there after 90 seconds is
# stopped, and its log says what it saw.
finish_watch() {
    [ -n "$WATCH_PID" ] || return 1
    waited_from=$(date +%s)
    while kill -0 "$WATCH_PID" 2>/dev/null; do
        if [ $(($(date +%s) - waited_from)) -ge 90 ]; then
            kill "$WATCH_PID" 2>/dev/null
            break
        fi
        sleep 1
    done
    wait "$WATCH_PID" 2>/dev/null
    WATCH_PID=
    CTL_AT=$(now_ms)
}

# How many devices the person has on the server, as the page's list says; the number goes to the desktop as the detail of the
# answer.
count_devices() {
    counted=$(run_people devices </dev/null) || return 1
    CTL_DETAIL=$(printf '%s\n' "$counted" | sed -n 's/^devices: \([0-9][0-9]*\).*/\1/p' | head -n 1)
    [ -n "$CTL_DETAIL" ] || return 1
    CTL_AT=$(now_ms)
}

# One step a row asks for, by its words. Sets CTL_AT, and CTL_DETAIL for a step that has something to tell. Anything else is no step.
run_step() {
    case "$1" in
        ping) CTL_AT=$(now_ms) ;;
        "watch-start "*) start_watch "${1#watch-start }" ;;
        watch-result) finish_watch ;;
        count-devices) count_devices ;;
        pause-proxy) ctl_pause_proxy ;;
        unpause-proxy) ctl_unpause_proxy ;;
        stop-server) ctl_stop_server ;;
        start-server) ctl_start_server ;;
        restart-server) ctl_restart_server ;;
        "answer 502" | "answer 503" | "answer 504" | "answer 429" | "answer off") ctl_answer "${1#answer }" ;;
        *) return 1 ;;
    esac
}

# ---- the desktop --------------------------------------------------------------------------------------------------------------

# The working tree as a tar stream, as scripts/linux-container-test.sh makes it: without target, node_modules, .engine (the engine
# of this machine) and .planning, and of .git only what `git ls-files` needs.
tree_stream() {
    COPYFILE_DISABLE=1 tar -c -C "$root" --exclude target --exclude .git/objects --exclude .git/config --exclude .git/hooks \
        --exclude .git/logs --exclude .git/FETCH_HEAD --exclude node_modules --exclude .planning --exclude .engine .
}

drive() {
    row=${1:-}
    case "$row" in
        "" | *[!a-z0-9_-]*) die2 "usage: sh scripts/server-standin.sh drive ROW (a row of host/tests/standin.rs: lower case, digits, - and _)" ;;
    esac
    # The row `frozen-proxy` is the test `frozen_proxy`.
    test_name=$(printf '%s' "$row" | tr - _)
    need_up
    need tar "the tree is streamed with it"
    docker image inspect "$LINUX_IMAGE" >/dev/null 2>&1 || {
        say "drive: making the image $LINUX_IMAGE (scripts/linux-container-test.sh image)"
        sh "$here/linux-container-test.sh" image >/dev/null || die2 "the image $LINUX_IMAGE could not be made"
    }
    # The desktop test is built in the Linux test image with the engine that scripts/engine.sh builds there from the checked archives.
    engine_container_prepare native || die2 "the terminal engine could not be fetched and checked (scripts/engine.sh fetch)"
    ctl=$STATE/ctl
    rm -f "$ctl/answer" "$ctl/watch.log" "$STATE/drive.code"
    fifo=$STATE/drive.fifo
    log=$STATE/drive-$row.log
    rm -f "$fifo"
    mkfifo "$fifo" || die2 "no named pipe could be made"
    : >"$log"
    chmod 0600 "$log"

    DRIVER_STARTED=yes
    say "drive: $row (the first run builds the test on Linux, which takes some minutes; the output is kept in $log)"
    # The test runs as root in the container of the Linux test image: the throwaway authority goes into its system store, and the
    # cargo registry, git checkouts and target directory are the volumes of scripts/linux-container-test.sh.
    {
        tree_stream | engine_container_run --rm -i --init --name "$DRIVER" --network "$NET" --add-host "$HOST:$NET_PREFIX.20" \
            -v holzwave-linux-cargo-registry:/root/.cargo/registry -v holzwave-linux-cargo-git:/root/.cargo/git \
            -v holzwave-linux-target:/work/target \
            -v "$ctl":/ctl -v "$STATE/ca/ca.crt":/standin/ca.crt:ro \
            -e CARGO_TERM_COLOR=never -e "CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-2}" \
            -e "HOLZWAVE_STANDIN_URL=$ORIGIN" -e HOLZWAVE_STANDIN_CONTROL=/ctl \
            "$LINUX_IMAGE" \
            sh -c 'tar -x --no-same-owner -C /work && { [ ! -d /work/.git ] || mkdir -p /work/.git/objects; } && cd /work || exit 1
                '"$(engine_container_step)"'
                cp /standin/ca.crt /usr/local/share/ca-certificates/standin-ca.crt && update-ca-certificates >/dev/null 2>&1 && exec "$@"' sh \
            cargo test --locked -p holzwave-host --test standin -- --ignored --nocapture --test-threads=1 "$test_name"
        echo $? >"$STATE/drive.code"
    } >"$fifo" 2>&1 &
    driver_job=$!

    verdict=
    harness=
    while IFS= read -r line; do
        printf '%s\n' "$line" >>"$log"
        # With --nocapture the first line of a test follows the harness's own `test <name> ... ` on the same row.
        case "$line" in
            *"STANDIN "*) line="STANDIN ${line#*STANDIN }" ;;
            *) continue ;;
        esac
        echo "$line"
        case "$line" in
            "STANDIN CODE "*)
                if ! run_people approve "${line#STANDIN CODE }" >>"$log" 2>&1 </dev/null; then
                    harness="the person could not approve the code of the desktop"
                    docker rm -f -v "$DRIVER" >/dev/null 2>&1
                fi
                ;;
            "STANDIN STEP "*)
                step=${line#STANDIN STEP }
                CTL_DETAIL=
                if run_step "$step" >>"$log" 2>&1 </dev/null; then
                    printf 'ok %s%s\n' "$CTL_AT" "${CTL_DETAIL:+ $CTL_DETAIL}" >"$ctl/answer.tmp"
                else
                    harness="the step '$step' could not be done"
                    printf 'failed %s\n' "the step could not be done" >"$ctl/answer.tmp"
                fi
                mv "$ctl/answer.tmp" "$ctl/answer"
                ;;
            "STANDIN RESULT $row ok"*) verdict=ok ;;
            "STANDIN RESULT $row fail"*) verdict=fail ;;
        esac
    done <"$fifo"
    wait "$driver_job"
    if [ -n "$WATCH_PID" ]; then
        kill "$WATCH_PID" 2>/dev/null
        wait "$WATCH_PID" 2>/dev/null
        WATCH_PID=
    fi
    code=$(cat "$STATE/drive.code" 2>/dev/null)
    DRIVER_STARTED=no

    if [ -n "$harness" ]; then
        tail -n 30 "$log" >&2
        die2 "drive $row: the harness failed: $harness"
    fi
    case "$verdict" in
        ok)
            if [ "$code" = 0 ]; then
                say "drive $row: ok"
                return 0
            fi
            tail -n 30 "$log" >&2
            die2 "drive $row: the row says ok but the test ended with status ${code:-unknown}"
            ;;
        fail)
            echo "server-standin: drive $row: the row found a failure (see its result line above)" >&2
            exit 1
            ;;
    esac
    tail -n 30 "$log" >&2
    die2 "drive $row: the test printed no result line (test status ${code:-unknown}): the harness failed"
}

# ---- selftest -----------------------------------------------------------------------------------------------------------------

CHECKS=0
BAD=0
good() {
    CHECKS=$((CHECKS + 1))
    say "selftest: ok: $*"
}
bad() {
    CHECKS=$((CHECKS + 1))
    BAD=$((BAD + 1))
    echo "server-standin: selftest: FAILED: $*" >&2
}

# $1 what is checked, $2 the status wanted, $3 the status got.
expect() {
    if [ "$2" = "$3" ]; then good "$1: $3"; else bad "$1: wanted $2, got $3"; fi
}

selftest() {
    do_up
    # Silent, nothing of the person is needed: the controls are proved with requests that need no sign-in.
    expect "the proxy answers the sign-in state" 200 "$(status_of GET /api/session 5)"

    ctl_pause_proxy || bad "pause-proxy did not pause the proxy"
    began=$(now_ms)
    paused=$(status_of GET /api/session 5)
    took=$(($(now_ms) - began))
    expect "a request to the paused proxy gets no answer" 000 "$paused"
    if [ "$took" -ge 4000 ] && [ "$took" -le 8000 ]; then
        good "the paused proxy is silent, not a refusal: the request ran into its 5 second limit after $took ms"
    else
        bad "the request to the paused proxy ended after $took ms, not at its 5 second limit"
    fi
    ctl_unpause_proxy || bad "unpause-proxy did not unpause the proxy"
    if wait_through_proxy 15; then good "the unpaused proxy answers again"; else bad "the unpaused proxy did not answer within 15 seconds"; fi

    for code in 503 504 502; do
        ctl_answer "$code" || bad "answer $code did not reload the proxy"
        expect "answer $code: the sign-in state" "$code" "$(status_of GET /api/session 5)"
    done
    ctl_answer 429 || bad "answer 429 did not reload the proxy"
    expect "answer 429: the start of a device sign-in" 429 "$(status_of POST /api/device/code 5 '{}')"
    expect "answer 429: the sign-in state still goes through" 200 "$(status_of GET /api/session 5)"
    ctl_answer off || bad "answer off did not reload the proxy"
    expect "answer off: the sign-in state" 200 "$(status_of GET /api/session 5)"
    off_start=$(status_of POST /api/device/code 5 '{}')
    if [ "$off_start" != 429 ] && [ "$off_start" != 000 ]; then good "answer off: the start of a device sign-in reaches the server ($off_start)"; else bad "answer off: the start of a device sign-in still says $off_start"; fi

    ctl_stop_server || bad "stop-server did not stop the server"
    expect "the server is gone: the proxy answers" 502 "$(status_of GET /api/session 10)"
    expect "the server container is not running" false "$(docker inspect -f '{{.State.Running}}' "$SERVER")"
    ctl_start_server || bad "start-server did not start the server"
    if wait_through_proxy 90; then good "the started server answers through the proxy"; else bad "the started server did not answer within 90 seconds"; fi

    before=$(docker inspect -f '{{.State.StartedAt}}' "$SERVER")
    ctl_restart_server || bad "restart-server did not restart the server"
    if wait_through_proxy 90; then good "the restarted server answers through the proxy"; else bad "the restarted server did not answer within 90 seconds"; fi
    after=$(docker inspect -f '{{.State.StartedAt}}' "$SERVER")
    if [ "$before" != "$after" ]; then good "the server container was started again by the restart"; else bad "the restart did not start the container again ($after)"; fi

    down_all
    TEARDOWN=no
    if leftovers; then bad "something of the stand-in is left after the teardown"; else good "nothing of the stand-in is left (containers, network, volumes, state)"; fi
    if [ "$BAD" = 0 ]; then
        say "selftest: ok: $CHECKS checks held"
        return 0
    fi
    echo "server-standin: selftest: $BAD of $CHECKS checks failed" >&2
    exit 1
}

# ---- the call -----------------------------------------------------------------------------------------------------------------

usage() {
    echo "usage: sh scripts/server-standin.sh up | down | status | people setup | approve CODE | watch SESSION | drive ROW |" >&2
    echo "       pause-proxy | unpause-proxy | stop-server | start-server | restart-server | answer 502|503|504|429|off | selftest" >&2
    exit 2
}

command=${1:-}
[ -n "$command" ] && shift
case "$command" in
    up) up ;;
    down) down ;;
    status) status ;;
    people) people "$@" ;;
    approve) approve "$@" ;;
    watch) watch_session "$@" ;;
    drive) drive "$@" ;;
    pause-proxy | unpause-proxy | stop-server | start-server | restart-server) control "$command" ;;
    answer) control answer "$@" ;;
    selftest) selftest ;;
    *) usage ;;
esac
