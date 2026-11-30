#!/usr/bin/env bash
# skills@a6aeaf3 (managed by skills/sync.sh, edit it there)
# PostToolUse hook, kept for apps whose .claude/settings.json still lists it (that file is the
# app's own after the first sync). check-edited-ts.sh formats before it checks, so this does
# nothing when the settings also list that hook: two hooks of one event run in parallel and a
# second formatter would rewrite the file under the checks. Alone, it formats.
case "$0" in */*) here=${0%/*} ;; *) here=. ;; esac
for s in "$here/../settings.json" "$here/../settings.local.json"; do
  [ -f "$s" ] || continue
  case "$(<"$s")" in *check-edited-ts.sh*) exit 0 ;; esac
done
[ -f "$here/check-edited-ts.sh" ] && exec bash "$here/check-edited-ts.sh" --format-only
exit 0
