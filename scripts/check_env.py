#!/usr/bin/env python3
# skills@733d6e6 (managed by skills/sync.sh, edit it there)
"""Env guard: no secret in a value a client can read, no secret left in a file a script wrote.

The rules are git-workflow, references/env-files.md. Values are never printed: a finding names
the file, the line, the variable and the kind of secret.

Usage: python3 scripts/check_env.py --tree [--process-env]
       python3 scripts/check_env.py [--process-env] [--no-files] [--scripts-root DIR]
       python3 scripts/check_env.py --names NAME[,NAME...] (--in FILE | --process-env)
       --tree runs from the folder that holds scripts/ (the hook and CI); the other forms run from
       the app root (the folder with package.json or pubspec.yaml).
  --names        only check that these names are set (not empty, as dotenv reads it) in FILE, or
                 in the environment with --process-env: the check after the owner filled in
                 values. Prints set / missing / empty per name, never a value; a missing name
                 with a second spelling in the file says so (MAIL_TOKEN asked, MAIL_TOKEN_SECRET set).
  --process-env  also check this process's environment: the build step runs it this way, so a
                 secret set in the host for a client variable stops the build before it is inlined
  --no-files     skip rules 2 and 3 (the build image has no local files to scan)
  --scripts-root rule 3 also reads DIR/scripts (DIR: the folder that holds scripts/, such as ..),
                 which lies outside an app folder below it; the older CI form of such an app
                 (cd frontend && python3 ../scripts/check_env.py --scripts-root ..), still valid,
                 but it reads no other root file: --tree does
  --tree         what the pre-commit hook and CI run, from the folder that holds scripts/: every app
                 folder below it (a package.json or pubspec.yaml at any depth, tracked or not
                 ignored, never in scripts/ or a DEP_DIRS folder) gets all rules, each under "Env guard in <folder>/:",
                 and the files outside them (root seed output and scripts, a tooling-only root
                 manifest's folder) get them in the run of ./; each file is read once. Only a
                 folder with a finding is headed; a clean run prints "check_env: ok (N folders)".
                 Exit 2 when this folder has no manifest and no app folder lies below, or a
                 listing fails. An app folder deleted from disk is skipped. Takes --process-env
                 (CI of a web app), whose findings come once, in the run of ./; nothing else.

Rules:
  1. A client value holds no secret. Client values: every NEXT_PUBLIC_, VITE_, EXPO_PUBLIC_ and
     PUBLIC_ variable in the app's env files (and, with --process-env, the environment), and every
     variable of an env file a mobile app bundles as an asset (listed under pubspec.yaml assets,
     at any path or inside a listed folder).
  2. No git-ignored file outside the env files holds a secret: a seed or token script writes a
     created credential to an env file, the host or an owner-only file outside the repo (no
     *.seed-output, log or JSON dump). Key files are left alone where they are meant to sit: *.p8, *.p12, *.pem,
     *.key, *.jks, *.keystore, key.properties, service-account JSON, anything under secrets/ or
     credentials/.
  3. A script prints no credential in full. In files under scripts/ and files named *seed*,
     *provision* or *bootstrap* (.sh, .bash, .py, .js, .mjs, .cjs, .ts, .mts, .cts, .dart, tracked
     or not ignored), an echo / printf, an unquoted `cat <<EOF` body, print( / debugPrint( /
     stdout.write, console.log( (info, warn, error, debug) or process.stdout.write( fails when it
     prints the value of a variable whose name has a part ending in key, token, secret or password
     (API_KEY, accessToken, apikey; not tokenizer, KEY_ID, keyPath, ANON_KEY, cacheKey). Allowed:
     a prefix of up to 16 or a suffix of up to 8 characters (${KEY:0:12}, ${KEY: -4}, key[:12],
     {key:.12}, .slice(0, 12), .substring(0, 12), .slice(-4)), the length (${#KEY}, len(key),
     key.length), the name inside a string, an attribute that is not the value (key.id,
     key.prefix, entry.key), output piped to a command that keeps it or redirected to a file
     (| cat, | base64, | jq, | tee and /dev/fd/1 or 2 still print), print(.., file=f), a loop or
     read variable inside its own block, a name only ever assigned a string literal, and a line
     that carries `allow-credential-print: <reason>`. Names only: an alias, a logger or a whole
     object holding the key is not seen.
Secret shapes: sk_ / rk_ (payment secret and restricted keys), sk- (AI provider keys), whsec_ (webhook secrets),
sb_secret_, a JWT whose role is service_role, a PEM private key.

Exit 0: clean (--names: every name set). Exit 1: findings. Exit 2: not an app root, or git is missing.
"""

import base64
import json
import os
import re
import stat
import subprocess
import sys

CLIENT_PREFIX = re.compile(r"^(NEXT_PUBLIC_|VITE_|EXPO_PUBLIC_|PUBLIC_)")
KEY_LINE = re.compile(r"^\s*(?:export\s+)?([A-Za-z_][A-Za-z0-9_]*)\s*=\s*(.*?)\s*$")
B = r"(?<![A-Za-z0-9_-])"   # a shape starts a token: my_sk_settings, sk-learn-x are words
SHAPES = [
    ("a secret API key (sk_)", re.compile(B + r"sk_(live|test)_[A-Za-z0-9]{10,}|" + B + r"sk_[A-Za-z0-9]{20,}")),
    ("an AI provider key (sk-)", re.compile(B + r"sk-(ant-|proj-)?(?=[A-Za-z0-9_-]*[0-9])[A-Za-z0-9_-]{20,}")),
    ("a restricted API key (rk_)", re.compile(B + r"rk_(live|test)_[A-Za-z0-9]{10,}")),
    ("a webhook secret (whsec_)", re.compile(B + r"whsec_[A-Za-z0-9+/=]{16,}")),
    ("a Supabase secret key (sb_secret_)", re.compile(B + r"sb_secret_[A-Za-z0-9_-]{8,}")),
    ("a private key (PEM)", re.compile(r"-----BEGIN [A-Z ]*PRIVATE KEY-----")),
]
JWT = re.compile(r"eyJ[A-Za-z0-9_-]{8,}\.(eyJ[A-Za-z0-9_-]{8,})\.[A-Za-z0-9_-]{8,}")
SKIP_DIRS = {"node_modules", ".git", ".next", ".open-next", ".wrangler", ".dart_tool", "build", "dist",
             "out", "coverage", "Pods", ".gradle", ".turbo", ".vercel", ".claude", ".venv", "venv", "vendor"}
# Where keys are meant to sit (the gitignore template's signing, service-account and secrets
# rows): rule 2 leaves them alone, they are key files by design.
KEY_DIRS = {"secrets", "credentials"}
KEY_FILE = re.compile(r"(\.(p8|p12|pem|key|jks|keystore|mobileprovision)$|^key\.properties$|"
                      r"service-?account.*\.json$|-service-account\.json$)", re.I)
MAX_BYTES = 1_000_000
# git's own variables point a command at another work tree: a hook in a linked worktree gets
# GIT_DIR, and git ls-files from an app subfolder would then list nothing
GIT_ENV = {k: v for k, v in os.environ.items() if k not in ("GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_PREFIX")}
# The caller's pathspec settings would change what "*/package.json" matches.
LIST_ENV = {k: v for k, v in GIT_ENV.items() if not (k.startswith("GIT_") and k.endswith("_PATHSPECS"))}
MANIFESTS = ("package.json", "pubspec.yaml")
# Third-party packages and session worktrees (another checkout): never an app folder of this one.
DEP_DIRS = {"node_modules", ".venv", "venv", "vendor", ".claude"}


def secret_kind(value):
    for kind, rx in SHAPES:
        if rx.search(value):
            return kind
    for m in JWT.finditer(value):
        part = m.group(1) + "=" * (-len(m.group(1)) % 4)
        try:
            claims = json.loads(base64.urlsafe_b64decode(part))
        except (ValueError, json.JSONDecodeError):
            continue
        if isinstance(claims, dict) and claims.get("role") == "service_role":
            return "a service_role JWT"
    return None


# The env files the standard keeps local: .env, .env.*, .dev.vars, .dev.vars.*, a direnv .envrc and
# *.env (prod.env), not the templates. The same set as env_names and env_templates in
# check_secrets.sh (a test compares them) and the gitignore rows.
ENV_NAMES = re.compile(r'(^|/)\.env($|\.)|(^|/)\.dev\.vars($|\.)|(^|/)\.envrc$|\.env$', re.I)
ENV_TEMPLATES = re.compile(r'\.(example|template|sample)$|\.example\.|(^|/)(example|sample|template)[^/]*\.env$')


def env_file(name):
    """An env file the standard keeps local (see ENV_NAMES), not a template."""
    return bool(ENV_NAMES.search(name)) and not ENV_TEMPLATES.search(name)


def read_lines(path):
    try:
        with open(path, encoding="utf-8", errors="replace") as f:
            return f.read().splitlines()
    except OSError:
        return []


def bundled_env_files(base="."):
    """Env files a mobile app ships as assets: a pubspec.yaml list entry naming one at any path
    (`- assets/.env`, `- path: .env.dev`), or one inside a listed folder (`- assets/`). Flutter
    bundles a folder's files, dotfiles too, but not its subfolders. Paths from base."""
    found = set()
    for line in read_lines(os.path.join(base, "pubspec.yaml")):
        m = re.match(r"^\s*-\s*(?:path:\s*)?['\"]?([^'\"\s#]+)", line)
        if not m:
            continue
        entry = m.group(1)
        if entry.endswith("/"):
            try:
                names = os.listdir(os.path.join(base, entry))
            except OSError:
                continue
            found.update(f for f in (os.path.join(entry, n) for n in names if env_file(n))
                         if os.path.isfile(os.path.join(base, f)))
        elif env_file(os.path.basename(entry)):
            found.add(entry)
    return {os.path.normpath(p).replace(os.sep, "/") for p in found}


ENV_NAME = re.compile(r"^[A-Z][A-Z0-9_]*$")


def close(asked, have):
    """Names in the file that extend or shorten the asked one at a `_` (MAIL_TOKEN_SECRET for
    MAIL_TOKEN, and the other way round): a second spelling, not a sibling like MAIL_FROM."""
    return sorted(h for h in have if h != asked and ENV_NAME.match(h)
                  and (h.startswith(asked + "_") or asked.startswith(h + "_")))


def dotenv_values(path):
    """NAME -> value as dotenv reads it: export, quotes, an inline # comment after an unquoted
    value, a quoted value over several lines (its inner lines are not names)."""
    values, lines, i = {}, read_lines(path), 0
    while i < len(lines):
        m = KEY_LINE.match(lines[i])
        i += 1
        if not m:
            continue
        raw = m.group(2)
        if raw[:1] in ("'", '"'):
            q, body, j = raw[0], raw[1:], i
            while q not in body and j < len(lines):   # a value that goes on to later lines
                body += "\n" + lines[j]
                j += 1
            if q in body:
                value, i = body.split(q, 1)[0], j
            else:                                     # never closed: dotenv keeps the one line
                value = raw[1:]
        else:
            value = re.split(r"(?:^|\s)#", raw, maxsplit=1)[0]
        values[m.group(1)] = value.strip()
    return values


def check_names(names, source, from_env):
    if from_env:
        values, where = dict(os.environ), "the environment"
    else:
        if not os.path.isfile(source):
            print(f"check_env: {source} not found", file=sys.stderr)
            return 2
        values, where = dotenv_values(source), source
    bad = 0
    for name in names:
        if values.get(name, "").strip():
            print(f"  set      {name}")
            continue
        bad += 1
        state = "empty   " if name in values else "missing "
        near = [] if from_env else close(name, values)
        if len(near) == 1:
            hint = f" ({where} has {near[0]}: rename it to {name})"
        elif near:
            hint = f" ({where} has {', '.join(near)}: did you mean one of them?)"
        else:
            hint = ""
        print(f"  {state} {name} in {where}{hint}")
    print(f"check_env: {len(names) - bad} of {len(names)} names set in {where} (values not shown)")
    return 1 if bad else 0


# Rule 3: a script prints no credential in full (env-files.md, *Scripts that create a credential*).
SCRIPT_LANG = {".sh": "sh", ".bash": "sh", ".py": "py", ".js": "js", ".mjs": "js", ".cjs": "js",
               ".ts": "js", ".mts": "js", ".cts": "js", ".dart": "dart"}
SCRIPT_NAME = re.compile(r"seed|provision|bootstrap", re.I)
ALLOW_PRINT = "allow-credential-print"
ALLOW_RE = re.compile(r"allow-credential-print:\s*\S")   # the reason is required
PRINT_CALL = {
    "sh": re.compile(r"(?:^|(?<=[\s;&|({!]))(echo|printf)(?=\s|$)"),
    "py": re.compile(r"(?<![\w.])print\s*\("),
    "js": re.compile(r"\bconsole\.(?:log|info|warn|error|debug)\s*\(|\bprocess\.std(?:out|err)\.write\s*\("),
    "dart": re.compile(r"(?<![\w.])(?:print|debugPrint)\s*\(|\bstd(?:out|err)\.write(?:ln)?\s*\("),
}
CRED_PART = re.compile(r"(key|token|secret|password|passwd)$")   # not tokens: a count, keys: names
# A name with one of these parts names something about a credential, not the credential (KEY_ID,
# keyPath, hasToken) or a value meant for clients (ANON_KEY, publishableKey).
META_PART = {"id", "ids", "name", "names", "path", "paths", "file", "files", "dir", "url", "uri", "endpoint",
             "host", "count", "len", "length", "size", "prefix", "suffix", "hint", "type", "kind", "hash",
             "fingerprint", "ttl", "exp", "expiry", "expires", "expiration", "env", "var", "vars", "field",
             "fields", "column", "table", "label", "header", "scope", "scopes", "public", "publishable", "anon",
             "masked", "redacted", "preview", "short", "last4", "has", "is", "missing", "set", "valid",
             "version", "index", "idx", "status", "created", "updated", "store", "chain", "total", "max",
             "min", "limit", "usage"}
# These make a name no credential only right before the credential part: cacheKey, csrfToken and
# nextPageToken are none, STORAGE_SECRET_KEY, fcmServerKey and pageAccessToken are.
META_BEFORE = {"cache", "sort", "storage", "object", "primary", "foreign", "idempotency", "page", "csrf", "fcm",
               "push", "device", "translation", "lookup"}
# What may follow a credential name and is not its value
SAFE_NEXT = {"length", "len", "startsWith", "endsWith", "startswith", "endswith", "keys", "address",
             "isEmpty", "isNotEmpty"}
SLICE_CALL = {"slice", "substring", "substr"}   # safe only with short_slice bounds
ENTRY_VARS = {"entry", "entries", "e", "kv", "pair"}   # entry.key is a map key, not a credential
# Commands that print what is piped into them, unless they write to a file
PRINT_FILTER = re.compile(r"\|\s*(tee|cat|base64|jq|sed|tr|xargs)\b")
STD_TARGET = re.compile(r"[\"']?/dev/(stdout|stderr|tty|fd/[12])\b")
PASS_THROUGH = {"String", "str", "repr", "stringify", "dumps", "jsonEncode", "toString", "format"}
TOKEN = re.compile(r"[A-Za-z_$][\w$]*|\?\.|!\.|\d+|\S")
SH_VAR = re.compile(r"\$\{(#?)([A-Za-z_]\w*)([^}]*)\}|\$([A-Za-z_]\w*)")


def name_parts(name):
    return [p.lower() for p in re.findall(r"[A-Z]+(?![a-z])|[A-Z]?[a-z]+|\d+", name)]


def cred_name(name):
    parts = name_parts(name)
    cred = [i for i, p in enumerate(parts) if CRED_PART.search(p)]
    return (bool(cred) and not any(p in META_PART for p in parts) and "i18n" not in name.lower()
            and not (cred[-1] > 0 and parts[cred[-1] - 1] in META_BEFORE))


def short_slice(start, length):
    """A prefix of at most 16 characters (start 0) or a suffix of at most 8 (negative start)."""
    try:
        a = int(start) if start not in (None, "") else 0
        b = int(length) if length not in (None, "") else None
    except ValueError:
        return False
    if a < 0:
        return a >= -8 and (b is None or b >= 0)
    return a == 0 and b is not None and 0 < b <= 16


def code_text(s, i, lang, close):
    """The code in s from i up to the `close` that ends it: string literals left out (their
    interpolations kept), comments left out. Returns (code, index after close, or -1 if unclosed)."""
    out, depth, n = [], 0, len(s)
    while i < n:
        c = s[i]
        if c in "'\"" or (c == "`" and lang == "js"):
            word = re.search(r"(?<![\w$])([A-Za-z]{1,2})$", s[:i])   # f"..", rb"..", r'..'
            pre = word.group(1).lower() if word else ""
            pre = pre if set(pre) <= set({"py": "rbuf", "dart": "r"}.get(lang, "")) else ""
            raw = "r" in pre
            q = c * 3 if s.startswith(c * 3, i) and lang in ("py", "dart") else c
            interp = (lang == "py" and "f" in pre) or (lang == "js" and c == "`") or (lang == "dart" and not raw)
            j = i + len(q)
            while j < n and not s.startswith(q, j):
                if s[j] == "\\" and not raw:
                    j += 2
                elif interp and lang == "py" and s[j] == "{":
                    if s.startswith("{{", j):
                        j += 2
                        continue
                    code, j = code_text(s, j + 1, lang, "}")
                    out.append(" " + code + " ")
                    j = n if j < 0 else j
                elif interp and s.startswith("${", j):
                    code, j = code_text(s, j + 2, lang, "}")
                    out.append(" " + code + " ")
                    j = n if j < 0 else j
                elif interp and lang == "dart" and re.match(r"\$[A-Za-z_]", s[j:j + 2]):
                    m = re.match(r"\$([A-Za-z_]\w*)", s[j:])
                    out.append(" " + m.group(1) + " ")
                    j += m.end()
                else:
                    j += 1
            out.append(" ")
            i = j + len(q)
            continue
        if (lang == "py" and c == "#") or (lang != "py" and s.startswith("//", i)):
            i = s.find("\n", i)
            i = n if i < 0 else i
            continue
        if lang != "py" and s.startswith("/*", i):
            i = s.find("*/", i)
            i = n if i < 0 else i + 2
            continue
        if lang == "py" and close == "}" and depth == 0 and c in ":!":   # f-string conversion or format spec
            end = s.find("}", i)
            end = n if end < 0 else end
            spec = re.match(r":\.(\d+)", s[i:end])
            if spec:
                out.append(f"[:{spec.group(1)}]")   # {key:.12} prints a prefix, like key[:12]
            i = end
            continue
        if c in "([{":
            depth += 1
        elif c in ")]}":
            if depth == 0 and c == close:
                return "".join(out), i + 1
            depth -= 1
        out.append(c)
        i += 1
    return "".join(out), -1


def printed_names(code, bound=()):
    """Credential names whose whole value the printed code holds. `bound`: loop and read variables
    in scope (a name in a list, not a credential)."""
    toks, found, stack = TOKEN.findall(code), [], []
    for k, t in enumerate(toks):
        if t in ("(", "[", "{"):
            callee = toks[k - 1] if t == "(" and k and re.match(r"[A-Za-z_$]", toks[k - 1]) else ""
            stack.append(callee)
            continue
        if t in (")", "]", "}"):
            if stack:
                stack.pop()
            continue
        if not re.match(r"[A-Za-z_$]", t) or not cred_name(t):
            continue
        nxt, prev = (toks[k + 1] if k + 1 < len(toks) else ""), (toks[k - 1] if k else "")
        attr_of = toks[k - 2] if prev in (".", "?.", "!.") and k >= 2 else None
        if nxt == "(" or (nxt == ":" and prev in ("{", ",")):
            continue   # a call, an object key
        if attr_of is None and t in bound:
            continue   # for secret in NAMES: echo "missing $secret"
        if t == "key" and attr_of and (attr_of in ENTRY_VARS or attr_of in bound
                                       or re.search(rf"(?<![\w$]){re.escape(attr_of)}\s*\??\.\s*value\b", code)):
            continue   # a map entry's key (entry.key next to entry.value)
        if any(c and c not in PASS_THROUGH for c in stack):   # an argument of len(), mask(), ...
            continue
        j = k + 1
        while j < len(toks) and toks[j] == "!":
            j += 1
        if j < len(toks) and toks[j] == "[":
            d, e = 0, j
            while e < len(toks):
                d += toks[e] == "["
                d -= toks[e] == "]"
                if d == 0:
                    break
                e += 1
            sl = re.fullmatch(r"(-?\d*):(\d*)", "".join(toks[j + 1:e]))
            if sl and short_slice(sl.group(1), sl.group(2) or None):
                continue   # key[:12], key[-4:]
            j = e + 1
        if j + 1 < len(toks) and toks[j] in (".", "?.", "!."):
            attr = toks[j + 1]
            if attr in SLICE_CALL:
                e = j + 2
                if e < len(toks) and toks[e] == "(":
                    close = e
                    while close < len(toks) and toks[close] != ")":
                        close += 1
                    args = re.fullmatch(r"(-?\d+)(?:,(\d+))?", "".join(toks[e + 1:close]))
                    if args and short_slice(args.group(1), args.group(2) if args.group(1) == "0" else None):
                        continue   # .slice(0, 12), .substring(0, 8), .slice(-4)
            elif attr in SAFE_NEXT or set(name_parts(attr)) & META_PART or cred_name(attr):
                continue
        found.append(t)
    return found


def sh_output(line, start):
    """From `start` (the command's first argument): (its words with expansions, single-quoted text
    and escapes left out; True when its output reaches the terminal)."""
    seg, i, q, n, filtered = [], start, None, len(line), False
    while i < n:
        c = line[i]
        if q == "'":
            q = None if c == "'" else q
            i += 1
            continue
        if c == "\\":
            i += 2
            continue
        if q == '"':
            if c == '"':
                q = None
            elif not filtered:
                seg.append(c)
            i += 1
            continue
        if c in "'\"":
            q = c
        elif c == "#" and line[i - 1:i].isspace():
            break
        elif c == "|" and not line.startswith("||", i):
            if not PRINT_FILTER.match(line, i):
                return "".join(seg), False   # piped into a command that keeps it
            filtered = True   # | cat, | base64, | tee: printed unless written to a file further on
        elif c == ">":
            target = line[i:].lstrip(">").strip()
            if not target.startswith("&") and not STD_TARGET.match(target):
                return "".join(seg), False   # written to a file
            break
        elif c in ";&)`":
            break
        elif c == "<" and line.startswith("<<", i):
            i += 2   # a here-document operator: its delimiter is no argument
            while i < n and line[i] in "-~ \t'\"\\":
                i += 1
            while i < n and (line[i].isalnum() or line[i] in "_'\""):
                i += 1
            continue
        elif not filtered:
            seg.append(c)
        i += 1
    return "".join(seg), True


def sh_names(text):
    """Credential variables a shell text expands in full (${#KEY} and a short ${KEY:0:12} do not)."""
    found = []
    for m in SH_VAR.finditer(text):
        if m.group(1):
            continue   # ${#KEY}
        sl = re.fullmatch(r":\s*\(?\s*(-?\d+)\s*\)?(?::\s*(\d+))?", m.group(3) or "")
        if sl and short_slice(sl.group(1), sl.group(2)):
            continue   # ${KEY:0:12}, ${KEY: -4}
        name = m.group(2) or m.group(4)
        if cred_name(name):
            found.append(name)
    return found


def sh_printed_names(line, cmd, start):
    """Credential variables the echo or printf at `cmd` (its words from `start`) prints in full."""
    if re.search(r"(\$\(|`)\s*$", line[:cmd]):
        return []   # $(echo ...): captured, not printed
    words, printed = sh_output(line, start)
    return sh_names(words) if printed else []


# cat [-] [redirects] <<[-]WORD; group 1 ends at cat, from where sh_output reads the redirects
HEREDOC = re.compile(r"(?:^|(?<=[\s;&|({!]))(cat)(?:\s+-|\s*\d*>>?&?\s*[^\s<>&|;]+)*\s*"
                     r"<<(?P<dash>-?)\s*(?P<q>['\"]?)(?P<bs>\\?)(?P<word>[A-Za-z_]\w*)(?P=q)")


def bindings(lines, lang):
    """Line number -> names bound there by a for loop, a `while read` or the parameters of a
    filter/map/forEach/find/some/every/reduce callback, each valid on its own line and the lines
    indented below it."""
    pats = [r"\bfor\s*\(?\s*(?:(?:const|let|var|final|[\w<>?]+)\s+)?\[?\s*([A-Za-z_$][\w$]*)"
            r"(?:\s*,\s*([A-Za-z_$][\w$]*))?\s*\]?\s+(?:in|of)\b",
            r"\.(?:filter|map|forEach|find|some|every|reduce)\s*\(\s*(?:async\s+)?(?:\(\s*\[?\s*([A-Za-z_$][\w$]*)"
            r"(?:\s*,\s*([A-Za-z_$][\w$]*))?\s*\]?\s*\)|([A-Za-z_$][\w$]*))\s*=>"]
    scope = {}
    for i, line in enumerate(lines):
        names = set()
        for p in pats:
            for m in re.finditer(p, line):
                names.update(g for g in m.groups() if g)
        if lang == "sh":
            for m in re.finditer(r"\bwhile\b.*?\bread\s+((?:-\w+\s+(?:'[^']*'\s+|\"[^\"]*\"\s+)?)*)"
                                 r"([A-Za-z_]\w*(?:\s+[A-Za-z_]\w*)*)", line):
                names.update(m.group(2).split())
        if not names:
            continue
        indent = len(line) - len(line.lstrip())
        j = i
        while True:
            scope.setdefault(j, set()).update(names)
            j += 1
            if j >= len(lines) or (lines[j].strip() and len(lines[j]) - len(lines[j].lstrip()) <= indent):
                break
    return scope


def literal_only(name, text):
    """The name is only ever assigned a non-empty string literal (a record key, not a credential)."""
    values = re.findall(rf"(?<![\w$.]){re.escape(name)}\s*(?::\s*[\w<>?]+\s*)?=(?![=>])[ \t]*(.*)", text)
    lit = re.compile(r"""[rRbBuU]?(['"])[^'"$\\{}`]+\1\s*[;,]?\s*((#|//).*)?|[^\s$`'"();&|]+""")
    return bool(values) and all(lit.fullmatch(v.strip()) for v in values)


def credential_prints(path, text, lang):
    """Findings for one script: every print of a credential's full value."""
    findings, lines = [], text.splitlines()
    scope = bindings(lines, lang)

    def report(line_no, names, bound):
        for name in dict.fromkeys(names):
            if name in bound or literal_only(name, text):
                continue
            findings.append(f"{path}:{line_no}: prints {name} in full → write it where it is used (the app's ignored "
                            f"env file, the host's env command on stdin, an owner-only file outside the repo) "
                            f"and print a prefix; a deliberate print carries "
                            f"`{ALLOW_PRINT}: <reason>` on the line (git-workflow references/env-files.md, "
                            f"Scripts that create a credential)")

    n = 0
    while n < len(lines):
        first, line = n, lines[n]
        n += 1
        if lang == "sh":
            while line.endswith("\\") and n < len(lines):
                line, n = line[:-1] + " " + lines[n], n + 1
        stripped = line.lstrip()
        if stripped.startswith(("#", "//", "*", "/*")):
            continue
        bound = scope.get(first, set())
        doc = HEREDOC.search(line) if lang == "sh" else None
        if doc:   # cat <<EOF ... EOF prints its body; <<'EOF' and <<\EOF expand nothing
            end = n
            while end < len(lines) and (lines[end].lstrip("\t") if doc["dash"] else lines[end]) != doc["word"]:
                end += 1
            body, n = lines[n:end], end + 1
            if (doc["q"] or doc["bs"] or ALLOW_RE.search(line) or re.search(r"(\$\(|`)\s*$", line[:doc.start(1)])
                    or not sh_output(line, doc.end(1))[1]):   # quoted, allowed, captured by $( ), or to a file
                continue
            for k, b in enumerate(body):
                report(first + 2 + k, sh_names(b.replace("\\$", "")), bound)
            continue
        if not PRINT_CALL[lang].search(line):
            continue
        while lang != "sh" and n < len(lines) and n - first < 12 and any(
                code_text(line, m.end(), lang, ")")[1] < 0 for m in PRINT_CALL[lang].finditer(line)):
            line, n = line + "\n" + lines[n], n + 1   # a call that goes on to the next lines
        if ALLOW_RE.search(line):
            continue
        if lang != "sh":
            line = re.sub(r"\[\s*(['\"])([A-Za-z_]\w*)\1\s*\]", r".\2", line)   # data["token"] is data.token
        names = []
        for m in PRINT_CALL[lang].finditer(line):
            if lang == "sh":
                names += sh_printed_names(line, m.start(1), m.end())
                continue
            code, _ = code_text(line, m.end(), lang, ")")
            if lang == "py" and re.search(r"\bfile\s*=(?!=)(?!\s*sys\.std(out|err)\b)", code):
                continue   # print(key, file=f) writes the file
            names += printed_names(code, bound)
        report(first + 1, names, bound)
    return findings


def script_files(base=None, apps=frozenset()):
    """Scripts in scope for rule 3: under scripts/, or named *seed*, *provision*, *bootstrap*.
    base: only base/scripts, named by their path from here (../scripts/seed.sh). apps: --tree's
    app folders, so a SKIP_DIRS name counts only below the folder a file belongs to."""
    cmd = ["git", "ls-files", "-z", "--cached", "--others", "--exclude-standard"]
    out = os.fsdecode(subprocess.run(cmd + (["--", "scripts"] if base else []), cwd=base, capture_output=True,
                                     check=True, env=GIT_ENV).stdout)
    for p in sorted(set(filter(None, out.split("\0")))):
        parts = (p if base else inside(p, apps)[1]).split("/")   # skip dirs count below the app folder
        lang = SCRIPT_LANG.get(os.path.splitext(p)[1].lower())
        if (not lang or set(parts[:-1]) & SKIP_DIRS or p.endswith(".min.js")
                or not ("scripts" in parts[:-1] or SCRIPT_NAME.search(parts[-1]))):
            continue
        yield (os.path.normpath(os.path.join(base, p)).replace(os.sep, "/") if base else p), lang


def client_findings(base, process_env):
    """Rule 1 for the app in base: findings named from base."""
    findings = []
    bundled = bundled_env_files(base)
    local = {n for n in os.listdir(base) if env_file(n) and os.path.isfile(os.path.join(base, n))}
    # a bundled file below the root too: rule 2 skips env files
    for name in sorted(local | {p for p in bundled if os.path.isfile(os.path.join(base, p))}):
        whole_file_client = name in bundled
        for n, line in enumerate(read_lines(os.path.join(base, name)), 1):
            m = KEY_LINE.match(line)
            if not m:
                continue
            key, value = m.group(1), m.group(2).strip("'\"")
            if not (whole_file_client or CLIENT_PREFIX.match(key)):
                continue
            kind = secret_kind(value)
            if kind:
                where = "bundled into the app" if whole_file_client else "inlined into the client"
                findings.append(f"{name}:{n}: {key} holds {kind}, and {where} → move it to a server-only name "
                                f"(rotate it first if it was ever built or deployed)")
    if process_env:
        for key in sorted(os.environ):
            if CLIENT_PREFIX.match(key):
                kind = secret_kind(os.environ[key])
                if kind:
                    findings.append(f"environment: {key} holds {kind}, and the build inlines it into the client → "
                                    f"set the secret under a server-only name in the host and rotate it")
    return findings


def ignored_files(apps=frozenset()):
    """Rule 2's files: git-ignored, from here, outside SKIP_DIRS, KEY_DIRS and the env files.
    apps: --tree's app folders, so those names count only below the folder a file belongs to."""
    out = os.fsdecode(subprocess.run(["git", "ls-files", "-z", "--others", "--ignored", "--exclude-standard",
                                      "--directory"], capture_output=True, check=True, env=GIT_ENV).stdout)
    paths = set()
    for entry in filter(None, out.split("\0")):
        rel = inside(entry, apps)[1]
        if entry.endswith("/"):
            if set(rel.rstrip("/").split("/")) & (SKIP_DIRS | KEY_DIRS):
                continue
            for base, dirs, files in os.walk(entry):
                dirs[:] = [d for d in dirs if d not in SKIP_DIRS]
                paths.update(os.path.join(base, f).replace(os.sep, "/") for f in files)
        elif not set(rel.split("/")[:-1]) & SKIP_DIRS:
            paths.add(entry)
    return sorted(p for p in paths if not (env_file(os.path.basename(p)) or KEY_FILE.search(os.path.basename(p))
                                           or set(inside(p, apps)[1].split("/")[:-1]) & KEY_DIRS))


def file_finding(path, name):
    """Rule 2 for one file: the finding for its first secret, named `name`, or None."""
    try:
        if os.path.getsize(path) > MAX_BYTES:
            return None
        with open(path, "rb") as f:
            data = f.read()
    except OSError:
        return None
    if b"\0" in data[:4096]:
        return None
    for n, line in enumerate(data.decode("utf-8", "replace").splitlines(), 1):
        kind = secret_kind(line)
        if kind:
            return (f"{name}:{n}: holds {kind} in a file outside the env files → delete the file; "
                    f"a script writes a created credential to an env file, the host or an owner-only file "
                    f"outside the repo")
    return None


def print_findings(path, name, lang):
    """Rule 3 for one script, its findings named `name`."""
    try:
        if os.path.getsize(path) > MAX_BYTES:
            return []
        with open(path, "rb") as f:
            data = f.read()
    except OSError:
        return []
    if b"\0" in data[:4096]:
        return []
    return credential_prints(name, data.decode("utf-8", "replace"), lang)


def app_folders():
    """--tree: folders below here with a package.json or pubspec.yaml that is tracked or untracked
    and not ignored (a staged app outside a `git commit <path>`, a folder moved without git mv), at
    any depth; not scripts/ (the synced copies) and nothing in or below a DEP_DIRS folder. A
    build-output name does not hide an app (packages/build/ is one): skipping one fails open."""
    out = os.fsdecode(subprocess.run(["git", "ls-files", "-z", "--cached", "--others", "--exclude-standard", "--"]
                                     + [f"*/{m}" for m in MANIFESTS],
                                     stdout=subprocess.PIPE, check=True, env=LIST_ENV).stdout)
    apps = set()
    for p in filter(None, out.split("\0")):
        parts = p.split("/")
        if parts[-1] in MANIFESTS and len(parts) > 1 and parts[0] != "scripts" and not set(parts[:-1]) & DEP_DIRS:
            apps.add("/".join(parts[:-1]))
    return sorted(apps)


def missing(folder):
    """Nothing is there to read: no such folder (or a file in its place). Any other stat error
    (a parent without search permission) is no reason to skip: the run then fails on it."""
    try:
        return not stat.S_ISDIR(os.stat(folder).st_mode)
    except (FileNotFoundError, NotADirectoryError):
        return True
    except OSError:
        return False


def inside(path, apps):
    """(the app folder that holds path, or ".", and the path from that folder)."""
    f = owner(path, apps)
    return f, (path if f == "." else path[len(f) + 1:])


def owner(path, apps):
    """The deepest app folder that holds path (from here), else "."."""
    parts = path.split("/")[:-1]
    while parts:
        if "/".join(parts) in apps:
            return "/".join(parts)
        parts.pop()
    return "."


def report(findings):
    if findings:
        print(f"check_env: {len(findings)} finding(s) (values not shown)")
        for f in findings:
            print(f"  {f}")
        return 1
    print("check_env: ok")
    return 0


def tree(process_env=False):
    """--tree: the root and every app folder below, each file read once (see the usage).
    process_env: rule 1 also reads this process's environment, once, in the run of ./."""
    try:
        apps = app_folders()
    except (OSError, subprocess.CalledProcessError):
        print("check_env: the env guard could not list the app folders (git ls-files failed, its message is above)")
        return 2
    if not apps and not any(os.path.isfile(m) for m in MANIFESTS):
        print("check_env: the env guard found no app folder, so nothing was checked.\n"
              f"  {os.getcwd()} has no package.json or pubspec.yaml, and git tracks none in a folder below it.\n"
              "  Fix: commit the app's package.json or pubspec.yaml.")
        return 2
    gone = [a for a in apps if missing(a)]   # deleted or moved away: nothing to read
    for a in gone:
        print(f"check_env: skipped {a}/ (not on disk)")
    apps = [a for a in apps if a not in gone]
    folders = ["."] + apps
    found = {f: [] for f in folders}
    in_app = set(apps)
    try:
        ignored, scripts = ignored_files(in_app), list(script_files(apps=in_app))
    except (OSError, subprocess.CalledProcessError):
        print("check_env: git ls-files failed (not a git repo?)")
        return 2
    for p in ignored:
        f, name = inside(p, in_app)
        hit = file_finding(p, name)
        if hit:
            found[f].append(hit)
    for p, lang in scripts:
        f, name = inside(p, in_app)
        found[f] += print_findings(p, name, lang)
    if not apps:
        try:
            return report(client_findings(".", process_env) + found["."])
        except OSError as e:
            print(f"check_env: could not run: {e}")
            return 2
    # Several folders: only one with a finding or an error gets its heading, then one summary line.
    bad, broken = 0, 0
    for f in folders:
        heading = "Env guard in ./ (all but the app folders below):" if f == "." else f"Env guard in {f}/:"
        try:
            hits = client_findings(f, process_env and f == ".") + found[f]
        except OSError as e:
            print(f"{heading}\ncheck_env: could not run in {f}/: {e}")
            broken += 1
            continue
        if hits:
            print(heading)
            report(hits)
            bad += 1
    if not bad and not broken:
        print(f"check_env: ok ({len(folders)} folders)")
        return 0
    print(f"check_env: {len(folders)} folders checked, findings in {bad}, could not run in {broken}")
    return 2 if broken else 1


def main(argv):
    # A finding holds "→". A Windows pipe encodes with the ANSI code page (cp1252), where print
    # then raises UnicodeEncodeError: exit 1 and a traceback, no finding. UTF-8 everywhere.
    for stream in (sys.stdout, sys.stderr):
        if hasattr(stream, "reconfigure"):
            stream.reconfigure(encoding="utf-8", errors="replace")
    opts, flags, names, source, scripts_root = list(argv), set(), [], None, None
    while opts:
        a = opts.pop(0)
        if a == "--scripts-root":
            if not opts or opts[0].startswith("--") or not os.path.isdir(opts[0]):
                print("check_env: --scripts-root needs the folder that holds scripts/", file=sys.stderr)
                return 2
            scripts_root = opts.pop(0)
            flags.add(a)
        elif a in ("--names", "--in"):
            if not opts or opts[0].startswith("--"):
                print(f"check_env: {a} needs a value", file=sys.stderr)
                return 2
            v = opts.pop(0)
            if a == "--names":
                names += [n.strip() for n in v.split(",") if n.strip()]
            elif source is not None:
                print("check_env: --in is given twice", file=sys.stderr)
                return 2
            else:
                source = v
            flags.add(a)
        elif a in ("--process-env", "--no-files", "--tree"):
            flags.add(a)
        else:
            print(f"check_env: unknown option {a}", file=sys.stderr)
            return 2
    if "--tree" in flags:
        if flags - {"--tree", "--process-env"}:
            print("check_env: --tree takes only --process-env: it reads every folder's files itself (rules 2 "
                  "and 3, the root's scripts/ too), so not with --no-files, --scripts-root, --names or --in",
                  file=sys.stderr)
            return 2
        return tree("--process-env" in flags)
    if not any(os.path.isfile(m) for m in MANIFESTS):
        print("check_env: run from the app root (package.json or pubspec.yaml), or with --tree from the folder "
              "that holds scripts/ (every app folder below it, at any depth, and the files outside them)",
              file=sys.stderr)
        return 2
    if "--scripts-root" in flags and ("--names" in flags or "--no-files" in flags):
        print("check_env: --scripts-root widens rule 3, so not with --names or --no-files", file=sys.stderr)
        return 2
    if "--names" in flags:
        if not names or "--no-files" in flags or (("--in" in flags) == ("--process-env" in flags)):
            print("check_env: --names takes names, and one of --in FILE or --process-env", file=sys.stderr)
            return 2
        return check_names(names, source, "--process-env" in flags)
    if "--in" in flags:
        print("check_env: --in only goes with --names", file=sys.stderr)
        return 2

    # 1: client values hold no secret
    findings = client_findings(".", "--process-env" in flags)
    if "--no-files" not in flags:
        try:
            ignored = ignored_files()
            scripts = list(script_files())
            if scripts_root:   # the same file twice (DIR is this folder) is read once
                seen = {os.path.normcase(os.path.realpath(p)) for p, _ in scripts}
                scripts += [(p, lang) for p, lang in script_files(scripts_root)
                            if os.path.normcase(os.path.realpath(p)) not in seen]
        except (OSError, subprocess.CalledProcessError):
            print("check_env: git ls-files failed (not a git repo?)", file=sys.stderr)
            return 2
        # 2: no secret in a git-ignored file outside the env files
        findings += filter(None, (file_finding(p, p) for p in ignored))
        # 3: a script prints no credential in full
        for p, lang in scripts:
            findings += print_findings(p, p, lang)
    return report(findings)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
