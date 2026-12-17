#!/bin/sh
# SPDX-FileCopyrightText: 2026 holzcloud.ch
# SPDX-License-Identifier: GPL-3.0-only
# List every published upstream Ghostty security advisory against the pinned engine commit and say whether the pin holds
# the fix. The release checklist runs it (section 1).
#
#   sh scripts/engine-advisories.sh [--commit <40 hex>] [--advisories <file>]
#
# The commit is the `commit=` line of packaging/engine/pin.txt unless --commit gives another one (for example the
# commit of an older pin, to see what it missed). The reviewed advisories, with their scope and fix commit, are in
# packaging/engine/advisories.txt (or the file --advisories names).
#
# One row per advisory: id, severity, scope, fix commit (12 digits), status, summary. The status is
#   FIXED           GitHub's compare of the fix commit and the pinned commit says "ahead" or "identical": the pin
#                   contains the fix. Nothing else makes an advisory FIXED.
#   MISSING         the compare says "behind" or "diverged": the pin does not contain the fix.
#   NOT-IN-LIBRARY  a person reviewed it as an application-only advisory.
#   UNREVIEWED      the advisory is not in advisories.txt, or advisories.txt calls it application-only although the
#                   advisory names libghostty-vt as a package.
#
# Exit status: 0 no library advisory is MISSING and none is UNREVIEWED; 1 at least one is; 2 the run itself failed (no
# gh, no login, a failed API call, no advisories at all, a malformed answer or file). The script only reads from
# GitHub through the gh login; it writes nothing, and it reads and prints no credential.

repo=ghostty-org/ghostty
here=$(cd "$(dirname "$0")" && pwd -P)
root=$(cd "$here/.." && pwd -P)
pin="$root/packaging/engine/pin.txt"
reviewed="$root/packaging/engine/advisories.txt"
commit=

die() {
    echo "engine-advisories: $*" >&2
    exit 2
}

while [ $# -gt 0 ]; do
    case $1 in
    --commit)
        [ $# -ge 2 ] || die "--commit needs a value"
        commit=$2
        shift 2
        ;;
    --advisories)
        [ $# -ge 2 ] || die "--advisories needs a value"
        reviewed=$2
        shift 2
        ;;
    *) die "unknown argument '$1' (usage: engine-advisories.sh [--commit <40 hex>] [--advisories <file>])" ;;
    esac
done

valid_commit() { # 40 lower-case hex digits and nothing else (a newline is not a hex digit)
    [ "${#1}" -eq 40 ] || return 1
    case $1 in *[!0-9a-f]*) return 1 ;; esac
    return 0
}
valid_id() { # GHSA-xxxx-xxxx-xxxx in lower case
    case $1 in
    GHSA-????-????-????)
        case ${1#GHSA-} in *[!0-9a-z-]*) return 1 ;; esac
        return 0
        ;;
    esac
    return 1
}
plain() { # a short value of letters, digits and . , _ - only
    [ -n "$1" ] || return 1
    case $1 in *[!0-9A-Za-z._,-]*) return 1 ;; esac
    return 0
}

if [ -z "$commit" ]; then
    [ -f "$pin" ] || die "$pin does not exist"
    commit=$(sed -n 's/^commit=//p' "$pin")
    case $commit in *'
'*) die "$pin has more than one commit= line" ;; esac
fi
valid_commit "$commit" || die "the commit '$commit' is not 40 lower-case hex digits"
[ -f "$reviewed" ] || die "$reviewed does not exist"
command -v gh >/dev/null 2>&1 || die "gh is not installed"

tab=$(printf '\t')

# The reviewed list: check every line before anything is fetched.
review_ids=
seen=
while IFS="$tab" read -r id scope fix summary; do
    case $id in '' | '#'*) continue ;; esac
    valid_id "$id" || die "$reviewed: '$id' is not a GHSA id"
    case $scope in
    library) valid_commit "$fix" || die "$reviewed: $id has no 40-digit fix commit" ;;
    app) [ "$fix" = "-" ] || die "$reviewed: $id is app scope and must have '-' as the fix commit" ;;
    *) die "$reviewed: $id has the scope '$scope', not library or app" ;;
    esac
    [ -n "$summary" ] || die "$reviewed: $id has no summary"
    case $seen in *" $id "*) die "$reviewed: $id is listed twice" ;; esac
    seen="$seen $id "
    review_ids=$review_ids$id
done <"$reviewed"
[ -n "$review_ids" ] || die "$reviewed lists no advisory"

# The jq program is for gh, not for the shell: $p is a jq variable.
# shellcheck disable=SC2016
list=$(gh api --paginate "repos/$repo/security-advisories" --jq '.[] | ([.vulnerabilities[]? | .package.name // "-"] | join(",")) as $p | [.ghsa_id, (.severity // "unknown"), (if $p == "" then "-" else $p end)] | @tsv') ||
    die "gh could not list the advisories of $repo"
[ -n "$list" ] || die "the advisory list of $repo is empty; that is an error, not a pass"

fixed=0
missing=0
unreviewed=0
other=0
total=0
printf '%-21s %-9s %-8s %-12s %-15s %s\n' ADVISORY SEVERITY SCOPE FIX STATUS SUMMARY
while IFS="$tab" read -r id severity packages extra; do
    [ -z "$id$severity$packages$extra" ] && continue
    valid_id "$id" || die "the advisory list holds '$id', which is not a GHSA id"
    case $severity in low | medium | high | critical | unknown) ;; *) die "$id has the severity '$severity'" ;; esac
    plain "$packages" || die "$id has a malformed package list"
    [ -z "$extra" ] || die "$id: the advisory list has an unexpected extra field"
    total=$((total + 1))

    scope=-
    fix=-
    summary=
    found=0
    while IFS="$tab" read -r rid rscope rfix rsummary; do
        if [ "$rid" = "$id" ]; then
            found=1
            scope=$rscope
            fix=$rfix
            summary=$rsummary
            break
        fi
    done <"$reviewed"

    if [ "$found" -eq 0 ]; then
        status=UNREVIEWED
        summary="not in advisories.txt: review it and record its scope and fix commit"
        unreviewed=$((unreviewed + 1))
    elif [ "$scope" = app ]; then
        case ",$packages," in
        *,libghostty-vt,*)
            status=UNREVIEWED
            summary="advisories.txt says app, but the advisory names libghostty-vt as a package"
            unreviewed=$((unreviewed + 1))
            ;;
        *)
            status=NOT-IN-LIBRARY
            other=$((other + 1))
            ;;
        esac
    else
        answer=$(gh api "repos/$repo/compare/$fix...$commit?per_page=1" --jq .status) ||
            die "gh could not compare $fix with $commit for $id"
        case $answer in
        ahead | identical)
            status=FIXED
            fixed=$((fixed + 1))
            ;;
        behind | diverged)
            status=MISSING
            missing=$((missing + 1))
            ;;
        *) die "the compare for $id answered '$answer', which is not one of ahead, identical, behind, diverged" ;;
        esac
    fi
    shortfix=$fix
    [ "$fix" = "-" ] || shortfix=$(printf '%s' "$fix" | cut -c1-12)
    printf '%-21s %-9s %-8s %-12s %-15s %s\n' "$id" "$severity" "$scope" "$shortfix" "$status" "$summary"
done <<EOF
$list
EOF

[ "$total" -gt 0 ] || die "the advisory list of $repo holds no advisory"
echo "engine-advisories: commit $commit: $total advisories, $fixed fixed, $missing missing, $unreviewed unreviewed, $other not in the library"
if [ "$missing" -gt 0 ] || [ "$unreviewed" -gt 0 ]; then
    echo "engine-advisories: a MISSING or UNREVIEWED line stops the release until it is resolved or the owner accepts it in writing" >&2
    exit 1
fi
echo "engine-advisories: ok"
