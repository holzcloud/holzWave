#!/bin/sh
# SPDX-FileCopyrightText: 2026 holzcloud.ch
# SPDX-License-Identifier: GPL-3.0-only
# The check for every day: only what the change can have broken, in a few minutes. The full proof is `scripts/all-gates.sh`,
# which a release needs and nothing else does.
#
#   sh scripts/quick-check.sh              the changes of the working tree and of the commits since origin/main
#   sh scripts/quick-check.sh REF          the changes since REF (a branch, a tag or a commit)
#
# What it runs, from the changed paths:
#   a Rust crate changed   cargo test -p <that crate> and the crates that depend on it (cargo's own reverse-dependency list)
#   app/src or a page test npm test (unit tests, seconds), then the browser tests whose file names, or whose text, mention a
#                          changed source file, in Chromium only (a test file that changed runs too); more than 60 files
#                          to run means the change is wide, and the whole browser suite runs in Chromium
#   anything else          nothing (docs, packaging): the check says so
# It never runs the perf gate and never WebKit: a change that touches the engine-specific behaviour, or one that is about to be
# released, goes through all-gates.sh. Exit status 0 all passed, 1 a check failed, 2 usage.
set -eu
cd "$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)"

base=${1:-}
if [ -z "$base" ]; then
    base=$(git merge-base HEAD origin/main 2>/dev/null || git rev-parse HEAD)
fi
changed=$( { git diff --name-only "$base"; git ls-files --others --exclude-standard; } | sort -u)
if [ -z "$changed" ]; then
    echo "quick-check: nothing changed since $base"
    exit 0
fi

start=$(date +%s)
failed=""
step() {
    name=$1
    shift
    echo "quick-check: $name"
    "$@" || failed="$failed $name"
}

# ---- Rust: the crates with a changed file, and the crates that depend on them -------------------------------------------
crates=""
for dir in $(echo "$changed" | grep -E '\.(rs|toml)$|^Cargo\.lock$' | grep -v '^app/' | xargs -n1 dirname 2>/dev/null | sort -u) \
    $(echo "$changed" | grep -E '^app/src-tauri/' >/dev/null && echo app/src-tauri); do
    d=$dir
    while [ "$d" != "." ] && [ "$d" != "/" ] && [ ! -f "$d/Cargo.toml" ]; do d=$(dirname "$d"); done
    [ -f "$d/Cargo.toml" ] || continue
    name=$(sed -n 's/^name *= *"\(.*\)"/\1/p' "$d/Cargo.toml" | head -n 1)
    [ -z "$name" ] || crates="$crates $name"
done
crates=$(echo "$crates" | tr ' ' '\n' | grep -v '^$' | sort -u | tr '\n' ' ' || true)
if echo "$changed" | grep -qE '^Cargo\.lock$|^Cargo\.toml$'; then
    echo "quick-check: the workspace manifest or lock changed; every crate is affected"
    . scripts/env.sh
    step cargo cargo test --workspace --locked --offline --no-fail-fast
elif [ -n "${crates# }" ]; then
    . scripts/env.sh
    args=""
    for c in $crates; do
        args="$args -p $c"
        for dep in $(cargo tree --locked --offline -e normal,dev --invert "$c" --prefix none --workspace 2>/dev/null | awk '{print $1}' | sort -u); do
            case " $args " in *" -p $dep "*) ;; *) grep -qs "^name *= *\"$dep\"" $(git ls-files '*Cargo.toml') && args="$args -p $dep" ;; esac
        done
    done
    # shellcheck disable=SC2086
    step "cargo$args" cargo test --locked --offline --no-fail-fast $args
fi

# ---- the page -------------------------------------------------------------------------------------------------------------
if echo "$changed" | grep -qE '^app/(src|tests|index\.html|package\.json|build)'; then
    (cd app && step unit npm test)
    stems=$(echo "$changed" | grep -E '^app/src/.*\.(ts|css|js)$' | sed -E 's|.*/||; s|\.[a-z]+$||' | sort -u)
    picked=$(echo "$changed" | grep -E '^app/tests/browser/.*\.test\.mjs$' | sed -E 's|.*/||; s|\.test\.mjs$||')
    for stem in $stems; do
        for f in app/tests/browser/*.test.mjs; do
            if basename "$f" | grep -q "^$stem" || grep -qE "(/|\")$stem(\.[a-z]+)?\"|\b$stem\b" "$f"; then
                picked="$picked $(basename "$f" .test.mjs)"
            fi
        done
    done
    picked=$(echo "$picked" | tr ' ' '\n' | grep -v '^$' | sort -u)
    if [ -z "$picked" ] && ! echo "$changed" | grep -qE '^app/src/.*\.(ts|css|js)$'; then
        echo "quick-check: no page source changed; no browser test chosen"
    elif [ -z "$picked" ] || [ "$(echo "$picked" | wc -l)" -gt 60 ]; then
        (cd app && step browser-all node tests/browser/run.mjs --engine chromium)
    else
        for t in $picked; do
            # --only matches by substring; the exact name must be the whole test name, so `-` is not needed
            (cd app && step "browser:$t" node tests/browser/run.mjs --engine chromium --jobs 1 --only "$t")
        done
    fi
fi

seconds=$(($(date +%s) - start))
if [ -n "$failed" ]; then
    echo "quick-check: FAILED in ${seconds}s:$failed"
    exit 1
fi
echo "quick-check: ok in ${seconds}s (a release needs scripts/all-gates.sh)"
