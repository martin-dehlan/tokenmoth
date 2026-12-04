#!/usr/bin/env bash
# skills@d82f16f (managed by skills/sync.sh, edit it there)
# Once per clone: install a git hook for every versioned hook in scripts/git-hooks.
# The app is the folder that holds scripts/ with this file: the repo root, or a folder below it
# (apps/<name>/), the same way check_secrets.sh finds it. A clone has one hooks dir: with several
# apps in it, the hooks of the app installed last run.
# Works from a worktree too (.git is a file there): the hooks dir is resolved with
# --git-path and is shared by every worktree of the clone.
#
# The installed hook is a small real file, not a link into one checkout. At commit
# time it runs <app>/scripts/git-hooks/<name> of the worktree that commits, and blocks the
# commit when that file is missing. A link to the main checkout's file dangles as
# soon as that checkout is on a branch without it, and git skips a dangling hook
# without a word. A real file also needs no symlink rights on Windows.
# A pre-commit hook a manager (lefthook, pre-commit, simple-git-hooks) or a person wrote there is
# kept as pre-commit.chained and runs after the scan; when lefthook installs its hooks again from
# inside that hook, ours puts itself back. Run this again after a manager installs its hooks. husky
# 4's own hook cannot run under another name: as before, ours replaces it (kept as
# pre-commit.replaced, check_secrets.sh warns), and its pre-commit commands stop until husky is
# upgraded. Exit 1 with what to do when a hook cannot be kept: a hand-written one reads its own name,
# pre-commit.chained already holds a hook another manager or a person wrote, or it is not pre-commit
# (git may hand it stdin, for one reader only).
set -euo pipefail
hooks="$(git rev-parse --path-format=absolute --git-path hooks)"
root="$(git rev-parse --show-toplevel)"
app="$root"; prefix=""
here="$(cd "$(dirname "$0")/.." 2>/dev/null && pwd -P)" || here=""
if [ -n "$here" ] && [ "$(git -C "$here" rev-parse --show-toplevel 2>/dev/null)" = "$root" ]; then
  app="$here"; prefix="$(git -C "$here" rev-parse --show-prefix 2>/dev/null)"
fi
source_dir="$app/scripts/git-hooks"
[ -d "$source_dir" ] || { echo "no $source_dir; commit ${prefix}scripts/git-hooks first" >&2; exit 1; }
# core.hooksPath set: git reads hooks from there, so nothing is installed (from a
# worktree a relative path would otherwise overwrite its tracked hooks). $hooks is that folder
# (--git-path follows it); its pre-commit must run the scan, or every commit goes unscanned.
# --- hook rule: identical in check_secrets.sh and install-git-hooks.sh (a test diffs them) ---
# Does the pre-commit hook git runs scan? Only that file is judged, never a hook manager's config
# (configs merge local overrides, extends, remotes and other paths no check can follow). It must be
# executable, with LF line endings, and be ours (the installer's header), or pre-commit's own hook
# with ours as pre-commit.legacy, or start with the scan line (runs_scan). husky v9 sets
# core.hooksPath to .husky/_, whose generated pre-commit sources h, which runs .husky/pre-commit with
# sh -e: the owner's file. The installer keeps a hook it finds (lefthook's, pre-commit's,
# simple-git-hooks', one written by hand) as pre-commit.chained and runs it after the scan; a
# manager that installs again replaces ours.
header='# Installed by scripts/install-git-hooks.sh; do not edit, re-run the installer.'
ours() {  # our wrapper, or a link from an earlier install to the tracked script
  case "$(readlink "$1" 2>/dev/null)" in */scripts/git-hooks/*) return 0 ;; esac
  grep -qsxF "$header" "$1" || grep -qsxF '# Installed by `bash scripts/install-git-hooks.sh`.' "$1"
}
owner_hook() {
  local d="${1%/pre-commit}"
  while [ "${d%/}" != "$d" ]; do d="${d%/}"; done   # core.hooksPath may end in a slash
  case "$d" in _|*/_) echo "${d%_}pre-commit" ;; *) echo "$1" ;; esac
}
# A whitelist; everything else is not scanning. Read top to bottom, every line before the scan line
# must be the shebang (sh, bash, dash, zsh or ksh, one option word of aeEfuvx or more after env -S),
# a blank or comment line, `set -e`, `set -eu`, `set -euo pipefail`, `set -o errexit`, husky v8's
# `. "$(dirname -- "$0")/_/husky.sh"` or simple-git-hooks' generated SKIP_SIMPLE_GIT_HOOKS and
# SIMPLE_GIT_HOOKS_RC blocks, text for text. The scan line is
# `[exec] [bash|sh] [dir/]scripts/git-hooks/pre-commit` or `[exec] [npx] gitleaks git [--pre-commit]`
# or `gitleaks protect` with --staged and only --redact, -v, --verbose or --exit-code N (N 1-255),
# no quotes and no other words. Its failure must end the hook: `|| exit`, `|| exit N` (N 1-255) or
# `|| exit $?` after it, exec before it, or -e (a set line above, or husky v9's runner: its owner
# file, $2 = 1). -e in the shebang does not count (Git for Windows drops it), nor husky v8's line
# (bash and zsh go on when _/husky.sh is missing, and git clean -xfd removes it). Then `; anything`
# or a comment may follow; lines below it are not read. So put the line at the top, right below
# the shebang. Not followed: what the sourced files do.
runs_scan() {  # $1: a hook file; $2: 1 when it runs under -e
  local LC_ALL=C   # [[:blank:]] is then space and tab only, as the shell splits words
  local e="${2:-0}" n=0 l x st="" code='([1-9]|[1-9][0-9]|1[0-9][0-9]|2[0-4][0-9]|25[0-5])'   # 1-255
  local re_sh='^(exec[[:blank:]]+)?((ba)?sh[[:blank:]]+)?(\./)?([A-Za-z0-9._-]+/)*scripts/git-hooks/pre-commit'
  local re_gl="^(exec[[:blank:]]+)?(npx[[:blank:]]+)?gitleaks[[:blank:]]+(git([[:blank:]]+--pre-commit)?|protect)(([[:blank:]]+(--staged(=true)?|--redact|-v|--verbose|--exit-code([[:blank:]]+|=)$code))*)"
  local re_end="^([[:blank:]]*[|][|][[:blank:]]*exit([[:blank:]]+($code|[\$][?]))?)?([[:blank:]]*(;.*)?|[[:blank:]]+#.*)\$"
  # sh, bash, dash, zsh or ksh, by path or through env, with one option word of aeEfuvx (any number
  # after env -S); its -e does not count: Git for Windows drops shebang options
  local sh_name='([^[:blank:]]*/)?(sh|bash|dash|zsh|ksh)' opt='[[:blank:]]+-[aeEfuvx]+'
  local re_bang="^#![[:blank:]]*(/([^[:blank:]]*/)?env[[:blank:]]+|/)$sh_name($opt)?[[:blank:]]*\$"
  local re_bang_s="^#![[:blank:]]*/([^[:blank:]]*/)?env[[:blank:]]+-S[[:blank:]]+$sh_name($opt)*[[:blank:]]*\$"
  local sgh_echo='echo "[INFO] SKIP_SIMPLE_GIT_HOOKS is set to 1, skipping hook."'
  [ -f "$1" ] || return 1
  while IFS= read -r l || [ -n "$l" ]; do
    n=$((n + 1))
    if [ "$n" -eq 1 ] && [ "${l#\#!}" != "$l" ]; then
      [[ "$l" =~ $re_bang ]] || [[ "$l" =~ $re_bang_s ]] || return 1
      continue
    fi
    l="${l#"${l%%[![:blank:]]*}"}"; l="${l%"${l##*[![:blank:]]}"}"
    case "$st:$l" in                                     # simple-git-hooks' blocks, text for text
      skip:"$sgh_echo") continue ;; skip:'exit 0') st=skip_end; continue ;; rc:'. "$SIMPLE_GIT_HOOKS_RC"') st=rc_end; continue ;;
      skip_end:fi|rc_end:fi) st=""; continue ;; skip:*|skip_end:*|rc:*|rc_end:*) return 1 ;;
    esac
    case "$l" in
      ''|'#'*) continue ;;
      'set -e'|'set -eu'|'set -euo pipefail'|'set -o errexit') e=1; continue ;;
      '. "$(dirname -- "$0")/_/husky.sh"'|'. "$(dirname "$0")/_/husky.sh"') continue ;;   # no -e: bash goes on without it
      'if [ "$SKIP_SIMPLE_GIT_HOOKS" = "1" ]; then') st=skip; continue ;;
      'if [ -f "$SIMPLE_GIT_HOOKS_RC" ]; then') st=rc; continue ;;
    esac
    if [[ "$l" =~ $re_sh ]]; then x="${BASH_REMATCH[1]}"
    elif [[ "$l" =~ $re_gl ]] && [[ " ${BASH_REMATCH[5]} " =~ [[:blank:]]--staged(=true)?[[:blank:]] ]]; then [[ "$l" =~ $re_gl ]]; x="${BASH_REMATCH[1]}"
    else return 1; fi
    [[ "${l:${#BASH_REMATCH[0]}}" =~ $re_end ]] || return 1
    [ -n "${BASH_REMATCH[1]}" ] || [ "$e" = 1 ] || [ -n "$x" ]; return
  done < "$1"
  return 1
}
has_cr() { grep -q "$(printf '\r')" "$1" 2>/dev/null; }
hook_scans() {  # $1: the pre-commit git runs
  local o
  [ -x "$1" ] || return 1
  ours "$1" && return 0
  # pre-commit install moves the hook it finds to pre-commit.legacy and runs that first
  [ "$(hook_writer "$1")" = pre-commit ] && [ -x "$1.legacy" ] && ours "$1.legacy" && return 0
  o=$(owner_hook "$1")
  has_cr "$1" && return 1
  [ "$o" != "$1" ] && { ! has_cr "$o" && runs_scan "$o" 1; return; }
  runs_scan "$1"
}
# husky 4's own hook runs what its package.json says for the hook's file name (husky.sh), so it
# cannot run as pre-commit.chained; the installer replaces it, as it always did.
husky4_hook() { grep -qsxF '# husky' "$1" && grep -qsE '^\. "\$\(dirname "\$0"\)/husky\.sh"' "$1"; }
# A hand-written hook that reads its own name (basename "$0") finds nothing to run under the name
# pre-commit.chained either: the installer refuses it.
reads_own_name() { grep -vE '^[[:space:]]*#' "$1" 2>/dev/null | grep -qE 'basename.*\$\{?0|\$\{0##'; }
hook_writer() {  # $1: a hook file; the manager that generated it, from its markers (none for ours)
  ours "$1" && return 0
  if grep -qsxF '# File generated by pre-commit: https://pre-commit.com' "$1"; then echo pre-commit
  elif grep -qsE '^if \[ "\$SKIP_SIMPLE_GIT_HOOKS" = "1" \]' "$1"; then echo simple-git-hooks
  elif grep -qsE '^call_lefthook[[:space:]]*\(\)' "$1"; then echo lefthook
  fi
}
# husky owns core.hooksPath (its prepare script sets it again on install), and unsetting it
# switches off its other hooks until then: the line goes into its hook instead.
uses_husky() { [ -d "$root/.husky" ] || [ -d "$app/.husky" ] ||
  grep -qsE '"prepare"[[:space:]]*:[[:space:]]*"[^"]*husky' "$root/package.json" "$app/package.json"; }
hook_advice() {  # $1: the pre-commit git runs, as shown; $2: that file; $hp: core.hooksPath
  # the line stops the hook when the scan fails, under -e or not
  local line="bash ${prefix}scripts/git-hooks/pre-commit || exit 1" install="bash ${prefix}scripts/install-git-hooks.sh"
  local target w unset="unset core.hooksPath (git config --unset core.hooksPath)"
  target=$(owner_hook "$1"); w=$(hook_writer "$2")
  if { [ -e "$2" ] && has_cr "$2"; } || { [ "$target" != "$1" ] && [ -e "$target" ] && has_cr "$target"; }; then
    printf "convert %s to LF line endings (a hook with CRLF does not run as written), then run %s" "$target" "$install"
  elif [ -z "${hp:-}" ]; then
    if [ -n "$w" ]; then printf "%s rewrote the pre-commit hook: run %s again (it keeps %s's hook and runs it after the scan)" "$w" "$install" "$w"
    elif husky4_hook "$2"; then printf "%s (it replaces husky 4's hook, whose pre-commit commands then stop until husky is upgraded)" "$install"
    elif reads_own_name "$2"; then printf "put the line '%s' in %s as the first command, right below the shebang (it looks up what to run by its own name, so the installer cannot keep it)" "$line" "$1"
    elif [ -e "$2" ]; then printf "%s (it keeps the hook there and runs it after the scan)" "$install"
    else printf "%s" "$install"; fi
  elif uses_husky; then
    printf "put the line '%s' in %s as the first command, right below the shebang; keep core.hooksPath (husky sets it)" "$line" "$target"
    if [ -x "$2" ]; then :
    elif [ "$target" != "$1" ]; then printf "; %s is missing or not executable: run npm install, husky writes it" "$1"
    else printf "; chmod +x %s (git skips a hook that is not executable)" "$1"; fi
  elif [ -n "$w" ]; then
    printf "%s wrote %s: %s, install %s's hooks again, then %s (it keeps %s's hook and runs it after the scan)" "$w" "$1" "$unset" "$w" "$install" "$w"
  elif [ ! -x "$2" ]; then
    printf "create %s with the lines '#!/bin/sh' and '%s', then chmod +x %s (git skips a hook that is not executable), or %s, then %s" "$1" "$line" "$1" "$unset" "$install"
  else
    printf "put the line '%s' in %s as the first command, right below the shebang, or %s, then %s" "$line" "$target" "$unset" "$install"
  fi
}
# --- end hook rule ---
hp="$(git config --get core.hooksPath || true)"
if [ -n "$hp" ]; then
  if [ ! -f "$source_dir/pre-commit" ] || hook_scans "$hooks/pre-commit"; then
    echo "core.hooksPath is set ($hp); nothing to install"
    exit 0
  fi
  echo "core.hooksPath is set ($hp), and its pre-commit does not run gitleaks: commits are not scanned." >&2
  echo "  To fix: $(hook_advice "${hp%/}/pre-commit" "$hooks/pre-commit")." >&2
  exit 1
fi
mkdir -p "$hooks"
write_wrapper() {  # $1: hook name, $2: the file to write
  local name="$1"
  {
    cat <<HOOK
#!/usr/bin/env bash
$header
# Runs ${prefix}scripts/git-hooks/$name of the worktree that commits (pre-commit: the gitleaks scan).
# Once per git call and hooks dir: pre-commit's own hook runs this one again as pre-commit.legacy.
self="\$(cd "\$(dirname "\$0")" && pwd -P)/$name"
case ":\${INSTALL_GIT_HOOKS_RAN:-}:" in *":\$self:"*) exit 0 ;; esac
export INSTALL_GIT_HOOKS_RAN="\${INSTALL_GIT_HOOKS_RAN:-}:\$self"
root="\$(git rev-parse --show-toplevel)" || exit 1
hook="\$root/${prefix}scripts/git-hooks/$name"
if [ ! -f "\$hook" ]; then
  echo "$name hook: \$hook is missing, so this checkout cannot run the check." >&2
  echo "  Commit blocked. Get ${prefix}scripts/git-hooks/$name onto this branch (merge or rebase on main), then retry." >&2
  exit 1
fi
if [ -x "\$hook" ]; then "\$hook" "\$@" || exit; else bash "\$hook" "\$@" || exit; fi
HOOK
    if [ "$name" = pre-commit ]; then cat <<HOOK
# Then $name.chained next to this file, the hook that was here before, when there is one.
chained="\$(dirname "\$0")/$name.chained"
[ -x "\$chained" ] || exit 0
# Run as pre-commit.legacy by pre-commit's own hook: that hook runs its checks itself, and a copy of
# it kept as .chained stops when it sees PRE_COMMIT_RUNNING_LEGACY.
if [ -n "\${PRE_COMMIT_RUNNING_LEGACY:-}" ] && grep -qs 'File generated by pre-commit' "\$chained"; then exit 0; fi
# lefthook installs its hooks again when its config changed: it renames this file to $name.old and
# writes its own. That hook replaces the same manager's $name.chained (the older one is kept as
# $name.chained.prev) and this one goes back in place, so the scan keeps running; the .old stays, as
# without this hook (lefthook then fails to sync with a warning and leaves this hook alone). A hook
# from someone else is kept as $name.replaced. One block, read whole before it runs, in case a
# manager writes over this file in place.
header='$header'
$(declare -f ours hook_writer)
me="\$(cat "\$0")"
{
  rc=0; "\$chained" "\$@" || rc=\$?
  if [ ! -e "\$0" ]; then
    # removed while the hook after it ran: put this one back
    if printf '%s\n' "\$me" > "\$0" && chmod +x "\$0"; then echo "$name hook: this hook was removed while $name.chained ran; it is back" >&2; fi
  elif ! grep -qsxF "\$header" "\$0"; then
    w="\$(hook_writer "\$0")"; keep="\$0.replaced"
    if cmp -s "\$0" "\$chained"; then keep="\$chained"
    elif [ -n "\$w" ] && [ "\$w" = "\$(hook_writer "\$chained")" ]; then keep="\$chained"; cp -p "\$chained" "\$chained.prev"; fi
    if mv -f "\$0" "\$keep" && printf '%s\n' "\$me" > "\$0" && chmod +x "\$0"; then
      if [ "\$keep" = "\$chained" ]; then
        echo "$name hook: \${w:-a hook manager} replaced this hook; it is back, and the new one runs after it as $name.chained" >&2
      else
        echo "$name hook: another hook replaced this one; it is back, and the new one is kept as $name.replaced, which does not run: merge it into $name.chained" >&2
      fi
    fi
  fi
  exit "\$rc"
}
HOOK
    fi
  } > "$2"
  chmod +x "$2"
}
failed=0
for hook in "$source_dir"/*; do
  [ -f "$hook" ] || continue
  name="$(basename "$hook")"
  found="$hooks/$name"
  line="bash ${prefix}scripts/git-hooks/$name || exit 1"
  if ours "$found"; then
    # Removed first, or the write below would go through a link and overwrite the tracked script.
    rm -f "$found"
  elif [ -e "$found" ] || [ -L "$found" ]; then
    # A hook someone else wrote (lefthook, pre-commit, simple-git-hooks, by hand): overwriting it
    # would switch off its checks, so it is kept as $name.chained and runs after ours.
    w=$(hook_writer "$found")
    if [ "$name" = pre-commit ] && [ "$w" = pre-commit ] && ours "$found.legacy"; then
      # pre-commit installed over ours (migration mode): ours runs first as pre-commit.legacy
      rm -f "$found.legacy"; write_wrapper "$name" "$found.legacy"
      echo "pre-commit's hook there runs ours first (pre-commit.legacy, rewritten); left as is"
      continue
    elif [ "$name" != pre-commit ]; then
      # git gives some hooks input on stdin, which only one of two hooks could read
      echo "a $name hook is already there ($found): add the line '$line' to it" >&2
      failed=1; continue
    elif husky4_hook "$found"; then
      # As before this hook was kept: ours replaces it (husky 4 then skips it as a user hook).
      mv -f "$found" "$found.replaced"
      echo "husky 4's pre-commit hook is kept as $name.replaced and no longer runs: its pre-commit commands stop until husky is upgraded (v9 keeps the line '$line' in the tracked .husky/pre-commit)"
    elif reads_own_name "$found"; then
      if hook_scans "$found"; then echo "the $name hook there runs the scan before it hands over; left as is"; continue; fi
      echo "the $name hook there ($found) looks up what to run by its own file name, so it cannot be kept as $name.chained." >&2
      echo "  To fix: put the line '$line' in it as the first command, right below the shebang, then run this again." >&2
      failed=1; continue
    elif { [ -e "$found.chained" ] || [ -L "$found.chained" ]; } && ! cmp -s "$found" "$found.chained"; then
      if [ -z "$w" ] || [ "$w" != "$(hook_writer "$found.chained")" ]; then
        echo "the $name hook there ($found) is not ours, and $found.chained already holds another hook: keeping both is not possible." >&2
        echo "  To fix: merge the two hooks into $found.chained and delete $found, then run this again." >&2
        failed=1; continue
      fi
      # The same manager's newer hook replaces its older one (it regenerates it from its config).
      mv -f "$found.chained" "$found.chained.prev"
    fi
    if [ -e "$found" ] || [ -L "$found" ]; then
      mv -f "$found" "$found.chained"
      echo "kept the $name hook found there as $name.chained: it runs after the scan"
    fi
  fi
  write_wrapper "$name" "$found"
  echo "installed $name"
done
exit "$failed"
