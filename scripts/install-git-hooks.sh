#!/usr/bin/env bash
# skills@a6aeaf3 (managed by skills/sync.sh, edit it there)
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
# worktree a relative path would otherwise overwrite its tracked hooks).
if [ -n "$(git config --get core.hooksPath || true)" ]; then
  echo "core.hooksPath is set ($(git config --get core.hooksPath)); nothing to install"
  exit 0
fi
mkdir -p "$hooks"
for hook in "$source_dir"/*; do
  [ -f "$hook" ] || continue
  name="$(basename "$hook")"
  # A link from an earlier install points at the tracked script: remove it first,
  # or the write below would go through the link and overwrite that script.
  rm -f "$hooks/$name"
  cat > "$hooks/$name" <<HOOK
#!/usr/bin/env bash
# Installed by scripts/install-git-hooks.sh; do not edit, re-run the installer.
# Runs ${prefix}scripts/git-hooks/$name of the worktree that commits (pre-commit: the gitleaks scan).
root="\$(git rev-parse --show-toplevel)" || exit 1
hook="\$root/${prefix}scripts/git-hooks/$name"
if [ ! -f "\$hook" ]; then
  echo "$name hook: \$hook is missing, so this checkout cannot run the check." >&2
  echo "  Commit blocked. Get ${prefix}scripts/git-hooks/$name onto this branch (merge or rebase on main), then retry." >&2
  exit 1
fi
if [ -x "\$hook" ]; then exec "\$hook" "\$@"; fi
exec bash "\$hook" "\$@"
HOOK
  chmod +x "$hooks/$name"
  echo "installed $name"
done
