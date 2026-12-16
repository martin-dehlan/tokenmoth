#!/usr/bin/env bash
# skills@eb445e2 (managed by skills/sync.sh, edit it there)
# PreToolUse (Write|Edit|MultiEdit and Bash): warns, never blocks, when a call is about to put a
# file or folder directly into the home folder, a volume root (/Volumes/<disk>/) or next to the
# repo (a sibling worktree). Loose logs and worktrees there pile up and nobody knows what they
# belong to.
# Reads the tool call JSON on stdin. The warning goes to Claude as additionalContext and to the
# user as systemMessage; there is no permissionDecision, so the call runs as it would without
# the hook. No interpreter, only bash, grep, sed, tr and head; every pass is linear, and only the
# first 4 KB of a command are checked (a long heredoc is data, not a target).
#
# Caught: Write to <root>/<name>, Edit/MultiEdit only when that file does not exist yet; in Bash,
# a redirect (> >> >| 2>), tee, -o of curl/sort/gcc/cc/clang/gh/go, --output, the last argument
# of cp/mv (the root itself counts, an existing folder below it does not), and `git worktree add`
# to ../<x> (not when the session already runs in <repo>/.claude/worktrees/<name>), ~/<x> or a
# volume root. A target is ~/x, $HOME/x, ${HOME}/x, the home path written out, or /Volumes/<disk>/x.
# Leading VAR=value words and sudo, env, time, nohup and command are skipped.
# Not caught (a heuristic over the command text): a relative target after `cd ~` or
# `cd /Volumes/x`, paths built in variables or with $(...), writes made inside a script the
# command runs, a write word split by quotes (t"e"e, git work"tree" add), `git -C <dir> worktree add`, `git worktree add --orphan`, `wget -O`, `touch`,
# `mkdir`, `cp -t <dir>`, -o of other programs (unzip -o is not a target), a target past the first 4 KB of the
# command.
# Warned by mistake: text in a heredoc body within the first 4 KB, and quoted text such as
# git commit -m "a > ~/b", are scanned like a command.
# Names starting with a dot (~/.zshrc, ~/.claude/...) are config, not clutter: never warned.
export LC_ALL=C   # bytes, not characters: a multibyte char cut at 4 KB cannot break sed
input=$(cat)
# Most calls (git status, ls, grep) hold none of the words a write needs: done in bash, before
# the dozen process starts below. One * per pattern, so each test is linear.
case "$input" in
  *">"*|*file_path*|*tee*|*cp*|*mv*|*-o*|*worktree*) ;;   # -o covers --output
  *) exit 0 ;;
esac
sl='/' c1=$'\001' c2=$'\002' hb=$'[\200-\377]'
home=${HOME%/}
max=4096
warns=()

# json_str <key>: the first "<key>": "<string>" in the input, unescaped enough for path matching.
# Only the first match is read: real PreToolUse input has one file_path or command, in tool_input.
json_str() {
  local raw
  raw=$(printf '%s' "$input" | grep -o -E "\"$1\"[[:space:]]*:[[:space:]]*\"([^\"\\\\]|\\\\.)*\"" | head -n 1)
  [ -n "$raw" ] || return 1
  # Drop the key and the quotes, cut to the bound, then undo the escapes in one sed pass.
  # \001 holds an escaped backslash and \002 an escaped newline while the other escapes go
  # (BSD sed knows no \x01 or \n in a replacement).
  # A cut at 4 KB can split a multibyte char: its leading bytes go with it.
  raw=$(printf '%s' "$raw" | sed -E 's/^"[^"]*"[[:space:]]*:[[:space:]]*"//; s/"$//')
  if ((${#raw} > max)); then raw=$(printf '%s' "$raw" | head -c "$max" | sed -e "\$ s/$hb*\$//"); fi
  printf '%s' "$raw" |
    sed -e "s/\\\\\\\\/$c1/g" -e 's/\\"/"/g' -e "s/\\\\n/$c2/g" -e 's/\\[tr]/ /g' -e 's|\\/|/|g' |
    tr '\001\002' '\\\n'
}

# expand <path>: sets X to the path with ~, $HOME and ${HOME} at the start as the home path and
# // and a trailing / gone. A global, not $(...): no fork per target.
expand() {
  local p=$1 tl='~'
  case "$p" in
    "$tl") p=$home ;;
    "$tl/"*) p="$home/${p#"$tl/"}" ;;
    '$HOME'|'${HOME}') p=$home ;;
    '$HOME/'*) p="$home/${p#'$HOME/'}" ;;
    '${HOME}/'*) p="$home/${p#'${HOME}/'}" ;;
  esac
  while [[ $p == *"$sl$sl"* ]]; do p=${p//"$sl$sl"/$sl}; done
  [ "$p" = / ] || p=${p%/}
  X=$p
}

# is_root <expanded path>: the home folder or a volume root itself.
is_root() { { [ -n "$home" ] && [ "$1" = "$home" ]; } || [[ $1 =~ ^/Volumes/[^/]+$ ]]; }

# in_root <expanded path>: names something directly in $HOME or a volume root (not a dot name).
in_root() {
  local p=$1 name
  [[ $p == /* ]] || return 1
  name=${p##*/}
  [ -n "$name" ] || return 1
  [[ $name == .* ]] && return 1
  is_root "${p%/*}"
}

warn() { warns+=("$1"); }

tool=$(printf '%s' "$input" | grep -o -E '"tool_name"[[:space:]]*:[[:space:]]*"[^"]*"' | head -n 1 |
  sed -E 's/.*"([^"]*)"$/\1/')

if fp=$(json_str file_path); then
  expand "$fp"
  if in_root "$X"; then
    case "$tool" in
      Edit|MultiEdit) [ -e "$X" ] || warn "$fp" ;;
      *) warn "$fp" ;;
    esac
  fi
fi

check_seg() {
  local n=${#seg[@]} i=0 w prog last="" t
  ((n)) || return 0
  # Skip VAR=value prefixes and the wrappers sudo, env, time, nohup, command (with their options).
  while ((i < n)); do
    w=${seg[i]}
    if [[ $w =~ ^[A-Za-z_][A-Za-z0-9_]*= ]]; then ((i++)); continue; fi
    case "$w" in
      sudo|env|time|nohup|command)
        ((i++)); while ((i < n)) && [[ ${seg[i]} == -* ]]; do ((i++)); done; continue ;;
    esac
    break
  done
  ((i < n)) || return 0
  prog=${seg[i]##*/}
  local start=$i args=()
  for ((i = start; i < n; i++)); do
    w=${seg[i]}
    case "$w" in
      '>') if ((i + 1 < n)); then t=${seg[i+1]}; expand "$t"; in_root "$X" && warn "$t"; fi; ((i++)); continue ;;
      -o) case "$prog" in curl|sort|gcc|cc|clang|gh|go)
            if ((i + 1 < n)); then t=${seg[i+1]}; expand "$t"; in_root "$X" && warn "$t"; fi ;; esac ;;
      --output) if ((i + 1 < n)); then t=${seg[i+1]}; expand "$t"; in_root "$X" && warn "$t"; fi ;;
      --output=*) t=${w#--output=}; expand "$t"; in_root "$X" && warn "$t" ;;
    esac
    ((i == start)) && continue
    [[ $w == -* ]] && continue
    args+=("$w"); last=$w
  done
  case "$prog" in
    tee) for w in ${args[@]+"${args[@]}"}; do expand "$w"; in_root "$X" && warn "$w"; done ;;
    cp|mv)
      if [ -n "$last" ]; then
        expand "$last"; t=$X
        if is_root "$t"; then warn "$last"          # the file lands in the root itself
        elif [ -d "$t" ]; then :                       # an existing folder: the file lands below it
        elif in_root "$t"; then warn "$last"; fi
      fi ;;
    git)
      if [ "${seg[start+1]:-}" = worktree ] && [ "${seg[start+2]:-}" = add ]; then
        for ((i = start + 3; i < n; i++)); do
          w=${seg[i]}
          case "$w" in -b|-B|--reason) ((i++)); continue ;; -*) continue ;; esac
          w=${w%/}
          expand "$w"
          if { ((!in_wt)) && [[ $w == ../* && ${w#../} != */* ]]; } || in_root "$X"; then warn "$w"; fi
          break
        done
      fi ;;
  esac
  return 0
}

if cmd=$(json_str command); then
  # A session that already runs in <repo>/.claude/worktrees/<name>: ../<x> is a sibling worktree
  # there, which is where it belongs.
  in_wt=0
  cwd=$(json_str cwd) && [[ ${cwd%/} == */.claude/worktrees/* && ${cwd%/} != */.claude/worktrees/*/* ]] && in_wt=1
  # One linear pass: every operator becomes its own word, ; | & and newlines end a simple command,
  # quotes go (a quoted path with spaces is checked by its first word).
  # A bare fd number before > (2>, 1>>) goes, so it is never taken for a cp/mv target.
  words_text=$(printf '%s' "$cmd" | tr '\n' ';' | sed -E -e 's/>[|]/>/g' -e 's/(^|[^[:alnum:]_])[0-9]+>/\1>/g' \
    -e 's/>+/ > /g' -e 's/&&/ ; /g' -e 's/[|][|]/ ; /g' -e 's/[|&;]/ ; /g' | tr -d "\"'")
  read -r -a words <<< "$words_text"
  words+=(";")
  seg=()
  for w in "${words[@]}"; do
    if [ "$w" = ";" ]; then check_seg; seg=(); else seg+=("$w"); fi
  done
fi

((${#warns[@]})) || exit 0
list="" shown=0 more=0 seen=$'\n'
for w in "${warns[@]}"; do
  case "$seen" in *$'\n'"$w"$'\n'*) continue ;; esac
  seen="$seen$w"$'\n'
  if ((shown < 5)); then list="$list $w"; ((shown++)); else ((more++)); fi
done
((more)) && list="$list and $more more"
msg="guard-root-writes: this call writes directly into the home folder, a volume root, or next to the repo:$list. Keep those roots clean: worktrees go under <repo>/.claude/worktrees/<name>, logs and scratch files in the session scratchpad or <repo>/.tmp/ (git-ignored). Move the target unless the owner asked for this path."
# JSON string: \ and " escaped, newline and tab as \n and \t, other control characters dropped.
msg=$(printf '%s' "$msg" | tr '\n\t' '\001\002' | tr -d '\000\003-\037' |
  sed -e 's/\\/\\\\/g' -e 's/"/\\"/g' -e "s/$c1/\\\\n/g" -e "s/$c2/\\\\t/g")
printf '{"systemMessage":"%s","hookSpecificOutput":{"hookEventName":"PreToolUse","additionalContext":"%s"}}\n' "$msg" "$msg"
exit 0
