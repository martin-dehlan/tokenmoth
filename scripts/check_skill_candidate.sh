#!/usr/bin/env bash
# skills@eb445e2 (managed by skills/sync.sh, edit it there)
# check_skill_candidate.sh: a PR that corrects shipped UI must say what the skills learn from it.
#
# Usage:  TITLE="<pr title>" BODY="<pr body>" scripts/check_skill_candidate.sh [base-ref]
# Exit:   0 not a UI correction, or it has the line; 1 the line is missing; 2 TITLE or base ref missing
#
# A UI correction is a PR titled fix(...) or design(...) whose diff touches UI files: in a Dart
# app presentation code, widgets, the theme or l10n copy; in a web app pages and components
# (tsx/jsx under app/ and components/, also below src/) and stylesheets. Both lists are always
# applied: a repo only has the paths of its own stack, so no flag is needed. Run it from the app
# root (pathspecs are relative to the working directory).
# Its body needs one line starting with "Skill candidate:" followed by text: the issue in the
# skills repo or "none (one-off: <reason>)". An empty line or one that still holds a placeholder
# of the reviewer's or this script's hint (<n>, <reason>, <skill>, ...) does not count; other
# text in angle brackets (an autolinked <https://...>, a <Card> widget) does. /ship-app writes it
# from the pr-reviewer's output.
set -euo pipefail
base="${1:-origin/main}"
title="${TITLE:-}"
body="${BODY:-}"

# Without a title every PR would count as "not a fix" and pass unchecked.
if [ -z "${title//[[:space:]]/}" ]; then
  echo 'check_skill_candidate: TITLE is empty. Usage: TITLE="<pr title>" BODY="<pr body>" check_skill_candidate.sh [base-ref]' >&2; exit 2
fi

if ! printf '%s' "$title" | grep -qE '^(fix|design)(\([^)]*\))?!?:'; then
  echo "skill candidate: not a fix or design PR"; exit 0
fi
if ! git rev-parse --verify --quiet "$base^{commit}" >/dev/null; then
  echo "check_skill_candidate: base ref '$base' not found (CI needs fetch-depth: 0)" >&2; exit 2
fi
# sed reads to the end (head would close the pipe and, under pipefail, kill the script with 141
# on a long list).
ui=$(git diff --name-only "$base"...HEAD -- \
  'lib/**/presentation/**' 'lib/**/widgets/**' 'lib/common/theme/**' 'lib/l10n/*.arb' \
  'lib/**/*.screen.dart' 'lib/**/*.widget.dart' \
  'app/*.tsx' 'app/*.jsx' 'app/*.css' 'components/*.tsx' 'components/*.jsx' 'components/*.css' \
  'src/app/*.tsx' 'src/app/*.jsx' 'src/app/*.css' \
  'src/components/*.tsx' 'src/components/*.jsx' 'src/components/*.css' \
  'styles/*.css' 'src/styles/*.css' | sed -n '1,5p')
if [ -z "$ui" ]; then
  echo "skill candidate: no UI files changed"; exit 0
fi
# The text after the colon, without markdown emphasis and the CR of a body edited on the web.
lines=$(printf '%s\n' "$body" | tr -d '\r' | grep -E '^[[:space:]>*_-]*Skill candidate:' \
  | sed -E 's/^[[:space:]>*_-]*Skill candidate:[[:space:]*_]*//; s/[[:space:]*_]+$//' || true)
placeholder='<(n|reason|issue url|url|class in a few words|one-sentence generic rule and its reason|skill|rung|placeholder)>'
# Case-insensitive: <Reason> or <Issue URL> is still the hint.
filled=$(printf '%s\n' "$lines" | grep -viE "^\$|$placeholder" | sed -n '1p' || true)
if [ -n "$filled" ]; then
  echo "skill candidate: $filled"; exit 0
fi
if printf '%s\n' "$body" | grep -qE '^[[:space:]>*_-]*Skill candidate:'; then
  echo "This PR corrects UI and its 'Skill candidate:' line is empty or still a <placeholder>. UI files:"
else
  echo "This PR corrects UI but its body has no 'Skill candidate:' line. UI files:"
fi
printf '%s\n' "$ui" | sed 's/^/  /'
echo
echo "Run the pr-reviewer (or /ship-app); it ends with a Skill candidate line. Put it in the PR body:"
echo "  Skill candidate: https://github.com/martin-dehlan/skills/issues/<n>"
echo "  Skill candidate: none (one-off: <reason>)"
exit 1
