#!/usr/bin/env bash
# skills@a6aeaf3 (managed by skills/sync.sh, edit it there)
# PostToolUse (Edit|Write|MultiEdit): format the TS/JS/CSS file Claude just wrote (the app's
# own prettier, else eslint --fix), then run the web layer and UI checks and eslint on it and
# hand violations back as context in the same turn. Never blocks.
# One script, in this order: hooks of one event run in parallel, so a separate format hook
# rewrote the file while the checks read it. eslint runs once per edit: with prettier it only
# reports, without prettier the same run fixes and reports what is left. No --cache: an edited
# file is never a cache hit, and cached results go stale for type-aware rules.
# tsc runs on the whole project and is too slow per edit; it runs before done and in CI.
# `--format-only` is how format-ts.sh calls it (settings that list no check hook).
input=$(cat)
re='"file_path"[[:space:]]*:[[:space:]]*"(([^"\\]|\\.)*)"'
[[ $input =~ $re ]] || exit 0
raw=${BASH_REMATCH[1]}
# Nothing below starts node for a file these tools do not handle.
case "$raw" in
  *.d.ts) exit 0 ;;
  *.ts|*.tsx|*.js|*.jsx|*.mjs) lint=1 ;;
  *.css) lint=0 ;;
  *) exit 0 ;;
esac
# JSON string to path. \\ \/ \" are undone here; any other escape (\uXXXX) goes to node.
bs='\'; sl='/'; dq='"'; soh=$'\001'
file=${raw//"$bs$bs"/$soh}; file=${file//"$bs$sl"/$sl}; file=${file//"$bs$dq"/$dq}
case "$file" in
  *"$bs"*)
    file=$(printf '%s' "$input" | node -e 'let s="";process.stdin.on("data",d=>s+=d).on("end",()=>{try{process.stdout.write(JSON.parse(s).tool_input?.file_path??"")}catch{}})' 2>/dev/null) ;;
  *) file=${file//$soh/$bs} ;;
esac
case "${file//"$bs"/$sl}" in */node_modules/*|*/.next/*) exit 0 ;; esac
root="${CLAUDE_PROJECT_DIR:-$(git rev-parse --show-toplevel 2>/dev/null)}"
[ -n "$root" ] && [ -f "$file" ] || exit 0
cd "$root" || exit 0
fix=--fix
if [ -x node_modules/.bin/prettier ]; then
  fix=""
  node_modules/.bin/prettier --write --log-level silent "$file" >/dev/null 2>&1
fi
[ "$lint" = 1 ] || exit 0
[ "${1:-}" = "--format-only" ] && [ -z "$fix" ] && exit 0
lintout=""
if [ -x node_modules/.bin/eslint ]; then
  # --no-warn-ignored exists in flat config mode only; with an eslintrc config ESLint 8 does
  # not know the option. Passed where a flat config is found, here or in a folder above.
  quiet=""; d=$PWD
  while [ -n "$d" ]; do
    for c in "$d"/eslint.config.*; do [ -f "$c" ] && quiet=--no-warn-ignored; done
    [ -n "$quiet" ] && break
    d=${d%/*}
  done
  # shellcheck disable=SC2086  # $fix and $quiet are one flag or nothing
  r=$(node_modules/.bin/eslint $fix $quiet "$file" 2>&1) || lintout="$r"$'\n'
fi
[ "${1:-}" = "--format-only" ] && exit 0
out=""
# The process.env rule runs once the app has both env modules (lib/env.ts, lib/env.public.ts).
envmods=""
if [ -f lib/env.ts ] && [ -f lib/env.public.ts ]; then envmods="--env-module=lib/env.ts,lib/env.public.ts"; fi
for c in check_web_layers.mjs check_web_ui_rules.mjs; do
  [ -f "scripts/$c" ] || continue
  set -- --file "$file"
  if [ "$c" = check_web_layers.mjs ] && [ -n "$envmods" ]; then set -- "$@" "$envmods"; fi
  r=$(node "scripts/$c" "$@" 2>&1) || out="$out$r"$'\n'
done
out="$out$lintout"
[ -n "$out" ] || exit 0
# JSON string without an interpreter: drop control characters, escape \ and ", join lines with \n.
body=$(printf 'Rule violations in the file you just wrote. Fix them now:\n%s' "$out" |
  LC_ALL=C tr '\t' ' ' | LC_ALL=C tr -d '\000-\010\013-\037' | LC_ALL=C sed -e 's/\\/\\\\/g' -e 's/"/\\"/g' |
  LC_ALL=C awk '{ printf "%s\\n", $0 }')
printf '{"hookSpecificOutput":{"hookEventName":"PostToolUse","additionalContext":"%s"}}\n' "$body"
exit 0
