#!/usr/bin/env bash
# skills@b3cdd01 (managed by skills/sync.sh, edit it there)
# PreToolUse (Bash, if Bash(*gh*)): block `gh pr create` (and `gh pr new`, `gh -R o/r pr create`,
# `gh pr -R o/r create`) until pr-reviewer has reviewed the commit that becomes the PR.
#
# Which commit: `--head <branch>` if given; else HEAD of the last `cd <dir>` before
# `gh pr create` in the command (a worktree; `cd` at a line start counts too); else HEAD of the
# working directory. Every `gh pr create` text in the command is judged, not just the first, and
# each twice: as written and with "$(cat <<'X' ... X)" bodies blanked, so a quoted
# `gh pr create --head x` or `-H x` in a body or an earlier command cannot pick the commit; all
# must be reviewed (more than 16 calls, or arguments too long to read: denied; so is a $(...),
# backtick or $'...' in the arguments other than such a body). A git verb that moves HEAD earlier in the
# same command (commit, pull, switch, ...) is denied outright: the hook runs before the command,
# so it would judge the old commit.
# The whole command is code, as on main: `gh pr create` or a git verb anywhere in it counts,
# also in quotes, comments and heredocs. Prose is skipped only when every simple command of the
# input is one of these shapes or neutral commands, read word by word against an exact list (no
# VAR= prefix, no pipe after it, no $(...), backtick, subshell or group). Prose shapes take no
# parameter expansion: a `$` outside single quotes or $'...' (in double quotes, an unquoted word, a
# redirect target or a cd argument) makes the input code, since ${x[_]}, ${_@P} or zsh's ${(e)_}
# run the prose of the command before; only "$(cat <<'X' ... X)" is read. Any word not on the list
# (another flag, a flag cluster like -eb, a --name=value form, an abbreviation like git's --uplo
# for --upload-pack) and any other command anywhere (bash, `.`, source, eval, exec, hash, alias,
# function, gh config, ...) could run what a shape wrote or change what its name runs: the whole
# input is code.
#   gh pr|issue comment|create|edit       its quoted arguments, "$(cat <<'X' ... X)" and, with
#                                         --body-file - (-F -), a quoted heredoc. Flags, each on
#                                         its own: --title -t --body -b --body-file -F (- or a .md
#                                         or .txt path) --base -B --head -H --label -l --assignee
#                                         -a with a value; --draft -d --fill; a number or URL.
#   git commit                            the same with -m/--message '...' and -F - with a quoted
#                                         heredoc; also -a --all --allow-empty --no-edit -q -s,
#                                         and --amend only with -m (never an editor: -e, -c,
#                                         --fixup=reword:)
#   cat > f.md <<'X' / cat <<'X' > f.md   the heredoc (one file redirect, nothing else)
#   printf|echo '...' > f.md              its quoted arguments (one file redirect; no printf -v
#                                         or %b, no echo flags)
#   grep|egrep|fgrep|rg ... 'pattern'     the pattern (first argument, or after -e); flags only
#                                         -e --regexp and clusters of -inrRlcvwEFHhoqsxI
# Neutral: `cd`; git push [-u --set-upstream --force-with-lease --tags] [remote [refspec...]];
# git fetch [--prune --all --tags] [remote [refspec]]; git status [-s --short -b --porcelain];
# git diff|log|show [--stat --name-only --oneline --cached --staged -n N -N] [rev...];
# git add [-A --all -u .] [path...]. No quotes, redirects or heredocs on a neutral command.
# A file these shapes write ends in .md or .txt and lies outside .git/ (never a hook, a shell rc
# file or a script). A "$(cat <<'X' ... X)" body with parens, quotes, a backtick, a backslash or
# `#` is read as code: bash 3.2 can end such a body early and run the rest. Prose like that
# belongs in --body-file, which the gate reads as a file and never runs. Denied outright, whatever
# else the input holds: any line that starts (after tabs) with the name of any heredoc operator in
# the input (`<<X`, `<<'X'`, `<<-"X"`, quoted or not, anywhere) and goes on, since bash 5.3 ends a
# heredoc in $(...) at a line `Xtext)` and runs the rest; and more than 8 different heredoc names
# in one input, which the gate does not read. A `#` inside a word (`a#b`) is text, as in the
# shell; only a `#` that starts a word starts a comment. A heredoc is read as the shell reads it:
# a delimiter word glued to more text (`<<'X'1`, `<<'X'-q`) and any carriage return anywhere make
# the input code.
# Known limits: a git alias (`git ci`), a quoted verb (`git "commit"`) and a word split by a line
# continuation (`g\` newline `it commit`) are not seen as moving HEAD. A file a shape writes can
# be run by a later separate command, or by git config or hooks set earlier (`git config
# core.fsmonitor 'sh n.md'` in one call, then `cat > n.md` and `git status` in the next); no rule
# that reads one input can close this, and main has the same gap with any obfuscated text.
# Also not seen as a call: a redirect between gh, pr and create whose target nests quotes in a
# quoted "$(...)" with a blank, nests parens more than two deep, or holds a blank between escaped
# quotes inside a quoted command (bash -c "gh 2>\"a b\" pr create"). The same holds for git and its
# verb. The arguments of a call end inside a >(...) that nests parens more than two deep.
# Accepted false denies: a git verb or `gh pr create` in a comment, in prose next to any other
# command, in a variant of a listed shape (`{ cat; } <<X`, `env A=1 cat`, `grep ... | head`,
# `cat > f.sh`, an unquoted delimiter `<<EOF`, a flag not on the list, a glob, a "$(cat <<'X'" body
# with parens, quotes, a backtick, a backslash or `#`), or in other prose. Accepted outright
# denies: a body closed with `EOF)"` on one line, prose that quotes such a repro (a line `Xgh`
# under a `<<'X'`), any heredoc body line that starts with its delimiter and goes on (`EOFs`), and
# more than 8 heredoc delimiters in one command; `echo` or `printf` of a gh call without a file
# redirect (`echo "next: gh pr create"`), which the settings filter Bash(*gh*) now sends here.
# Markers live in the common git dir, one file per reviewed commit, so the main checkout and
# every worktree see the same ones: <git-common-dir>/pr-reviews/<sha>, next to the report
# reports/<sha>.md. The reviewer writes both through `pr_review.sh finish` (scripts/ of the skills
# repo) when no [blocker] is open and the working tree is clean.
# The user can override for one call with SKIP_PR_REVIEW=1 directly in front of the gh command.
input=$(cat)
# Cheap filter first: the settings run this hook for every command holding gh (if: Bash(*gh*)). Loose on
# purpose; Python decides. Plain substring tests only: an ordered pattern (*gh*pr*create*) is
# cubic in bash 3.2 and took a minute on 16 KB of text dense in "gh" and "pr".
case "$input" in *pr*) ;; *) exit 0 ;; esac
case "$input" in *create*|*new*) ;; *) exit 0 ;; esac
# The filter also sends github or "right new prompt": go on only when the command field holds gh
# or gh.exe before a blank, a backslash or a redirect (gh>f pr create; anything may come before
# it: a heredoc line `Xgh` runs gh), and pr and create or new as words. Each tested on its own (one
# regex each, no order: linear); a word may follow a JSON-escaped blank (\n, \t, \r, \f). Not the whole input: its
# transcript_path holds "projects" and its description any prose. No command field: Python reads it.
re_cmd='"command"[[:space:]]*:[[:space:]]*"(([^"\\]|\\.)*)"'
if [[ $input =~ $re_cmd ]]; then
  cmd=${BASH_REMATCH[1]} pre='(^|[^[:alnum:]_]|\\[ntrf])'
  re_gh='gh(\.exe)?([[:space:]\\<>&]|$)' re_pr="${pre}pr([^[:alnum:]_.-]|\$)" re_cn="${pre}(create|new)([^[:alnum:]_-]|\$)"
  [[ $cmd =~ $re_gh && $cmd =~ $re_pr && $cmd =~ $re_cn ]] || exit 0
fi
py=python3; case "$(command -v python3)" in ""|*/WindowsApps/*) py=python ;; esac   # Windows: python3 is a Store stub
nopy='{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"deny","permissionDecisionReason":"PR gate: no working python3/python found, so the review marker cannot be checked. Install Python, or put SKIP_PR_REVIEW=1 directly in front of gh if the user says so."}}'
command -v "$py" >/dev/null || { printf '%s\n' "$nopy"; exit 0; }

# One Python start: finds the gh calls and prints NUL-ended fields: verdict
# (none|gate|moved|body53|toomany|manycalls|toolong|subst), "body" when a "$(cat <<'X'" body was
# read as code, then for moved the git verb, for gate a checkout and a --head branch per check
# (empty: . and HEAD).
IFS= read -r -d '' parse <<'PY'
import json, os, re, sys
cmd = json.load(sys.stdin).get("tool_input", {}).get("command", "")
def out(*f):   # NUL-ended fields: a checkout path may hold a newline
    sys.stdout.write("".join(x + "\0" for x in f)); sys.exit()

# Everything is code, as on main: any `gh pr create` text is the call and any git verb before it
# moves HEAD. Only the prose of the simple commands in the header's list is blanked to x in code
# (same length as cmd): their quoted text or heredoc goes to a program that does not run it.
# Reading stops at the first thing it does not know exactly ($(...), a backtick, a subshell or
# group, a here-string, an unquoted heredoc delimiter, a line continuation, an unterminated quote
# or heredoc): the rest stays code. One pass: no text is read twice.
n = len(cmd)
code = list(cmd)
NAME = r"(?:'([A-Za-z_][\w.-]*)'|\"([A-Za-z_][\w.-]*)\"|\\([A-Za-z_][\w.-]*))"
DOC = re.compile(r"<<(-?)[ \t]*" + NAME)
BODY = re.compile(r"\"\$\(cat[ \t]+<<(-?)[ \t]*" + NAME + r"[ \t]*\n")
BODYEND = re.compile(r"[ \t\n]*\)\"")
REDIR = re.compile(r"\d*(>>|>\||>&|<&|&>>|&>|<>|>|<)[ \t]*")
WORDCH = re.compile(r"[^\s;&|<>()'\"\\`$#]+")
ASSIGN = re.compile(r"[A-Za-z_]\w*=")

class Stop(Exception):
    pass

hint = []   # set when a "$(cat <<'X'" body is read as code: the deny says where such text goes

def body53():  # a heredoc body line that starts with its delimiter and goes on: deny outright
    # bash 5.3 ends a "$(cat <<'X'" body (or another heredoc in $(...)) at a line Xtext) and runs
    # the rest. Every heredoc operator counts, quoted or not; at most 8 names, one pass each.
    names = set(m.group(1) for m in re.finditer(r"<<-?[ \t]*['\"\\]?([A-Za-z_][\w.-]*)", cmd))
    if len(names) > 8:
        return "toomany"
    for w in names:
        if re.search(r"(?m)^\t*" + re.escape(w) + r".", cmd):
            return "body53"
    return ""
def blank(a, b):
    code[a:b] = "x" * (b - a)

def doc_end(k, word, tabs):  # k after the newline: (body end, index after the delimiter line)
    while True:
        e = cmd.find("\n", k)
        e = n if e < 0 else e
        line = cmd[k:e]   # compared exactly, as the shell does (an \r is code before this)
        if (line.lstrip("\t") if tabs else line) == word:
            return k, min(e + 1, n)
        if e >= n:
            raise Stop   # unterminated
        k = e + 1

def quote_end(i):  # i at ' " $' or "$(cat <<'X' ...)": index after the closing quote
    if cmd[i] == "'":
        j = cmd.find("'", i + 1)
        if j < 0:
            raise Stop
        return j + 1
    if cmd[i] == "$":   # $'...'
        k = i + 2
        while k < n and cmd[k] != "'":
            k += 2 if cmd[k] == "\\" else 1
        if k >= n:
            raise Stop
        return k + 1
    b = BODY.match(cmd, i)   # "$(cat <<'EOF' ... EOF )": a heredoc body as one argument
    if b:
        word_ = b.group(2) or b.group(3) or b.group(4)
        k, e = doc_end(b.end(), word_, b.group(1) == "-")
        # bash 3.2 matches the ) of $( through the body with its own paren, quote and comment
        # rules, and bash 5.3 ends the body at a line that starts with EOF and ends with ). The
        # body is prose only when it holds none of ( ) ' " ` \ # and no line starts with EOF
        # and is more; anything else is code (such prose belongs in --body-file, never run)
        body = cmd[b.end():k]
        if re.search(r"[()'\"`\\#]", body) or re.search(r"(?m)^\t*" + re.escape(word_) + r".", body):
            hint.append(1)
            raise Stop
        t = BODYEND.match(cmd, e)
        if not t:
            raise Stop
        return t.end()
    k = i + 1
    while k < n:
        c = cmd[k]
        if c == "\\":
            k += 2; continue
        if c in "`$":   # $(...), `...` or a parameter expansion: ${x[_]} runs $(...) in $_
            raise Stop
        if c == '"':
            return k + 1
        k += 1
    raise Stop

def word(i):  # one word from i: (end, its quoted parts [(a, b)], its text with each quote as Q)
    parts, text = [], []
    while i < n:
        c = cmd[i]
        if c in "'\"" or cmd.startswith("$'", i):
            j = quote_end(i); parts.append((i, j)); text.append("Q"); i = j
        elif c == "\\":
            if i + 1 >= n or cmd[i + 1] == "\n":
                raise Stop   # a line continuation
            text.append(cmd[i:i + 2]); i += 2
        elif c == "#" and text:   # a # inside a word is text; only a word-initial # starts a comment
            text.append("#"); i += 1
        elif c == "$":   # any expansion outside single quotes: ${x[_]}, ${_@P}, zsh ${(e)_}
            raise Stop
        elif c == "`":
            raise Stop
        else:
            m = WORDCH.match(cmd, i)
            if not m:
                break
            text.append(m.group()); i = m.end()
    return i, parts, "".join(text)

TARGET = re.compile(r"[^\s'\"]+\.(?:md|txt)")
NEUTRAL = "neutral"
# Every allowed command is read against an exact list of words: any other word, a flag cluster, a
# --name=value form or an abbreviation (git takes --uplo for --upload-pack) makes the input code.
REMOTE = re.compile(r"[A-Za-z0-9._-]+")        # a remote name (no URL, no ext:: or fd:: helper)
REF = re.compile(r"\+?[A-Za-z0-9._/:-]+")      # a branch or refspec, + forces
REV = re.compile(r"[A-Za-z0-9._/~^@-]+")        # a revision or range
ADDPATH = re.compile(r"[A-Za-z0-9._/@+,~-]+")  # a path (no glob: it could expand to an option)
GITFLAGS = {
    "push": {"-u", "--set-upstream", "--force-with-lease", "--tags"},
    "fetch": {"--prune", "--all", "--tags"},
    "status": {"-s", "--short", "-b", "--porcelain"},
    "diff": {"--stat", "--name-only", "--oneline", "--cached", "--staged"},
    "add": {"-A", "--all", "-u", "."},
}
GITFLAGS["log"] = GITFLAGS["show"] = GITFLAGS["diff"]

def plain_git(w):  # git push|fetch|status|diff|log|show|add with listed words only
    verb, k, pos = w[1], 2, 0
    while k < len(w):
        t = w[k]
        if t in GITFLAGS[verb]:
            pass
        elif verb in ("diff", "log", "show") and (re.fullmatch(r"-[0-9]+", t) or
                                                  t == "-n" and k + 1 < len(w) and re.fullmatch(r"[0-9]+", w[k + 1])):
            k += t == "-n"
        elif t.startswith("-") or verb == "status" or verb == "fetch" and pos > 1:
            return False
        elif not (REMOTE if verb in ("push", "fetch") and not pos else
                  REF if verb in ("push", "fetch") else REV if verb != "add" else ADDPATH).fullmatch(t):
            return False
        else:
            pos += 1
        k += 1
    return True

GHVAL = {"--title", "-t", "--body", "-b", "--body-file", "-F", "--base", "-B", "--head", "-H",
         "--label", "-l", "--assignee", "-a"}

def gh_shape(w, ndocs):  # gh pr|issue comment|create|edit with listed flags, each on its own
    if len(w) < 3 or w[1] not in ("pr", "issue") or w[2] not in ("comment", "create", "edit"):
        return False
    k, stdin = 3, False
    while k < len(w):
        t = w[k]
        if t in GHVAL:
            if k + 1 >= len(w):
                return False
            v = w[k + 1]
            if t in ("--body-file", "-F"):
                if v == "-":
                    stdin = True
                elif not TARGET.fullmatch(v):
                    return False
            elif v.startswith("-"):
                return False
            k += 2; continue
        if t in ("--draft", "-d", "--fill") or re.fullmatch(r"\d+|https?://[\w./#-]+", t):
            k += 1; continue
        return False
    return ndocs == 0 or (ndocs == 1 and stdin)

def commit_shape(w, ndocs):  # git commit -m '...' / -F - with a quoted heredoc, listed flags only
    k, msg, stdin, amend = 2, False, False, False
    while k < len(w):
        t = w[k]
        if t in ("-m", "--message") and k + 1 < len(w) and w[k + 1] == "Q":
            msg = True; k += 2; continue
        if t == "-F" and k + 1 < len(w) and w[k + 1] == "-":
            stdin = True; k += 2; continue
        if t == "--amend":
            amend = True
        elif t not in ("-a", "--all", "--allow-empty", "--no-edit", "-q", "-s"):
            return False
        k += 1
    return (not amend or msg) and (ndocs == 0 or (ndocs == 1 and stdin))

def prose(words, redirs, ndocs):  # the quoted parts that are prose; NEUTRAL; or None: code
    if not words or ASSIGN.match(words[0][0]):   # A=1 cmd: the variable can make it run its prose
        return None
    w = [t for t, _ in words]
    quoted = [p for _, ps in words[1:] for p in ps]
    # a file the shapes below may write: .md or .txt, outside .git/ (never a hook, rc file or script)
    outfile = [t for op, t in redirs if op in (">", ">>", ">|") and TARGET.fullmatch(t)
               and ".git" not in re.split(r"/", t)]
    if w[0] == "cd" and not ndocs:
        return NEUTRAL
    if w[0] == "git" and len(w) > 1 and w[1] in GITFLAGS and not ndocs and not redirs and not quoted:
        return NEUTRAL if plain_git(w) else None
    if w[0] == "gh":   # --editor (-e, also in a cluster -eb) would run $GH_EDITOR on the body
        return quoted if gh_shape(w, ndocs) else None
    if w[:2] == ["git", "commit"]:   # never -e, -c, --fixup=reword: or a prefix of them (an editor)
        return quoted if commit_shape(w, ndocs) else None
    if w == ["cat"]:   # cat > file.md <<'X'
        return [] if ndocs == 1 and len(redirs) == 1 and outfile else None
    if w[0] == "echo" and all(not t.startswith("-") for t in w[1:]) or \
            w[0] == "printf" and len(words) > 1 and words[1][1] and not w[1].startswith("-") and \
            "%b" not in cmd[words[1][1][0][0]:words[1][1][0][1]]:   # printf '...' > file.md, no -v, no %b
        return quoted if ndocs == 0 and len(redirs) == 1 and outfile else None
    if w[0] in ("grep", "egrep", "fgrep", "rg") and ndocs == 0 and not redirs and \
            all(t in ("-e", "--regexp") or re.fullmatch(r"-[inrRlcvwEFHhoqsxI]+", t)
                for t in w[1:] if t.startswith("-")):   # listed flags only (never rg --pre or -z)
        pats, k, first = [], 1, True
        while k < len(words):
            t, ps = words[k]
            if t in ("-e", "--regexp") and k + 1 < len(words):
                pats += words[k + 1][1]; k += 2; continue
            if first and not t.startswith("-"):
                pats += ps; first = False
            k += 1
        return pats
    return None

spans = []   # prose spans to blank, used only if every command is a listed shape or neutral

def command(i, docs):  # one simple command from i: returns the index of what ends it
    words, redirs, mine = [], [], []
    while i < n:
        c = cmd[i]
        if c in " \t":
            i += 1; continue
        if cmd.startswith("<<<", i) or c in "()" or (not words and not redirs and c in "{}" and
                                                     (i + 1 >= n or cmd[i + 1] in " \t\n;")):
            raise Stop   # a here-string, a subshell or group: not read
        if cmd.startswith("<<", i):
            d = DOC.match(cmd, i)
            if not d:
                raise Stop   # an unquoted delimiter: the body expands $(...)
            if d.end() < n and cmd[d.end()] not in " \t;&|<>\n":
                raise Stop   # <<'X'1, <<'X'-q, <<'X''y': the shell's delimiter is longer
            mine.append((d.group(2) or d.group(3) or d.group(4), d.group(1) == "-")); i = d.end(); continue
        r = REDIR.match(cmd, i)
        if r:
            j, _, t = word(r.end())
            if j == r.end():
                raise Stop   # >(...) or no target
            redirs.append((r.group(1), t)); i = j; continue
        if c in "\n;&|#":
            break
        j, parts, t = word(i)
        if j == i:
            raise Stop
        words.append((t, parts)); i = j
    if i < n and cmd[i] == "|" and not cmd.startswith("||", i):
        raise Stop   # piped into another command
    p = prose(words, redirs, len(mine))
    if p is None:
        raise Stop   # another command could run what a listed shape wrote: the whole input is code
    if p is not NEUTRAL:
        spans.extend(p)
    docs += [(w, tabs, p is not NEUTRAL) for w, tabs in mine]
    return i

def read():
    if "\r" in cmd:
        raise Stop   # the shell keeps an \r in a word and a delimiter line: X\r is not X
    i, docs = 0, []   # docs: heredocs of this line, read after its newline: (word, tabs, prose)
    while i < n:
        c = cmd[i]
        if c in " \t;&|":
            i += 1; continue
        if c == "\n":
            i += 1
            for w, tabs, isprose in docs:
                b, e = doc_end(i, w, tabs)
                if isprose:
                    spans.append((i, b))
                i = e
            docs = []
            continue
        if c == "#":   # a comment is code, to the end of the line
            e = cmd.find("\n", i)
            i = n if e < 0 else e
            continue
        i = command(i, docs)
    if docs:
        raise Stop   # a heredoc on the last line without its body

b53 = body53()   # checked on the raw input, before any reading: denied whatever else it holds
if b53:
    out(b53, "")
try:
    read()
    for a, b in spans:   # read to the end, every command known: the listed prose is blanked
        blank(a, b)
except Stop:
    pass   # the whole input is code
code = "".join(code).replace("\\\r\n", "   ").replace("\\\n", "  ")   # a line continuation, as main
# The override counts for the gh call it stands in front of, not for another command in the line.
# Only the 400 characters before each call are searched: the whole prefix per call was quadratic.
skip = re.compile(r"(?<![^\s;&|(])SKIP_PR_REVIEW=1\s+(?:\w+=\S*\s+)*$")
# gh (bare or by path), flags (-R o/r, --repo=o/r), `pr`, flags again, then `create` or its alias `new`.
# A redirect may stand between them, also glued to the word before (gh>/dev/null pr create). Its
# target is one shell word (quotes, ${...}, (...) and `...` in it may hold blanks) and ends at ; & |;
# after a bare operator (2> f, >& f, zsh's >! f) it is the next word. Where a text reads two ways,
# both are followed, and every gh that reaches a create counts: none can hide a later one.
GH = re.compile(r"(?<![\w./~-])(?:[\w.~-]*/)*gh(?:\.exe)?")
PART = (r"(?:\$'(?:[^'\\]|\\.)*'|\"(?:[^\"\\]|\\.)*\"|'[^']*'|`[^`]*`|\$\{[^{}]*\}"
        r"|\((?:[^()]|\([^()]*\))*\)|\\.|[^\s\"'`()\\<>;&|])+")
VALUE, REDIRECT = re.compile(r"\s+" + PART), re.compile(r"(?:\s+(?:\d+|\{\w+\})?)?&?[<>]+[&|]?!?(?:" + PART + r")?")
FLAGS = [re.compile(x) for x in (
    r"\s+(?:-R|--repo)(?:=|\s+)\S+", r"\s+-(?!R\b|-repo\b)[\w-]+(?:=\S+)?",   # its value to the next blank
    r"\s+(?:-R|--repo)(?:=|\s+)[^\s<>&]+", r"\s+-(?!R\b|-repo\b)[\w-]+=[^\s<>&]+",   # or to a redirect
    r"\s+-R" + PART, r"\s+-R[^\s<>&]+")]   # -Ro/r: the value glued to the shorthand
REPO = re.compile(r"\s+(?:-R|--repo)(?=[\s<>&])")   # its value may come after a redirect
BARE = re.compile(r"[<>][&|]?!?$")
PR, CREATE = re.compile(r"\s+pr"), re.compile(r"\s+(?:create|new)(?![\w-])")
class Call:
    def __init__(self, a, b):
        self.a, self.b = a, b
    def start(self):
        return self.a
    def end(self):
        return self.b
def walk(s, head, words, flags, wait, again):
    # yields (head match, match of the last word) for each head whose flags and redirects lead
    # through words. A position is walked once per state, so long chains stay linear; with again,
    # the next head walks anew after one that got through
    seen, walked = set(), 0
    for g in head.finditer(s):
        hit = False
        todo = [(g.end(), 0, False)]   # (position, words read, a flag waits for its value)
        while todo:
            at = i, k, value = todo.pop()
            if at in seen:
                continue
            seen.add(at)
            walked += 1
            if walked > 200000:   # calls the override drops do not count below: bound the work too
                out("toolong", "")
            m = None if value else words[k].match(s, i)
            if m and k == len(words) - 1:
                hit = True
                yield g, m
                continue   # another reading may reach another create, with another --head
            if m:
                todo.append((m.end(), k + 1, False))
            steps = [(REDIRECT, value)]
            if value:
                steps.append((VALUE, False))
            else:
                steps += [(f, False) for f in flags] + [(wait, True)]
            if BARE.search(s, max(0, i - 3), i):
                steps.append((VALUE, value))   # the target of a bare operator
            todo += [(x.end(), k, v) for x, v in ((t.match(s, i), v) for t, v in steps) if x]
        if hit and again:
            seen.clear()
def ghcalls(s):
    found = []
    for g, m in walk(s, GH, (PR, CREATE), FLAGS, REPO, True):
        if not skip.search(s, max(0, g.start() - 400), g.start()):
            found.append(Call(g.start(), m.end()))
        if len(found) > 16:
            break   # denied as manycalls below
    return found
calls = ghcalls(code)
if not calls:
    out("none", "")
# A commit, pull or branch switch before gh: the hook runs first and would judge the old HEAD.
# Redirects may stand between git, its flags and the verb, as for gh above.
GIT = re.compile(r"(?<![\w./~-])(?:[\w.~-]*/)*git(?:\.exe)?")
GITFLAG = r"\s+-(?![Cc]\s|-(?:git-dir|work-tree|namespace)\s)[\w-]+"
GFLAGS = [re.compile(x) for x in (
    r"\s+-[Cc]\s+\S+", r"\s+--(?:git-dir|work-tree|namespace)\s+(?!-)\S+", GITFLAG + r"(?:=\S+)?", GITFLAG + r"=[^\s<>&]+")]
GWAIT = re.compile(r"\s+(?:-[Cc]|--(?:git-dir|work-tree|namespace))(?=[\s<>&])")
VERB = re.compile(r"\s+(commit|merge|rebase|pull|cherry-pick|revert|reset|checkout|switch|am)(?![\w-])")
# `checkout -b x` / `switch -c x` without a start point make a branch at the same commit: no move.
newbranch = re.compile(r"(?:\s+-[qf]|\s+--quiet|\s+--track|\s+--no-track)*\s+(?:-[bB]|-[cC])\s+[\w./-]+"
                       r"(?:\s+-[qf]|\s+--quiet|\s+\d*[<>]&?\S*)*\s*(?:$|[;&|\n)]|#)")   # read on cmd: a comment is x in code
for _, mv in walk(code[:calls[-1].start()], GIT, (VERB,), GFLAGS, GWAIT, False):
    if mv.group(1) in ("checkout", "switch") and newbranch.match(cmd, mv.end()):
        continue
    out("moved", "body" if hint else "", mv.group(1))
BODYDOC = re.compile(r"\"\$\(cat[ \t]+<<(-?)[ \t]*" + NAME + r"[ \t]*\n")
def unbody(s):  # each "$(cat <<'X' ... X )" span blanked to x (same length): its text is no flag
    out, i = list(s), 0
    while True:
        b = BODYDOC.search(s, i)
        if not b:
            return "".join(out)
        w = b.group(2) or b.group(3) or b.group(4)
        z = re.compile(r"(?m)^" + (r"\t*" if b.group(1) else "") + re.escape(w) + r"$").search(s, b.end())
        if not z:
            return "".join(out)
        t = BODYEND.match(s, z.end())
        e = t.end() if t else z.end()
        out[b.start():e] = "x" * (e - b.start()); i = e
CD = re.compile(r"(?:^|[;&|(])[ \t]*cd[ \t]+", re.M)   # a line start counts
CDARG = re.compile(r"\"[^\"]+\"|'[^']+'|[^\s;&|)]+")
# a quote, what may end a command, or a whole redirect operator: the & in 2>&1 or &>f ends nothing
# (an escaped \> is text, the & after it is real). A >(...) is jumped like a quote: its text is no flag
STOP = re.compile(r"\\[\\<>;&|()]|[<>]\((?:[^()]|\([^()]*\))*\)|&>+[&|]?|[<>]+(?:&\|?|\|)?|[\"';&|)\n#]")
import bisect
def reading(text):  # one linear pass over text: its cd targets and where each "..." closes
    cds = []
    for c in CD.finditer(text):
        v = CDARG.match(cmd, c.end())
        if v:
            d = v.group().strip("\"'")
            cds.append((c.start(), os.path.expanduser(d.replace("$HOME", os.path.expanduser("~")))))
    # dq[k]: the closing " of a "..." whose text starts at pos[k] or later (-1: never closes), as
    # "(?:[^"\\]|\\.)*" reads it; filled right to left, so an unclosed " costs no rescan.
    pos = [m.start() for m in re.finditer(r"[\"\\]", text)]
    dq = [-1] * len(pos)
    for k in range(len(pos) - 1, -1, -1):
        j = pos[k]
        if text[j] == '"':
            dq[k] = j
        elif j + 1 < len(text) and text[j + 1] != "\n":   # \. : . is no newline
            n = bisect.bisect_left(pos, j + 2, k + 1)
            dq[k] = dq[n] if n < len(pos) else -1
    return text, cds, pos, dq, text.rfind("'")
steps = [0]
def target(r, m):  # (checkout, --head branches, $( in the arguments) of the call m in a reading r
    text, cds, pos, dq, lastsq = r
    d = ""
    for at, v in cds:   # the last cd before the call
        if at >= m.start():
            break
        d = v
    # --head is looked for outside quoted text (a "-H" in the --body is prose) and in this command
    # only: up to the first ; & | ) newline or comment outside quotes. Every step jumps a quote or
    # stops; all calls together get a fixed number of steps.
    spans, i, end = [], m.end(), len(text)
    while True:
        steps[0] += 1
        if steps[0] > 100000:
            out("toolong", "")
        t = STOP.search(text, i)
        if not t:
            break
        k = t.start(); ch = text[k]
        if len(t.group()) > 1 or ch in "<>":
            if t.group()[-1] == ")":
                spans.append((k, t.end()))
            i = t.end(); continue
        if ch == '"':
            n = bisect.bisect_left(pos, k + 1)
            c = dq[n] if n < len(pos) else -1
            if c >= 0:
                spans.append((k, c + 1)); i = c + 1; continue
        elif ch == "'":
            if k < lastsq:
                c = text.find("'", k + 1)
                spans.append((k, c + 1)); i = c + 1; continue
        elif ch != "#" or k == 0 or text[k - 1].isspace():
            end = k; break
        i = k + 1
    parts, at = [], m.end()
    for a, b in spans:
        parts += [text[at:a], "x" * (b - a)]; at = b
    bare = "".join(parts) + text[at:end]
    post = cmd[m.end():end]
    heads = []   # every one is judged: gh takes the last, but a -H may be the value of another flag
    # -H takes a glued value too (-Hfix/x), as pflag reads a shorthand flag, and follows the
    # on/off flags -d -e -f -w in one cluster
    for h in re.finditer(r"(?:^|\s)(?:--head(?:=|\s+|(?=[<>&]))|-[defw]*H(?:=|\s*))", bare):   # -fH x: run together
        # the value ends at a redirect. Any other form (--head >f x, x'>y') does not resolve: denied
        v = re.match(r"(?:\"[^\"]+\"|'[^']+'|[^\s<>&\"'\\]+)(?=[\s<>&]|$)|\S+", post[h.end():])
        head = v.group().strip("\"'").split(":")[-1] if v else ""
        if head not in heads:
            heads.append(head)
        if len(heads) > 16:
            out("toolong", "")
    a = text[m.end():end]   # $'...' too: there \' does not end the string, the walk would stop early
    return d, heads or [""], "$(" in a or "`" in a or "$'" in a
# Every call is judged, each read twice: as is, and with "$(cat <<'X'" bodies blanked. A body read
# as code may hold a quoted "gh pr create --head x" or "curl -H x"; either reading can be the one
# the shell runs, so both must name a reviewed commit. No text picks one call or one reading.
# Other command substitution in the arguments (--title "$(printf '"')" --head x) can hide a flag
# from both readings: denied.
if len(calls) > 16:
    out("manycalls", "")   # a fixed count keeps the per-call work small
readings = (reading(code), reading(unbody(code)))
checks = []
for m in calls:
    for second, r in enumerate(readings):
        c = target(r, m)
        if second and c[2]:
            out("subst", "")
        checks += [(c[0], h) for h in c[1] if (c[0], h) not in checks]
out("gate", "body" if hint else "", *[f for c in checks for f in c])
PY
f=()
while IFS= read -r -d '' x; do f+=("$x"); done < <(printf '%s' "$input" | "$py" -c "$parse" 2>/dev/null)
verdict=${f[0]:-}; hint=${f[1]:-}
case "$verdict" in
  none) exit 0 ;;
  gate|moved|body53|toomany|manycalls|toolong|subst) ;;
  *) printf '%s\n' "$nopy"; exit 0 ;;   # Python is there but did not run (a Store stub): fail closed
esac

deny() {
  "$py" -c 'import json,sys; print(json.dumps({"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"deny","permissionDecisionReason":sys.argv[1]}}))' "$1"
  exit 0
}

# a "$(cat <<'X'" body with ( ) ' " ` \ or # is read as code, so its text may be what was judged
body=""
[ "$hint" = body ] && body=" A \"\$(cat <<'EOF'\" body with parens, quotes, a backtick, a backslash or # is read as code here: pass such text with git commit -F - <<'EOF', gh --body-file - <<'EOF' or a .md file."
[ "$verdict" = body53 ] &&
  deny "PR gate: a line in a heredoc body starts with its delimiter and goes on (like X) or Xtext); in \"\$(cat <<'X'\" bash 5.3 ends the body there and runs the rest of that line as a command. Write the text to a .md file in one command and pass it with --body-file or git commit -F in the next, or change that line."
[ "$verdict" = toomany ] &&
  deny "PR gate: more than 8 different heredoc delimiters in one command; the gate does not read that many. Split the command, or write the text to .md files and pass them with --body-file or git commit -F."
[ "$verdict" = manycalls ] &&
  deny "PR gate: more than 16 gh pr create calls or mentions in one command; the gate does not judge that many. Run gh pr create as its own command, and pass text that names it with --body-file or a .md file."
[ "$verdict" = toolong ] &&
  deny "PR gate: the arguments of gh pr create are too long or hold too many quotes to judge. Run gh pr create as its own command, and pass long text with --body-file or a .md file."
[ "$verdict" = subst ] &&
  deny "PR gate: gh pr create has a \$(...), backtick or \$'...' in its arguments (other than a \"\$(cat <<'EOF' ... EOF)\" body), which can hide which branch it opens. Pass the text literally, with --body-file or a .md file."
[ "$verdict" = moved ] &&
  deny "PR gate: git ${f[2]} runs before gh pr create in the same command, so the commit that becomes the PR is not the one checked here. Commit first, review that commit, then run gh pr create as its own command.$body Override only if the user says so: put SKIP_PR_REVIEW=1 directly in front of gh."
# every check must name a reviewed commit: each gh pr create call, each reading of its text
i=2
while [ "$i" -lt "${#f[@]}" ]; do
  dir=${f[$i]:-.}; branch=${f[$((i + 1))]:-}; i=$((i + 2))
  [ -d "$dir" ] || deny "PR gate: cannot find the checkout '$dir' named by cd in the command. Run gh pr create from the worktree of the branch."
  sha=$(git -C "$dir" rev-parse --verify -q "${branch:-HEAD}^{commit}" 2>/dev/null) ||
    deny "PR gate: cannot resolve '${branch:-HEAD}' in $dir. Push the branch from its worktree and run gh pr create there.$body"
  common=$(git -C "$dir" rev-parse --path-format=absolute --git-common-dir 2>/dev/null)
  # the report beside the marker: a marker alone was not written by pr_review.sh finish
  [ -n "$common" ] && [ -f "$common/pr-reviews/$sha" ] && [ -f "$common/pr-reviews/reports/$sha.md" ] && continue
  deny "No pr-reviewer run for ${branch:-HEAD} (${sha:0:8}) in $dir. Run the pr-reviewer agent on that checkout first; it records the review.$body Override only if the user says so: put SKIP_PR_REVIEW=1 directly in front of gh."
done
exit 0
