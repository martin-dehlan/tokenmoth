#!/usr/bin/env bash
# Fail when the checkout carries the demo recording code (auth gate bypassed,
# fixtures shown as live data), so it is never deployed or merged.
#
#   scripts/check_demo_branch.sh [base]      # base defaults to origin/main
#
# Any one of these is enough:
#   - the branch is named demo/*
#   - a commit since base has "[DO NOT MERGE]" in its subject
#   - a file in frontend/ contains the "[demo/recording]" marker comment
# Run by scripts/deploy-web.sh and by CI. How the branch is marked: scripts/README.md.
set -euo pipefail

BASE="${1:-origin/main}"
cd "$(dirname "$0")/.."
rc=0
fail() { echo "check_demo_branch: $1" >&2; rc=1; }

# On a pull request CI checks out a detached merge commit; the name is in the env.
branch="${GITHUB_HEAD_REF:-$(git branch --show-current)}"
case "$branch" in demo/*) fail "branch '$branch' is a demo branch" ;; esac

# An unknown base must not pass as "no marked commits".
git rev-parse --verify --quiet "$BASE^{commit}" >/dev/null \
  || { echo "check_demo_branch: base '$BASE' not found, run 'git fetch origin'" >&2; exit 2; }
log="$(git log --format='%h %s' "$BASE..HEAD")" || { echo "check_demo_branch: git log failed" >&2; exit 2; }
marked="$(grep -F '[DO NOT MERGE]' <<<"$log" || true)"
[ -z "$marked" ] || fail "commits marked DO NOT MERGE:
$marked"

# Untracked files count too: a deploy uploads the working tree.
grc=0
files="$(git grep --untracked -lF '[demo/recording]' -- frontend)" || grc=$?
[ "$grc" -le 1 ] || { echo "check_demo_branch: git grep failed" >&2; exit 2; }
[ -z "$files" ] || fail "demo recording code in:
$files"

[ "$rc" -ne 0 ] || echo "check_demo_branch: ok"
exit "$rc"
