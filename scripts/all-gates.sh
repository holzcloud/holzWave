#!/bin/sh
# SPDX-FileCopyrightText: 2026 holzcloud.ch
# SPDX-License-Identifier: GPL-3.0-only
# The four gates in one command, with a log per gate and one table at the end.
#
#   sh scripts/all-gates.sh                     run the four gates, in this order, one at a time
#   sh scripts/all-gates.sh --list              print the gate names, one per line, and exit
#   sh scripts/all-gates.sh --only GATE         run one gate (a partial run: it never counts towards a series)
#   sh scripts/all-gates.sh --allow-dirty       run on a tree with uncommitted changes (a partial run, never counted)
#
# The gates (a failing gate does not stop the others):
#   cargo    the tests of the whole workspace and the doc tests, then the server tests that only exist behind its
#            `in-process-workers` feature (without the feature 27 of the 29 server test files compile empty and pass without
#            running a test). The test programs run several at a time (scripts/cargo-parallel.mjs): cargo itself runs them one
#            after the other, which left the machine idle for most of twenty minutes. Last, the project policy test of the core
#            without its default features: a pull request check builds the core this way.
#   unit    npm test, in app/ (builds the page, then the unit tests)
#   browser  npm run test:browser, in app/ (builds the page, then every browser test file in Chromium and WebKit)
#   perf     sh scripts/perf-check.sh all (core, server and web against the baseline recorded on this machine)
#
# What it keeps: target/all-gates/<UTC stamp>-<short commit>/ holds one log per gate (cargo.log, unit.log, browser.log,
# perf.log) and summary.txt, the table that is also printed. The table gives per gate the status, the seconds, the 1-minute
# load average when the gate started, and one count line (for cargo the sum of the passed, failed and ignored figures of every
# `test result:` line; for the node gates the totals the runner prints; for perf the PERF OK or PERF WORSE lines). A gate
# whose exit status is 0 but which printed no count line counts as failed: a gate that ran nothing proves nothing.
# While the gates run, load.log in the same directory gets one line every 20 seconds (time, 1-minute load average, the three
# busiest processes); a failed gate's section of the table shows the busiest samples of its minutes, so a failure that came
# with a foreign process can be told from one that did not.
#
# A series member: a run of all four gates on a clean tree appends one line to target/all-gates/series.log:
#   <UTC date> <ok or failed> <short commit> <seconds>s gates=4
# Nothing else ever writes to that file: not a run with --only, not a run with --allow-dirty, not a refused run. A release
# tree is checked by three `ok` lines in a row with the same short commit. The commit is the one that ran: a dirty tree is
# refused, and a run during which the tree or HEAD changed ends `failed`.
#
# Exit status: 0 every gate that ran passed, 1 at least one gate failed (or the tree changed during the run), 2 a usage error
# or a tree with uncommitted changes (and no --allow-dirty). Run it on a quiet machine, one process at a time: the gates
# measure time, and a gate that fails while another build or test runs proves nothing either way. Not part of `cargo test`
# or CI: a person runs it, on the machine whose result it is. Each full run takes an hour or more.
set -eu

GATES="cargo unit browser perf"

usage() {
    echo "usage: sh scripts/all-gates.sh [--list | [--only GATE] [--allow-dirty]]   gates: $GATES" >&2
    exit 2
}

only=""
allow_dirty=no
list=no
while [ "$#" -gt 0 ]; do
    case "$1" in
        --list) list=yes ;;
        --allow-dirty) allow_dirty=yes ;;
        --only)
            [ "$#" -ge 2 ] || usage
            only=$2
            shift
            ;;
        *) usage ;;
    esac
    shift
done

if [ "$list" = yes ]; then
    for gate in $GATES; do
        echo "$gate"
    done
    exit 0
fi

if [ -n "$only" ]; then
    case " $GATES " in
        *" $only "*) ;;
        *) usage ;;
    esac
fi

cd "$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)"
root=$(pwd)

if [ "$allow_dirty" = no ] && [ -n "$(git status --porcelain)" ]; then
    echo "all-gates: the tree has uncommitted changes (git status --porcelain), so the commit would not be the code that runs; commit or remove them, or give --allow-dirty for a partial run that is never counted" >&2
    exit 2
fi

# The terminal engine of this machine, built before the first gate so that a fresh checkout needs no manual step. A finished
# build is not touched, so a run does not change it. Without it the cargo gate could not link and the perf gate would fail.
sh scripts/engine.sh build >/dev/null || {
    echo "all-gates: the terminal engine could not be built (scripts/engine.sh says why above)" >&2
    exit 2
}

commit=$(git rev-parse --short HEAD)
full_commit=$(git rev-parse HEAD)
stamp=$(date -u +%Y%m%dT%H%M%SZ)
out="$root/target/all-gates/$stamp-$commit"
mkdir -p "$out"

# ---- the gates: each runs in a subshell, writes to its log, and returns the exit status of its commands -------------------

gate_cargo() {
    . scripts/env.sh
    first=0
    second=0
    third=0
    fourth=0
    echo "all-gates: node scripts/cargo-parallel.mjs -- --workspace"
    node scripts/cargo-parallel.mjs -- --workspace || first=$?
    echo "all-gates: cargo test --doc --workspace --locked --offline --no-fail-fast"
    cargo test --doc --workspace --locked --offline --no-fail-fast || second=$?
    echo "all-gates: node scripts/cargo-parallel.mjs -- -p holzwave-server --features in-process-workers"
    node scripts/cargo-parallel.mjs -- -p holzwave-server --features in-process-workers || third=$?
    echo "all-gates: cargo test --locked -p holzwave-core --no-default-features --test project_policy --offline --no-fail-fast"
    cargo test --locked -p holzwave-core --no-default-features --test project_policy --offline --no-fail-fast || fourth=$?
    [ "$first" -eq 0 ] || return "$first"
    [ "$second" -eq 0 ] || return "$second"
    [ "$third" -eq 0 ] || return "$third"
    return "$fourth"
}

gate_unit() {
    cd app
    npm test
}

gate_browser() {
    cd app
    npm run test:browser
}

gate_perf() {
    sh scripts/perf-check.sh all
}

# ---- the count line of each gate, read from its log; empty when the log holds none --------------------------------------------

count_cargo() {
    awk '/^test result:/ {
        for (i = 2; i <= NF; i++) {
            word = $i
            sub(/;$/, "", word)
            if (word == "passed") p += $(i - 1)
            else if (word == "failed") f += $(i - 1)
            else if (word == "ignored") g += $(i - 1)
        }
        n++
    }
    END { if (n > 0) printf "%d passed, %d failed, %d ignored in %d test results", p, f, g, n }' "$1"
}

count_unit() {
    LC_ALL=C sed -n -E 's/^(# |ℹ )(pass|fail|cancelled|skipped) ([0-9]+).*/\2 \3/p' "$1" | awk '
        { v[$1] = $2 }
        END { if ("pass" in v) printf "%d passed, %d failed, %d cancelled, %d skipped", v["pass"], v["fail"], v["cancelled"], v["skipped"] }'
}

count_browser() {
    passed=$(LC_ALL=C grep -E '^[0-9]+ passed, [0-9]+ failed$' "$1" | tail -n 1) || passed=""
    [ -n "$passed" ] || return 0
    set_aside=$(LC_ALL=C grep -E '^quarantined: [0-9]+ ' "$1" | tail -n 1 | sed 's/ (.*//') || set_aside=""
    echo "$passed; $set_aside"
}

count_perf() {
    ok=$(grep -c '^PERF OK$' "$1") || ok=0
    worse=$(grep -c '^PERF WORSE$' "$1") || worse=0
    [ "$ok" -gt 0 ] || [ "$worse" -gt 0 ] || return 0
    echo "PERF OK x$ok, PERF WORSE x$worse"
}

# The lines of a failed gate's log that say what failed, so the table can name them.
failure_lines() {
    case "$1" in
        cargo) pattern='^test .* FAILED$|^error(\[[A-Z0-9]+\])?: |^failures:$|^    [a-z_0-9:]+$' ;;
        unit) pattern='^not ok |^# fail [1-9]|^ℹ fail [1-9]|^✖ ' ;;
        browser) pattern='^FAIL ' ;;
        perf) pattern='^(WORSE|worse|PERF WORSE|perf-check:)' ;;
    esac
    found=$(LC_ALL=C grep -E "$pattern" "$2" | head -n 30) || found=""
    if [ -n "$found" ]; then
        echo "$found"
    else
        tail -n 15 "$2"
    fi
}

# One line every 20 seconds: time, 1-minute load average and the three busiest processes (by CPU), to tell a failure that
# came with a foreign process from one that did not. ps only reads; it adds no measurable load of its own.
sample_load() {
    while :; do
        busiest=$(ps -Ao pcpu=,comm= -r | head -n 3 | awk '{ cpu = $1; $1 = ""; printf "%s%% %s; ", cpu, substr($0, 2, 80) }')
        printf '%s %s %s %s\n' "$(date +%s)" "$(date -u +%H:%M:%S)" "$(uptime | sed 's/.*load averages*: *//' | tr -d ',' | awk '{ print $1 }')" "$busiest"
        sleep 20
    done
}

# The busiest samples of load.log between two epoch seconds (from the start of the gate to its end).
busy_samples() {
    awk -v from="$1" -v to="$2" '$1 >= from - 20 && $1 <= to + 20' "$out/load.log" | sort -k3,3 -rn | head -n 6 | cut -d' ' -f2-
}

# ---- run -------------------------------------------------------------------------------------------------------------------

run_list="$GATES"
[ -z "$only" ] || run_list=$only

table="$out/table.tmp"
details="$out/details.tmp"
: > "$table"
: > "$details"
failed_gates=""
run_start=$(date +%s)
sample_load >> "$out/load.log" 2>/dev/null &
sampler=$!
trap 'kill "$sampler" 2>/dev/null || true' EXIT
trap 'exit 1' HUP INT TERM

for gate in $run_list; do
    log="$out/$gate.log"
    load=$(uptime | sed 's/.*load averages*: *//' | tr -d ',' | awk '{ print $1 }')
    echo "all-gates: $gate started at $(date -u +%H:%M:%SZ), load $load (log: $log)" >&2
    gate_start=$(date +%s)
    code=0
    ( "gate_$gate" ) > "$log" 2>&1 || code=$?
    seconds=$(($(date +%s) - gate_start))
    count=$("count_$gate" "$log")
    status=ok
    if [ "$code" -ne 0 ]; then
        status="failed"
    elif [ -z "$count" ]; then
        status="failed"
        count="(exit status 0 but no count line in the log)"
    elif [ "$gate" = perf ] && ! printf '%s' "$count" | grep -q 'PERF WORSE x0'; then
        status="failed"
    fi
    [ -n "$count" ] || count="(no count line)"
    if [ "$status" != ok ]; then
        failed_gates="$failed_gates $gate"
        {
            echo "-- $gate failed (exit status $code), log $log"
            failure_lines "$gate" "$log"
            echo "busiest samples while it ran (time, 1-minute load, busiest processes):"
            busy_samples "$gate_start" "$(date +%s)"
        } >> "$details"
    fi
    printf '%-8s %-7s %-8s %-5s %s\n' "$gate" "$status" "$seconds" "$load" "$count" >> "$table"
    echo "all-gates: $gate $status in ${seconds}s" >&2
done

# The commit that ran must still be the commit of a clean tree: a gate that rewrites a tracked file or moves HEAD ends the run.
changed=""
if [ "$allow_dirty" = no ]; then
    if [ "$(git rev-parse HEAD)" != "$full_commit" ]; then
        changed="HEAD moved during the run"
    elif [ -n "$(git status --porcelain)" ]; then
        changed="the tree changed during the run: $(git status --porcelain | head -n 10 | tr '\n' ';')"
    fi
fi

total=$(($(date +%s) - run_start))
result=ok
if [ -n "$failed_gates" ] || [ -n "$changed" ]; then
    result=failed
fi

series_note="not written (a partial run never counts towards a series)"
if [ -z "$only" ] && [ "$allow_dirty" = no ]; then
    series_note="written to target/all-gates/series.log"
fi

{
    echo "all-gates: $result  commit $full_commit  $(date -u +%Y-%m-%dT%H:%M:%SZ)  ${total}s"
    echo "machine: $(uname -sm), tree $([ "$allow_dirty" = no ] && echo clean || echo "not required clean (--allow-dirty)"), gates run: $run_list"
    echo
    printf '%-8s %-7s %-8s %-5s %s\n' gate status seconds load count
    cat "$table"
    echo
    [ -z "$failed_gates" ] || echo "failed gates:$failed_gates"
    [ -z "$changed" ] || echo "failed: $changed"
    [ ! -s "$details" ] || { echo; cat "$details"; }
    echo
    echo "series line: $series_note"
    echo "logs: $out"
} > "$out/summary.txt"
rm -f "$table" "$details"
cat "$out/summary.txt"

if [ -z "$only" ] && [ "$allow_dirty" = no ]; then
    printf '%s %s %s %ss gates=4\n' "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "$result" "$commit" "$total" >> "$root/target/all-gates/series.log"
fi

[ "$result" = ok ] || exit 1
exit 0
