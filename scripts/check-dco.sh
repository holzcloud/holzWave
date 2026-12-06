#!/bin/sh
# SPDX-FileCopyrightText: 2026 holzcloud.ch
# SPDX-License-Identifier: GPL-3.0-only
# Developer Certificate of Origin check: every non-merge commit in BASE..HEAD carries a `Signed-off-by` line whose email
# is the email of the commit's author or committer (`git commit -s` writes it). Exits 1 and names the commits that do not.
#
#   sh scripts/check-dco.sh <base> <head>
#
# Read-only: it only runs `git log` and `git rev-list`. Used by .github/workflows/checks.yml on pull requests.
set -eu

[ "$#" -eq 2 ] || { echo "usage: sh scripts/check-dco.sh <base> <head>" >&2; exit 2; }
base=$1
head=$2

bad=0
count=0
for c in $(git rev-list --no-merges "$base..$head"); do
  count=$((count + 1))
  author=$(git log -1 --format='%ae' "$c")
  committer=$(git log -1 --format='%ce' "$c")
  signed=$(git log -1 --format='%(trailers:key=Signed-off-by,valueonly)' "$c")
  if printf '%s\n' "$signed" | grep -qF "<$author>" || printf '%s\n' "$signed" | grep -qF "<$committer>"; then
    continue
  fi
  bad=$((bad + 1))
  echo "no matching Signed-off-by: $(git log -1 --format='%h %s (%an <%ae>)' "$c")" >&2
done

if [ "$bad" -ne 0 ]; then
  echo "$bad of $count commit(s) lack a Signed-off-by line. Amend with 'git commit --amend -s' or 'git rebase --signoff'." >&2
  exit 1
fi
echo "DCO: $count commit(s) signed off"
