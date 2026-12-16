#!/usr/bin/env bash
# skills@b3cdd01 (managed by skills/sync.sh, edit it there)
# check_design_md.sh: a PR that changes the look or adds a screen needs a DESIGN.md next to it,
# so the next session reads the picked look instead of guessing it from the page in front of it.
#
# Usage:  bash scripts/check_design_md.sh [base-ref]      (default: origin/main)
# Reads COMMITTED changes (base...HEAD): commit first.
# Fails when the diff
#   - adds, changes or moves a theme or token file: app/globals.css or lib/common/theme/ at any
#     depth, and the paths in backticks in the "| token file | ... |" or "| theme file | ... |"
#     row of a CLAUDE.md (Helpers table; as they stand or below that CLAUDE.md's folder);
#   - or adds a page (page.tsx, .jsx, .ts, .js, .md, .mdx below an app/ folder) or a screen
#     (*.screen.dart, *_screen.dart, *.page.dart, *_page.dart below lib/); a moved one is not new;
# and neither the repo root nor a folder above that file (an app in a monorepo) has a DESIGN.md
# with content at HEAD. Example apps (example/, examples/) are not the product and are skipped.
# Whether DESIGN.md is current is the reviewer's to read (ui-direction, Generic-look checklist).
# Exit:   0 clean, 1 no DESIGN.md, 2 cannot run (no repository, base ref not found)
set -uo pipefail

[ $# -le 1 ] || { echo "check_design_md: usage: check_design_md.sh [base-ref]" >&2; exit 2; }
base="${1:-origin/main}"
root=$(git rev-parse --show-toplevel 2>/dev/null) || { echo "check_design_md: not inside a git repository" >&2; exit 2; }
cd "$root" || exit 2
# A missing base (shallow checkout, typo) must never read as "nothing changed".
git rev-parse --verify --quiet "$base^{commit}" >/dev/null ||
  { echo "check_design_md: base ref '$base' not found (fetch it; a shallow clone needs its history)" >&2; exit 2; }
changes=$(git -c core.quotePath=false diff --name-status -M --diff-filter=AMR "$base...HEAD" --) ||
  { echo "check_design_md: git diff against '$base' failed" >&2; exit 2; }

# The token files every CLAUDE.md at HEAD names, one path per line.
token_files() {
  local md dir p
  git -c core.quotePath=false ls-tree -r --name-only HEAD | grep -E '(^|/)CLAUDE\.md$' | while IFS= read -r md; do
    dir="${md%CLAUDE.md}"
    # shellcheck disable=SC2016  # literal backticks: the paths in the table cell
    git show "HEAD:$md" | grep -iE '^\|[[:space:]]*(token|theme) files?[[:space:]]*\|' | grep -oE '`[^` ]+`' | tr -d '`' |
      while IFS= read -r p; do p="${p#./}"; printf '%s\n%s\n' "$p" "$dir$p"; done
  done
}
named=$(token_files)

is_theme() {
  local p
  case "/$1" in */app/globals.css|*/lib/common/theme/*) return 0 ;; esac
  while IFS= read -r p; do
    [ -n "$p" ] || continue
    [ "$1" = "$p" ] && return 0
    case "$p" in */) case "$1" in "$p"*) return 0 ;; esac ;; esac
  done <<<"$named"
  return 1
}
is_screen() {
  case "/$1" in
    */app/page.tsx|*/app/page.jsx|*/app/page.ts|*/app/page.js|*/app/page.md|*/app/page.mdx) return 0 ;;
    */app/*/page.tsx|*/app/*/page.jsx|*/app/*/page.ts|*/app/*/page.js|*/app/*/page.md|*/app/*/page.mdx) return 0 ;;
    */lib/*[._]screen.dart|*/lib/*[._]page.dart) return 0 ;;
  esac
  return 1
}
# A DESIGN.md with content at HEAD in the folder of <path> or any folder above it, up to the root.
has_design() {
  local d="$1" size
  while :; do
    case "$d" in */*) d="${d%/*}" ;; *) d="" ;; esac
    size=$(git cat-file -s "HEAD:${d:+$d/}DESIGN.md" 2>/dev/null) && [ "$size" -gt 1 ] && return 0
    [ -n "$d" ] || return 1
  done
}

fail=0 screen=0
while IFS=$'\t' read -r status path moved; do
  [ -n "$status" ] || continue
  path="${moved:-$path}"
  case "/$path" in */example/*|*/examples/*) continue ;; esac
  new=0
  if is_theme "$path"; then why="changes the look"
  elif [ "$status" = A ] && is_screen "$path"; then why="new screen or page"; new=1
  else continue; fi
  has_design "$path" || { echo "$path: $why, and there is no DESIGN.md"; fail=1; [ "$new" = 0 ] || screen=1; }
done <<<"$changes"

if [ "$fail" = 1 ]; then
  echo "DESIGN.md: write it in this PR (ui-direction section 1): from the code, first line"
  echo "\"Recorded from code, not picked\", or from the owner's pick with its date and reference."
  [ "$screen" = 0 ] ||
    echo "A recorded look does not carry a new screen or page: the owner picks a direction first (section 2)."
  exit 1
fi
echo "DESIGN.md: OK"
