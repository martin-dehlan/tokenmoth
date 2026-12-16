#!/usr/bin/env bash
# skills@eb445e2 (managed by skills/sync.sh, edit it there)
# SessionStart hook: say so when the enforcement this repo relies on is not there.
# Hooks fail silently when they are missing, so this is the only place that notices.
#
# 1. This checkout is behind origin/main and origin/main changed .claude/ (hooks, rules,
#    settings). Claude Code reads hooks from this checkout, not from the worktree you work
#    in, so stale hooks here mean no PR gate and no edit checks anywhere.
# 2. The installed skills are behind origin/main of the checkout they are served from: after a
#    merge every session keeps the old skills until install.sh runs again.
# 3. The shared skills or the pr-reviewer agent are not installed. In a cloud session the hook
#    installs them (clone, install.sh --clone) and asks Claude Code to reload skills.
#
# No network call outside a cloud session: compares against the last fetch. Never blocks the
# session; in a cloud session that installs, its start can wait up to about two minutes.
# No interpreter: the JSON is built with printf, tr and sed, so the message still shows on a bare
# machine with no Python, where an interpreter is least certain.
claude_dir="${CLAUDE_CONFIG_DIR:-$HOME/.claude}"
msgs=()

if git rev-parse --git-dir >/dev/null 2>&1 && git rev-parse -q --verify origin/main >/dev/null; then
  head=$(git rev-parse HEAD)
  main=$(git rev-parse origin/main)
  if [ "$head" != "$main" ] && git merge-base --is-ancestor "$head" "$main" &&
    ! git diff --quiet "$head" "$main" -- ':(top).claude'; then   # top-anchored: cwd may be a subfolder
    msgs+=("Hooks and rules in this checkout are behind origin/main (.claude/ changed). Claude Code reads them from here, so the PR gate and edit checks are stale: run git pull --ff-only, then restart the session.")
  fi
fi

# The served checkout is wherever the links point (live worktree, --dev, --clone, SKILLS_LIVE_DIR).
# Behind means HEAD is an ancestor of origin/main: a --dev branch with its own commits is not.
if link=$(readlink "$claude_dir/skills/git-workflow" 2>/dev/null) &&
  served=$(cd "$claude_dir/skills" 2>/dev/null && cd "$(dirname "$link")/.." 2>/dev/null && pwd -P) &&
  git -C "$served" rev-parse -q --verify origin/main >/dev/null 2>&1; then
  shead=$(git -C "$served" rev-parse HEAD)
  if [ "$shead" != "$(git -C "$served" rev-parse origin/main)" ] &&
    git -C "$served" merge-base --is-ancestor "$shead" origin/main; then
    n=$(git -C "$served" rev-list --count --first-parent "$shead..origin/main")
    common=$(git -C "$served" rev-parse --path-format=absolute --git-common-dir)
    clone=$(cd "$(dirname "$common")" && pwd -P)
    fix="$clone/install.sh"
    # Served from the clone itself: --clone or --dev installed it, and a plain run would switch to
    # a live copy. Same rule as install.sh --check, so both name one fix.
    [ "$clone" = "$served" ] && fix="git -C $clone pull --ff-only, then $clone/install.sh --clone (or --dev, as it was installed)"
    msgs+=("Installed skills are $n merges behind origin/main ($served). Sessions load them from there, so merged skill and agent changes are missing: run $fix, then restart the session.")
  fi
fi

# 3. A cloud session installs the skills itself. The environment's setup script cannot: it runs
#    before the session sets the environment's variables, so a token there is not readable (#286).
#    Network only here (CLAUDE_CODE_REMOTE=true), never on a local machine.
skills_url=https://github.com/martin-dehlan/skills
is_missing() {
  missing=""
  [ -f "$claude_dir/skills/git-workflow/SKILL.md" ] || missing="skills"
  [ -f "$claude_dir/agents/pr-reviewer.md" ] || missing="${missing:+$missing and the }pr-reviewer agent"
  [ -n "$missing" ]
}
clone() {   # clone <url> [git -c ...]: into a temp dir next to $dest, then move it into place
  local url=$1 tmp; shift
  tmp=$(mktemp -d "$HOME/.skills-clone.XXXXXX") || return 1
  # A stalled transfer stops after 20 s below 1 KB/s even where `timeout` is missing.
  if GIT_TERMINAL_PROMPT=0 ${tmo:+$tmo} git -c http.lowSpeedLimit=1000 -c http.lowSpeedTime=20 "$@" \
    clone -q --depth 1 "$url" "$tmp/s" >/dev/null 2>&1 &&
    [ ! -e "$dest" ] && mv "$tmp/s" "$dest" 2>/dev/null; then   # mv into an existing dir nests it
    rmdir "$tmp"; return 0
  fi
  rm -rf "$tmp"; return 1   # only the temp dir this call made
}
cloud_install() {
  dest="$HOME/skills" tmo=""
  command -v timeout >/dev/null 2>&1 && tmo="timeout 60"
  if [ -f "${CLAUDE_PROJECT_DIR:-/nonexistent}/install.sh" ] &&
    [ -f "$CLAUDE_PROJECT_DIR/skills/git-workflow/SKILL.md" ]; then
    # A session in the skills repo: a plain install serves origin/main from a live worktree, so a
    # branch never reviews itself with its own skills and review script.
    how="origin/main of the session's checkout"
    CLAUDE_CONFIG_DIR="$claude_dir" ${tmo:+$tmo} bash "$CLAUDE_PROJECT_DIR/install.sh" >/dev/null 2>&1 ||
      { why="$CLAUDE_PROJECT_DIR/install.sh failed"; return 1; }
    return 0
  fi
  if [ -e "$dest" ]; then
    # A clone killed mid-way leaves .git without a checkout: accept only a usable one.
    if git -C "$dest" rev-parse -q --verify HEAD >/dev/null 2>&1 && [ -f "$dest/install.sh" ]; then
      how="the clone at $dest"
    else
      why="$dest exists and is not a usable clone of the skills repo (delete it to retry)"; return 1
    fi
  elif clone "$skills_url"; then
    how="the GitHub proxy"   # the session's own GitHub credential, swapped in by the proxy
  elif [ -n "${SKILLS_TOKEN:-}" ] &&
    clone "https://x-access-token:${SKILLS_TOKEN}@github.com/martin-dehlan/skills" -c credential.helper=; then
    # No credential helper on this try, so no git store keeps the token; and not in the config.
    git -C "$dest" remote set-url origin "$skills_url"
    how="SKILLS_TOKEN"
  else
    # SKILLS_TOKEN only by name: the message never prints the value.
    why="the clone of $skills_url failed through the GitHub proxy and SKILLS_TOKEN is not set in this session"
    [ -n "${SKILLS_TOKEN:-}" ] && why="the clone of $skills_url failed through the GitHub proxy and with SKILLS_TOKEN"
    return 1
  fi
  CLAUDE_CONFIG_DIR="$claude_dir" bash "$dest/install.sh" --clone >/dev/null 2>&1 ||
    { why="$dest/install.sh --clone failed"; return 1; }
}

reload=""
if is_missing && [ "${CLAUDE_CODE_REMOTE:-}" = true ]; then
  if cloud_install && ! is_missing; then
    reload=1
    msgs+=("Cloud session: installed the shared skills and the pr-reviewer agent from $how into $claude_dir. Skills reload now; pr-reviewer should show up within seconds. If the Agent tool does not offer it, tell the owner (skills repo README, Install, Cloud sessions).")
  else
    msgs+=("Cloud session: shared $missing not installed in $claude_dir: ${why:-install.sh left them missing}. The skills repo is private; see its README (Install, Cloud sessions) for what the owner sets up. Until then the skills and the PR review are missing in this session.")
  fi
elif is_missing; then
  msgs+=("Shared $missing not installed in $claude_dir. Install once per machine: git clone $skills_url ~/skills && ~/skills/install.sh, then restart the session (skills repo README, Install).")
fi

[ ${#msgs[@]} -eq 0 ] && exit 0
# JSON string: \ and " escaped, newline and tab as \n and \t, other control characters dropped.
c1=$'\001' c2=$'\002'
text=$(printf '%s\n' "${msgs[@]}")
text=$(printf '%s' "$text" | LC_ALL=C tr '\n\t' '\001\002' | LC_ALL=C tr -d '\000\003-\037' |
  LC_ALL=C sed -e 's/\\/\\\\/g' -e 's/"/\\"/g' -e "s/$c1/\\\\n/g" -e "s/$c2/\\\\t/g")
extra=""
[ -n "$reload" ] && extra=',"reloadSkills":true'   # load the skills installed above in this session
printf '{"systemMessage":"%s","hookSpecificOutput":{"hookEventName":"SessionStart","additionalContext":"%s"%s}}\n' \
  "$text" "$text" "$extra"
exit 0
