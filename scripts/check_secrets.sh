#!/usr/bin/env bash
# skills@eb445e2 (managed by skills/sync.sh, edit it there)
# Checks that secrets cannot reach git: scanner installed and wired up,
# .gitignore covers the usual secret files, nothing sensitive is tracked,
# and the history (or the branch) scans clean.
#
#   bash scripts/check_secrets.sh              # full history
#   bash scripts/check_secrets.sh origin/main  # only commits since that ref (before a push)
#
# Exit 1 on any "fail", 2 when the base ref does not exist. "warn" lines do not fail the run.
#
# The app is the folder that holds scripts/ with this file: the repo root, or a folder below it
# (apps/<name>/). .gitleaks.toml and the .gitignore patterns are read from the app, the hook,
# the workflows, the tracked files and the scan from the whole repository.
#
# Exception (owned by the app, sync never touches it):
#   .secrets-allow   Firebase client configs the app tracks on purpose, one path per line
#                    relative to the app folder, reason required:
#                      android/app/google-services.json  # client config, key restricted in GCP
#                    Listed files are reported as "warn", not "ok". Anything other than
#                    google-services.json, GoogleService-Info.plist, firebase_options.dart or a
#                    direnv .envrc that holds no values (use flake, dotenv) still fails when listed.
set -uo pipefail

base="${1:-}"
root="$(git rev-parse --show-toplevel)" || exit 1
# A base that does not resolve (shallow checkout, remote never fetched, typo) would scan
# zero commits and report them clean.
if [ -n "$base" ] && ! git rev-parse --verify --quiet "$base^{commit}" >/dev/null; then
  echo "check_secrets: base ref '$base' not found, nothing would be scanned (CI needs fetch-depth: 0; locally: git fetch)" >&2
  exit 2
fi
app="$root"; prefix=""
here="$(cd "$(dirname "$0")/.." 2>/dev/null && pwd -P)" || here=""
if [ -n "$here" ] && [ "$(git -C "$here" rev-parse --show-toplevel 2>/dev/null)" = "$root" ]; then
  app="$here"; prefix="$(git -C "$here" rev-parse --show-prefix 2>/dev/null)"
fi
cd "$app" || exit 1

fails=0
warns=0
ok()   { echo "  ok    $1"; }
warn() { echo "  warn  $1"; warns=$((warns + 1)); }
fail() { echo "  FAIL  $1"; fails=$((fails + 1)); }

echo "Secret hygiene"

# 1. Scanner
if command -v gitleaks >/dev/null 2>&1; then
  ok "gitleaks installed ($(gitleaks version 2>/dev/null))"
else
  fail "gitleaks not installed: brew install gitleaks"
fi

config=""
if [ -f .gitleaks.toml ]; then
  config="$app/.gitleaks.toml"; ok "${prefix}.gitleaks.toml present"
elif [ -f "$root/.gitleaks.toml" ]; then
  config="$root/.gitleaks.toml"; ok ".gitleaks.toml present (repo root)"
else
  fail ".gitleaks.toml missing (copy the template from the skills repo)"
fi

# 2. Local hook (skipped in CI, where hooks never run)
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
if [ -z "${CI:-}" ]; then
  # --git-path: in a worktree .git is a file and the hooks live in the common dir.
  hook=$(git rev-parse --git-path hooks/pre-commit 2>/dev/null || echo .git/hooks/pre-commit)
  hp=$(git config --get core.hooksPath || true)
  if hook_scans "$hook"; then
    ok "pre-commit hook runs gitleaks"
  elif [ -n "$hp" ]; then
    # git reads hooks only from core.hooksPath (husky), where the installer writes nothing.
    fail "pre-commit hook not running gitleaks: core.hooksPath is $hp; $(hook_advice "${hp%/}/pre-commit" "$hook")"
  else
    fail "pre-commit hook missing or not running gitleaks: $(hook_advice "$hook" "$hook")"
  fi
  # The installer keeps a hook it could not chain (husky 4's, or one that replaced ours while it ran)
  if [ -e "$hook.replaced" ] || [ -L "$hook.replaced" ]; then
    if husky4_hook "$hook.replaced"; then
      warn "husky 4's pre-commit commands no longer run ($hook.replaced): upgrade husky (v9 keeps the line '$(printf 'bash %sscripts/git-hooks/pre-commit || exit 1' "$prefix")' in .husky/pre-commit), then delete it"
    else
      warn "$hook.replaced does not run: merge it into $hook.chained, then delete it"
    fi
  fi
fi

# 3. Workflow backstop: release tags and by hand (Actions CI on PRs is off, #288). GitHub reads workflows from .github/workflows at the repo root only.
runs_gitleaks() { grep -lqs gitleaks "$1"/.github/workflows/*.yml "$1"/.github/workflows/*.yaml 2>/dev/null; }
if runs_gitleaks "$root"; then
  ok "a workflow runs gitleaks (release tags, by hand)"
elif [ -n "$prefix" ] && runs_gitleaks "$app"; then
  fail "${prefix}.github/workflows runs gitleaks, but GitHub ignores workflows outside .github/workflows at the repo root: move it there"
else
  fail "no workflow runs gitleaks (release tags, by hand; copy secret-scan.yml from the skills repo)"
fi

# 4. .gitignore covers secret files (pattern check, works whether or not the file exists)
# Signing files and Firebase configs only where the app has a mobile build.
mobile=0; { [ -f pubspec.yaml ] || [ -d android ] || [ -d ios ]; } && mobile=1
must_ignore=".env .env.local .env.tools .env.dev .envrc prod.env AuthKey_ABC123.p8 cert.p12 private.pem private.key
service-account.json supabase/.temp/x"
[ "$mobile" = 1 ] && must_ignore="$must_ignore android/key.properties android/app/upload.jks release.keystore"
# a Cloudflare Worker keeps local values in .dev.vars
for w in wrangler.toml wrangler.json wrangler.jsonc; do [ -f "$w" ] && { must_ignore="$must_ignore .dev.vars"; break; }; done
missing=""
for p in $must_ignore; do
  git check-ignore -q --no-index "$p" || missing="$missing $p"
done
if [ -z "$missing" ]; then
  ok ".gitignore covers env files, signing keys, service accounts"
else
  fail ".gitignore does not cover:$missing (add the rows of templates/secrets/gitignore-secrets.txt from the skills repo)"
fi
# Session worktrees and scratch (git-workflow): not secret, but a worktree or a log committed by
# accident is noise in every diff. Checked at the repo root, where the folders live.
ses_missing=""
for p in .claude/worktrees/x .tmp/x; do
  git -C "$root" check-ignore -q --no-index "$p" || ses_missing="$ses_missing ${p%x}"
done
[ -z "$ses_missing" ] ||
  warn ".gitignore does not cover:$ses_missing (session worktrees and scratch; add them to the repo-root .gitignore)"

# Firebase client configs: not secret on their own, but they carry API keys that get abused
# when unrestricted. Ignore them and ship a template, or restrict the keys.
fb_missing=""
[ "$mobile" = 1 ] && for p in android/app/google-services.json ios/Runner/GoogleService-Info.plist lib/firebase_options.dart; do
  git check-ignore -q --no-index "$p" || fb_missing="$fb_missing $p"
done
if [ "$mobile" = 0 ]; then
  :
elif [ -z "$fb_missing" ]; then
  ok ".gitignore covers Firebase client configs"
else
  warn "Firebase configs not ignored:$fb_missing (fine only if their API keys are restricted)"
fi

# shellcheck disable=SC2043
for p in .env.example; do
  if git check-ignore -q --no-index "$p"; then
    warn "$p is ignored: add '!.env.example' so the template stays in git"
  fi
done

# 5. Nothing sensitive is tracked right now
# The env file names, the same set as check_env.py's ENV_NAMES and ENV_TEMPLATES (a test compares
# them) and the gitignore rows: a name one check demands be ignored is an env file to the other.
env_names='(^|/)\.env($|\.)|(^|/)\.dev\.vars($|\.)|(^|/)\.envrc$|\.env$'
env_templates='\.(example|template|sample)$|\.example\.|(^|/)(example|sample|template)[^/]*\.env$'
tracked="$(git -C "$root" ls-files | grep -i -E \
  "$env_names"'|\.jks$|\.keystore$|\.p8$|\.p12$|\.pem$|\.key$|(^|/)key\.properties$|google-services\.json$|GoogleService-Info\.plist$|service.?account[^/]*\.json$|(^|/)firebase_options\.dart$|\.mobileprovision$' \
  | grep -v -E "$env_templates"'|\.template\.dart$' || true)"
# .secrets-allow (owned by the app, never synced): Firebase client configs, and a direnv .envrc
# that holds no values, tracked on purpose, one path per line relative to the app folder, then
# "# reason". Exact paths, no globs. Nothing but google-services.json, GoogleService-Info.plist,
# firebase_options.dart and .envrc can be allowed: a keystore, .p8 or .env stays a FAIL even when listed.
allowed=""
if [ -f .secrets-allow ]; then
  n=0
  while IFS= read -r line || [ -n "$line" ]; do
    n=$((n + 1)); line="${line%$'\r'}"
    entry="${line%%#*}"; entry="${entry#"${entry%%[![:space:]]*}"}"; entry="${entry%"${entry##*[![:space:]]}"}"
    entry="${entry#./}"
    [ -z "$entry" ] && continue
    reason=""
    case "$line" in *'#'*) reason="${line#*#}"; reason="${reason#"${reason%%[![:space:]]*}"}" ;; esac
    if [ -z "$reason" ]; then
      fail "${prefix}.secrets-allow line $n: '$entry' has no reason (write: $entry  # why it is tracked)"
      continue
    fi
    case "${entry##*/}" in
      google-services.json|GoogleService-Info.plist|firebase_options.dart|.envrc) ;;
      *) fail "${prefix}.secrets-allow line $n: '$entry' cannot be allowed (only google-services.json, GoogleService-Info.plist, firebase_options.dart, .envrc)"
         continue ;;
    esac
    allowed="$allowed$prefix$entry
"
  done < .secrets-allow
fi
accepted=""; rest=""
while IFS= read -r f; do
  [ -z "$f" ] && continue
  if [ -n "$allowed" ] && printf '%s' "$allowed" | grep -Fxq -e "$f"; then
    accepted="$accepted$f
"
  else
    rest="$rest$f
"
  fi
done <<EOF
$tracked
EOF
while IFS= read -r f; do
  [ -z "$f" ] && continue
  printf '%s' "$tracked" | grep -Fxq -e "$f" || warn "${prefix}.secrets-allow lists $f, which is not tracked (drop the line)"
done <<EOF
$allowed
EOF
envrcs=$(printf '%s' "$accepted" | grep -E '(^|/)\.envrc$' || true)
configs=$(printf '%s' "$accepted" | grep -vE '(^|/)\.envrc$' || true)
if [ -n "$configs" ]; then
  warn "tracked on purpose (${prefix}.secrets-allow), keep their API keys restricted:"
  printf '%s\n' "$configs" | sed 's/^/          /'
fi
if [ -n "$envrcs" ]; then
  warn "direnv .envrc tracked on purpose (${prefix}.secrets-allow), keep values out of it (dotenv loads the ignored .env):"
  printf '%s\n' "$envrcs" | sed 's/^/          /'
fi
if [ -z "$rest" ]; then
  [ -z "$accepted" ] && ok "no secret-shaped files tracked"
else
  hint=""
  printf '%s' "$rest" | grep -qE '(google-services\.json|GoogleService-Info\.plist|firebase_options\.dart)$' \
    && hint=" A Firebase client config kept on purpose goes in ${prefix}.secrets-allow."
  fail "secret-shaped files are tracked (git rm --cached, then rotate the secret):$hint"
  printf '%s' "$rest" | sed 's/^/          /'
fi

# 6. Content scan. gitleaks exits 1 for a leak and for its own errors alike (a config it
# cannot parse), so leaks get their own exit code and everything else is "could not run".
if command -v gitleaks >/dev/null 2>&1; then
  args=(git --redact --no-banner --log-level error)
  [ -n "$config" ] && args+=(--config "$config")
  if [ -n "$base" ]; then
    args+=(--log-opts "$base..HEAD")
    scope="commits since $base"
  else
    scope="full history"
  fi
  err=$(gitleaks "${args[@]}" --exit-code 3 "$root" 2>&1 >/dev/null); code=$?
  case "$code" in
    0) ok "gitleaks: no leaks in $scope" ;;
    3) fail "gitleaks found leaks in $scope: run 'gitleaks ${args[*]} $root' to see them" ;;
    *) fail "gitleaks could not run (exit $code), $scope was not scanned:"
       printf '%s\n' "$err" | sed $'s/\x1b\\[[0-9;]*m//g; s/^/          /' ;;
  esac
fi

echo
if [ "$fails" -gt 0 ]; then
  echo "Secret hygiene: $fails failed, $warns warnings"
  exit 1
fi
[ "$warns" -gt 0 ] && echo "Secret hygiene: OK with warnings" || echo "Secret hygiene: OK"
