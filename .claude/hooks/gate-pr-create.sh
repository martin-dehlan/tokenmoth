#!/usr/bin/env bash
# skills@c6f9609 (managed by skills/sync.sh, edit it there)
# PreToolUse (Bash, if Bash(gh *)): block `gh pr create` (and `gh pr new`, `gh -R o/r pr create`,
# `gh pr -R o/r create`) until pr-reviewer has reviewed the commit that becomes the PR.
#
# Which commit: `--head <branch>` if given; else HEAD of the last `cd <dir>` before
# `gh pr create` in the command (a worktree); else HEAD of the working directory.
# Markers live in the common git dir, one file per reviewed commit, so the main checkout and
# every worktree see the same ones: <git-common-dir>/pr-reviews/<sha>. The reviewer writes them
# through `pr_review.sh finish` (scripts/ of the skills repo) when no [blocker] is open and the
# working tree is clean.
# The user can override for one call with SKIP_PR_REVIEW=1 directly in front of the gh command.
input=$(cat)
# Cheap filter first: the settings run this hook for every gh command (if: Bash(gh *)). Loose on
# purpose (this is the raw JSON: a line continuation is \\\n here); Python decides.
case "$input" in *gh*pr*create*|*gh*pr*new*) ;; *) exit 0 ;; esac
py=python3; case "$(command -v python3)" in ""|*/WindowsApps/*) py=python ;; esac   # Windows: python3 is a Store stub
nopy='{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"deny","permissionDecisionReason":"PR gate: no working python3/python found, so the review marker cannot be checked. Install Python, or put SKIP_PR_REVIEW=1 directly in front of gh if the user says so."}}'
command -v "$py" >/dev/null || { printf '%s\n' "$nopy"; exit 0; }

# One Python start: finds the gh call and prints three lines: verdict (none|gate), dir, head branch.
IFS= read -r -d '' parse <<'PY'
import json, os, re, sys
cmd = json.load(sys.stdin).get("tool_input", {}).get("command", "")
cmd = cmd.replace("\\\r\n", " ").replace("\\\n", " ")
# gh (bare or by path), flags (-R o/r, --repo=o/r), `pr`, flags again, then `create` or its alias `new`
flags = r"(?:\s+(?:-R|--repo)(?:=|\s+)\S+|\s+-[\w-]+(?:=\S+)?)*"
calls = list(re.finditer(r"(?<![\w./~-])(?:[\w.~-]*/)*gh" + flags + r"\s+pr" + flags + r"\s+(?:create|new)(?![\w-])", cmd))
# The override counts for the gh call it stands in front of, not for another command in the line.
calls = [m for m in calls if not re.search(r"(?:^|[\s;&|(])SKIP_PR_REVIEW=1\s+(?:\w+=\S*\s+)*$", cmd[:m.start()])]
if not calls:
    print("none\n\n"); sys.exit()
m = calls[0]
pre, post = cmd[:m.start()], cmd[m.end():]
dirs = re.findall(r"(?:^|[;&|(]\s*)cd\s+(\"[^\"]+\"|'[^']+'|[^\s;&|)]+)", pre)
d = ""
if dirs:
    d = dirs[-1].strip("\"'")
    d = os.path.expanduser(d.replace("$HOME", os.path.expanduser("~")))
# --head is looked for outside quoted text (a "-H" in the --body is prose) and in this command only.
bare = re.sub(r"\"(?:[^\"\\]|\\.)*\"|'[^']*'", lambda q: "x" * len(q.group()), post, flags=re.S)
end = re.search(r"[;&|)\n]|(?:^|\s)#", bare)   # a shell comment ends the command too
if end:
    bare, post = bare[:end.start()], post[:end.start()]
head = ""
h = re.search(r"(?:^|\s)(?:--head|-H)(?:=|\s+)", bare)
if h:
    v = re.match(r"\"[^\"]+\"|'[^']+'|\S+", post[h.end():])
    head = v.group().strip("\"'").split(":")[-1] if v else ""
print(f"gate\n{d}\n{head}")
PY
{ IFS= read -r verdict; IFS= read -r dir; IFS= read -r branch; } < <(printf '%s' "$input" | "$py" -c "$parse" 2>/dev/null)
verdict=${verdict%$'\r'}; dir=${dir%$'\r'}; branch=${branch%$'\r'}
case "$verdict" in
  none) exit 0 ;;
  gate) ;;
  *) printf '%s\n' "$nopy"; exit 0 ;;   # Python is there but did not run (a Store stub): fail closed
esac
[ -n "$dir" ] || dir=.

deny() {
  "$py" -c 'import json,sys; print(json.dumps({"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"deny","permissionDecisionReason":sys.argv[1]}}))' "$1"
  exit 0
}

[ -d "$dir" ] || deny "PR gate: cannot find the checkout '$dir' named by cd in the command. Run gh pr create from the worktree of the branch."
sha=$(git -C "$dir" rev-parse --verify -q "${branch:-HEAD}^{commit}" 2>/dev/null) ||
  deny "PR gate: cannot resolve '${branch:-HEAD}' in $dir. Push the branch from its worktree and run gh pr create there."
common=$(git -C "$dir" rev-parse --path-format=absolute --git-common-dir 2>/dev/null)
[ -n "$common" ] && [ -f "$common/pr-reviews/$sha" ] && exit 0
# markers written by the reviewer before markers moved to the common dir
legacy=$(git -C "$dir" rev-parse --path-format=absolute --git-path pr-reviewed 2>/dev/null)
[ -f "$legacy" ] && [ "$(cat "$legacy")" = "$sha" ] && exit 0

deny "No pr-reviewer run for ${branch:-HEAD} (${sha:0:8}) in $dir. Run the pr-reviewer agent on that checkout first; it records the review. Override only if the user says so: put SKIP_PR_REVIEW=1 directly in front of gh."
