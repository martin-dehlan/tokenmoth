#!/usr/bin/env bash
# skills@c6f9609 (managed by skills/sync.sh, edit it there)
# Checks that secrets cannot reach git: scanner installed and wired up,
# .gitignore covers the usual secret files, nothing sensitive is tracked,
# and the history (or the branch) scans clean.
#
#   bash scripts/check_secrets.sh              # full history
#   bash scripts/check_secrets.sh origin/main  # only commits since that ref (CI on PRs)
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
#                    google-services.json, GoogleService-Info.plist or firebase_options.dart
#                    still fails when listed.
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
if [ -z "${CI:-}" ]; then
  # --git-path: in a worktree .git is a file and the hooks live in the common dir.
  hook=$(git rev-parse --git-path hooks/pre-commit 2>/dev/null || echo .git/hooks/pre-commit)
  if [ -e "$hook" ] && grep -q gitleaks "$hook" 2>/dev/null; then
    ok "pre-commit hook runs gitleaks"
  else
    fail "pre-commit hook missing or not running gitleaks: bash ${prefix}scripts/install-git-hooks.sh"
  fi
fi

# 3. CI backstop. GitHub reads workflows from .github/workflows at the repo root only.
runs_gitleaks() { grep -lqs gitleaks "$1"/.github/workflows/*.yml "$1"/.github/workflows/*.yaml 2>/dev/null; }
if runs_gitleaks "$root"; then
  ok "a CI workflow runs gitleaks"
elif [ -n "$prefix" ] && runs_gitleaks "$app"; then
  fail "${prefix}.github/workflows runs gitleaks, but GitHub ignores workflows outside .github/workflows at the repo root: move it there"
else
  fail "no CI workflow runs gitleaks (copy secret-scan.yml from the skills repo)"
fi

# 4. .gitignore covers secret files (pattern check, works whether or not the file exists)
# Signing files and Firebase configs only where the app has a mobile build.
mobile=0; { [ -f pubspec.yaml ] || [ -d android ] || [ -d ios ]; } && mobile=1
must_ignore=".env .env.local .env.tools .env.dev AuthKey_ABC123.p8 cert.p12 private.pem private.key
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
  fail ".gitignore does not cover:$missing"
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
tracked="$(git -C "$root" ls-files | grep -i -E \
  '(^|/)\.env($|\.)|\.jks$|\.keystore$|\.p8$|\.p12$|\.pem$|\.key$|(^|/)key\.properties$|google-services\.json$|GoogleService-Info\.plist$|service.?account[^/]*\.json$|(^|/)firebase_options\.dart$|\.mobileprovision$' \
  | grep -v -E '\.(example|template|sample)$|\.template\.dart$|\.example\.' || true)"
# .secrets-allow (owned by the app, never synced): Firebase client configs tracked on purpose,
# one path per line relative to the app folder, then "# reason". Exact paths, no globs.
# Nothing but google-services.json, GoogleService-Info.plist and firebase_options.dart can
# be allowed: a keystore, .p8 or .env stays a FAIL even when listed.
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
      google-services.json|GoogleService-Info.plist|firebase_options.dart) ;;
      *) fail "${prefix}.secrets-allow line $n: '$entry' cannot be allowed (only google-services.json, GoogleService-Info.plist, firebase_options.dart)"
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
if [ -n "$accepted" ]; then
  warn "tracked on purpose (${prefix}.secrets-allow), keep their API keys restricted:"
  printf '%s' "$accepted" | sed 's/^/          /'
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
