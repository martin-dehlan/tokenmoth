#!/usr/bin/env bash
# skills@b3cdd01 (managed by skills/sync.sh, edit it there)
# PreToolUse (Edit|Write|MultiEdit and Bash): refuse writes to generated files and to the secret
# files templates/secrets/gitignore-secrets.txt keeps out of git (env files, signing keys, service
# accounts). Reads the tool call JSON on stdin; prints a deny decision with the reason, or
# nothing. Edit and Write are checked in pure bash: no interpreter to be missing, so they cannot
# fail open on a bare machine.
#
# Bash: one awk pass splits the command into words the way the shell quotes them (a quoted string
# is one word, so `git commit -m "no > .env"` writes nothing) and skips heredoc bodies the way the
# shell ends them (only a << outside quotes starts one). These targets are checked like a
# file_path: a redirect (> >> >| &> 2>), every file of tee, the last argument of cp, mv and
# install (and the file it puts into a folder: a trailing /, a folder that exists, -t DIR), the
# files of sed -i and perl -i, and dd of=. Leading VAR=value words and sudo, env, time, nohup,
# command and exec are skipped; ( ) ; & | and newlines end a command.
# Allowed on purpose (copy_ok, #445): a plain cp that creates a missing env file from its tracked
# template (the README setup step), or that copies one from the main checkout into a linked
# worktree of the same repo. Neither may carry content the same command wrote; a template edited
# in an earlier call is not noticed.
# Not caught (a heuristic over the command text, no shell): a path in a variable, built with
# an unquoted $(...) or backticks, a glob or a name split by quotes
# (".e"nv), a command on the line after $((1<<2)) (read as a heredoc body), a relative path after
# a cd elsewhere, writes made inside a script or program the command runs (python, node, dart,
# git), ln, rsync, touch, truncate; with no awk on PATH shell writes go unchecked (Edit and Write
# stay guarded).
deny() {
  local m=${1//"$bs"/"$bs$bs"}; m=${m//\"/"$bs\""}; m=${m//[$'\n\r\t']/ }
  printf '{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"deny","permissionDecisionReason":"%s"}}\n' "$m"
  exit 0
}
input=$(cat)
bs='\'; sl='/'
keymsg="Signing key or credential file (git-ignored, holds secrets). The user puts it in place; name the file and what belongs in it instead of writing it."

# copy_ok <source> <target>: may this cp create the env file <target>? Only when nothing is there
# yet (a filled file is never overwritten) and the source is a tracked env template, or a file of the
# same name in the main checkout while the target is git-ignored in a linked worktree of the repo.
# The scan passes a source only for a plain cp whose paths it can resolve. No match: check decides.
copy_ok() {
  local s=$1 d=$2 sd=. dd=. sb db sg='' sc='' dg='' dc='' env='' tpl=''
  [ -n "$s" ] || return 1
  case "$s$d" in *['$`*?[{~']*) return 1 ;; esac   # the shell would expand it, the test here not
  if [ -e "$d" ] || [ -L "$d" ]; then return 1; fi
  sb=${s##*/}; db=${d##*/}
  case "$s" in */*) sd=${s%/*}/ ;; esac
  case "$d" in */*) dd=${d%/*}/ ;; esac
  shopt -s nocasematch
  case "$db" in *.g.dart|*.freezed.dart|*.gr.dart) ;; .env|.env.*|.envrc|*.env|.dev.vars|.dev.vars.*) env=1 ;; esac
  case "$sb" in
    .env.example|.env.*.example|.envrc.example|*.env.example|.dev.vars.example|.dev.vars.*.example|\
    example*.env|sample*.env|template*.env|*.example.env) tpl=1 ;;
  esac
  shopt -u nocasematch
  [ -n "$env" ] || return 1
  if [ -n "$tpl" ]; then
    case "/$d" in */secrets/*|*/credentials/*) return 1 ;; esac
    git -C "$sd" ls-files --error-unmatch -- "$sb" >/dev/null 2>&1; return
  fi
  if [ "$sb" != "$db" ] || [ ! -f "$s" ] || [ -L "$s" ]; then return 1; fi
  # The main checkout's git dir is the common one, a linked worktree has its own beside it.
  { read -r sg; read -r sc; } < <(git -C "$sd" rev-parse --path-format=absolute --git-dir --git-common-dir 2>/dev/null)
  { read -r dg; read -r dc; } < <(git -C "$dd" rev-parse --path-format=absolute --git-dir --git-common-dir 2>/dev/null)
  [ -n "$sc" ] && [ "$sg" = "$sc" ] && [ "$dc" = "$sc" ] && [ -n "$dg" ] && [ "$dg" != "$dc" ] || return 1
  git -C "$dd" check-ignore -q -- "$db" 2>/dev/null
}

# check <path> [<prefix>]: deny when the path is a generated or a secret file. Each \ (a Windows
# separator, also a JSON escape in a file_path) becomes /.
check() {
  local p=$1 pre=${2:-} root
  p=${p//"$bs"/$sl}
  while [[ $p == *"$sl$sl"* ]]; do p=${p//"$sl$sl"/$sl}; done
  p="/$p"
  shopt -s nocasematch   # .ENV is .env on macOS and Windows
  case "$p" in
    *.g.dart|*.freezed.dart|*.gr.dart)
      deny "${pre}Generated file. Change the source (@riverpod, @freezed, Drift table) and run: dart run build_runner build" ;;
    *.example) ;;
    */.env|*/.env.*|*/.envrc|*/*.env|*/.dev.vars|*/.dev.vars.*)
      # Tracked env templates, the names gitignore-secrets.txt re-includes. On the file name:
      # a glob's * crosses /, so examples/prod.env would match */example*.env.
      case "${p##*/}" in
        example*.env|sample*.env|template*.env|*.example.env)
          # git cannot re-include a file whose folder is ignored: a template inside one is not
          # tracked, so the folder rules still apply (no ;;& : macOS ships bash 3.2).
          case "${p%/*}/" in
            */secrets/*|*/credentials/*|*/.env/*|*/.env.*/*|*.env/*|*/.envrc/*|*/.dev.vars*/*) deny "$pre$keymsg" ;;
          esac ;;
        *) deny "${pre}Real env file (git-ignored, holds secrets). Edit the .example file; the user fills the real one.${pre:+ Allowed while the target does not exist: a plain cp from its .example file, or from the main checkout into an existing worktree of this repo, same file name, git-ignored there (git worktree add in an earlier call). Literal paths, no ~ or variable, absolute when the command has a cd; only the options -a -f -n -p -v; the .example file is tracked and not written in the same command.}" ;;
      esac ;;
    *.jks|*.keystore|*/android/key.properties|*.p8|*.p12|*.pem|*.key|*.mobileprovision|\
    */service-account*.json|*/serviceAccount*.json|*-service-account.json)
      deny "$pre$keymsg" ;;
    */secrets/*|*/credentials/*)
      # The two folders are key material at the project root. Deeper down the name is also a
      # settings page, an API route or a feature folder: there only non-source files are refused.
      root=${CLAUDE_PROJECT_DIR:-}; root=${root//"$bs"/$sl}
      while [[ $root == *"$sl$sl"* ]]; do root=${root//"$sl$sl"/$sl}; done
      root="/${root%/}"
      # (/secrets/ with one slash: the path was relative, so it starts at the project)
      case "$p" in "$root"/secrets/*|"$root"/credentials/*|/secrets/*|/credentials/*) deny "$pre$keymsg" ;; esac
      case "$p" in
        *.dart|*.ts|*.tsx|*.js|*.jsx|*.mjs|*.cjs|*.css|*.scss|*.md|*.mdx|*.sql|*.html) ;;
        *) deny "$pre$keymsg" ;;
      esac ;;
  esac
  shopt -u nocasematch
  return 0
}

re='"file_path"[[:space:]]*:[[:space:]]*"(([^"\\]|\\.)*)"'
if [[ $input =~ $re ]]; then
  check "${BASH_REMATCH[1]}"
  exit 0
fi
case "$input" in *'"command"'*) ;; *)
  deny "guard-files: no file_path in the hook input, so the edit cannot be checked against generated and secret files. Use Edit or Write with a file_path." ;;
esac

# Bash. Cheap filter first, plain substring tests only (an ordered pattern is cubic in bash 3.2):
# no write operator or no name the rules above know, nothing to check.
shopt -s nocasematch
case "$input" in *'>'*|*tee*|*cp*|*mv*|*install*|*sed*|*perl*|*of=*) ;; *) exit 0 ;; esac
case "$input" in *env*|*vars*|*.dart*|*key*|*.jks*|*.p8*|*.p12*|*.pem*|*provision*|*ccount*|*secrets*|*credentials*) ;; *) exit 0 ;; esac
shopt -u nocasematch

# One awk pass, linear (bash 3.2 indexes a string in O(i) and its ${x//a/b} is quadratic): read
# the JSON string "command", split it into words the way the shell quotes them, skip heredoc
# bodies the way the shell ends them, and print one line per target: "T<TAB>path", or
# "D<TAB>folder<TAB>name" when cp/mv/install may put the source into an existing folder. A plain
# cp adds <TAB>source to both, for copy_ok.
IFS= read -r -d '' scan <<'AWK'
function addw(c) { if (wl < 4096) { w = w c; wl++ } have = 1 }   # a path is never longer
function clean(s) { gsub(/[\001-\037\177]/, "?", s); return s }
function norm(s) { while (sub(/^\.\//, "", s)); return s }
function out(k, s, t, from) {
  wrote[norm(k == "D" ? s "/" t : s)] = 1
  print k "\t" clean(s) (k == "D" ? "\t" clean(t) : "") (from != "" ? "\t" clean(from) : "")
}
function abs(s) { return s ~ /^(\/|[A-Za-z]:\/)/ }
# the source when copy_ok may judge it: not a folder, not written by this command, and no relative
# path after a cd (it is not where the hook looks)
function src(s, dest) { return plain && s !~ /\/$/ && !(norm(s) in wrote) && (!cd || (abs(s) && abs(dest))) ? s : "" }
function base(s) { sub(/.*\//, "", s); return s }
function flush() {
  if (have) {
    if (redir) { out("T", w); redir = 0 }
    else if (hd) { nd++; dname[nd] = w; dtab[nd] = dt; hd = 0; dt = 0 }
    else if (drop) drop = 0
    else seg[++ns] = w
  }
  w = ""; wl = 0; have = 0
}
function endcmd() { flush(); redir = 0; drop = 0; hd = 0; checkseg(); ns = 0 }
function checkseg(   i, k, prog, x, np, pos, tdir, script, inplace, skip, dest) {
  for (k = 1; k <= ns; k++) if (seg[k] ~ /^(cd|pushd|popd)$/) cd = 1
  i = 1
  while (i <= ns) {   # VAR=value words and the wrappers, with their options
    if (seg[i] ~ /^[A-Za-z_][A-Za-z0-9_]*=/) { i++; continue }
    if (seg[i] ~ /^(sudo|env|time|nohup|command|exec)$/) { i++; while (i <= ns && seg[i] ~ /^-/) i++; continue }
    break
  }
  if (i > ns) return
  prog = base(seg[i])
  if (prog !~ /^(tee|cp|mv|install|g?sed|perl|dd)$/) return
  plain = (prog == "cp" && i == 1)   # no sudo or env in front, and below no option but these
  np = 0; tdir = ""; script = 1; inplace = 0; skip = 0
  for (k = i + 1; k <= ns; k++) {
    x = seg[k]
    if (skip) { skip = 0; continue }
    if (prog == "dd") { if (x ~ /^of=/) out("T", substr(x, 4)); continue }
    if (prog ~ /^(cp|mv|install)$/) {
      if (x == "-t") { tdir = seg[k + 1]; skip = 1; continue }
      if (x ~ /^--target-directory=/) { tdir = substr(x, 20); continue }
      if (prog == "install" && x ~ /^-[mog]$/) { skip = 1; continue }
    }
    if (prog ~ /sed$/) {
      if (x == "-i") {   # BSD sed takes the next word as the suffix ('' or .bak)
        inplace = 1; if (k < ns && (seg[k + 1] == "" || seg[k + 1] ~ /^\./)) skip = 1; continue
      }
      if (x ~ /^(-e|-f|--expression|--file)$/) { script = 0; skip = 1; continue }
      if (x ~ /^--(expression|file)=/) { script = 0; continue }
      if (x ~ /^--in-place/) { inplace = 1; continue }
      if (x == "-l") { skip = 1; continue }
    }
    if (prog == "perl" && x ~ /^-[eE]$/) { script = 0; skip = 1; continue }
    if (prog == "perl" && x ~ /^-[MmIx]/) continue   # -MFile::Copy -Ilib: a module or folder name
    if ((prog ~ /sed$/ || prog == "perl") && x ~ /^-[^-]/) {   # a cluster: -i.bak -Ei -pi -pie
      sub(/\..*/, "", x)
      if (x ~ /i/) inplace = 1
      if (prog == "perl" ? x ~ /[eE]$/ : x ~ /[ef]$/) { script = 0; skip = 1 }
      continue
    }
    if (x ~ /^-./) { if (x !~ /^-[afnpv]+$/) plain = 0; continue }
    pos[++np] = x
  }
  if (prog == "tee") for (k = 1; k <= np; k++) out("T", pos[k])
  if (prog ~ /^(cp|mv|install)$/) {
    if (tdir != "") { for (k = 1; k <= np; k++) out("T", tdir "/" base(pos[k])) }
    else if (np > 1) {
      dest = pos[np]; out("T", dest, "", np == 2 ? src(pos[1], dest) : "")
      for (k = 1; k < np; k++)
        if (dest ~ /\/$/) out("T", dest base(pos[k]), "", src(pos[k], dest)); else out("D", dest, base(pos[k]), src(pos[k], dest))
    }
  }
  if ((prog ~ /sed$/ || prog == "perl") && inplace)
    for (k = 1 + script; k <= np; k++) out("T", pos[k])
}
function push(   k) {   # "$(": save the outer command, read the inside as code
  sp++; pd[sp] = 0; sw[sp] = w; swl[sp] = wl; sredir[sp] = redir; sns[sp] = ns
  for (k = 1; k <= ns; k++) sseg[sp, k] = seg[k]
  w = ""; wl = 0; have = 0; redir = 0; drop = 0; hd = 0; ns = 0; mode = ""
}
function pop(   k) {    # its ): back in the outer word, in double quotes
  w = sw[sp]; wl = swl[sp]; redir = sredir[sp]; ns = sns[sp]
  for (k = 1; k <= ns; k++) seg[k] = sseg[sp, k]
  sp--; addw("$"); addw("("); addw(")"); mode = "dq"
}
function feed(c) {
  if (mode == "body") {   # a heredoc body: a line equal to the delimiter ends it
    if (c != "\n") { if (bl < 4096) { line = line c; bl++ } else long = 1; return }   # no delimiter is longer
    x = line; if (dtab[cur]) sub(/^\t+/, "", x)
    if (!long && x == dname[cur]) cur++
    line = ""; bl = 0; long = 0
    if (cur > nd) { mode = ""; nd = 0 }
    return
  }
  if (mode == "sq") { if (c == "'") mode = ""; else addw(c); return }
  if (mode == "dq") {
    if (esc) { esc = 0; if (c ~ /[$`"\\\n]/) addw(c); else addw("\\" c); return }
    # "$(...)": its text is code (a "$(cat <<'EOF'" body: a heredoc) up to the matching )
    # The outer command is kept and goes on after the ): "$(pwd)/.env" is the word $()/.env.
    if (dol) { dol = 0; if (c == "(") { push(); return } }
    if (c == "\\") esc = 1; else if (c == "\"") mode = ""; else { addw(c); if (c == "$") dol = 1 }
    return
  }
  if (cmt) { if (c != "\n") return; cmt = 0 }
  if (esc) { esc = 0; if (c != "\n") addw(c); return }
  if (amp) { amp = 0; if (c == ">") { flush(); redir = 1; gt = 1; return } endcmd() }
  if (gt == 1) { gt = 2; if (c == ">" || c == "|") return }
  if (gt == 2) { gt = 0; if (c == "&") { dup = 1; return } }
  if (dup == 1) { dup = 0; if (c ~ /[0-9-]/) { redir = 0; dup = 2; return } }
  if (dup == 2) { if (c ~ /[0-9-]/) return; dup = 0 }
  if (lt == 1) { lt = 0; if (c == "<") { lt = 2; drop = 0; hd = 1; return } }
  if (lt == 2) { lt = 0; if (c == "<") { hd = 0; drop = 1; return } if (c == "-") { dt = 1; return } }
  if (c == "'") { mode = "sq"; have = 1 }
  else if (c == "\"") { mode = "dq"; have = 1 }
  else if (c == "\\") { esc = 1; have = 1 }
  else if (c == " " || c == "\t") flush()
  else if (c == "\n") { endcmd(); if (nd) { mode = "body"; cur = 1; line = ""; bl = 0 } }
  else if (c == "(") { endcmd(); if (sp) pd[sp]++ }
  else if (c == ")") { endcmd(); if (sp) { if (pd[sp]) pd[sp]--; else pop() } }
  else if (c == ";" || c == "|") endcmd()
  else if (c == "&") amp = 1
  else if (c == ">") {
    if (have && w ~ /^[0-9]+$/) { w = ""; wl = 0; have = 0 }   # 2>: the fd number is no word
    flush(); redir = 1; gt = 1
  }
  else if (c == "<") { flush(); lt = 1; drop = 1 }
  else if (c == "#" && !have) cmt = 1
  else addw(c)
}
BEGIN { RS = "\001" }   # the whole input is one record
{
  n = split($0, a, "")
  # the key "command": the first "command" followed by a colon (a value may read "command" too)
  for (off = 0; off < 64; off++) {
    p = index(substr($0, j0 + 1), "\"command\"")
    if (!p) exit
    j = j0 + p + 9; j0 = j - 1
    while (j <= n && a[j] ~ /[ \t\r\n]/) j++
    if (a[j] == ":") break
  }
  if (a[j] != ":") exit
  j++
  while (j <= n && a[j] ~ /[ \t\r\n]/) j++
  if (a[j] != "\"") exit
  for (j++; j <= n && a[j] != "\""; j++) {
    c = a[j]
    if (c == "\\") {
      e = a[++j]
      if (e == "n") c = "\n"; else if (e == "t") c = "\t"; else if (e == "r") c = "\r"
      else if (e == "b" || e == "f") c = " "
      else if (e == "u") {   # \u00XX: the ASCII char, anything else one placeholder
        h = tolower(a[j + 1] a[j + 2] a[j + 3] a[j + 4]); j += 4; c = "?"
        if (h ~ /^00[0-7][0-9a-f]$/) c = sprintf("%c", index("0123456789abcdef", substr(h, 3, 1)) * 16 + index("0123456789abcdef", substr(h, 4, 1)) - 17)
      }
      else c = e
    }
    feed(c)
  }
  feed("\n")
}
AWK
while IFS=$'\t' read -r kind a b c; do
  case "$kind" in
    T) copy_ok "$b" "$a" || check "$a" "guard-files: this command writes $a. " ;;
    D) [ -d "$a" ] && { copy_ok "$c" "${a%/}/$b" || check "${a%/}/$b" "guard-files: this command writes ${a%/}/$b. "; } ;;
  esac
done < <(printf '%s' "$input" | LC_ALL=C awk "$scan" 2>/dev/null)
exit 0
